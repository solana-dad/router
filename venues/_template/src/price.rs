//! **What a swap on a pool pays**: the program's arithmetic, on numbers.
//!
//! A pool is a constant product of its two reserves. The fee is the
//! pool's fraction of the input, rounded up: with the input pinned,
//! `fee = ⌈in · n / d⌉`, and the pool pays
//! `⌊(in − fee) · R_out / (R_in + in − fee)⌋`.
//!
//! Template: this is the venue's arithmetic, in integers, rounded where
//! and as its program rounds, read from its source. A difference of one
//! atom is a wrong module: the conformance bench pays the quote to the
//! atom. Nothing here reads an account.

use dad_num::rate::at_ratio;

/// What a swap pays, and the fee it is charged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Priced {
    /// What the pool sends.
    pub amount: u64,
    /// The fee, in atoms of the input.
    pub fee: u64,
}

/// **A swap fee, as the fraction the pool states**: `numerator` over
/// `denominator`, of the input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fee {
    pub numerator: u64,
    pub denominator: u64,
}

impl Fee {
    /// `true` for a fee the program can charge and still price a swap:
    /// less than the whole of it, over a denominator that is not zero.
    pub const fn charges_less_than_all(&self) -> bool {
        self.denominator != 0 && self.numerator < self.denominator
    }
}

/// **`amount_in` in**: what the pool sends for it, and the fee. `None`
/// for a fee that is not less than the whole swap, or an answer past a
/// u64.
pub fn exact_in(amount_in: u64, reserve_in: u64, reserve_out: u64, fee: Fee) -> Option<Priced> {
    if !fee.charges_less_than_all() {
        return None;
    }
    let amount = u128::from(amount_in);
    let charged = (amount * u128::from(fee.numerator)).div_ceil(u128::from(fee.denominator));
    let net = amount.checked_sub(charged)?;
    let after = u128::from(reserve_in) + net;
    let out = (net * u128::from(reserve_out)).checked_div(after)?;
    Some(Priced {
        amount: u64::try_from(out).ok()?,
        fee: u64::try_from(charged).ok()?,
    })
}

/// **`amount` at the pool's price before a swap moves it**, the fee
/// taken: the rate `R_out · (d − n) / (R_in · d)`, what [`exact_in`] pays
/// for an atom as its amount goes to nothing.
///
/// - `exact_in`: what `amount` of the input is worth, `⌈amount · rate⌉`;
/// - otherwise: what `amount` of the output costs, `⌊amount / rate⌋`.
///
/// One division of the whole products, rounded once, [`u64::MAX`] past a
/// u64. `None` for a fee that is not less than the whole swap, and for a
/// reserve of zero on either side: no rate.
pub fn at_spot(
    amount: u64,
    reserve_in: u64,
    reserve_out: u64,
    fee: Fee,
    exact_in: bool,
) -> Option<u64> {
    if !fee.charges_less_than_all() || reserve_in == 0 || reserve_out == 0 {
        return None;
    }
    let amount = u128::from(amount);
    let (kept, whole) = (
        u128::from(fee.denominator - fee.numerator),
        u128::from(fee.denominator),
    );
    let (reserve_in, reserve_out) = (u128::from(reserve_in), u128::from(reserve_out));
    if exact_in {
        at_ratio(amount * kept, reserve_out, reserve_in, whole, true)
    } else {
        at_ratio(amount * whole, reserve_in, reserve_out, kept, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FEE: Fee = Fee {
        numerator: 25,
        denominator: 10_000,
    };

    /// Worked by hand: 100 in at 25/10,000 is 1 of fee, and
    /// 99 · 2,000 / 1,099 = 180.16 out.
    #[test]
    fn an_exact_input_is_paid_the_product_rounded_down() {
        assert_eq!(
            exact_in(100, 1_000, 2_000, FEE),
            Some(Priced {
                amount: 180,
                fee: 1
            })
        );
        // A fee under an atom is an atom, and one atom in pays nothing.
        assert_eq!(
            exact_in(1, 1_000, 2_000, FEE),
            Some(Priced { amount: 0, fee: 1 })
        );
    }

    /// A fee of the whole swap, or over nothing, prices nothing.
    #[test]
    fn a_fee_of_everything_prices_nothing() {
        for fee in [
            Fee {
                numerator: 1,
                denominator: 1,
            },
            Fee {
                numerator: 0,
                denominator: 0,
            },
        ] {
            assert_eq!(exact_in(100, 1_000, 2_000, fee), None);
            assert_eq!(at_spot(100, 1_000, 2_000, fee, true), None);
        }
    }

    /// No swap is paid more than the spot answer for its amount.
    #[test]
    fn no_swap_beats_the_spot_answer() {
        for amount in [1, 7, 100, 10_000, 1_000_000, u64::MAX / 4] {
            let spot = at_spot(amount, 1_000_000, 3_000_000, FEE, true).unwrap();
            let paid = exact_in(amount, 1_000_000, 3_000_000, FEE).map_or(0, |p| p.amount);
            assert!(paid <= spot, "{amount}: {paid} over {spot}");
        }
    }
}
