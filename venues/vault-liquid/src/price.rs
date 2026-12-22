//! **What a swap pays**, each step rounded as the program rounds it.
//!
//! ```text
//! growth   = 1 + part of the epoch gone * inflation of an epoch
//! sale:      value = floor(tokens * stake / supply * growth)
//!            fee   = floor(value * (base + sale fee))
//!            paid  = value - fee - ceil(value * the stake pool's fee)
//! purchase:  cost  = floor(tokens * stake / supply * growth
//!                          * (1 - half of the stake pool's fee))
//!            taken = cost + floor(cost * purchase fee)
//! ```
//!
//! A sale's `base` is the pool's least fee while the SOL it leaves is over
//! the pool's `full`, and grows towards its most as that falls to nothing.

use dad_num::rate::at_ratio;

use crate::accounts::{PoolState, Stake};

/// The pool's fees are in hundred-thousandths.
const PARTS: u64 = 100_000;
/// The growth of a stake is in billionths.
const ONE: u64 = 1_000_000_000;
/// The slots of an epoch.
pub const EPOCH: u64 = 432_000;
/// The activity a purchase's fee is measured on.
const REFERENCE: u128 = 1_000_000_000_000;

/// **How much of `epoch` is gone at `slot`**, a `u64` of it.
pub fn gone(slot: u64, epoch: u64) -> u64 {
    let slots = slot.saturating_sub(epoch.saturating_mul(EPOCH));
    let part = u128::from(slots) * u128::from(u64::MAX) / u128::from(EPOCH);
    u64::try_from(part).unwrap_or(u64::MAX)
}

/// Which way a swap goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// The token in, SOL out.
    Sale,
    /// SOL in, the token out.
    Purchase,
}

/// **What a pool prices a token at**, both ways.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rate {
    /// The lamports and tokens of the stake pool; there is a token.
    lamports: u64,
    supply: u64,
    /// The part it takes of a stake withdrawn.
    stake_fee: (u64, u64),
    growth: u64,
    fee_min: u64,
    fee_span: u64,
    full: u64,
    sol: u64,
    sale_fee: u64,
    purchase_fee: u64,
}

/// What a swap leaves as a fee, in lamports, and the lamports it pays or
/// takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Filled {
    pub fee: u64,
    pub lamports: u64,
}

fn part(amount: u64, of: u64, whole: u64) -> Option<u64> {
    u64::try_from(u128::from(amount) * u128::from(of) / u128::from(whole)).ok()
}

impl Rate {
    /// The rate when `gone` of the epoch is.
    pub fn new(pool: &PoolState, stake: &Stake, gone: u64) -> Rate {
        let gone = u128::from(gone) * u128::from(ONE) / u128::from(u64::MAX);
        let grown = gone * u128::from(pool.inflation) / u128::from(PARTS);
        // The square of the activity, a hundredth of it.
        let active = u128::from(pool.activity) * 10_000 / REFERENCE;
        let active = u64::try_from(active * active / 100).unwrap_or(u64::MAX);
        let purchase_fee = match pool.activity {
            0 => pool.purchase_fee.into(),
            _ => u64::from(pool.purchase_fee)
                .saturating_add(active)
                .min(pool.purchase_fee_max.into()),
        };
        Rate {
            lamports: stake.lamports,
            supply: stake.supply,
            stake_fee: stake.fee,
            // Under 2^46: a u32 of hundred-thousandths.
            growth: ONE + grown as u64,
            fee_min: pool.fee_min.into(),
            fee_span: pool.fee_max.saturating_sub(pool.fee_min).into(),
            full: pool.full,
            sol: pool.sol,
            sale_fee: pool.sale_fee.into(),
            purchase_fee,
        }
    }

    /// The base fee of a sale worth `value`, of the pool's SOL.
    fn base(&self, value: u64) -> Option<u64> {
        let left = self.sol.checked_sub(value)?;
        if left >= self.full {
            Some(self.fee_min)
        } else if self.sol >= self.full {
            let over = self.sol - self.full;
            let under = value - over;
            let grown = part(self.fee_span, under, self.full)?;
            let least = self.fee_min.checked_mul(over)?;
            let most = grown.checked_add(self.fee_min)?.checked_mul(under)?;
            Some(least.checked_add(most)? / value)
        } else {
            Some(part(self.fee_span, self.full - self.sol, self.full)? + self.fee_min)
        }
    }

