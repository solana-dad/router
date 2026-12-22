//! **What a swap on a pool pays**: the program's arithmetic, on numbers.
//!
//! The curve is the product of mint A's reserve, a fixed shift over it, and
//! mint B's. Every fee is of mint A: taken from what goes in on a buy and
//! from what comes out on a sale, each beneficiary's part rounded down
//! apart.

use dad_num::rate::at_ratio;

/// The parts a fee is written in.
pub const WHOLE: u128 = 10_000;

/// The parts of a swap that go to each beneficiary, the platform's among
/// them, in ten-thousandths.
pub type Fees = [u16];

/// **A pool as a swap finds it.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Curve {
    pub reserve_a: u64,
    pub reserve_b: u64,
    pub shift: u64,
}

impl Curve {
    /// What the curve counts of mint A.
    fn a(&self) -> u128 {
        u128::from(self.reserve_a) + u128::from(self.shift)
    }
}

/// What a swap pays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swapped {
    pub pays: u64,
    /// In atoms of mint A.
    pub fee: u64,
}

/// What the fees leave of a swap, in parts of [`WHOLE`]: `None` where they
/// leave nothing.
pub fn kept(fees: &Fees) -> Option<u128> {
    let taken: u128 = fees.iter().map(|bps| u128::from(*bps)).sum();
    WHOLE.checked_sub(taken).filter(|kept| *kept != 0)
}

/// The fees of `amount`, each rounded down.
fn fee(amount: u64, fees: &Fees) -> Option<u64> {
    let of = |bps: &u16| u128::from(amount) * u128::from(*bps) / WHOLE;
    u64::try_from(fees.iter().map(of).sum::<u128>()).ok()
}

/// **`amount` of mint A in, fees taken first**. `None` where nothing is
/// paid.
pub fn buy(amount: u64, curve: &Curve, fees: &Fees) -> Option<Swapped> {
    let fee = fee(amount, fees)?;
    let net = amount.checked_sub(fee)?;
    curve.reserve_a.checked_add(net)?;
    let net = u128::from(net);
    let pays = (u128::from(curve.reserve_b) * net).checked_div(curve.a() + net)?;
    let pays = u64::try_from(pays).ok().filter(|pays| *pays != 0)?;
    Some(Swapped { pays, fee })
}

/// **`amount` of mint B in, fees taken of what comes out**. `None` where
/// nothing is paid, or more than the pool has over its shift.
pub fn sell(amount: u64, curve: &Curve, fees: &Fees) -> Option<Swapped> {
    let after = curve.reserve_b.checked_add(amount)?;
    let gross = curve
        .a()
        .checked_mul(u128::from(amount))?
        .checked_div(u128::from(after))?;
    let gross = u64::try_from(gross)
        .ok()
        .filter(|gross| *gross <= curve.reserve_a)?;
    let fee = fee(gross, fees)?;
    let pays = gross.checked_sub(fee).filter(|pays| *pays != 0)?;
    Some(Swapped { pays, fee })
}

/// **`amount` at the pool's price before a swap moves it**, the fees taken
/// at their fractions.
///
/// - `exact_in`: what `amount` of the input is worth, rounded up;
/// - otherwise: what `amount` of the output costs, rounded down.
///
/// [`u64::MAX`] past a u64; `None` for a side of nothing.
pub fn at_spot(amount: u64, a_in: bool, curve: &Curve, kept: u128, exact_in: bool) -> Option<u64> {
    let (a, b) = (curve.a(), u128::from(curve.reserve_b));
    if a == 0 || b == 0 {
        return None;
    }
    let (side_in, side_out) = if a_in { (a, b) } else { (b, a) };
    let amount = u128::from(amount);
    // A side is at most 2⁶⁵ and a fraction under 2¹⁴: the products hold.
    if exact_in {
        at_ratio(amount, side_out * kept, side_in, WHOLE, true)
    } else {
        at_ratio(amount, side_in * WHOLE, side_out, kept, false)
    }
}

/// **The small-trade bound**: the most a swap is paid over [`at_spot`]'s
/// answer for it. Each fee is rounded down, so a swap keeps under an atom
/// of mint A more a fee than its fraction leaves: on a buy the curve's
/// worth of them, on a sale the atoms.
pub fn small_trade_bound(a_in: bool, curve: &Curve, fees: &Fees) -> u64 {
    let atoms = fees.iter().filter(|bps| **bps != 0).count() as u128;
    let bound = if a_in {
        (atoms * u128::from(curve.reserve_b))
            .checked_div(curve.a())
            .map_or(0, |worth| worth + 1)
    } else {
        atoms
    };
    u64::try_from(bound).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Swaps mainnet ran, from the events the program logged: the reserves
    /// before, what went in, what was paid and the fee.
    #[test]
    fn swaps_mainnet_ran_are_priced_to_the_atom() {
        let curve = |a: u64, b: u64| Curve {
            reserve_a: a - 46_331_461_930,
            reserve_b: b,
            shift: 46_331_461_930,
        };
        let fees = [100, 20];
        let paid = |pays, fee| Some(Swapped { pays, fee });
        let before = curve(1_895_621_515_814, 24_441_304_112_930);
        assert_eq!(
            buy(1_980_000_000, &before, &fees),
            paid(25_196_889_356, 23_760_000)
        );
        let before = curve(1_960_800_722_672, 23_628_847_855_487);
        assert_eq!(
            sell(203_114_071_860, &before, &fees),
            paid(16_510_895_136, 200_537_187)
        );
    }

    #[test]
    fn no_swap_beats_the_spot_answer_by_more_than_its_bound() {
        let fees = [100, 20, 33];
        let kept = kept(&fees).unwrap();
        for (reserve_a, reserve_b, shift) in [
            (368_685_471_744, 111_637_521_733_328, 46_331_461_930),
            (0, 1_000_000_000_000_000, 343_912_524_383),
            (5_000, 7, 3),
            (7, 5_000_000, 0),
        ] {
            let curve = Curve {
                reserve_a,
                reserve_b,
                shift,
            };
            for a_in in [true, false] {
                let bound = small_trade_bound(a_in, &curve, &fees);
                for amount in (1..300).chain((3..60).map(|bit| 1u64 << bit)) {
                    let swapped = if a_in {
                        buy(amount, &curve, &fees)
                    } else {
                        sell(amount, &curve, &fees)
                    };
                    let spot = at_spot(amount, a_in, &curve, kept, true).unwrap();
                    if let Some(swapped) = swapped {
                        assert!(
                            swapped.pays <= spot.saturating_add(bound),
                            "{curve:?} {a_in} {amount}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_sale_takes_no_more_than_the_pool_has() {
        let curve = Curve {
            reserve_a: 100,
            reserve_b: 1_000,
            shift: 1_000,
        };
        assert_eq!(sell(100, &curve, &[]).unwrap().pays, 100);
        assert_eq!(sell(101, &curve, &[]).unwrap().pays, 100);
        assert_eq!(sell(102, &curve, &[]), None);
        assert_eq!(kept(&[9_980, 20]), None);
    }
}
