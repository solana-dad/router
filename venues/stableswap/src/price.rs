//! **What a swap pays**: its amount, one atom for one, less the pair's fee
//! that way.

/// Basis points in the whole.
pub const WHOLE: u64 = 10_000;

/// **The fee the program swaps at**, of what the pair's account says that
/// way: from nothing to the whole amount. `None` below nothing or over the
/// whole, which it refuses.
pub fn rate(bps: i16) -> Option<u64> {
    u64::try_from(bps).ok().filter(|bps| *bps <= WHOLE)
}

/// What a swap leaves with the exchange, and what it pays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swapped {
    pub fee: u64,
    pub out: u64,
}

/// **A swap of `amount` at a fee of `bps`** ([`rate`]), as the program
/// works it out: the fee rounded down, in a `u64`. `None` where the amount
/// times the fee is past one, which the program refuses.
pub fn swapped(amount: u64, bps: u64) -> Option<Swapped> {
    let fee = amount.checked_mul(bps)? / WHOLE;
    Some(Swapped {
        fee,
        out: amount.checked_sub(fee)?,
    })
}

/// **What `amount` is worth at the pair's rate**: of the input, what it
/// pays, rounded up; of the output (`exact_in` false), what it costs,
/// rounded down. [`u64::MAX`] is that much at least. `None` where the fee
/// is the whole amount.
pub fn at_spot(amount: u64, bps: u64, exact_in: bool) -> Option<u64> {
    let kept = u128::from(WHOLE.checked_sub(bps).filter(|kept| *kept != 0)?);
    let (amount, whole) = (u128::from(amount), u128::from(WHOLE));
    let worth = if exact_in {
        (amount * kept).div_ceil(whole)
    } else {
        amount * whole / kept
    };
    Some(u64::try_from(worth).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The amounts the program paid when it ran them.
    #[test]
    fn a_swap_pays_its_amount_less_the_fee_rounded_down() {
        for (amount, bps, fee, out) in [
            (1, 8, 0, 1),
            (1_249, 8, 0, 1_249),
            (1_250, 8, 1, 1_249),
            (1_000_000, 8, 800, 999_200),
            (19_945_599_339, 11, 21_940_159, 19_923_659_180),
            (1_000_000, 10_000, 1_000_000, 0),
            (1 << 63, 0, 0, 1 << 63),
        ] {
            assert_eq!(swapped(amount, bps), Some(Swapped { fee, out }));
        }
        assert!(swapped(u64::MAX / 8, 8).is_some());
        assert_eq!(swapped(u64::MAX / 8 + 1, 8), None);
    }

    /// A fee below nothing, or over the whole, is no fee.
    #[test]
    fn a_rate_is_from_nothing_to_the_whole() {
        assert_eq!(
            [-1, 0, 8, 10_000, 10_001].map(rate),
            [None, Some(0), Some(8), Some(10_000), None]
        );
    }

    /// A swap pays its spot answer, to the atom; what an answer costs is
    /// its amount or more.
    #[test]
    fn the_spot_answer_is_the_swap() {
        for bps in [0, 1, 8, 12, 9_999] {
            for amount in [1, 7, 1_249, 1_250, 10_049, 999_999_999, u64::MAX / 10_000] {
                let out = swapped(amount, bps).unwrap().out;
                assert_eq!(at_spot(amount, bps, true), Some(out));
                assert!(at_spot(out, bps, false).unwrap() >= amount);
            }
        }
        assert_eq!(at_spot(u64::MAX, 1, false), Some(u64::MAX));
        assert_eq!(at_spot(1, 10_000, true), None);
    }
}
