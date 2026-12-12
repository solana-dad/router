//! **The Token-2022 transfer fee**: what a transfer of a mint with the
//! `TransferFeeConfig` extension withholds, and what must be sent for an
//! amount to arrive.
//!
//! A mint carries two schedules, an older and a newer one, and the newer
//! applies from its epoch on. Which transfers of a swap pay the fee, and
//! whether a program prices on the amount sent or on the amount received,
//! is the venue's: each module applies these functions where its program
//! does.
//!
//! The arithmetic is the token program's own, rounded as it rounds: the fee
//! up, capped at the schedule's maximum. Where the program has no answer
//! (a number past a u64), neither has this module.

/// A fee of 10,000 basis points takes everything, up to the maximum. The
/// program writes no schedule above it.
pub(crate) const ONE_IN_BASIS_POINTS: u16 = 10_000;

/// One schedule of a mint's transfer fee.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransferFee {
    /// The epoch this schedule applies from.
    pub epoch: u64,
    pub maximum_fee: u64,
    pub transfer_fee_basis_points: u16,
}

impl TransferFee {
    /// What a transfer of `amount` withholds:
    /// `min(⌈amount · bps / 10,000⌉, maximum_fee)`, as the token program
    /// computes it (`calculate_fee`). `None` where the program has no
    /// answer: the uncapped fee is past a u64, which only a schedule above
    /// 10,000 basis points reaches.
    pub fn fee(&self, amount: u64) -> Option<u64> {
        if self.transfer_fee_basis_points == 0 {
            return Some(0);
        }
        // A u64 times a u16 fits a u128.
        let raw = (u128::from(amount) * u128::from(self.transfer_fee_basis_points))
            .div_ceil(u128::from(ONE_IN_BASIS_POINTS));
        Some(u64::try_from(raw).ok()?.min(self.maximum_fee))
    }

    /// **What must be sent for `post` to arrive**, as the token program
    /// computes it (`calculate_pre_fee_amount`), which is also what a venue's
    /// program calls for an exact output. `None` where the program has no
    /// answer: an overflow, or a schedule above 10,000 basis points.
    ///
    /// Exactly `post` arrives, and the amount is the smallest that delivers
    /// it: under the cap the program answers `post + maximum_fee`, whose
    /// fee is the maximum.
    pub fn pre_fee_amount(&self, post: u64) -> Option<u64> {
        let bps = self.transfer_fee_basis_points;
        match (bps, post) {
            (0, _) => Some(post),
            (_, 0) => Some(0),
            (ONE_IN_BASIS_POINTS, _) => self.maximum_fee.checked_add(post),
            _ => {
                let rest = u128::from(ONE_IN_BASIS_POINTS.checked_sub(bps)?);
                let raw = (u128::from(post) * u128::from(ONE_IN_BASIS_POINTS)).div_ceil(rest);
                // `raw ≥ post`: the divisor is below the multiplier.
                if raw.saturating_sub(u128::from(post)) >= u128::from(self.maximum_fee) {
                    post.checked_add(self.maximum_fee)
                } else {
                    u64::try_from(raw).ok()
                }
            }
        }
    }

    /// `true` if a transfer under this schedule can withhold anything.
    pub const fn charges(&self) -> bool {
        self.transfer_fee_basis_points > 0 && self.maximum_fee > 0
    }
}

/// A mint's transfer fee: two schedules, the newer from its epoch on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransferFeeConfig {
    pub older: TransferFee,
    pub newer: TransferFee,
}

impl TransferFeeConfig {
    /// The schedule in force at `epoch`.
    pub fn active(&self, epoch: u64) -> &TransferFee {
        if epoch >= self.newer.epoch {
            &self.newer
        } else {
            &self.older
        }
    }

    /// What a transfer of `amount` withholds at `epoch`
    /// ([`TransferFee::fee`]).
    pub fn fee(&self, amount: u64, epoch: u64) -> Option<u64> {
        self.active(epoch).fee(amount)
    }

    /// What arrives of a transfer of `amount` at `epoch`.
    pub fn amount_after_fee(&self, amount: u64, epoch: u64) -> Option<u64> {
        amount.checked_sub(self.fee(amount, epoch)?)
    }

    /// `true` when the two schedules charge differently, so the epoch
    /// decides the fee. Most mints write one schedule twice.
    pub fn epoch_matters(&self) -> bool {
        self.older.transfer_fee_basis_points != self.newer.transfer_fee_basis_points
            || self.older.maximum_fee != self.newer.maximum_fee
    }

    /// The fee at `epoch`, or, with the epoch unknown, the larger of the two
    /// schedules at this amount: whoever cannot tell which schedule the
    /// program will apply must not promise the smaller one.
    pub fn fee_at(&self, amount: u64, epoch: Option<u64>) -> Option<u64> {
        match epoch {
            Some(e) => self.fee(amount, e),
            None => Some(self.older.fee(amount)?.max(self.newer.fee(amount)?)),
        }
    }

