//! **What the interest-bearing token is worth**, and what a swap pays at
//! it, every step rounded as the program rounds it.
//!
//! ```text
//! price    = last price * (1 + interest + rewards)
//! interest = the lending market's own, since the last swap
//! rewards  = seconds of a period since the last swap
//!            * what the period pays in a year / what is lent / a year
//! ```

use dad_num::rate::at_ratio;

use crate::accounts::{Lending, Rewards};
use crate::trade::Way;

/// One, as a price and as what a unit supplied is worth.
pub const ONE: u128 = 1_000_000_000_000;
/// One, as a return.
const WHOLE: u128 = 100 * ONE;
/// The most a period pays in a year: half of what is lent.
const MOST: u128 = 50 * ONE;
const YEAR: u128 = 365 * 24 * 60 * 60;

/// What a period that pays `a_year` returns on `lent` in a year.
fn return_of(a_year: u128, lent: u128) -> Option<u128> {
    let rate = a_year.checked_mul(WHOLE)?.checked_div(lent)?;
    Some(rate.min(MOST))
}

impl Rewards {
    /// **What was paid on `lent` from the second `since` to `now`**, as a
    /// return: the period's seconds, and the next one's after it.
    fn paid(&self, lent: u128, since: u64, now: u64) -> Option<u128> {
        let end = self.start.checked_add(self.seconds)?;
        if self.start == 0 || now < self.start {
            return Some(0);
        }
        let earns = lent >= u128::from(self.least_lent);
        let over = |rate: u128, from: u64, to: u64| {
            Some(rate.checked_mul(to.saturating_sub(from).into())? / YEAR)
        };
        let mut paid = 0;
        if earns {
            let rate = return_of(self.a_year.into(), lent)?;
            paid = over(rate, since.max(self.start), now.min(end))?;
        }
        if self.next_pays > 0 {
            let next_end = end.checked_add(self.next_seconds)?;
            if earns {
                let a_year = u128::from(self.next_pays) * YEAR;
                let a_year = a_year.checked_div(self.next_seconds.into())?;
                let rate = return_of(a_year, lent)?;
                paid += over(rate, since.max(end), now.min(next_end))?;
            }
        }
        Some(paid)
    }
}

/// **The two prices of a market at a second**.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rate {
    /// What a unit supplied to the lending market is worth.
    unit: u128,
    /// What one of the interest-bearing token is worth.
    price: u128,
}

impl Rate {
    /// The rate at `now`, when a unit is worth `unit` and `supply` of the
    /// interest-bearing token was issued; `None` where the program's count
    /// fails.
    pub fn at(
        lending: &Lending,
        rewards: &Rewards,
        unit: u128,
        supply: u64,
        now: u64,
    ) -> Option<Rate> {
        let last = u128::from(lending.price);
        let lent = last * u128::from(supply) / ONE;
        let lent = u64::try_from(lent).ok()?.into();
        let grown = unit.checked_sub(lending.unit.into())? * WHOLE;
        let interest = grown.checked_div(lending.unit.into())?;
        let whole = interest.checked_add(rewards.paid(lent, lending.updated, now)?)?;
        let price = last.checked_add(last.checked_mul(whole)? / WHOLE)?;
        // It starts at one and never falls.
        (price >= ONE && price <= u64::MAX.into() && unit <= u64::MAX.into())
            .then_some(Rate { unit, price })
    }

    /// **What `amount` pays**, or for a withdrawal what it costs; `None`
    /// where that is nothing or past what the program counts.
    pub fn moves(&self, way: Way, amount: u64) -> Option<u64> {
        let amount = u128::from(amount);
        let other = match way {
            // What the lending market registers of it, in whole units.
            Way::Deposit => (amount * ONE / self.unit * self.unit / ONE) * ONE / self.price,
            Way::Redeem => amount * self.price / ONE,
            Way::Withdraw => (amount * ONE).div_ceil(self.price),
        };
        u64::try_from(other).ok().filter(|other| *other != 0)
    }

