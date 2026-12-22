//! **What a swap pays**: a part of the pool's lamports for the same part of
//! its tokens, less the pool's fee, each step rounded as the program rounds
//! it.
//!
//! ```text
//! deposit:   minted = floor(lamports * supply / pool lamports)
//!            fee    = ceil(minted * deposit fee)
//!            paid   = minted - fee + floor(fee * referral)
//! withdraw:  fee    = ceil(tokens * withdrawal fee)
//!            paid   = floor((tokens - fee) * pool lamports / supply)
//! ```
//!
//! The rate is the pool's own numbers, which a swap moves together: none
//! has an impact, and none beats the rate, every rounding being the
//! pool's.

use dad_num::rate::at_ratio;

use crate::accounts::Fee;

/// The referral's part is in hundredths.
const HUNDRED: u64 = 100;

/// Which way a swap goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// SOL in, the pool's token out.
    Deposit,
    /// The pool's token in, SOL out.
    Withdraw,
}

/// **What a pool prices a swap at**, one way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rate {
    way: Way,
    /// The pool's lamports and tokens; none is zero.
    lamports: u64,
    supply: u64,
    fee: Fee,
    /// The part of the fee that comes back to who is paid.
    back: u8,
}

/// What a swap leaves as a fee, in the pool's token, and what it pays;
/// `moved` is what it mints or burns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Filled {
    pub fee: u64,
    pub out: u64,
    pub moved: u64,
}

fn part(amount: u64, of: u64, whole: u64) -> Option<u64> {
    u64::try_from(u128::from(amount) * u128::from(of) / u128::from(whole)).ok()
}

/// A fee on `amount`, rounded up. `None` past a `u64`.
fn charged(amount: u64, fee: Fee) -> Option<u64> {
    if fee.numerator == 0 || fee.denominator == 0 {
        return Some(0);
    }
    let most = u128::from(amount) * u128::from(fee.numerator);
    u64::try_from(most.div_ceil(u128::from(fee.denominator))).ok()
}

impl Rate {
    /// `None` for a withdrawal from a pool with nothing in it. A pool with
    /// no token or no lamport mints one for one.
    pub fn new(way: Way, lamports: u64, supply: u64, fee: Fee, back: u8) -> Option<Rate> {
        let empty = lamports == 0 || supply == 0;
        let (lamports, supply) = match way {
            Way::Deposit if empty => (1, 1),
            _ => (lamports, supply),
        };
        (lamports != 0 && supply != 0).then_some(Rate {
            way,
            lamports,
            supply,
            fee,
            back,
        })
    }

    /// **A swap of `amount`**, as the program works it out. `None` where a
    /// number is past a `u64`, a fee is over what it is of, or the swap
    /// pays nothing.
    pub fn filled(&self, amount: u64) -> Option<Filled> {
        match self.way {
            Way::Deposit => {
                let moved = part(amount, self.supply, self.lamports)?;
                let fee = charged(moved, self.fee)?;
                // The program wants something left before the referral.
                let kept = moved.checked_sub(fee).filter(|kept| *kept != 0)?;
                let back = part(fee, u64::from(self.back), HUNDRED).filter(|back| *back <= fee)?;
                Some(Filled {
                    fee: fee - back,
                    out: kept + back,
                    moved,
                })
            }
            Way::Withdraw => {
                let fee = charged(amount, self.fee)?;
                let moved = amount.checked_sub(fee)?;
                let out = part(moved, self.lamports, self.supply).filter(|out| *out != 0)?;
                Some(Filled { fee, out, moved })
            }
        }
    }

