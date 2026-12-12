//! **An amount at a rate**: `amount · rate`, rounded once, where the rate
//! is what a pool's state holds of its price before a swap moves it.
//!
//! A pool's price is a ratio of numbers its state has exactly: two
//! reserves and the two halves of a fee, or the square of a `√P` in
//! Q64.64. What an amount is worth at it is one product over another,
//! both past a u128, and the square of a `√P` times an amount is past 256
//! bits. Rounded factor by factor the answer drifts by an atom a factor;
//! here it is one division, exact, and one rounding.
//!
//! Every answer is a u64 that **saturates**: an amount at a rate can be
//! worth more than a u64 holds, and the answer is then the most one
//! holds, which is more than any balance and less than the amount is
//! worth. `None` is a rate with nothing under it: a divisor of zero.

use crate::u256::U256;

/// The quotient as a u64, [`u64::MAX`] past one.
fn saturated(q: &U256) -> u64 {
    q.try_u128()
        .and_then(|q| u64::try_from(q).ok())
        .unwrap_or(u64::MAX)
}

/// One more, where a quotient that rounds up left a remainder.
fn rounded(floor: u64, round_up: bool, remainder: bool) -> u64 {
    if round_up && remainder {
        floor.saturating_add(1)
    } else {
        floor
    }
}

/// **`a · b / (c · d)`**, rounded up where `round_up` and down otherwise,
/// [`u64::MAX`] past a u64. Both products are taken whole, in 256 bits,
/// and divided once. `None` where `c` or `d` is zero.
///
/// An amount at the rate of two reserves and a fee is this: the amount
/// and the part of the fee's fraction on its side as `a`, the reserve it
/// is paid from as `b`, the reserve it is paid into and the other part of
/// the fraction as `c` and `d`.
pub fn at_ratio(a: u128, b: u128, c: u128, d: u128, round_up: bool) -> Option<u64> {
    let (q, r) = U256::mul(a, b).div_rem(&U256::mul(c, d))?;
    Some(rounded(saturated(&q), round_up, !r.is_zero()))
}

/// **Token B for `amount` of token A at `√P`**, times `n / d`:
/// `amount · √P² · n / (2¹²⁸ · d)`, with `√P` in Q64.64, rounded up where
/// `round_up`, [`u64::MAX`] past a u64. `None` where `d` is zero.
///
/// `√P²` is 256 bits and its product with the amount more: the high and
/// the low half of the square are multiplied apart, and the division by
/// `2¹²⁸` is exact because what it leaves is kept (the low half of the
/// low product), and counts as a remainder.
pub fn b_for_a_at_sqrt_price(
    amount: u64,
    sqrt_price: u128,
    n: u64,
    d: u64,
    round_up: bool,
) -> Option<u64> {
    if d == 0 {
        return None;
    }
    // Under 2¹²⁸: two u64.
    let m = u128::from(amount) * u128::from(n);
    let (square_hi, square_lo) = U256::mul(sqrt_price, sqrt_price).parts();
    // `m · √P² / 2¹²⁸ = m · hi + (m · lo) / 2¹²⁸`. The sum is under 2²⁵⁶:
    // `m` is two u64 multiplied, 2¹²⁸ − 2⁶⁵ + 1 at most, and `hi` is
    // 2¹²⁸ − 2 at most.
    let (low_hi, low_lo) = U256::mul(m, square_lo).parts();
    let whole = U256::mul(m, square_hi).checked_add(&U256::from(low_hi))?;
    let (q, r) = whole.div_rem(&U256::from(d))?;
    Some(rounded(
        saturated(&q),
        round_up,
        !r.is_zero() || low_lo != 0,
    ))
}

