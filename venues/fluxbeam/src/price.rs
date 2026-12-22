//! **What a swap on a pool pays**: the program's arithmetic, on numbers.
//!
//! As token-swap computes a swap (`SwapCurve::swap`, `ConstantProductCurve`):
//!
//! - each fee is its fraction of the input, rounded down, and one atom
//!   where that rounds to nothing (`calculate_fee`); a fee of numerator
//!   zero is nothing. The pool's fee and the owner's are taken apart;
//! - the rest, `net`, is swapped on `x · y = k`: the pool's new output
//!   reserve is `⌈R_in · R_out / (R_in + net)⌉`, and it pays what leaves
//!   its old one, `⌊R_out · net / (R_in + net)⌋`; a swap that pays nothing
//!   is refused;
//! - the input it takes back from that is the least that keeps `k`:
//!   `⌈k / R_out'⌉ − R_in`, which can be less than `net`. What it does not
//!   take stays with the trader: the program takes that plus the two fees.
//!
//! The arithmetic is in u128, as the program's; nothing here reads an
//! account. A mint's transfer fee is the pool's to apply
//! ([`crate::FluxBeamPool`]).

use dad_num::rate::at_ratio;

use crate::accounts::{Fees, Fraction};

/// **A fee of `amount`** at `fraction`, as the program computes it: the
/// floor of the fraction, one atom where that is nothing, nothing for a
/// numerator of zero or an amount of zero. `None` where the program has
/// no answer: a denominator of zero under a numerator that is not.
pub fn fee(amount: u128, fraction: Fraction) -> Option<u128> {
    if fraction.numerator == 0 || amount == 0 {
        return Some(0);
    }
    let fee = amount
        .checked_mul(u128::from(fraction.numerator))?
        .checked_div(u128::from(fraction.denominator))?;
    Some(fee.max(1))
}

/// The program's `checked_ceil_div` (spl-math) of `dividend` by
/// `divisor`: the quotient rounded up, and the least divisor that still
/// gives it. A quotient of zero is no answer, as the program has none:
/// a pool whose product is under its new input reserve swaps nothing.
fn ceil_div(dividend: u128, divisor: u128) -> Option<(u128, u128)> {
    let quotient = dividend.checked_div(divisor)?;
    if quotient == 0 {
        return None;
    }
    if dividend.checked_rem(divisor)? == 0 {
        return Some((quotient, divisor));
    }
    let quotient = quotient.checked_add(1)?;
    let mut divisor = dividend.checked_div(quotient)?;
    if dividend.checked_rem(quotient)? > 0 {
        divisor = divisor.checked_add(1)?;
    }
    Some((quotient, divisor))
}

/// What a swap moves, on the amount that reached the pool's vault.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swapped {
    /// What the program takes of the amount: the input the curve keeps
    /// and the two fees.
    pub takes: u64,
    /// What the pool's output vault sends.
    pub pays: u64,
    /// The pool's fee and the owner's, in atoms of the input.
    pub trade_fee: u64,
    pub owner_fee: u64,
}

/// **`amount` reaches the pool**: what the pool sends for it, and what of
/// it the program takes. `None` where the program refuses the swap: the
/// fees are the whole of it, nothing would be paid, or a number is past
/// what it computes in.
pub fn swap(amount: u64, reserve_in: u64, reserve_out: u64, fees: &Fees) -> Option<Swapped> {
    let amount = u128::from(amount);
    let trade_fee = fee(amount, fees.trade)?;
    let owner_fee = fee(amount, fees.owner_trade)?;
    let total = trade_fee.checked_add(owner_fee)?;
    let net = amount.checked_sub(total)?;
    let (reserve_in, reserve_out) = (u128::from(reserve_in), u128::from(reserve_out));
    let invariant = reserve_in.checked_mul(reserve_out)?;
    let (new_out, new_in) = ceil_div(invariant, reserve_in.checked_add(net)?)?;
    let kept = new_in.checked_sub(reserve_in)?;
    let pays = reserve_out.checked_sub(new_out)?;
    if pays == 0 {
        return None;
    }
    Some(Swapped {
        takes: u64::try_from(kept.checked_add(total)?).ok()?,
        pays: u64::try_from(pays).ok()?,
        trade_fee: u64::try_from(trade_fee).ok()?,
        owner_fee: u64::try_from(owner_fee).ok()?,
    })
}