    /// What arrives of a transfer of `amount`, the epoch possibly unknown
    /// ([`TransferFeeConfig::fee_at`]).
    pub fn after_fee_at(&self, amount: u64, epoch: Option<u64>) -> Option<u64> {
        amount.checked_sub(self.fee_at(amount, epoch)?)
    }

    /// [`TransferFee::pre_fee_amount`] of the schedule in force at `epoch`,
    /// or, with the epoch unknown, the larger of the two.
    pub fn pre_fee_amount_at(&self, post: u64, epoch: Option<u64>) -> Option<u64> {
        match epoch {
            Some(e) => self.active(e).pre_fee_amount(post),
            None => Some(
                self.older
                    .pre_fee_amount(post)?
                    .max(self.newer.pre_fee_amount(post)?),
            ),
        }
    }

    /// Whether a transfer of this mint withholds anything at `epoch`; with
    /// the epoch unknown, under either schedule.
    pub fn charges(&self, epoch: Option<u64>) -> bool {
        match epoch {
            Some(e) => self.active(e).charges(),
            None => self.older.charges() || self.newer.charges(),
        }
    }
}

/// The slots of an epoch on mainnet-beta.
pub const SLOTS_PER_EPOCH: u64 = 432_000;

/// **The epoch of `slot` on mainnet-beta**, where every epoch has had the
/// same length since the first: `slot / 432,000`. Not the rule of a cluster
/// whose first epochs were shorter, as testnet's were: there the epoch is
/// read from the `Clock` sysvar.
pub const fn mainnet_epoch_of_slot(slot: u64) -> u64 {
    slot / SLOTS_PER_EPOCH
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn schedule(epoch: u64, maximum_fee: u64, bps: u16) -> TransferFee {
        TransferFee {
            epoch,
            maximum_fee,
            transfer_fee_basis_points: bps,
        }
    }

    #[test]
    fn the_newer_schedule_applies_from_its_epoch() {
        // 1 % until epoch 10, 0.5 % from it.
        let cfg = TransferFeeConfig {
            older: schedule(0, 1_000_000_000, 100),
            newer: schedule(10, 1_000_000_000, 50),
        };
        assert_eq!(cfg.fee(1_000_000, 9), Some(10_000));
        assert_eq!(cfg.fee(1_000_000, 10), Some(5_000));
        assert_eq!(cfg.amount_after_fee(1_000_000, 10), Some(995_000));
        assert_eq!(cfg.active(9), &cfg.older);
        assert_eq!(cfg.active(10), &cfg.newer);
    }

    #[test]
    fn the_fee_is_capped_and_rounds_up() {
        let capped = schedule(0, 100, 100);
        assert_eq!(capped.fee(1_000_000), Some(100));
        // One atom at 1 % is a hundredth of an atom: it rounds up to one.
        assert_eq!(capped.fee(1), Some(1));
        assert_eq!(capped.fee(0), Some(0));
        assert_eq!(schedule(0, 0, 0).fee(1_000_000), Some(0));
        // On the border of the cap: 9,999 pays 100, and 9,900 pays 99.
        assert_eq!(capped.fee(9_999), Some(100));
        assert_eq!(capped.fee(9_900), Some(99));
        assert_eq!(capped.fee(9_901), Some(100));
        // The highest rate the program writes, on the largest amount.
        assert_eq!(schedule(0, u64::MAX, 10_000).fee(u64::MAX), Some(u64::MAX));
        // A rate above the whole is one the program cannot hold: where its
        // fee leaves a u64 the program has no answer, and neither has this.
        let above = schedule(0, 5, 10_001);
        assert_eq!(above.fee(u64::MAX), None);
        assert_eq!(above.fee(1_000), Some(5));
        assert_eq!(schedule(0, u64::MAX, 10_001).fee(9_999), Some(10_000));
    }

    /// The inverse, as the program computes it: what it answers delivers
    /// `post` after the fee, and one atom less does not. Every amount of a
    /// band, at rates that round both ways.
    #[test]
    fn the_pre_fee_amount_delivers_exactly_and_is_the_smallest_below_the_cap() {
        for bps in [1u16, 20, 269, 300, 1_000, 7_600, 9_999] {
            let f = schedule(0, u64::MAX, bps);
            for post in (1u64..3_000).chain([1_000_000_007, 123_456_789_012]) {
                let pre = f.pre_fee_amount(post).expect("no overflow");
                let arrives = |sent: u64| sent - f.fee(sent).unwrap();
                assert_eq!(arrives(pre), post, "{bps} bps, post {post}");
                assert!(arrives(pre - 1) < post, "{bps} bps, post {post}");
            }
        }
    }

    /// Under the cap the program answers `post + maximum_fee`, which delivers
    /// `post` and is the smallest that does; at 10,000 basis points the fee takes everything up to
    /// the cap; nothing in is nothing out; an overflow is `None`, not a
    /// wrap; and a schedule above 10,000 has no answer.
    #[test]
    fn the_pre_fee_amount_at_the_cap_the_full_rate_and_past_a_u64() {
        let capped = schedule(0, 50, 300);
        let pre = capped.pre_fee_amount(1_000_000).unwrap();
        assert_eq!(pre, 1_000_050);
        assert_eq!(capped.fee(pre), Some(50));
        // One atom less sent, the same fee: one atom less arrives.
        assert_eq!(capped.fee(pre - 1), Some(50));
        // On the border of the cap. At 1 %, 9,900 arrive of 10,000 sent, a
        // fee of 100: a cap of 100 or more leaves that answer, and a cap of
        // 99 lowers it to 9,999, of which 99 are withheld.
        assert_eq!(schedule(0, 101, 100).pre_fee_amount(9_900), Some(10_000));
        assert_eq!(schedule(0, 100, 100).pre_fee_amount(9_900), Some(10_000));
        let under = schedule(0, 99, 100);
        assert_eq!(under.pre_fee_amount(9_900), Some(9_999));
        assert_eq!(under.fee(9_999), Some(99));
        assert_eq!(schedule(0, 98, 100).pre_fee_amount(9_900), Some(9_998));
        let full = schedule(0, 7, 10_000);
        assert_eq!(full.pre_fee_amount(100), Some(107));
        assert_eq!(full.pre_fee_amount(0), Some(0));
        let huge = schedule(0, u64::MAX, 5_000);
        assert_eq!(huge.pre_fee_amount(u64::MAX / 2 + 1), None);
        assert_eq!(huge.pre_fee_amount(u64::MAX / 2), Some(u64::MAX - 1));
        assert_eq!(schedule(0, 7, 10_001).pre_fee_amount(100), None);
        assert_eq!(schedule(0, u64::MAX, 10_000).pre_fee_amount(1), None);
    }

    /// 10 basis points until epoch 11 and none from it: the epoch picks, and
    /// without it the larger schedule is the one that may be promised.
    #[test]
    fn an_unknown_epoch_charges_the_larger_schedule() {
        let cfg = TransferFeeConfig {
            older: schedule(0, u64::MAX, 10),
            newer: schedule(11, u64::MAX, 0),
        };
        assert!(cfg.epoch_matters());
        assert_eq!(cfg.fee_at(1_000_000, Some(10)), Some(1_000));
        assert_eq!(cfg.fee_at(1_000_000, Some(11)), Some(0));
        assert_eq!(cfg.fee_at(1_000_000, None), Some(1_000));
        assert_eq!(cfg.after_fee_at(1_000_000, None), Some(999_000));
        assert_eq!(cfg.after_fee_at(1_000_000, Some(11)), Some(1_000_000));
        assert_eq!(cfg.pre_fee_amount_at(999_000, None), Some(1_000_000));
        assert_eq!(cfg.pre_fee_amount_at(999_000, Some(11)), Some(999_000));
        assert!(cfg.charges(None) && cfg.charges(Some(10)) && !cfg.charges(Some(11)));
        // The larger is the larger whichever of the two it is.
        let rising = TransferFeeConfig {
            older: cfg.newer,
            newer: schedule(11, u64::MAX, 10),
        };
        assert_eq!(rising.fee_at(1_000_000, None), Some(1_000));
        assert_eq!(rising.fee_at(1_000_000, Some(10)), Some(0));
        let same = TransferFeeConfig {
            older: schedule(3, 9, 5),
            newer: schedule(7, 9, 5),
        };
        assert!(!same.epoch_matters());
        // A rate with a zero cap, or a cap with a zero rate, withholds
        // nothing.
        assert!(!schedule(0, 0, 500).charges());
        assert!(!schedule(0, 500, 0).charges());
    }

    /// With no warm-up, slot 447,667,219 is in epoch 1,036 and 451,681,579
    /// in 1,045. An epoch read too high would pick a newer schedule before
    /// the chain does.
    #[test]
    fn the_mainnet_epoch_is_the_slot_over_432000() {
        assert_eq!(mainnet_epoch_of_slot(447_667_219), 1_036);
        assert_eq!(mainnet_epoch_of_slot(451_681_579), 1_045);
        assert_eq!(mainnet_epoch_of_slot(1_036 * SLOTS_PER_EPOCH - 1), 1_035);
        assert_eq!(mainnet_epoch_of_slot(1_036 * SLOTS_PER_EPOCH), 1_036);
        let cfg = TransferFeeConfig {
            older: schedule(0, 1_000_000_000, 100),
            newer: schedule(1_040, 1_000_000_000, 50),
        };
        assert_eq!(
            cfg.fee(1_000_000, mainnet_epoch_of_slot(447_667_219)),
            Some(10_000)
        );
        assert_eq!(
            cfg.fee(1_000_000, mainnet_epoch_of_slot(451_681_579)),
            Some(5_000)
        );
    }
}
