//! **What a leg declares its swap burns**: a sum of parts, each the most
//! it was measured to burn on the program.
//!
//! The parts were measured on the deployed program, on the recorded pairs
//! and on states written from them to reach the costliest case found:
//! bins of a supply of one atom to one of 2¹²⁶, a base fee and a variable
//! one, the fee on the input and on token Y, limit orders on either side
//! and alone, bins with nothing to sell between those that do, arrays next
//! to each other and up to 400 apart, a pair of two mints of the token
//! program and one with a mint under Token-2022. A part is the most it
//! burnt there with a margin of a few hundredths; what each holds and on
//! what it is held is in the bench's page.
//!
//! - the instruction, by its mode: what a swap of one turn burns, less
//!   that turn ([`BASE_IN`], [`BASE_OUT`]); the second form a little more
//!   ([`FORM_TWO`]);
//! - the event the build of slot 484,841,302 logs beside the two of the
//!   build before it ([`EVENT`]);
//! - each array the instruction names ([`NAMED`]), the array before the
//!   active one where it names it ([`PRECEDING`]), and the bitmap
//!   extension where it names it ([`EXTENSION`]);
//! - each turn ([`TURN_IN`], [`TURN_OUT`]), and on top each turn in a bin
//!   whose limit orders sell the swap's way ([`ORDERS_IN`],
//!   [`ORDERS_OUT`]): the program takes them in two more layers;
//! - each bin passed with nothing to sell ([`PASSED`]), each array entered
//!   after the first ([`ENTERED`]), however far the bitmap jumps to it;
//!   where the walk starts in an array the bitmap extension holds
//!   ([`EXTENSION_START`]), each search for the next array that reads the
//!   extension ([`EXTENSION_SEARCH`]) and each group of it read
//!   ([`EXTENSION_GROUP`]);
//! - each side under Token-2022 ([`TOKEN_2022`]), each of its mint's
//!   extensions ([`EXTENSION_OF_A_MINT`]), a transfer fee
//!   ([`TRANSFER_FEE`]), and a memo where the account paid into requires
//!   one ([`MEMO`]);
//! - on a pair that pays rewards, what the program pays them over: it
//!   splits what each has emitted since it was last paid over the first
//!   [`REWARD_SPLIT`] bins a swap trades in. The swap once
//!   ([`REWARDED`]), each bin of those ([`REWARDED_TURN`]) and each array
//!   entered among them after the first ([`REWARDED_ARRAY`]); and for
//!   each reward, once ([`REWARD`]) and at each bin of those
//!   ([`REWARD_TURN`]).

use crate::trade::Form;

/// The most a transaction has: what a leg built without its quote's turns
/// declares, "not known".
pub(crate) const UNITS_MOST: u32 = 1_400_000;

/// The instruction that pins its input, and the one that pins its output,
/// in the first form, less their first turn.
pub(crate) const BASE_IN: u32 = 27_500;
pub(crate) const BASE_OUT: u32 = 28_600;
/// The second form over the first: it names the memo program and reads a
/// count of a hook's accounts. Measured at 705 and 946.
pub(crate) const FORM_TWO: u32 = 1_000;
/// The third event of a swap, which the build of slot 484,841,302 logs by
/// calling itself and the build before it does not. Measured at most at
/// 1,233 over the same swap on that build, in a swap of one turn. The new
/// build burns less at each turn, so a longer walk makes up for it; the
/// turns are declared as the build before it burns them, and a leg holds
/// on either.
pub(crate) const EVENT: u32 = 1_300;
/// Each array named. Measured at 313.
pub(crate) const NAMED: u32 = 320;
/// The array before the active one, named first: the program reads it
/// and passes over it to the active array. Measured at 917 over the same
/// leg without it.
pub(crate) const PRECEDING: u32 = 960;
/// The bitmap extension named. Measured at about 500 over a pair without.
pub(crate) const EXTENSION: u32 = 800;
/// A turn, by mode. Measured at most at 6,063 and 7,260 on the recorded
/// pairs, 5,389 and 6,582 on written bins without orders.
pub(crate) const TURN_IN: u32 = 6_100;
pub(crate) const TURN_OUT: u32 = 7_300;
/// A turn in a bin whose limit orders sell the swap's way, on top. Measured
/// at most at 2,251 and 2,340.
pub(crate) const ORDERS_IN: u32 = 2_400;
pub(crate) const ORDERS_OUT: u32 = 2_500;
/// A bin passed with nothing to sell. Measured at 266 to 300.
pub(crate) const PASSED: u32 = 320;
/// An array entered after the first, the search of the bitmap that finds
/// it included. Measured at 1,324 for the next array and 1,379 for one 400
/// arrays away.
pub(crate) const ENTERED: u32 = 1_450;
/// A walk that starts in an array the bitmap extension holds, over what
/// it burns in the pair's own bitmap: measured at most at 504.
pub(crate) const EXTENSION_START: u32 = 560;
/// A search for the next array that reads the extension, and each of its
/// groups of 512 arrays the search reads, over a search of the next array
/// in the pair's bitmap ([`ENTERED`]): measured at most at 620, and at 59
/// to 62 a group on one side of the pair, to the far end of the bins a
/// pair of a step of one holds (12 groups), from the pair and from the
/// extension, toward it and out of it. A search across the whole bitmap,
/// 24 groups on both sides, burnt 2,845 with the walk's start there.
pub(crate) const EXTENSION_SEARCH: u32 = 680;
pub(crate) const EXTENSION_GROUP: u32 = 80;
/// A side under Token-2022, each extension of its mint, and a transfer fee.
/// The side's part holds its mint's first extension too: once a mint has
/// one, the programs read its extensions where they read none of a mint
/// without (measured at 2,589 for a side whose mint has none, 3,978 with
/// one). Each extension is measured at most at 465 (a hook before the
/// mint's last extension) and at 382 each in the costliest order of
/// sixteen found, where the three a transfer looks for and finds come
/// last: each lookup reads past every other.
pub(crate) const TOKEN_2022: u32 = 4_200;
pub(crate) const EXTENSION_OF_A_MINT: u32 = 480;
pub(crate) const TRANSFER_FEE: u32 = 1_600;
/// The memo the program writes before it pays an account that requires
/// one. Measured at 6,577.
pub(crate) const MEMO: u32 = 6_700;