/// **Token A for `amount` of token B at `√P`**, times `n / d`:
/// `amount · 2¹²⁸ · n / (√P² · d)`, with `√P` in Q64.64, rounded up where
/// `round_up`, [`u64::MAX`] past a u64. `None` where `√P` or `d` is zero.
pub fn a_for_b_at_sqrt_price(
    amount: u64,
    sqrt_price: u128,
    n: u64,
    d: u64,
    round_up: bool,
) -> Option<u64> {
    if d == 0 || sqrt_price == 0 {
        return None;
    }
    // Under 2¹²⁸: two u64.
    let m = u128::from(amount) * u128::from(n);
    let numerator = U256::from_parts(m, 0);
    let Some(denominator) = U256::mul(sqrt_price, sqrt_price).scale(u128::from(d)) else {
        // A divisor past 256 bits is past the numerator: nothing, and all
        // of it a remainder.
        return Some(rounded(0, round_up, m != 0));
    };
    let (q, r) = numerator.div_rem(&denominator)?;
    Some(rounded(saturated(&q), round_up, !r.is_zero()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::u256::tests::Xorshift;

    /// An unsigned integer of 512 bits, for these tests alone: the
    /// products above are taken here by another road, a limb at a time,
    /// and divided a bit at a time.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    struct Wide([u64; 8]);

    impl Wide {
        const ZERO: Wide = Wide([0; 8]);

        fn of(x: u128) -> Wide {
            let mut w = [0; 8];
            w[7] = x as u64;
            w[6] = (x >> 64) as u64;
            Wide(w)
        }

        /// `self · x`; the tests stay under 512 bits.
        fn times(self, x: u128) -> Wide {
            let mut out = [0u64; 8];
            for (shift, limb) in [(0usize, x as u64), (1, (x >> 64) as u64)] {
                let mut carry = 0u128;
                for i in (0..8usize).rev() {
                    let Some(at) = i.checked_sub(shift) else {
                        assert_eq!(u128::from(self.0[i]) * u128::from(limb) + carry, 0);
                        continue;
                    };
                    let sum =
                        u128::from(self.0[i]) * u128::from(limb) + u128::from(out[at]) + carry;
                    out[at] = sum as u64;
                    carry = sum >> 64;
                }
                assert_eq!(carry, 0, "past 512 bits");
            }
            Wide(out)
        }

        fn bit(&self, i: usize) -> bool {
            self.0[7 - i / 64] >> (i % 64) & 1 == 1
        }

        fn shl1(&mut self, low: bool) {
            let mut carry = u64::from(low);
            for limb in self.0.iter_mut().rev() {
                let next = *limb >> 63;
                *limb = (*limb << 1) | carry;
                carry = next;
            }
            assert_eq!(carry, 0, "past 512 bits");
        }

        fn sub(&mut self, o: &Wide) {
            let mut borrow = false;
            for i in (0..8).rev() {
                let (x, b1) = self.0[i].overflowing_sub(o.0[i]);
                let (x, b2) = x.overflowing_sub(u64::from(borrow));
                self.0[i] = x;
                borrow = b1 || b2;
            }
            assert!(!borrow);
        }

        /// `(self / d, whether a remainder is left)`, a bit at a time; the
        /// quotient as a u64 that saturates.
        fn over(&self, d: &Wide) -> (u64, bool) {
            assert_ne!(*d, Wide::ZERO);
            let (mut q, mut r) = (Wide::ZERO, Wide::ZERO);
            for i in (0..512).rev() {
                r.shl1(self.bit(i));
                q.shl1(false);
                if r >= *d {
                    r.sub(d);
                    q.0[7] |= 1;
                }
            }
            let fits = q.0[..7].iter().all(|limb| *limb == 0);
            (if fits { q.0[7] } else { u64::MAX }, r != Wide::ZERO)
        }
    }

    const Q128: Wide = Wide([0, 0, 0, 0, 0, 1, 0, 0]);

    fn expected((floor, remainder): (u64, bool), up: bool) -> u64 {
        if up && remainder {
            floor.saturating_add(1)
        } else {
            floor
        }
    }

    /// A u64 of a random length in bits, the ends of the range included.
    fn sized(x: &mut Xorshift) -> u64 {
        match x.next() % 16 {
            0 => 0,
            1 => 1,
            2 => u64::MAX,
            _ => x.next() >> (x.next() % 64),
        }
    }

    /// The test's own integer divides as the native one does where both
    /// can: the reference the three functions are judged by is one.
    #[test]
    fn the_reference_divides() {
        let mut x = Xorshift(0x4A7E_0000_0000_0001);
        for _ in 0..5_000 {
            let (n, d) = (x.sized_u128(), x.sized_u128().max(1));
            let (q, r) = Wide::of(n).over(&Wide::of(d));
            let want = u64::try_from(n / d).unwrap_or(u64::MAX);
            assert_eq!((q, r), (want, n % d != 0), "{n} / {d}");
        }
        // A product taken a limb at a time, against the native one.
        assert_eq!(
            Wide::of(u128::from(u64::MAX)).times(u128::from(u64::MAX)),
            Wide::of(u128::from(u64::MAX) * u128::from(u64::MAX))
        );
        assert_eq!(Wide::of(1 << 127).times(2), Wide([0, 0, 0, 0, 0, 1, 0, 0]));
    }

    /// **One product over another, whole**: on factors of every length,
    /// against the reference; by hand where a factor-by-factor rounding
    /// would be an atom off; and saturating.
    #[test]
    fn a_ratio_of_products_is_divided_once() {
        let mut x = Xorshift(0x4A7E_0000_0000_0002);
        let (mut exact, mut saturated, mut up_differs) = (0u32, 0u32, 0u32);
        for _ in 0..10_000 {
            let (a, b) = (x.sized_u128(), x.sized_u128());
            let (c, d) = (x.sized_u128(), x.sized_u128());
            if c == 0 || d == 0 {
                assert_eq!(at_ratio(a, b, c, d, false), None);
                assert_eq!(at_ratio(a, b, c, d, true), None);
                continue;
            }
            let want = Wide::of(a).times(b).over(&Wide::of(c).times(d));
            for up in [false, true] {
                assert_eq!(
                    at_ratio(a, b, c, d, up),
                    Some(expected(want, up)),
                    "{a}·{b} / ({c}·{d}), up {up}"
                );
            }
            exact += u32::from(!want.1);
            saturated += u32::from(want.0 == u64::MAX);
            up_differs += u32::from(want.1 && want.0 != u64::MAX);
        }
        assert!(
            exact > 25 && saturated > 250 && up_differs > 250,
            "exact {exact}, saturated {saturated}, rounded {up_differs}"
        );
        // 10·7/(3·5) = 4.67: 4 down, 5 up.
        assert_eq!(at_ratio(10, 7, 3, 5, false), Some(4));
        assert_eq!(at_ratio(10, 7, 3, 5, true), Some(5));
        // Exact: nothing is added.
        assert_eq!(at_ratio(10, 6, 3, 5, true), Some(4));
        // Rounded a factor at a time, ⌈⌈7·3/2⌉·3/2⌉ is 17: the whole is
        // 15.75, and 16.
        assert_eq!(at_ratio(7, 9, 2, 2, true), Some(16));
        assert_eq!(at_ratio(7, 9, 2, 2, false), Some(15));
        // Nothing in is nothing out, and no remainder.
        assert_eq!(at_ratio(0, 9, 2, 2, true), Some(0));
        // The largest factors there are, and a rate past a u64.
        assert_eq!(
            at_ratio(u128::MAX, u128::MAX, u128::MAX, u128::MAX, true),
            Some(1)
        );
        assert_eq!(at_ratio(u128::MAX, u128::MAX, 1, 1, false), Some(u64::MAX));
        assert_eq!(at_ratio(1 << 64, 1, 1, 1, false), Some(u64::MAX));
        assert_eq!(at_ratio((1 << 64) - 1, 1, 1, 1, true), Some(u64::MAX));
        // A rate under 2⁻¹²⁸: nothing down, one atom up.
        assert_eq!(at_ratio(1, 1, u128::MAX, u128::MAX, false), Some(0));
        assert_eq!(at_ratio(1, 1, u128::MAX, u128::MAX, true), Some(1));
    }

    /// **An amount of token A at `√P`**: `amount · √P² · n / (2¹²⁸ · d)`
    /// against the reference, on prices from the least a pool has to the
    /// most a u128 holds; by hand at price one.
    #[test]
    fn token_b_for_token_a_is_the_square_whole() {
        let mut x = Xorshift(0x4A7E_0000_0000_0003);
        let (mut carried, mut saturated, mut rounded) = (0u32, 0u32, 0u32);
        for _ in 0..10_000 {
            let (amount, n, d) = (sized(&mut x), sized(&mut x), sized(&mut x));
            let sqrt = x.sized_u128();
            if d == 0 {
                assert_eq!(b_for_a_at_sqrt_price(amount, sqrt, n, d, true), None);
                continue;
            }
            let numerator = Wide::of(u128::from(amount))
                .times(u128::from(n))
                .times(sqrt)
                .times(sqrt);
            let want = numerator.over(&Q128.times(u128::from(d)));
            for up in [false, true] {
                assert_eq!(
                    b_for_a_at_sqrt_price(amount, sqrt, n, d, up),
                    Some(expected(want, up)),
                    "{amount}·{sqrt}²·{n} / (2¹²⁸·{d}), up {up}"
                );
            }
            // Where only what the shift by 2¹²⁸ drops is left over.
            let floor = numerator.over(&Q128);
            carried += u32::from(floor.1 && floor.0 != u64::MAX && floor.0.is_multiple_of(d));
            saturated += u32::from(want.0 == u64::MAX);
            rounded += u32::from(want.1 && want.0 != u64::MAX);
        }
        assert!(
            carried > 5 && saturated > 250 && rounded > 250,
            "carried {carried}, saturated {saturated}, rounded {rounded}"
        );
        let one = 1u128 << 64;
        // At price one, an amount is itself; at price four, four times.
        assert_eq!(b_for_a_at_sqrt_price(1_000, one, 1, 1, true), Some(1_000));
        assert_eq!(
            b_for_a_at_sqrt_price(1_000, 2 * one, 1, 1, false),
            Some(4_000)
        );
        // A fee of 0.3 %: 997 of a thousand, exactly; of 1,001, 997.997.
        assert_eq!(
            b_for_a_at_sqrt_price(1_000, one, 997_000, 1_000_000, true),
            Some(997)
        );
        assert_eq!(
            b_for_a_at_sqrt_price(1_001, one, 997_000, 1_000_000, true),
            Some(998)
        );
        assert_eq!(
            b_for_a_at_sqrt_price(1_001, one, 997_000, 1_000_000, false),
            Some(997)
        );
        // One unit of √P over one: the price is 1 + 2⁻⁶³ + 2⁻¹²⁸, and what
        // is past the atoms shows only as a remainder.
        assert_eq!(b_for_a_at_sqrt_price(1, one + 1, 1, 1, false), Some(1));
        assert_eq!(b_for_a_at_sqrt_price(1, one + 1, 1, 1, true), Some(2));
        // A price under 2⁻⁶⁴ an atom: nothing down, one atom up, whatever
        // the amount; and no price pays nothing either way.
        assert_eq!(
            b_for_a_at_sqrt_price(u64::MAX, 1 << 31, 1, 1, false),
            Some(0)
        );
        assert_eq!(
            b_for_a_at_sqrt_price(u64::MAX, 1 << 31, 1, 1, true),
            Some(1)
        );
        assert_eq!(b_for_a_at_sqrt_price(u64::MAX, 0, 1, 1, true), Some(0));
        assert_eq!(b_for_a_at_sqrt_price(0, one, 1, 1, true), Some(0));
        // A price over 2⁶⁴ an atom, and the largest there is.
        assert_eq!(
            b_for_a_at_sqrt_price(1, 1 << 97, 1, 1, false),
            Some(u64::MAX)
        );
        assert_eq!(
            b_for_a_at_sqrt_price(u64::MAX, u128::MAX, u64::MAX, 1, false),
            Some(u64::MAX)
        );
        assert_eq!(
            b_for_a_at_sqrt_price(1, 1 << 96, 1, 1, false),
            Some(u64::MAX)
        );
        assert_eq!(
            b_for_a_at_sqrt_price(1, (1 << 96) - 1, 1, 2, false),
            Some(u64::MAX / 2)
        );
    }

    /// **An amount of token B at `√P`**: `amount · 2¹²⁸ · n / (√P² · d)`
    /// against the reference; by hand at price one; and it is the other
    /// function read backwards.
    #[test]
    fn token_a_for_token_b_is_the_square_whole() {
        let mut x = Xorshift(0x4A7E_0000_0000_0004);
        let (mut wide, mut saturated, mut rounded) = (0u32, 0u32, 0u32);
        for _ in 0..10_000 {
            let (amount, n, d) = (sized(&mut x), sized(&mut x), sized(&mut x));
            // Short enough for the reference: `√P² · d` under 512 bits
            // always is.
            let sqrt = x.sized_u128();
            if d == 0 || sqrt == 0 {
                assert_eq!(a_for_b_at_sqrt_price(amount, sqrt, n, d, false), None);
                continue;
            }
            let numerator = Q128.times(u128::from(amount)).times(u128::from(n));
            let denominator = Wide::of(sqrt).times(sqrt).times(u128::from(d));
            let want = numerator.over(&denominator);
            for up in [false, true] {
                assert_eq!(
                    a_for_b_at_sqrt_price(amount, sqrt, n, d, up),
                    Some(expected(want, up)),
                    "{amount}·2¹²⁸·{n} / ({sqrt}²·{d}), up {up}"
                );
            }
            wide += u32::from(U256::mul(sqrt, sqrt).scale(u128::from(d)).is_none());
            saturated += u32::from(want.0 == u64::MAX);
            rounded += u32::from(want.1 && want.0 != u64::MAX);
        }
        assert!(
            wide > 25 && saturated > 250 && rounded > 250,
            "wide {wide}, saturated {saturated}, rounded {rounded}"
        );
        let one = 1u128 << 64;
        assert_eq!(a_for_b_at_sqrt_price(1_000, one, 1, 1, true), Some(1_000));
        assert_eq!(
            a_for_b_at_sqrt_price(1_000, 2 * one, 1, 1, false),
            Some(250)
        );
        assert_eq!(
            a_for_b_at_sqrt_price(1_001, 2 * one, 1, 1, false),
            Some(250)
        );
        assert_eq!(a_for_b_at_sqrt_price(1_001, 2 * one, 1, 1, true), Some(251));
        // A price over 2⁶⁴ an atom: nothing down, one atom up; a price
        // past what the divisor holds in 256 bits, the same.
        assert_eq!(
            a_for_b_at_sqrt_price(u64::MAX, 1 << 97, 1, 1, false),
            Some(0)
        );
        assert_eq!(
            a_for_b_at_sqrt_price(u64::MAX, 1 << 97, 1, 1, true),
            Some(1)
        );
        assert_eq!(
            a_for_b_at_sqrt_price(u64::MAX, u128::MAX, u64::MAX, u64::MAX, false),
            Some(0)
        );
        assert_eq!(
            a_for_b_at_sqrt_price(u64::MAX, u128::MAX, u64::MAX, u64::MAX, true),
            Some(1)
        );
        assert_eq!(
            a_for_b_at_sqrt_price(0, u128::MAX, u64::MAX, u64::MAX, true),
            Some(0)
        );
        // A price under 2⁻⁶⁴ an atom: past a u64.
        assert_eq!(
            a_for_b_at_sqrt_price(1, 1 << 31, 1, 1, false),
            Some(u64::MAX)
        );
        // Backwards: what an amount of A is worth in B, rounded up, costs
        // that amount of A at least, rounded down.
        let mut x = Xorshift(0x4A7E_0000_0000_0005);
        let mut held = 0u32;
        for _ in 0..5_000 {
            let amount = sized(&mut x);
            let sqrt = (x.sized_u128() >> 32).max(1 << 32);
            let (n, d) = (1 + x.next() % 1_000_000, 1_000_000);
            let Some(b) =
                b_for_a_at_sqrt_price(amount, sqrt, n, d, true).filter(|b| *b != u64::MAX)
            else {
                continue;
            };
            let back = a_for_b_at_sqrt_price(b, sqrt, d, n, false).unwrap();
            assert!(back >= amount, "{amount} at {sqrt}: {b}, back {back}");
            held += 1;
        }
        assert!(held > 1_250, "{held}");
    }
}
