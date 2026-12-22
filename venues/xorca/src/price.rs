//! **What a stake is paid**: the ORCA it adds, at the xORCA there are over
//! the ORCA that backs them, each counted a hundred atoms over, rounded
//! down. No fee.

use dad_num::rate::at_ratio;

/// What the program adds to both sides of its rate.
const VIRTUAL: u128 = 100;

/// The rate of a stake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rate {
    /// The xORCA there are.
    supply: u64,
    /// The ORCA that backs them.
    backing: u64,
}

impl Rate {
    pub fn new(supply: u64, backing: u64) -> Rate {
        Rate { supply, backing }
    }

    /// The xORCA of the rate and the ORCA they cost: one for one where
    /// there is none of either.
    fn sides(&self) -> (u128, u128) {
        if self.supply == 0 || self.backing == 0 {
            (1, 1)
        } else {
            (
                u128::from(self.supply) + VIRTUAL,
                u128::from(self.backing) + VIRTUAL,
            )
        }
    }

    /// **The xORCA minted for `amount` of ORCA**; `None` where it rounds
    /// to nothing, which the program refuses, and past what its counts
    /// hold.
    pub fn minted(&self, amount: u64) -> Option<u64> {
        let (gives, takes) = self.sides();
        let out = u64::try_from(u128::from(amount).checked_mul(gives)? / takes).ok()?;
        self.supply.checked_add(out).filter(|_| out != 0)?;
        Some(out)
    }

    /// **What `amount` is worth at the rate**: of ORCA, the xORCA it pays,
    /// rounded up; of xORCA (`exact_in` false), the ORCA it costs, rounded
    /// down.
    pub fn at_spot(&self, amount: u64, exact_in: bool) -> Option<u64> {
        let (gives, takes) = self.sides();
        let amount = u128::from(amount);
        if exact_in {
            at_ratio(amount, gives, takes, 1, true)
        } else {
            at_ratio(amount, takes, gives, 1, false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The amounts the program minted when it ran them, on the vault as it
    /// was at slot 484_442_901, and on a program with nothing staked.
    #[test]
    fn a_stake_is_paid_what_the_program_minted() {
        let rate = Rate::new(5_894_988_104_844, 10_140_369_981_710);
        for (amount, out) in [
            (2, 1),
            (1_000, 581),
            (1_000_000, 581_338),
            (123_456_789_012, 71_770_192_212),
            (5_000_000_000_000, 2_906_692_810_774),
        ] {
            assert_eq!(rate.minted(amount), Some(out), "{amount}");
        }
        assert_eq!(rate.minted(1), None);
        for empty in [Rate::new(0, 5), Rate::new(5, 0)] {
            assert_eq!(empty.minted(7), Some(7));
        }
        assert_eq!(Rate::new(u64::MAX, u64::MAX).minted(1), None);
        assert_eq!(Rate::new(u64::MAX, 1).minted(u64::MAX), None);
    }

    /// No stake is paid over the rate, by less than an atom under it.
    #[test]
    fn a_stake_is_paid_the_rate_rounded_down() {
        for rate in [
            Rate::new(5_894_988_104_844, 10_140_369_981_710),
            Rate::new(9, 4),
            Rate::new(0, 0),
        ] {
            for amount in (0..64).map(|bits| 1u64 << bits) {
                let worth = rate.at_spot(amount, true).unwrap();
                if let Some(out) = rate.minted(amount) {
                    assert!(out == worth || out + 1 == worth, "{rate:?} {amount}");
                }
            }
        }
    }
}