/// The bins a swap pays a pair's rewards into: the first it trades in,
/// fifteen at most (`MAX_REWARD_BIN_SPLIT`). A bin it passes with nothing
/// to sell is not one of them.
pub(crate) const REWARD_SPLIT: u32 = 15;
/// A swap on a pair that pays a reward, whatever its rewards, once and at
/// each bin of the split: measured at 663 and 530 (a reward that emitted
/// nothing since it was paid costs no more).
pub(crate) const REWARDED: u32 = 700;
pub(crate) const REWARDED_TURN: u32 = 560;
/// Each array entered after the first inside the split. Measured at 589,
/// however far the array.
pub(crate) const REWARDED_ARRAY: u32 = 620;
/// Each reward, once and at each bin of the split, where it emitted since
/// it was last paid. Measured at most at 602 and 371, on the costliest
/// rates, times and supplies found.
pub(crate) const REWARD: u32 = 640;
pub(crate) const REWARD_TURN: u32 = 400;

/// What a mint under Token-2022 costs a transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MintAt {
    pub(crate) extensions: u16,
    pub(crate) transfer_fee: bool,
}

/// What a swap is made of, for what it burns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Burn {
    pub(crate) form: Form,
    pub(crate) exact_in: bool,
    /// The arrays the instruction names from the active one on, and
    /// whether it names the one before as well.
    pub(crate) arrays: u32,
    pub(crate) preceding: bool,
    /// The bitmap extension is named.
    pub(crate) extension: bool,
    /// The arrays the swap goes into.
    pub(crate) entered: u32,
    /// The bins the swap passes with nothing to sell it.
    pub(crate) passed: u32,
    /// The bins it trades in, and of those the ones whose orders sell its
    /// way.
    pub(crate) turns: u32,
    pub(crate) turns_with_orders: u32,
    pub(crate) mint_in: Option<MintAt>,
    pub(crate) mint_out: Option<MintAt>,
    /// The account paid into requires a memo.
    pub(crate) memo: bool,
    /// The rewards the swap pays (none on a pair of limit orders), and
    /// the arrays it enters after the first inside their split.
    pub(crate) rewards: u32,
    pub(crate) rewarded_entered: u32,
    /// The walk starts in an array the extension holds; the searches for
    /// the next array that read the extension, and the groups of it they
    /// read.
    pub(crate) started_far: bool,
    pub(crate) searched_far: u32,
    pub(crate) groups_read: u32,
}

