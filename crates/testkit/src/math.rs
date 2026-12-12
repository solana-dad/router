//! The arithmetic the made-up venues share: an amount times a rate of two
//! numbers, rounded once, with no 256-bit integer.

/// The whole of a fee in basis points.
pub(crate) const BPS: u64 = 10_000;

/// `⌊a · n / d⌋`, and whether it rounded, for `d` under 2⁹⁵ and not zero;
/// `None` past a u128.
///
/// `n = q·d + r` with `r < d`, so `a·n / d = a·q + a·r / d`; `a` is cut in
/// two halves of 32 bits, so that every product below fits a u128: `r` and
/// a remainder are under `d`, and `d · 2³²` under 2¹²⁷.
fn mul_div(a: u64, n: u128, d: u128) -> Option<(u128, bool)> {
    if d == 0 || d >= 1 << 95 {
        return None;
    }
    let (q, r) = (n / d, n % d);
    let whole = u128::from(a).checked_mul(q)?;
    let (high, low) = (u128::from(a >> 32), u128::from(a & 0xFFFF_FFFF));
    let first = high * r;
    let second = (first % d) * (1 << 32) + low * r;
    let part = (first / d) * (1 << 32) + second / d;
    Some((whole.checked_add(part)?, !second.is_multiple_of(d)))
}

/// `⌈a · n / d⌉`, [`u64::MAX`] past a u64: an amount at a rate, rounded up.
pub(crate) fn up(a: u64, n: u128, d: u128) -> u64 {
    mul_div(a, n, d)
        .and_then(|(floor, rounded)| floor.checked_add(u128::from(rounded)))
        .and_then(|x| u64::try_from(x).ok())
        .unwrap_or(u64::MAX)
}

/// `⌊a · n / d⌋`, [`u64::MAX`] past a u64: an amount at a rate, rounded
/// down.
pub(crate) fn down(a: u64, n: u128, d: u128) -> u64 {
    mul_div(a, n, d)
        .and_then(|(floor, _)| u64::try_from(floor).ok())
        .unwrap_or(u64::MAX)
}

/// The fee of `bps` on `amount`, rounded up: `⌈amount · bps / 10,000⌉`.
pub(crate) fn fee(amount: u64, bps: u16) -> u64 {
    // Under the amount: `bps` is under the whole.
    (u128::from(amount) * u128::from(bps)).div_ceil(u128::from(BPS)) as u64
}

/// The least amount whose fee of `bps` leaves `net`:
/// `⌈net · 10,000 / (10,000 − bps)⌉`. `None` past a u64, and for a fee
/// of the whole or more, which leaves nothing of any amount.
pub(crate) fn gross_for(net: u64, bps: u16) -> Option<u64> {
    let kept = u128::from(BPS.checked_sub(u64::from(bps)).filter(|kept| *kept > 0)?);
    u64::try_from((u128::from(net) * u128::from(BPS)).div_ceil(kept)).ok()
}

/// `⌊x · y / z⌋` of three u64s, `z` not zero; `None` past a u64.
pub(crate) fn ratio(x: u64, y: u64, z: u64) -> Option<u64> {
    u64::try_from(u128::from(x) * u128::from(y) / u128::from(z)).ok()
}

/// `⌈x · y / z⌉` of three u64s, `z` not zero; `None` past a u64.
pub(crate) fn ratio_up(x: u64, y: u64, z: u64) -> Option<u64> {
    u64::try_from((u128::from(x) * u128::from(y)).div_ceil(u128::from(z))).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `a · n / d` by long division, a bit at a time over the 192 bits of
    /// the product: the reference.
    fn reference(a: u64, n: u128, d: u128) -> Option<(u128, bool)> {
        let low = u128::from(a) * (n & u128::from(u64::MAX));
        let mid = u128::from(a) * (n >> 64) + (low >> 64);
        let words = [(mid >> 64) as u64, mid as u64, low as u64];
        let (mut quotient, mut rest) = (0u128, 0u128);
        for word in words {
            for bit in (0..64).rev() {
                rest = rest * 2 + u128::from(word >> bit & 1);
                let one = rest >= d;
                if one {
                    rest -= d;
                }
                quotient = quotient.checked_mul(2)? + u128::from(one);
            }
        }
        Some((quotient, rest != 0))
    }

    /// The split product is the product, at the edges of the halves and of
    /// the divisor, and where it is past a u128.
    #[test]
    fn a_rate_of_two_numbers_is_rounded_once() {
        let cases: [(u64, u128, u128); 9] = [
            (7, 3, 2),
            (u64::MAX, 1, 1),
            (u64::MAX, u128::from(u64::MAX), u128::from(u64::MAX)),
            (1 << 32, (1 << 77) + 5, (1 << 78) - 1),
            ((1 << 32) - 1, (1 << 90) + 1, (1 << 94) + 3),
            (123_456_789_012_345, 98_765_432_109_876_543_210, 1 << 64),
            (u64::MAX, (1 << 78) - 1, (1 << 94) - 1),
            (u64::MAX, u128::MAX, 3),
            (u64::MAX, u128::MAX, (1 << 94) + 1),
        ];
        for (a, n, d) in cases {
            assert_eq!(mul_div(a, n, d), reference(a, n, d), "{a} · {n} / {d}");
        }
        assert_eq!(mul_div(1, 1, 0), None);
        assert_eq!(mul_div(1, 1, 1 << 95), None);
        assert_eq!((up(3, 1, 2), down(3, 1, 2)), (2, 1));
        assert_eq!((up(4, 1, 2), down(4, 1, 2)), (2, 2));
        assert_eq!(up(u64::MAX, 2, 1), u64::MAX);
        assert_eq!(down(u64::MAX, 2, 1), u64::MAX);
    }

    #[test]
    fn a_fee_is_rounded_up_and_its_gross_is_the_least() {
        assert_eq!(fee(1, 1), 1);
        assert_eq!(fee(10_000, 30), 30);
        assert_eq!(fee(0, 9_999), 0);
        assert_eq!(gross_for(1, 10_000), None);
        assert_eq!(gross_for(1, u16::MAX), None);
        for (net, bps) in [(1, 30), (997, 30), (1_000_000, 9_999), (5, 0)] {
            let gross = gross_for(net, bps).unwrap();
            assert!(gross - fee(gross, bps) >= net, "{net} at {bps}");
            assert!(
                gross == 0 || gross - 1 - fee(gross - 1, bps) < net,
                "{net} at {bps}"
            );
        }
    }
}