/// **Whether a swap of `amount` may leave atoms of it with the trader**, on
/// these reserves or on what trades before it make of them.
///
/// The program takes the least input that keeps the product, so what it
/// leaves is under `R_in' / R_out'` atoms, the reserves the swap leaves:
/// nothing, wherever the pool then holds as many atoms of the output as of
/// the input. The answer is of twice that ratio, since a swap lands on
/// reserves the trades before it may have moved: a price moved by more is
/// past a slippage of half the output.
pub fn may_leave(amount: u64, reserve_in: u64, reserve_out: u64, fees: &Fees) -> bool {
    let Some(swapped) = swap(amount, reserve_in, reserve_out, fees) else {
        return true;
    };
    let new_in = u128::from(reserve_in) + u128::from(amount);
    let new_out = u128::from(reserve_out.saturating_sub(swapped.pays));
    new_in * 2 > new_out
}

/// **What the two fees leave of a swap, as one fraction**: `kept` parts
/// of `whole`, `whole` the product of the two denominators. `None` where
/// they leave nothing, or a fraction is not one the program accepts.
pub fn left(fees: &Fees) -> Option<(u128, u128)> {
    let part = |f: Fraction| -> Option<(u128, u128)> {
        match (f.numerator, f.denominator) {
            (0, _) => Some((0, 1)),
            (n, d) if n < d => Some((u128::from(n), u128::from(d))),
            _ => None,
        }
    };
    let (tn, td) = part(fees.trade)?;
    let (on, od) = part(fees.owner_trade)?;
    let whole = td.checked_mul(od)?;
    let kept = whole
        .checked_sub(tn.checked_mul(od)?)?
        .checked_sub(on.checked_mul(td)?)?;
    (kept != 0).then_some((kept, whole))
}

/// **`amount` at the pool's price before a swap moves it**, the two fees
/// taken at their fractions: the rate `R_out · kept / (R_in · whole)`.
///
/// - `exact_in`: what `amount` of the input is worth, `⌈amount · rate⌉`;
/// - otherwise: what `amount` of the output costs, `⌊amount / rate⌋`.
///
/// One division of the whole products, rounded once, [`u64::MAX`] past a
/// u64. `None` for a reserve of zero on either side, which the program
/// swaps nothing through, or fees that leave nothing.
pub fn at_spot(
    amount: u64,
    reserve_in: u64,
    reserve_out: u64,
    fees: &Fees,
    exact_in: bool,
) -> Option<u64> {
    let (kept, whole) = left(fees)?;
    if reserve_out == 0 {
        return None;
    }
    let amount = u128::from(amount);
    if reserve_in == 0 {
        return None;
    }
    let (reserve_in, reserve_out) = (u128::from(reserve_in), u128::from(reserve_out));
    if exact_in {
        at_ratio(amount * reserve_out, kept, reserve_in, whole, true)
    } else {
        at_ratio(amount * reserve_in, whole, reserve_out, kept, false)
    }
}