    /// **A sale of `amount`**; `None` where a number is past what the
    /// program counts with, or it is worth more than the pool's SOL.
    pub fn sold(&self, amount: u64) -> Option<Filled> {
        let value = u128::from(amount)
            .checked_mul(self.lamports.into())?
            .checked_mul(self.growth.into())?;
        let value = value / u128::from(self.supply) / u128::from(ONE);
        let value = u64::try_from(value).ok()?;
        let charged = self.base(value)?.checked_add(self.sale_fee)?;
        let fee = part(value, charged, PARTS)?;
        let (taken, of) = self.stake_fee;
        let taken = match of {
            0 => 0,
            _ => {
                let taken = u128::from(value) * u128::from(taken);
                u64::try_from(taken.div_ceil(of.into())).ok()?
            }
        };
        let fee = fee.checked_add(taken)?;
        Some(Filled {
            fee,
            lamports: value.checked_sub(fee)?,
        })
    }

    /// What a purchase pays of a token's worth, in hundred-thousandths: a
    /// stake pool's fee is shared with who buys.
    fn shared(&self) -> u64 {
        let (taken, of) = self.stake_fee;
        let half = match of {
            0 => 0,
            _ => u128::from(taken) * u128::from(PARTS) / u128::from(of) / 2,
        };
        PARTS.saturating_sub(u64::try_from(half).unwrap_or(u64::MAX))
    }

    /// **A purchase of `amount` of the token**; `None` where a number is
    /// past what the program counts with, or it costs nothing.
    pub fn bought(&self, amount: u64) -> Option<Filled> {
        let cost = u128::from(amount)
            .checked_mul(self.lamports.into())?
            .checked_mul(self.growth.into())?
            / u128::from(self.supply);
        let cost = cost.checked_mul(self.shared().into())? / u128::from(ONE) / u128::from(PARTS);
        let cost = u64::try_from(cost).ok()?;
        let fee = part(cost, self.purchase_fee, PARTS)?;
        let lamports = cost.checked_add(fee).filter(|taken| *taken != 0)?;
        Some(Filled { fee, lamports })
    }

    /// **What `amount` is worth at the rate**, `way`, its fees taken: of
    /// the input, what it pays, rounded up; of the output (`exact_in`
    /// false), what it costs, rounded down. [`u64::MAX`] is that much at
    /// least. `None` where the fees leave nothing, or are written in parts
    /// no stake pool uses.
    pub fn at_spot(&self, way: Way, amount: u64, exact_in: bool) -> Option<u64> {
        let (parts, one) = (u128::from(PARTS), u128::from(ONE));
        // Lamports for a token, as two halves of a fraction whose products
        // are taken in 256 bits: `up / down`.
        let (up, down) = match way {
            Way::Sale => {
                let charged = u128::from(self.base(0)?) + u128::from(self.sale_fee);
                let of = u128::from(self.stake_fee.1).max(1);
                let taken = match self.stake_fee.1 {
                    0 => 0,
                    _ => u128::from(self.stake_fee.0) * parts,
                };
                let kept = (parts.checked_mul(of)?).checked_sub(charged.checked_mul(of)?)?;
                (kept.checked_sub(taken)?, parts * of)
            }
            Way::Purchase => {
                let paid = u128::from(self.shared()) * u128::from(PARTS + self.purchase_fee);
                (paid, parts * parts)
            }
        };
        let worth = u128::from(self.lamports) * u128::from(self.growth);
        let tokens = u128::from(self.supply) * one;
        if up == 0 || worth == 0 {
            return None;
        }
        // Whether the input is the token.
        let amount = u128::from(amount);
        if (way == Way::Sale) == exact_in {
            at_ratio(worth, amount.checked_mul(up)?, tokens, down, exact_in)
        } else {
            at_ratio(tokens, amount.checked_mul(down)?, worth, up, exact_in)
        }
    }

