//! Pure arithmetic (SPEC §14): floors, slack, price impact and fees. Host tests
//! compare with full-precision reference calculations.

use dad_wire::consts::BPS_DENOM;
use dad_wire::SwapError::{self, ArithmeticOverflow, LegRate};

const BPS: u128 = BPS_DENOM as u128;

/// Divide a two-word numerator by a u64 with a single-word quotient.
#[inline]
fn div_rem_2x1(hi: u64, lo: u64, d: u64) -> (u64, u64) {
    const B: u64 = 1 << 32;
    // Normalize the divisor so its leading bit is set.

    let s = d.leading_zeros();
    let dn = d << s;
    let (d1, d0) = (dn >> 32, dn & (B - 1));
    let un32 = if s == 0 {
        hi
    } else {
        (hi << s) | (lo >> (64 - s))
    };
    let un10 = lo << s;
    let (un1, un0) = (un10 >> 32, un10 & (B - 1));

    // Compute the high quotient digit.
    let mut q1 = un32 / d1;
    let mut r = un32 % d1;
    while q1 >= B || q1 * d0 > (r << 32) + un1 {
        q1 -= 1;
        r += d1;
        if r >= B {
            break;
        }
    }
    let un21 = (un32 << 32)
        .wrapping_add(un1)
        .wrapping_sub(q1.wrapping_mul(dn));

    // Compute the low quotient digit.
    let mut q0 = un21 / d1;
    r = un21 % d1;
    while q0 >= B || q0 * d0 > (r << 32) + un0 {
        q0 -= 1;
        r += d1;
        if r >= B {
            break;
        }
    }
    let rem = (un21 << 32)
        .wrapping_add(un0)
        .wrapping_sub(q0.wrapping_mul(dn))
        >> s;
    ((q1 << 32) | q0, rem)
}

/// Divide a u128 numerator by a nonzero u64 and return quotient and remainder.
#[inline]
fn div_rem_128_64(n: u128, d: u64) -> (u128, u64) {
    let hi = (n >> 64) as u64;
    let lo = n as u64;
    if hi == 0 {
        return ((lo / d) as u128, lo % d);
    }
    let (q1, hi_rem) = (hi / d, hi % d);
    let (q0, rem) = div_rem_2x1(hi_rem, lo, d);
    (((q1 as u128) << 64) | q0 as u128, rem)
}

/// Ceiling division with saturation.
#[inline]
fn div_ceil_128_64(n: u128, d: u64) -> u128 {
    let (q, rem) = div_rem_128_64(n, d);
    if rem != 0 {
        q + 1
    } else {
        q
    }
}

#[inline]
pub fn mul_div_ceil_sat(a: u64, n: u64, d: u64) -> u64 {
    if d == 0 {
        return u64::MAX;
    }

    if let Some(p) = a.checked_mul(n) {
        return p.div_ceil(d);
    }
    let p = a as u128 * n as u128;
    let q = div_ceil_128_64(p, d);
    if q > u64::MAX as u128 {
        u64::MAX
    } else {
        q as u64
    }
}

/// Compute the amount for a HOP_MIN_OUT patch.
#[inline]
pub fn hop_min_out(running: u64, num: u64, den: u64, cap_bps: u16) -> u64 {
    let floor_v = mul_div_ceil_sat(running, num, den);
    let keep = BPS_DENOM.saturating_sub(cap_bps as u64);
    let v = match floor_v.checked_mul(keep) {
        Some(p) => p.div_ceil(BPS_DENOM),
        None => div_ceil_128_64(floor_v as u128 * keep as u128, BPS_DENOM) as u64,
    };
    v.max(1)
}

/// Round the relative output shortfall up to basis points.
#[inline]
pub fn shortfall_bps(floor: u64, out: u64) -> u64 {
    let gap = floor - out;
    match gap.checked_mul(BPS_DENOM) {
        Some(p) => p.div_ceil(floor),
        None => div_ceil_128_64(gap as u128 * BPS, floor) as u64,
    }
}

/// Check the rate and debit the route’s remaining slack when a leg falls short.
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn leg_rate(
    i: u8,
    actual_in: u64,
    actual_out: u64,
    running: u64,
    num: u64,
    den: u64,
    max_slack_bps: u16,
    slack_left: u16,
) -> Result<u16, SwapError> {
    if actual_out == 0 || actual_in == 0 {
        return Err(LegRate(i));
    }
    let floor = mul_div_ceil_sat(actual_in.min(running), num, den);
    if actual_out >= floor {
        return Ok(slack_left);
    }
    let short = shortfall_bps(floor, actual_out);
    let cap = slack_left.min(max_slack_bps) as u64;
    if short > cap {
        return Err(LegRate(i));
    }

    Ok(slack_left - short as u16)
}

