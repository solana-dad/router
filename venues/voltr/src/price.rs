//! **What a vault's share is worth**, every step rounded as the program
//! rounds it.
//!
//! ```text
//! shares    = supply + owed for fees + dead + the yearly fee's since taken
//! deposited = asset  * (1 - fee) * shares / (total + asset * fee)
//! withdrawn = shares * (1 - fee) * (total - profit not given out yet) / shares
//! ```

use dad_num::rate::at_ratio;

use crate::accounts::Vault;

const WHOLE: u128 = 10_000;
const YEAR: u128 = 31_536_000;
/// The shares the first deposit leaves behind.
const DEAD: u64 = 1_000;

/// **A vault's two rates at a second.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rate {
    /// All it has, and what of it a withdrawal is paid at.
    total: u64,
    given_out: u64,
    /// All its shares, those owed for fees too.
    shares: u128,
    issuance_bps: u16,
    redemption_bps: u16,
    /// What the first deposit leaves behind of its shares.
    left: u64,
}

impl Rate {
    /// The rates of `vault` at `now`, `supply` of its shares minted;
    /// `None` where it has nothing or the program's count fails.
    pub fn at(vault: &Vault, supply: u64, now: u64) -> Option<Rate> {
        let total = u128::from(vault.total);
        let mut shares = u128::from(supply)
            .checked_add(vault.owed)?
            .checked_add(vault.dead.into())?;
        // The yearly fee is owed in shares, of what is there without it.
        let due = total
            .checked_mul(vault.a_year_bps.into())?
            .checked_mul(now.checked_sub(vault.taken)?.into())?
            .div_ceil(WHOLE * YEAR);
        if due > 0 {
            let owed = at_ratio(due, shares, total.checked_sub(due)?, 1, true)?;
            shares = shares.checked_add(within(owed)?.into())?;
        }
        let since = now.saturating_sub(vault.reported);
        let kept = match vault.spread.checked_sub(since) {
            Some(left) if left > 0 => {
                u128::from(vault.profit) * u128::from(left) / u128::from(vault.spread)
            }
            _ => 0,
        };
        (total > 0 && shares > 0).then_some(Rate {
            total: vault.total,
            given_out: vault.total.checked_sub(u64::try_from(kept).ok()?)?,
            shares,
            issuance_bps: vault.issuance_bps,
            redemption_bps: vault.redemption_bps,
            left: if vault.dead == 0 { DEAD } else { 0 },
        })
    }

    /// The shares a deposit of `amount` is given.
    pub fn shares(&self, amount: u64) -> Option<u64> {
        let (amount, fee) = (u128::from(amount), u128::from(self.issuance_bps));
        let after = u128::from(self.total) * WHOLE + amount * fee;
        let shares = at_ratio(amount * (WHOLE - fee), self.shares, after, 1, false)?;
        within(shares)?.checked_sub(self.left)
    }

    /// What `shares` withdrawn are paid.
    pub fn paid(&self, shares: u64) -> Option<u64> {
        let kept = u128::from(shares) * (WHOLE - u128::from(self.redemption_bps));
        let paid = at_ratio(kept, self.given_out.into(), self.shares, WHOLE, false)?;
        within(paid)
    }

    /// **`amount` at the rate**, less the fee: of the input, what it pays,
    /// rounded up; of the output (`exact_in` false), what it costs, rounded
    /// down.
    pub fn at_spot(&self, deposit: bool, amount: u64, exact_in: bool) -> Option<u64> {
        let (to, from, fee) = if deposit {
            (self.shares, self.total.into(), self.issuance_bps)
        } else {
            (self.given_out.into(), self.shares, self.redemption_bps)
        };
        let (amount, kept) = (u128::from(amount), WHOLE - u128::from(fee));
        if exact_in {
            at_ratio(amount * kept, to, from, WHOLE, true)
        } else {
            at_ratio(amount * WHOLE, from, to, kept, false)
        }
    }
}