/// **The small-trade bound**: the most a swap of `amount` reaching the
/// pool is paid over [`at_spot`]'s answer for it. Each fee is rounded
/// down, so a swap keeps under an atom of the input more than the
/// fractions leave, per fee; what that is worth at the rate is the bound,
/// as the answer on what the program's fees leave over the answer on the
/// fractions. Nothing where the fees leave no more than their fractions
/// (an atom's minimum fee takes more), and nothing where there is no
/// answer.
pub fn small_trade_bound(amount: u64, reserve_in: u64, reserve_out: u64, fees: &Fees) -> u64 {
    let Some((kept, whole)) = left(fees) else {
        return 0;
    };
    let wide = u128::from(amount);
    let (Some(trade), Some(owner)) = (fee(wide, fees.trade), fee(wide, fees.owner_trade)) else {
        return 0;
    };
    let Some(net) = trade
        .checked_add(owner)
        .and_then(|total| wide.checked_sub(total))
    else {
        return 0;
    };
    if reserve_in == 0 || reserve_out == 0 {
        return 0;
    }
    // The usual fee fractions fit in these cross-products. For wider
    // fractions, skip this shortcut and compare the rounded answers.
    if matches!((net.checked_mul(whole), wide.checked_mul(kept)),
        (Some(net), Some(spot)) if net <= spot)
    {
        return 0;
    }
    let (reserve_in, reserve_out) = (u128::from(reserve_in), u128::from(reserve_out));
    let charged = at_ratio(net * reserve_out, 1, reserve_in, 1, true).unwrap_or(0);
    let fraction = at_ratio(wide * reserve_out, kept, reserve_in, whole, true).unwrap_or(0);
    charged.saturating_sub(fraction)
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn fraction(numerator: u64, denominator: u64) -> Fraction {
        Fraction {
            numerator,
            denominator,
        }
    }

    #[test]
    fn the_bound_accepts_large_fee_denominators() {
        let fees = Fees {
            trade: fraction(1, u64::MAX),
            owner_trade: fraction(1, u64::MAX - 1),
            owner_withdraw: fraction(0, 0),
            host: fraction(0, 0),
        };
        assert_eq!(small_trade_bound(10_000, 10_000, 20_000, &fees), 0);
    }

    /// FluxBeam's most common fees: 20 in 10,000 to the pool, 5 in
    /// 10,000 to the owner.
    const FEES: Fees = Fees {
        trade: fraction(20, 10_000),
        owner_trade: fraction(5, 10_000),
        owner_withdraw: fraction(0, 0),
        host: fraction(20, 10_000),
    };

    /// The fee is the floor of its fraction, an atom where that is
    /// nothing, and nothing at numerator zero; a denominator of zero under
    /// a numerator is the program's failure.
    #[test]
    fn a_fee_is_its_floor_and_at_least_an_atom() {
        assert_eq!(fee(10_000, fraction(20, 10_000)), Some(20));
        assert_eq!(fee(10_049, fraction(20, 10_000)), Some(20));
        assert_eq!(fee(1, fraction(20, 10_000)), Some(1));
        assert_eq!(fee(1, fraction(0, 10_000)), Some(0));
        assert_eq!(fee(0, fraction(20, 10_000)), Some(0));
        assert_eq!(fee(5, fraction(1, 0)), None);
    }

    /// Worked by hand, the swap seen on chain on a pool of a 99% owner's
    /// fee: 293,000,000 lamports in, a fee of 586,000 to the pool and
    /// 290,070,000 to the owner, 2,344,000 swapped against 92,804,000,000
    /// and 982,227,701,170,859: 24,808,021,007 out.
    #[test]
    fn a_swap_on_chain_is_paid_to_the_atom() {
        let fees = Fees {
            trade: fraction(20, 10_000),
            owner_trade: fraction(99, 100),
            owner_withdraw: fraction(99, 100),
            host: fraction(0, 10_000),
        };
        let swapped = swap(293_000_000, 92_804_000_000, 982_227_701_170_859, &fees).unwrap();
        assert_eq!(swapped.pays, 24_808_021_007);
        assert_eq!(
            (swapped.trade_fee, swapped.owner_fee),
            (586_000, 290_070_000)
        );
        assert_eq!(swapped.takes, 293_000_000);
    }

    /// The input the curve keeps is the least that holds `k`: from a deep
    /// input side into a shallow output, it is less than what was sent.
    #[test]
    fn the_program_takes_the_least_that_holds_the_product() {
        // 10,000,000 in is 25,000 of fees and 9,975,000 net, which moves
        // the output to ⌈10^18 / 1,000,009,975,000⌉ = 999,991: 9 out.
        // 1,000,009,000,082 already gives that, so the curve keeps
        // 9,000,082 and the program takes 9,025,082.
        let swapped = swap(10_000_000, 1_000_000_000_000, 1_000_000, &FEES).unwrap();
        assert_eq!(swapped.pays, 9);
        assert_eq!(swapped.takes, 9_025_082);
    }

    /// **Wherever the program takes less than the amount, the pool says it
    /// may**, over every small pool; and a pool that says it takes all
    /// still does with an atom moved in either reserve since.
    #[test]
    fn a_swap_that_leaves_a_remainder_was_said_to() {
        let (mut left, mut said, mut whole) = (0, 0, 0);
        for reserve_in in 1..=48u64 {
            for reserve_out in 1..=48u64 {
                for amount in 1..=48u64 {
                    let Some(swapped) = swap(amount, reserve_in, reserve_out, &FEES) else {
                        continue;
                    };
                    let may = may_leave(amount, reserve_in, reserve_out, &FEES);
                    if may {
                        said += 1;
                        left += u32::from(swapped.takes < amount);
                        continue;
                    }
                    for (more_in, less_out) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let (moved_in, moved_out) = (reserve_in + more_in, reserve_out - less_out);
                        if let Some(later) = swap(amount, moved_in, moved_out, &FEES) {
                            assert_eq!(later.takes, amount, "{amount} into {moved_in}/{moved_out}");
                        }
                    }
                    whole += 1;
                }
            }
        }
        assert!(left > 500 && whole > 500, "{left} of {said}, {whole}");
        // The pool of the test above, each way.
        assert!(may_leave(10_000_000, 1_000_000_000_000, 1_000_000, &FEES));
        assert!(!may_leave(10_000, 1_000_000, 1_000_000_000_000, &FEES));
        // One the program would not swap may be another by the time.
        assert!(may_leave(1, 1_000, 2_000, &FEES));
    }

    /// A swap that pays nothing, or whose fees are all of it, is refused.
    #[test]
    fn a_swap_of_nothing_is_refused() {
        assert_eq!(swap(1, 1_000, 2_000, &FEES), None);
        assert_eq!(swap(2, 1_000, 2_000, &FEES), None);
        assert_eq!(swap(100, 1_000, 0, &FEES), None);
    }

    /// An empty input side pays nothing: its product is nothing, and the
    /// program refuses the swap (`ZeroTradingTokens`). The spot answer
    /// says there is nothing to trade that way.
    #[test]
    fn an_empty_input_side_swaps_nothing() {
        assert_eq!(swap(10_000, 0, 5_000, &FEES), None);
        assert_eq!(at_spot(10_000, 0, 5_000, &FEES, true), None);
        assert_eq!(at_spot(10_000, 0, 5_000, &FEES, false), None);
    }

    /// No swap is paid more than the spot answer for its amount and the
    /// bound.
    #[test]
    fn no_swap_beats_the_spot_answer_and_its_bound() {
        for amount in [3, 7, 100, 10_049, 1_000_000, u64::MAX / 4] {
            let spot = at_spot(amount, 1_000_000, 3_000_000, &FEES, true).unwrap();
            let bound = small_trade_bound(amount, 1_000_000, 3_000_000, &FEES);
            let paid = swap(amount, 1_000_000, 3_000_000, &FEES).map_or(0, |s| s.pays);
            assert!(
                paid <= spot + bound,
                "{amount}: {paid} over {spot} + {bound}"
            );
        }
    }

    /// Fees of the whole swap, or a fraction the program refuses, price
    /// nothing.
    #[test]
    fn fees_of_everything_price_nothing() {
        let all = Fees {
            trade: fraction(1, 2),
            owner_trade: fraction(1, 2),
            ..FEES
        };
        assert_eq!(left(&all), None);
        assert_eq!(at_spot(100, 1_000, 2_000, &all, true), None);
        let refused = Fees {
            trade: fraction(3, 3),
            ..FEES
        };
        assert_eq!(left(&refused), None);
    }
}