/// Round the fee down as floor(base * bps / 10,000).
#[inline]
pub fn fee_of(base: u64, bps: u16) -> Result<u64, SwapError> {
    if let Some(p) = base.checked_mul(bps as u64) {
        return Ok(p / BPS_DENOM);
    }
    let (f, _) = div_rem_128_64(base as u128 * bps as u128, BPS_DENOM);
    u64::try_from(f).map_err(|_| ArithmeticOverflow)
}

/// Represent a 192-bit integer as three words.
type U192 = [u64; 3];

#[inline]
fn mul_128_64(x: u128, m: u64) -> U192 {
    let lo = (x as u64) as u128 * m as u128;
    let hi = (x >> 64) * m as u128;

    let w0 = lo as u64;
    let mid = (lo >> 64) + (hi as u64) as u128;
    let w1 = mid as u64;
    let w2 = ((hi >> 64) + (mid >> 64)) as u64;
    [w2, w1, w0]
}

/// Check price impact with wide integer arithmetic, without floating point.
#[inline]
pub fn impact_ok(in_pre: u64, out_pre: u64, in_post: u64, out_post: u64, cap_bps: u16) -> bool {
    let lhs = mul_128_64(out_post as u128 * in_pre as u128, BPS_DENOM);
    let keep = BPS_DENOM.saturating_sub(cap_bps as u64);
    let rhs = mul_128_64(out_pre as u128 * in_post as u128, keep);
    lhs >= rhs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ceil_ref(a: u64, n: u64, d: u64) -> u128 {
        let p = a as u128 * n as u128;
        p.div_ceil(d as u128)
    }

    #[test]
    fn the_hand_written_division_is_the_native_one_on_every_corner() {
        let cases: &[(u128, u64)] = &[
            (0, 1),
            (0, u64::MAX),
            (1, 1),
            (u128::MAX, 1),
            (u128::MAX, 2),
            (u128::MAX, u64::MAX),
            (u128::MAX, u64::MAX - 1),
            (u128::MAX, 1 << 63),
            (u128::MAX, (1 << 63) + 1),
            (u128::MAX, (1 << 32) - 1),
            (u128::MAX, 1 << 32),
            (u64::MAX as u128 * u64::MAX as u128, u64::MAX),
            (u64::MAX as u128 * u64::MAX as u128, u64::MAX - 1),
            (((u64::MAX - 1) as u128) << 64 | u64::MAX as u128, u64::MAX),
            (((1u128 << 63) - 1) << 64, 1 << 63),
            (1u128 << 127, 3),
            (1u128 << 100, 7),
            (u64::MAX as u128, u64::MAX),
            (u64::MAX as u128, 3),
            (u64::MAX as u128 * 1_000, 1_000),
            (BPS * (u64::MAX as u128), BPS_DENOM),
        ];
        for &(n, d) in cases {
            assert_eq!(
                div_rem_128_64(n, d),
                (n / d as u128, (n % d as u128) as u64),
                "{n} / {d}"
            );
            assert_eq!(div_ceil_128_64(n, d), n.div_ceil(d as u128), "⌈{n}/{d}⌉");
        }
    }

    #[test]
    fn the_hand_written_division_agrees_with_u128_on_many_values() {
        let v: std::vec::Vec<u64> = values(6_000).collect();
        for w in v.as_chunks::<3>().0 {
            let d = w[2].max(1);
            for n in [
                (w[0] as u128) << 64 | w[1] as u128,
                (w[1] as u128) << 64 | w[0] as u128,
                w[0] as u128 * w[1] as u128,
                ((d as u128) << 64) | w[0] as u128,
                (((d - 1) as u128) << 64) | w[1] as u128,
                (d as u128).wrapping_mul(w[0] as u128),
            ] {
                assert_eq!(
                    div_rem_128_64(n, d),
                    (n / d as u128, (n % d as u128) as u64),
                    "{n} / {d}"
                );
                assert_eq!(div_ceil_128_64(n, d), n.div_ceil(d as u128), "⌈{n}/{d}⌉");
            }
        }
    }

    #[test]
    fn the_ceiling_division_is_exact_and_saturates() {
        for &(a, n, d) in &[
            (0u64, 5u64, 7u64),
            (1, 1, 1),
            (10, 3, 7),
            (1_000_000, 990_000, 1_000_000),
            (u64::MAX, u64::MAX, 1),
            (u64::MAX, u64::MAX, u64::MAX),
            (u64::MAX, 2, 3),
            (123_456_789, 987_654_321, 1_000_000_007),
            (u64::MAX, u64::MAX, u64::MAX - 1),
        ] {
            let r = ceil_ref(a, n, d);
            let want = if r > u64::MAX as u128 {
                u64::MAX
            } else {
                r as u64
            };
            assert_eq!(mul_div_ceil_sat(a, n, d), want, "{a}·{n}/{d}");
        }
        assert_eq!(mul_div_ceil_sat(5, 5, 0), u64::MAX);

        assert_eq!(
            mul_div_ceil_sat(u64::MAX, u64::MAX, u64::MAX),
            u64::MAX,
            "(2⁶⁴−1)²/(2⁶⁴−1)"
        );
    }

    #[test]
    fn hop_min_out_is_the_floor_scaled_by_the_cap_and_never_zero() {
        assert_eq!(hop_min_out(1_000, 99, 100, 50), 986);
        assert_eq!(hop_min_out(1_000, 99, 100, 0), 990);

        assert_eq!(hop_min_out(10, 1, 3, 0), 4);

        assert_eq!(hop_min_out(1_000, 99, 100, 10_000), 1);
        assert_eq!(hop_min_out(0, 99, 100, 0), 1);

        assert_eq!(hop_min_out(u64::MAX, u64::MAX, 1, 0), u64::MAX);
        assert_eq!(
            hop_min_out(u64::MAX, u64::MAX, 1, 5_000),
            (u64::MAX as u128 * 5_000).div_ceil(10_000) as u64
        );

        for running in [1u64, 7, 1_000, 123_456_789, u64::MAX / 3] {
            for (num, den) in [(1u64, 1u64), (3, 7), (990_000, 1_000_000), (5, 2)] {
                for cap in [0u16, 1, 30, 500, 9_999, 10_000] {
                    let floor_v = ceil_ref(running, num, den).min(u64::MAX as u128);
                    let v = (floor_v * (10_000 - cap as u128)).div_ceil(10_000);
                    assert_eq!(
                        hop_min_out(running, num, den, cap),
                        (v as u64).max(1),
                        "{running} {num}/{den} cap {cap}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_shortfall_rounds_up_and_stays_in_bps() {
        assert_eq!(shortfall_bps(10_000, 9_999), 1);
        assert_eq!(shortfall_bps(3, 2), 3_334);
        assert_eq!(shortfall_bps(u64::MAX, 1), 10_000);
        assert_eq!(shortfall_bps(u64::MAX, u64::MAX - 1), 1);
        assert_eq!(shortfall_bps(1, 0), 10_000);
    }

    #[test]
    fn the_purse_is_debit_only() {
        assert_eq!(leg_rate(0, 100, 99, 100, 99, 100, 50, 30), Ok(30));

        assert_eq!(leg_rate(0, 100, 150, 100, 99, 100, 50, 30), Ok(30));

        assert_eq!(leg_rate(3, 100, 98, 100, 99, 100, 500, 30), Err(LegRate(3)));

        assert_eq!(leg_rate(3, 100, 98, 100, 99, 100, 500, 200), Ok(98));

        assert_eq!(
            leg_rate(3, 100, 98, 100, 99, 100, 101, 200),
            Err(LegRate(3))
        );

        assert_eq!(leg_rate(1, 100, 99, 100, 1, 1, 0, 10_000), Err(LegRate(1)));
        assert_eq!(leg_rate(1, 100, 100, 100, 1, 1, 0, 0), Ok(0));

        assert_eq!(
            leg_rate(7, 100, 0, 100, 1, 1, 10_000, 10_000),
            Err(LegRate(7))
        );

        assert_eq!(leg_rate(0, 5_000, 1_000, 1_000, 1, 1, 0, 0), Ok(0));

        assert_eq!(leg_rate(0, 500, 500, 1_000, 1, 1, 0, 0), Ok(0));

        assert_eq!(
            leg_rate(2, u64::MAX, u64::MAX - 1, u64::MAX, 3, 1, 0, 0),
            Err(LegRate(2))
        );

        assert_eq!(
            leg_rate(0, 0, 1, 1_000_000, 1, 1, 10_000, 10_000),
            Err(LegRate(0))
        );
        assert_eq!(leg_rate(0, 0, 0, 0, 1, 1, 0, 0), Err(LegRate(0)));
    }

    #[test]
    fn the_written_minimum_is_exactly_the_one_the_rate_check_accepts() {
        let demanded = |floor: u64, cap: u16| -> u64 {
            (1..=floor)
                .rev()
                .take_while(|&out| {
                    leg_rate(0, u64::MAX, out, u64::MAX, floor, u64::MAX, cap, cap).is_ok()
                })
                .last()
                .unwrap_or(floor)
        };

        assert_eq!(hop_min_out(999_700, 1, 1, 47), 995_002);
        assert_eq!(leg_rate(0, 999_700, 995_002, 999_700, 1, 1, 47, 47), Ok(0));
        assert_eq!(
            leg_rate(0, 999_700, 995_001, 999_700, 1, 1, 47, 47),
            Err(LegRate(0)),
            "one atom less is outside the slack budget"
        );

        for floor in [1u64, 2, 3, 99, 1_000, 999_700, 1_000_001, 123_456_789] {
            for cap in [0u16, 1, 7, 47, 50, 300, 9_999] {
                let w = hop_min_out(floor, 1, 1, cap);
                assert_eq!(w, demanded(floor, cap).max(1), "floor {floor} cap {cap}");
                assert!(
                    leg_rate(0, floor, w, floor, 1, 1, cap, cap).is_ok(),
                    "floor {floor} cap {cap}: scritto {w} e poi rifiutato"
                );
            }
        }
    }

    #[test]
    fn the_fee_rounds_down() {
        assert_eq!(fee_of(10_000, 30), Ok(30));
        assert_eq!(fee_of(9_999, 30), Ok(29));
        assert_eq!(fee_of(1, 1_000), Ok(0));
        assert_eq!(fee_of(u64::MAX, 1_000), Ok(u64::MAX / 10));
        assert_eq!(fee_of(u64::MAX, 10_000), Ok(u64::MAX));

        assert_eq!(fee_of(u64::MAX, 10_001), Err(ArithmeticOverflow));
    }

    fn values(n: usize) -> impl Iterator<Item = u64> {
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        (0..n).map(move |_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let shift = (x >> 58) as u32;
            (x >> 6) >> shift
        })
    }

    #[test]
    fn the_64_bit_fast_paths_agree_with_the_128_bit_reference() {
        let v: std::vec::Vec<u64> = values(4_000).collect();
        for w in v.as_chunks::<4>().0 {
            let (a, n, d, c) = (w[0], w[1], w[2].max(1), (w[3] % 10_001) as u16);
            let r = ceil_ref(a, n, d).min(u64::MAX as u128) as u64;
            assert_eq!(mul_div_ceil_sat(a, n, d), r, "{a}·{n}/{d}");
            let hm = (r as u128 * (10_000 - c as u128)).div_ceil(10_000).max(1) as u64;
            assert_eq!(hop_min_out(a, n, d, c), hm, "{a} {n}/{d} cap {c}");
            let (hi, lo) = (a.max(n).max(1), a.min(n));
            if lo < hi {
                let s = ((hi - lo) as u128 * 10_000).div_ceil(hi as u128) as u64;
                assert_eq!(shortfall_bps(hi, lo), s, "{hi} {lo}");
            }
            let f = (a as u128 * (c % 1_001) as u128 / 10_000) as u64;
            assert_eq!(fee_of(a, c % 1_001), Ok(f));
        }
    }

    fn impact_ref(in_pre: u64, out_pre: u64, in_post: u64, out_post: u64, cap: u16) -> bool {
        let keep = 10_000u128.saturating_sub(cap as u128);
        out_post as u128 * in_pre as u128 * 10_000 >= out_pre as u128 * in_post as u128 * keep
    }

    #[test]
    fn impact_matches_the_u128_reference_on_small_values() {
        let vals = [
            0u64,
            1,
            2,
            999,
            1_000,
            1_001,
            65_535,
            1 << 20,
            (1 << 32) - 1,
        ];
        for &a in &vals {
            for &b in &vals {
                for &c in &vals {
                    for &d in &vals {
                        for cap in [0u16, 1, 100, 9_999, 10_000, 65_535] {
                            assert_eq!(
                                impact_ok(a, b, c, d, cap),
                                impact_ref(a, b, c, d, cap),
                                "{a} {b} {c} {d} {cap}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn impact_is_exact_where_u128_would_overflow() {
        let m = u64::MAX;

        assert!(impact_ok(m, m, m, m, 0));

        assert!(impact_ok(m, m, m, m - 1, 1));

        assert!(!impact_ok(m, m, m, m - 1, 0));

        assert!(!impact_ok(m, m, m, m / 2, 4_999));
        assert!(impact_ok(m, m, m, m / 2 + 1, 5_000));

        assert!(!impact_ok(m / 2, m, m - 1, m, 4_999));
        assert!(impact_ok(m / 2, m, m - 1, m, 5_000));

        let lhs = mul_128_64(m as u128 * m as u128, 10_000);
        assert_eq!(lhs[0], 9_999);
        let full = (m as u128 * m as u128).wrapping_mul(10_000);
        assert_eq!(((lhs[1] as u128) << 64) | lhs[2] as u128, full);
    }
}