/// An amount the program can move: the ratio's answer past a u64 is none.
fn within(amount: u64) -> Option<u64> {
    (amount != u64::MAX).then_some(amount)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_venue::Address;

    fn vault(
        total: u64,
        owed: u128,
        dead: u64,
        [redemption_bps, issuance_bps]: [u16; 2],
        (a_year_bps, taken): (u32, u64),
        [profit, reported, spread]: [u64; 3],
    ) -> Vault {
        Vault {
            asset: Address::default(),
            idle: Address::default(),
            total,
            share: Address::default(),
            cap: u64::MAX,
            opens: 0,
            waits: 0,
            no_deposits: false,
            no_withdrawals: false,
            redemption_bps,
            issuance_bps,
            a_year_bps,
            taken,
            owed,
            dead,
            profit,
            reported,
            spread,
        }
    }

    const NOW: u64 = 1_797_912_629;

    /// What the program paid of vaults written by hand: with a yearly fee
    /// due, a first deposit, a profit not all given out, and neither.
    #[test]
    fn a_swap_pays_what_the_program_paid() {
        for (deposit, vault, supply, amount, pays) in [
            (
                true,
                vault(
                    9_480_237_240_224,
                    632_203_750,
                    1_000,
                    [0, 228],
                    (189, 1_751_228_603),
                    [2_950_893_415_581, 1_797_912_629, 0],
                ),
                14_710_352_740_683,
                222_886_018_344,
                347_520_312_768,
            ),
            (
                true,
                vault(
                    791_844_473_144,
                    895_603_786_470,
                    0,
                    [0, 273],
                    (295, 1_743_187_344),
                    [532_731_979_567, 1_797_837_466, 0],
                ),
                1_514_520_442_684,
                771,
                1_405,
            ),
            (
                true,
                vault(
                    3_573_650_716_649,
                    72_583_143_521,
                    0,
                    [286, 71],
                    (775, 1_797_912_574),
                    [219_169_493_798, 1_797_912_588, 58_198],
                ),
                471_619_835_331,
                68_660_060_587,
                10_380_046_115,
            ),
            (
                false,
                vault(
                    19_792_434_410_224,
                    153_153_962,
                    0,
                    [140, 0],
                    (366, 1_797_912_629),
                    [4_516_281_968_771, 1_797_912_603, 7_984],
                ),
                57_334_395_884_229,
                7_824_526_960_796,
                2_057_550_536_267,
            ),
            (
                false,
                vault(
                    35_056_798_478_526,
                    340_593_254_769,
                    0,
                    [146, 74],
                    (437, 1_797_912_609),
                    [1_332_857_833_267, 1_797_912_628, 31_621],
                ),
                43_479_639_355_954,
                14_264_855_234_555,
                10_817_928_209_104,
            ),
            (
                false,
                vault(
                    92_947_285_003_848,
                    217_680_892_574,
                    0,
                    [52, 29],
                    (67, 1_797_912_530),
                    [89_920_383_212_635, 1_797_912_629, 0],
                ),
                120_610_122_625_955_857,
                5_604_864_890_932_238,
                4_296_878_575_582,
            ),
        ] {
            let rate = Rate::at(&vault, supply, NOW).unwrap();
            let paid = if deposit {
                rate.shares(amount)
            } else {
                rate.paid(amount)
            };
            assert_eq!(paid, Some(pays), "{deposit} {amount}");
            assert!(rate.at_spot(deposit, amount, true).unwrap() >= pays);
            assert!(rate.at_spot(deposit, pays, false).unwrap() <= amount);
        }
    }

    /// A vault with nothing in it, with no share, or whose clock is behind
    /// the fee it took has no rate.
    #[test]
    fn a_vault_with_nothing_has_no_rate() {
        let of = |total, dead| vault(total, 0, dead, [0, 0], (0, NOW), [0, 0, 0]);
        assert!(Rate::at(&of(1, 0), 1, NOW).is_some());
        assert_eq!(Rate::at(&of(0, 1_000), 1, NOW), None);
        assert_eq!(Rate::at(&of(1, 0), 0, NOW), None);
        assert_eq!(Rate::at(&of(1, 0), 1, NOW - 1), None);
    }
}