    /// **What `amount` is worth at the pool's rate**, its fee taken: of the
    /// input, what it pays, rounded up; of the output (`exact_in` false),
    /// what it costs, rounded down. [`u64::MAX`] is that much at least.
    /// `None` where the fee leaves nothing.
    pub fn at_spot(&self, amount: u64, exact_in: bool) -> Option<u64> {
        // What the fee leaves, and of what.
        let (kept, whole) = if self.fee.numerator == 0 || self.fee.denominator == 0 {
            (1, 1)
        } else {
            let whole = u128::from(self.fee.denominator) * u128::from(HUNDRED);
            let taken = match self.way {
                Way::Deposit => HUNDRED.checked_sub(u64::from(self.back))?,
                Way::Withdraw => HUNDRED,
            };
            let taken = u128::from(self.fee.numerator) * u128::from(taken);
            (whole.checked_sub(taken).filter(|kept| *kept != 0)?, whole)
        };
        let (gives, takes) = match self.way {
            Way::Deposit => (self.supply, self.lamports),
            Way::Withdraw => (self.lamports, self.supply),
        };
        let (amount, gives, takes) = (u128::from(amount), u128::from(gives), u128::from(takes));
        if exact_in {
            at_ratio(amount * gives, kept, takes, whole, true)
        } else {
            at_ratio(amount * takes, whole, gives, kept, false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WAYS: [Way; 2] = [Way::Deposit, Way::Withdraw];

    fn fee(numerator: u64, denominator: u64) -> Fee {
        Fee {
            numerator,
            denominator,
        }
    }

    /// The amounts the program paid when it ran them, on two pools of
    /// mainnet's.
    #[test]
    fn a_swap_pays_what_the_program_paid() {
        let jito = (9_805_193_741_375_782, 7_439_101_991_462_754);
        let laine = (25_489_862_003_754, 18_861_645_177_840);
        for (way, (lamports, supply), charge, back, amount, out) in [
            (Way::Deposit, jito, fee(0, 0), 0, 2, 1),
            (Way::Deposit, jito, fee(0, 0), 0, 1_000_000_000, 758_689_954),
            (Way::Withdraw, jito, fee(1, 1_000), 0, 2, 1),
            (
                Way::Withdraw,
                jito,
                fee(1, 1_000),
                0,
                1_000_000_000,
                1_316_743_413,
            ),
            (
                Way::Deposit,
                laine,
                fee(1, 1_000),
                0,
                100_000_000,
                73_922_657,
            ),
            (Way::Deposit, laine, fee(5_000, 10_000), 99, 779, 573),
            (
                Way::Withdraw,
                laine,
                fee(1, 1_000),
                0,
                100_000_000,
                135_006_103,
            ),
        ] {
            let rate = Rate::new(way, lamports, supply, charge, back).unwrap();
            assert_eq!(rate.filled(amount).unwrap().out, out, "{rate:?} {amount}");
        }
    }

    /// What pays nothing is no swap; an empty pool mints one for one and
    /// gives nothing back.
    #[test]
    fn a_swap_that_pays_nothing_is_none() {
        let of = |way, charge| Rate::new(way, 1_300, 1_000, charge, 50).unwrap();
        assert_eq!(of(Way::Deposit, fee(0, 0)).filled(1), None);
        // The whole of it a fee: refused, though half would come back.
        assert_eq!(of(Way::Deposit, fee(7, 7)).filled(1_000), None);
        assert_eq!(of(Way::Withdraw, fee(1, 1_000)).filled(1), None);
        assert_eq!(of(Way::Withdraw, fee(9, 8)).filled(1_000), None);
        assert_eq!(Rate::new(Way::Withdraw, 0, 5, fee(0, 0), 0), None);
        assert_eq!(Rate::new(Way::Withdraw, 5, 0, fee(0, 0), 0), None);
        let first = Rate::new(Way::Deposit, 0, 5, fee(0, 0), 0).unwrap();
        assert_eq!(first.filled(7).unwrap().out, 7);
    }

    /// No swap is paid more than the spot answer, at any rate, fee and
    /// amount; and an answer costs its amount or more.
    #[test]
    fn no_swap_beats_the_spot_answer() {
        let mut swaps = 0;
        for way in WAYS {
            for (lamports, supply) in [(1_000, 1_000), (1_000_003, 977), (977, 1_000_003)] {
                for charge in [fee(0, 0), fee(1, 1_000), fee(81, 16_000), fee(6, 7)] {
                    for back in [0, 20, 100] {
                        let rate = Rate::new(way, lamports, supply, charge, back).unwrap();
                        for amount in [1, 2, 3, 40, 999, 2_001, 9_999_999, 1 << 40] {
                            let spot = rate.at_spot(amount, true).unwrap();
                            assert!(rate.at_spot(spot, false).unwrap() >= amount);
                            let Some(filled) = rate.filled(amount) else {
                                continue;
                            };
                            swaps += 1;
                            assert!(filled.out <= spot, "{rate:?} {amount} {filled:?}");
                        }
                    }
                }
            }
        }
        assert!(swaps > 380, "{swaps}");
        for way in WAYS {
            let whole = Rate::new(way, 5, 5, fee(3, 3), 0).unwrap();
            assert_eq!(
                (whole.at_spot(1, true), whole.at_spot(1, false)),
                (None, None)
            );
        }
    }
}
