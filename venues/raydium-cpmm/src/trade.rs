//! **A swap on a pool, as the program's instruction.**
//!
//! The program has two swaps, which take the same thirteen accounts. With
//! the input pinned (`swap_base_input`) the two amounts are what the
//! trader gives and the least it accepts; with the output pinned
//! (`swap_base_output`) they are the most the trader gives and what it
//! receives. The accounts are named by what goes in and what comes out:
//! the trader's two token accounts, the pool's two vaults, the two token
//! programs and the two mints, the input's first.

use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, AUTHORITY, PROGRAM};

/// The length of the instruction's data: the discriminator and two
/// amounts.
pub const DATA_LEN: usize = 24;
/// Where the first amount sits in the data: after the discriminator.
pub const FIRST_AMOUNT_AT: u16 = 8;
/// Where the second amount sits.
pub const SECOND_AMOUNT_AT: u16 = 16;

/// The two amounts of a swap, as the program reads them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Amounts {
    /// Give exactly `amount_in`; receive at least `min_out`.
    ExactIn { amount_in: u64, min_out: u64 },
    /// Receive exactly `amount_out`; give at most `max_in`.
    ExactOut { amount_out: u64, max_in: u64 },
}

/// One side of a swap: the wallet's token account, the pool's vault, the
/// mint and its token program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Side {
    pub token_account: Address,
    pub vault: Address,
    pub token_program: Address,
    pub mint: Address,
}

/// The accounts of a swap, each already resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    /// The trader: the only signer.
    pub trader: Address,
    /// The config the pool names.
    pub amm_config: Address,
    pub pool: Address,
    /// What goes in, and what comes out.
    pub input: Side,
    pub output: Side,
    /// The account the pool's swaps write its price to.
    pub observation: Address,
}

/// The swap on a pool.
///
/// The program writes the pool's account, which counts the fees it owes,
/// the two vaults, the trader's two token accounts, and the account it
/// keeps the pool's price in. It reads the config and the two mints, and
/// signs for the vaults as its authority. The trader signs and is not
/// written to: the token programs take the tokens on its signature.
pub fn swap(a: &Accounts, amounts: Amounts) -> Instruction {
    let readonly = |key: &Address| AccountMeta::new_readonly(*key, false);
    let writable = |key: &Address| AccountMeta::new(*key, false);
    let (discriminator, first, second) = match amounts {
        Amounts::ExactIn { amount_in, min_out } => {
            (instruction::SWAP_BASE_INPUT, amount_in, min_out)
        }
        Amounts::ExactOut { amount_out, max_in } => {
            (instruction::SWAP_BASE_OUTPUT, max_in, amount_out)
        }
    };
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(&discriminator);
    data.extend_from_slice(&first.to_le_bytes());
    data.extend_from_slice(&second.to_le_bytes());
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            AccountMeta::new_readonly(a.trader, true),
            readonly(&AUTHORITY),
            readonly(&a.amm_config),
            writable(&a.pool),
            writable(&a.input.token_account),
            writable(&a.output.token_account),
            writable(&a.input.vault),
            writable(&a.output.vault),
            readonly(&a.input.token_program),
            readonly(&a.output.token_program),
            readonly(&a.input.mint),
            readonly(&a.output.mint),
            writable(&a.observation),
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
            trader: key(1),
            amm_config: key(2),
            pool: key(3),
            input: Side {
                token_account: key(4),
                vault: key(6),
                token_program: key(8),
                mint: key(10),
            },
            output: Side {
                token_account: key(5),
                vault: key(7),
                token_program: key(9),
                mint: key(11),
            },
            observation: key(12),
        }
    }

    /// The thirteen accounts in the program's order, with the trader the
    /// only signer and nothing writable but the pool, the two vaults, the
    /// trader's two token accounts and the observation account.
    #[test]
    fn a_swap_names_thirteen_accounts_in_the_programs_order() {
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
            let ix = swap(&accounts(), amounts);
            assert_eq!(ix.program_id, PROGRAM);
            let metas: Vec<(Address, bool, bool)> = ix
                .accounts
                .iter()
                .map(|m| (m.pubkey, m.is_signer, m.is_writable))
                .collect();
            assert_eq!(
                metas,
                [
                    (key(1), true, false),
                    (AUTHORITY, false, false),
                    (key(2), false, false),
                    (key(3), false, true),
                    (key(4), false, true),
                    (key(5), false, true),
                    (key(6), false, true),
                    (key(7), false, true),
                    (key(8), false, false),
                    (key(9), false, false),
                    (key(10), false, false),
                    (key(11), false, false),
                    (key(12), false, true),
                ]
            );
        }
    }

    /// The data: the discriminator, then the two amounts where the
    /// constants say. With the output pinned the most to give comes
    /// first.
    #[test]
    fn the_data_is_a_discriminator_and_two_amounts() {
        let pinned_in = swap(
            &accounts(),
            Amounts::ExactIn {
                amount_in: 0x0102_0304_0506_0708,
                min_out: 0x1112_1314_1516_1718,
            },
        )
        .data;
        let pinned_out = swap(
            &accounts(),
            Amounts::ExactOut {
                max_in: 0x0102_0304_0506_0708,
                amount_out: 0x1112_1314_1516_1718,
            },
        )
        .data;
        for (data, discriminator) in [
            (&pinned_in, instruction::SWAP_BASE_INPUT),
            (&pinned_out, instruction::SWAP_BASE_OUTPUT),
        ] {
            assert_eq!(data.len(), DATA_LEN);
            assert_eq!(data[..8], discriminator);
            let (first, second) = (usize::from(FIRST_AMOUNT_AT), usize::from(SECOND_AMOUNT_AT));
            assert_eq!(data[first..second], 0x0102_0304_0506_0708u64.to_le_bytes());
            assert_eq!(data[second..], 0x1112_1314_1516_1718u64.to_le_bytes());
        }
        assert_eq!((FIRST_AMOUNT_AT, SECOND_AMOUNT_AT, DATA_LEN), (8, 16, 24));
    }
}