/// The units a leg declares for `burn`.
pub(crate) fn units(burn: &Burn) -> u32 {
    let part = |units: u32, count: u32| u64::from(units) * u64::from(count);
    let (base, turn, orders) = if burn.exact_in {
        (BASE_IN, TURN_IN, ORDERS_IN)
    } else {
        (BASE_OUT, TURN_OUT, ORDERS_OUT)
    };
    let mut units = u64::from(base)
        + u64::from(EVENT)
        + part(turn, burn.turns.max(1))
        + part(orders, burn.turns_with_orders)
        + part(NAMED, burn.arrays)
        + part(PASSED, burn.passed)
        + part(ENTERED, burn.entered.saturating_sub(1));
    if burn.form == Form::Two {
        units += u64::from(FORM_TWO);
    }
    if burn.preceding {
        units += u64::from(PRECEDING);
    }
    if burn.extension {
        units += u64::from(EXTENSION);
    }
    if burn.started_far {
        units += u64::from(EXTENSION_START);
    }
    units += part(EXTENSION_SEARCH, burn.searched_far) + part(EXTENSION_GROUP, burn.groups_read);
    for mint in [burn.mint_in, burn.mint_out].into_iter().flatten() {
        units += u64::from(TOKEN_2022) + part(EXTENSION_OF_A_MINT, u32::from(mint.extensions));
        if mint.transfer_fee {
            units += u64::from(TRANSFER_FEE);
        }
    }
    if burn.memo {
        units += u64::from(MEMO);
    }
    if burn.rewards > 0 {
        let split = burn.turns.clamp(1, REWARD_SPLIT);
        units += u64::from(REWARDED)
            + part(REWARDED_TURN, split)
            + part(REWARDED_ARRAY, burn.rewarded_entered)
            + part(REWARD, burn.rewards)
            + part(REWARD_TURN, split * burn.rewards);
    }
    u32::try_from(units).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn burn() -> Burn {
        Burn {
            form: Form::One,
            exact_in: true,
            arrays: 1,
            preceding: false,
            extension: false,
            entered: 1,
            passed: 0,
            turns: 1,
            turns_with_orders: 0,
            mint_in: None,
            mint_out: None,
            memo: false,
            rewards: 0,
            rewarded_entered: 0,
            started_far: false,
            searched_far: 0,
            groups_read: 0,
        }
    }

    /// Each part adds what it says, and only where its swap has it.
    #[test]
    fn a_leg_declares_the_sum_of_its_parts() {
        let one = units(&burn());
        assert_eq!(one, BASE_IN + EVENT + TURN_IN + NAMED);
        assert_eq!(
            units(&Burn {
                exact_in: false,
                ..burn()
            }),
            BASE_OUT + EVENT + TURN_OUT + NAMED
        );
        // A walk of no turn is declared at one: the program's first.
        assert_eq!(units(&Burn { turns: 0, ..burn() }), one);
        for (changed, more) in [
            (
                Burn {
                    form: Form::Two,
                    ..burn()
                },
                FORM_TWO,
            ),
            (
                Burn {
                    arrays: 8,
                    ..burn()
                },
                7 * NAMED,
            ),
            (
                Burn {
                    preceding: true,
                    ..burn()
                },
                PRECEDING,
            ),
            (
                Burn {
                    extension: true,
                    ..burn()
                },
                EXTENSION,
            ),
            (
                Burn {
                    entered: 3,
                    ..burn()
                },
                2 * ENTERED,
            ),
            (
                Burn {
                    passed: 10,
                    ..burn()
                },
                10 * PASSED,
            ),
            (Burn { turns: 5, ..burn() }, 4 * TURN_IN),
            (
                Burn {
                    turns: 5,
                    turns_with_orders: 2,
                    ..burn()
                },
                4 * TURN_IN + 2 * ORDERS_IN,
            ),
            (
                Burn {
                    mint_in: Some(MintAt {
                        extensions: 3,
                        transfer_fee: true,
                    }),
                    ..burn()
                },
                TOKEN_2022 + 3 * EXTENSION_OF_A_MINT + TRANSFER_FEE,
            ),
            (
                Burn {
                    mint_out: Some(MintAt {
                        extensions: 0,
                        transfer_fee: false,
                    }),
                    ..burn()
                },
                TOKEN_2022,
            ),
            (
                Burn {
                    memo: true,
                    ..burn()
                },
                MEMO,
            ),
            (
                Burn {
                    started_far: true,
                    searched_far: 2,
                    groups_read: 13,
                    ..burn()
                },
                EXTENSION_START + 2 * EXTENSION_SEARCH + 13 * EXTENSION_GROUP,
            ),
            (
                Burn {
                    rewards: 1,
                    ..burn()
                },
                REWARDED + REWARDED_TURN + REWARD + REWARD_TURN,
            ),
            (
                Burn {
                    rewards: 2,
                    turns: 5,
                    rewarded_entered: 1,
                    ..burn()
                },
                4 * TURN_IN
                    + REWARDED
                    + 5 * REWARDED_TURN
                    + REWARDED_ARRAY
                    + 2 * (REWARD + 5 * REWARD_TURN),
            ),
            // Past the split the turns pay no reward.
            (
                Burn {
                    rewards: 2,
                    turns: 40,
                    rewarded_entered: 2,
                    ..burn()
                },
                39 * TURN_IN
                    + REWARDED
                    + 15 * REWARDED_TURN
                    + 2 * REWARDED_ARRAY
                    + 2 * (REWARD + 15 * REWARD_TURN),
            ),
        ] {
            assert_eq!(units(&changed), one + more, "{changed:?}");
        }
        // The most a count can be stops at the most a u32 holds.
        assert_eq!(
            units(&Burn {
                turns: u32::MAX,
                ..burn()
            }),
            u32::MAX
        );
    }
}