    /// **What `amount` is worth at the rate**: of the input, what it pays,
    /// rounded up; of the output (`exact_in` false), what it costs, rounded
    /// down. `deposit` is whether the input is the token lent.
    pub fn at_spot(&self, deposit: bool, amount: u64, exact_in: bool) -> Option<u64> {
        let amount = u128::from(amount);
        if deposit == exact_in {
            at_ratio(amount, ONE, self.price, 1, exact_in)
        } else {
            at_ratio(amount, self.price, ONE, 1, exact_in)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_venue::Address;

    fn rate(
        (unit, price, updated, supply): (u64, u64, u64, u64),
        [least_lent, seconds, start, a_year, next_seconds, next_pays]: [u64; 6],
        now: u64,
        new_unit: u128,
    ) -> Rate {
        let lending = Lending {
            mint: Address::default(),
            share: Address::default(),
            rewards: Address::default(),
            reserve: Address::default(),
            position: Address::default(),
            unit,
            price,
            updated,
        };
        let rewards = Rewards {
            least_lent,
            seconds,
            start,
            a_year,
            next_seconds,
            next_pays,
        };
        Rate::at(&lending, &rewards, new_unit, supply, now).unwrap()
    }

    /// What the program wrote as its price and what it moved when it ran:
    /// within a period, past its end, into the next one, with none.
    #[test]
    fn a_swap_pays_what_the_program_paid() {
        let jup_usd = (
            1_034_093_720_988,
            1_054_131_815_389,
            1_797_911_093,
            32_453_225_527_118,
        );
        let usds = (
            1_043_477_079_015,
            1_077_598_003_277,
            1_797_911_093,
            1_422_713_167_442,
        );
        let usdc = (
            1_052_890_182_146,
            1_073_832_253_083,
            1_797_911_093,
            351_300_188_553_830,
        );
        let sol = (
            1_054_672_800_680,
            1_054_672_594_569,
            1_797_911_016,
            312_563_170_346_324,
        );
        let usdt = (
            1_044_209_447_638,
            1_062_153_363_480,
            1_797_911_093,
            14_555_197_428_809,
        );
        for (market, rewards, now, unit, price, way, amount, other) in [
            (
                jup_usd,
                [1_000_000_000, 604_800, 1_797_909_053, 85_524_793_647, 0, 0],
                1_797_914_693,
                1_034_098_852_608,
                1_054_137_347_282,
                Way::Redeem,
                544_415_907,
                573_889_140,
            ),
            (
                usds,
                [
                    1_000_000_000,
                    604_800,
                    1_797_821_093,
                    1_009_545_541_932_519,
                    1_000,
                    504_129_307_791,
                ],
                1_797_997_493,
                1_043_661_514_344,
                1_079_264_631_152,
                Way::Withdraw,
                731_186_879,
                677_486_187,
            ),
            (
                usdc,
                [
                    1_000_000_000,
                    100_000,
                    1_797_821_093,
                    866_752_763,
                    86_400,
                    682_067_683_822,
                ],
                1_797_914_693,
                1_052_894_834_439,
                1_073_836_998_192,
                Way::Withdraw,
                313_471_299,
                291_917_023,
            ),
            (
                sol,
                [
                    1 << 62,
                    604_800,
                    1_797_907_416,
                    191_960_714_722_123,
                    86_400,
                    0,
                ],
                1_797_997_416,
                1_054_774_862_890,
                1_054_774_656_759,
                Way::Withdraw,
                581_716_758,
                551_508_092,
            ),
            (
                usdt,
                [
                    1_000_000_000,
                    2_678_400,
                    1_770_987_236,
                    647_580_645_161,
                    0,
                    0,
                ],
                1_800_503_093,
                1_047_004_395_885,
                1_064_996_340_708,
                Way::Deposit,
                445_814_719,
                418_606_807,
            ),
        ] {
            let rate = rate(market, rewards, now, unit);
            assert_eq!(rate.price, price, "{way:?} {amount}");
            assert_eq!(rate.moves(way, amount), Some(other), "{way:?} {amount}");
        }
    }

    /// Nothing for nothing, no panic at the ends, and no swap beats the
    /// rate.
    #[test]
    fn no_swap_beats_the_rate() {
        for price in [ONE as u64, 1_054_672_594_569, u64::MAX / 2] {
            let market = (ONE as u64, price, 5, 1);
            let rate = rate(market, [0; 6], 9, ONE + 7);
            for amount in (0..64).flat_map(|bits| [u64::MAX >> bits, 1 << bits]) {
                let paid = rate.moves(Way::Deposit, amount).unwrap_or(0);
                assert!(paid <= rate.at_spot(true, amount, true).unwrap());
                let paid = rate.moves(Way::Redeem, amount).unwrap_or(0);
                assert!(paid <= rate.at_spot(false, amount, true).unwrap());
                let takes = rate.moves(Way::Withdraw, amount).unwrap_or(u64::MAX);
                assert!(takes >= rate.at_spot(false, amount, false).unwrap());
                // A redemption burns all it is given.
                if let Some(paid) = rate.moves(Way::Redeem, amount) {
                    assert_eq!(rate.moves(Way::Withdraw, paid), Some(amount));
                }
            }
            assert_eq!(rate.moves(Way::Redeem, 0), None);
        }
    }
}