    /// **The small-trade bound**: the most lamports a purchase takes under
    /// [`Rate::at_spot`]. Its cost is rounded down, and so is its fee. A
    /// sale's fee is too, and the answer, rounded up, covers it.
    pub fn beats_spot_by(&self, way: Way, exact_in: bool) -> u64 {
        match (way, exact_in) {
            (Way::Purchase, false) => 1 + u64::from(self.purchase_fee != 0),
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_venue::Address;

    /// The live pool at slot 484,445,259.
    fn pool() -> PoolState {
        PoolState {
            sol_vault: Address::default(),
            fee_account: Address::default(),
            fee_max: 1_000,
            fee_min: 27,
            full: 500_000_000_000,
            sol: 579_608_928_520,
            inflation: 18,
            sale_fee: 1,
            purchase_fee: 1,
            purchase_fee_max: 1,
            activity: 1_825_415,
            trades_until: 100,
            least_purchase: 0,
            drift_max: 5_000,
            halted: None,
        }
    }

    /// Bybit's, at the same slot.
    fn stake() -> Stake {
        Stake {
            mint: Address::default(),
            lamports: 945_542_950_879_700,
            supply: 797_746_776_932_414,
            epoch: 1_121,
            fee: (1, 1_000),
        }
    }

    fn rate(pool: PoolState) -> Rate {
        Rate::new(&pool, &stake(), gone(484_445_259, 1_121))
    }

    /// The amounts the program paid and took when it ran them: sales under
    /// the pool's full, across it and past it, and on a pool that is not.
    #[test]
    fn a_swap_pays_what_the_program_paid() {
        let live = rate(pool());
        for (amount, paid) in [
            (10, 10),
            (1_000, 1_183),
            (1_000_000_000, 1_183_835_341),
            (50_000_000_000, 59_191_767_082),
            (200_000_000_000, 236_285_815_178),
            (480_000_000_000, 563_586_795_571),
        ] {
            let sold = live.sold(amount).map(|filled| filled.lamports);
            assert_eq!(sold, Some(paid), "{amount}");
        }
        assert_eq!(live.sold(600_000_000_000), None);
        for (amount, taken) in [
            (1, 1),
            (1_000, 1_184),
            (1_000_000_000, 1_184_771_763),
            (10_000_000_000, 11_847_717_641),
        ] {
            let bought = live.bought(amount).map(|filled| filled.lamports);
            assert_eq!(bought, Some(taken), "{amount}");
        }
        let low = rate(PoolState {
            sol: 300_000_000_000,
            ..pool()
        });
        let sold = low.sold(1_000_000_000).map(|filled| filled.lamports);
        assert_eq!(sold, Some(1_179_224_319));
    }

    /// No sale is paid over the rate, and no purchase takes less than the
    /// bound under it, which one reaches.
    #[test]
    fn a_swap_beats_the_rate_by_its_bound_at_most() {
        let mut nearest = [0; 2];
        for (n, purchase_fee) in [0, 90_000].into_iter().enumerate() {
            let rate = rate(PoolState {
                purchase_fee,
                purchase_fee_max: purchase_fee,
                ..pool()
            });
            for amount in (1..3_000).chain((12..38).map(|bits| 1 << bits)) {
                let worth = rate.at_spot(Way::Sale, amount, true).unwrap();
                let sold = rate.sold(amount).unwrap().lamports;
                assert!(sold <= worth, "{amount}: {sold} over {worth}");
                let cost = rate.at_spot(Way::Purchase, amount, false).unwrap();
                let taken = rate.bought(amount).map_or(cost, |filled| filled.lamports);
                nearest[n] = nearest[n].max(cost.saturating_sub(taken));
            }
            let bound = rate.beats_spot_by(Way::Purchase, false);
            assert!(nearest[n] <= bound, "a fee of {purchase_fee}");
        }
        assert_eq!(nearest[1], 2);
        // With no fee, only where a part of a billionth that the program
        // drops was the last one of a lamport.
        let rate = Rate::new(
            &PoolState {
                inflation: 0,
                purchase_fee: 0,
                activity: 0,
                ..pool()
            },
            &Stake {
                lamports: 20_010_005_003,
                supply: 10_000_000_000,
                ..stake()
            },
            0,
        );
        assert_eq!(rate.at_spot(Way::Purchase, 1, false), Some(2));
        assert_eq!(rate.bought(1).map(|filled| filled.lamports), Some(1));
        assert_eq!(rate.beats_spot_by(Way::Purchase, false), 1);
    }

    /// The part of an epoch gone, from none of it to all of it.
    #[test]
    fn an_epoch_goes_from_its_first_slot_to_its_last() {
        assert_eq!(gone(EPOCH * 7, 7), 0);
        assert_eq!(gone(EPOCH * 7 - 1, 7), 0);
        assert_eq!(gone(EPOCH * 7 + EPOCH / 2, 7), u64::MAX / 2);
        assert_eq!(gone(EPOCH * 9, 7), u64::MAX);
    }
}
