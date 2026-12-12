//! **A swap on a pool, as the program's instruction.**
//!
//! The program has two swaps, each in two forms. The first form names the
//! accounts of the pool's order book; the second, built here, names eight
//! accounts and none of the book's. With the input pinned
//! (`swap_base_in_v2`) the two amounts are what the trader gives and the
//! least it accepts; with the output pinned (`swap_base_out_v2`) they are
//! the most the trader gives and what it receives. The eight accounts are
//! the same either way and whichever token goes in: the program reads the
//! direction from the mints of the trader's two token accounts.

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, PROGRAM};

/// The length of the instruction's data: the tag and two amounts.
pub const DATA_LEN: usize = 17;
/// Where the first amount sits in the data: after the tag.
pub const FIRST_AMOUNT_AT: u16 = 1;
/// Where the second amount sits.
pub const SECOND_AMOUNT_AT: u16 = 9;

/// The two amounts of a swap, as the program reads them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Amounts {
    /// Give exactly `amount_in`; receive at least `min_out`.
    ExactIn { amount_in: u64, min_out: u64 },
    /// Receive exactly `amount_out`; give at most `max_in`.
    ExactOut { amount_out: u64, max_in: u64 },
}

/// The accounts of a swap, each already resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub pool: Address,
    /// The authority of the pool's vaults.
    pub authority: Address,
    /// The pool's two vaults, in the pool's order.
    pub coin_vault: Address,
    pub pc_vault: Address,
    /// The token account the swap takes from, and the one it pays into.
    pub source: Address,
    pub destination: Address,
    /// The trader: the only signer.
    pub trader: Address,
}

/// The swap of the second form on a pool.
///
/// The pool's account is named writable, though most swaps leave it as it
/// was: the program writes it on the first swap of a pool that waits for
/// its first trade, which opens it, and on the first swap of every epoch,
/// which it keeps there. A swap that names it read-only is refused then
/// and runs otherwise. The trader signs and is not written to.
pub fn swap_v2(a: &Accounts, amounts: Amounts) -> Instruction {
    let readonly = |key: &Address| AccountMeta::new_readonly(*key, false);
    let writable = |key: &Address| AccountMeta::new(*key, false);
    let (tag, first, second) = match amounts {
        Amounts::ExactIn { amount_in, min_out } => {
            (instruction::SWAP_BASE_IN_V2, amount_in, min_out)
        }
        Amounts::ExactOut { amount_out, max_in } => {
            (instruction::SWAP_BASE_OUT_V2, max_in, amount_out)
        }
    };
    let mut data = Vec::with_capacity(DATA_LEN);
    data.push(tag);
    data.extend_from_slice(&first.to_le_bytes());
    data.extend_from_slice(&second.to_le_bytes());
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            readonly(&TOKEN_PROGRAM),
            writable(&a.pool),
            readonly(&a.authority),
            writable(&a.coin_vault),
            writable(&a.pc_vault),
            writable(&a.source),
            writable(&a.destination),
            AccountMeta::new_readonly(a.trader, true),
        ],
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    fn accounts() -> Accounts {
        Accounts {
            pool: key(1),
            authority: key(2),
            coin_vault: key(3),
            pc_vault: key(4),
            source: key(5),
            destination: key(6),
            trader: key(7),
        }
    }

    /// The eight accounts in the program's order, with the trader the only
    /// signer and nothing writable but the pool, its two vaults and the
    /// trader's two token accounts.
    #[test]
    fn a_swap_names_eight_accounts_in_the_programs_order() {
        for amounts in [
            Amounts::ExactIn {
                amount_in: 1,
                min_out: 2,
            },
            Amounts::ExactOut {
                amount_out: 1,
                max_in: 2,
            },
        ] {
            let ix = swap_v2(&accounts(), amounts);
            assert_eq!(ix.program_id, PROGRAM);
            let metas: Vec<(Address, bool, bool)> = ix
                .accounts
                .iter()
                .map(|m| (m.pubkey, m.is_signer, m.is_writable))
                .collect();
            assert_eq!(
                metas,
                [
                    (TOKEN_PROGRAM, false, false),
                    (key(1), false, true),
                    (key(2), false, false),
                    (key(3), false, true),
                    (key(4), false, true),
                    (key(5), false, true),
                    (key(6), false, true),
                    (key(7), true, false),
                ]
            );
        }
    }

    /// The data: the tag, then the two amounts where the constants say.
    /// With the output pinned the most to give comes first.
    #[test]
    fn the_data_is_a_tag_and_two_amounts() {
        let pinned_in = swap_v2(
            &accounts(),
            Amounts::ExactIn {
                amount_in: 0x0102_0304_0506_0708,
                min_out: 0x1112_1314_1516_1718,
            },
        )
        .data;
        let pinned_out = swap_v2(
            &accounts(),
            Amounts::ExactOut {
                max_in: 0x0102_0304_0506_0708,
                amount_out: 0x1112_1314_1516_1718,
            },
        )
        .data;
        for (data, tag) in [(&pinned_in, 16u8), (&pinned_out, 17)] {
            assert_eq!(data.len(), DATA_LEN);
            assert_eq!(data[0], tag);
            let (first, second) = (usize::from(FIRST_AMOUNT_AT), usize::from(SECOND_AMOUNT_AT));
            assert_eq!(data[first..second], 0x0102_0304_0506_0708u64.to_le_bytes());
            assert_eq!(data[second..], 0x1112_1314_1516_1718u64.to_le_bytes());
        }
        assert_eq!((FIRST_AMOUNT_AT, SECOND_AMOUNT_AT, DATA_LEN), (1, 9, 17));
    }
}
