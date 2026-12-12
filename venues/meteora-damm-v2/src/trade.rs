//! **A swap on a pool, as the program's instruction.**
//!
//! `swap2` takes two amounts and a mode. With the input pinned the first
//! amount is what the trader gives and the second the least it accepts;
//! with the output pinned the first is what the trader receives and the
//! second the most it gives. The fourteen accounts are the same either
//! way, the vaults, the mints and the token programs in the pool's own
//! order: the direction is which of the trader's token accounts is named
//! as the input.

use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, EVENT_AUTHORITY, POOL_AUTHORITY, PROGRAM};

/// The length of the instruction's data.
pub const DATA_LEN: usize = 25;
/// Where the first amount sits in the data: after the discriminator.
pub const FIRST_AMOUNT_AT: u16 = 8;
/// Where the second amount sits.
pub const SECOND_AMOUNT_AT: u16 = 16;
/// Where the mode sits, and its two values this module writes.
pub const MODE_AT: u8 = 24;
pub const MODE_EXACT_IN: u8 = 0;
pub const MODE_EXACT_OUT: u8 = 2;

/// The two amounts of a swap, as the program reads them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Amounts {
    /// Give exactly `amount_in`; receive at least `min_out`.
    ExactIn { amount_in: u64, min_out: u64 },
    /// Receive exactly `amount_out`; give at most `max_in`.
    ExactOut { amount_out: u64, max_in: u64 },
}

/// The accounts of a swap that are not the program's own, each already
/// resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub pool: Address,
    /// The trader: the only signer.
    pub trader: Address,
    /// The token account the swap takes from, and the one it pays into.
    pub input_token_account: Address,
    pub output_token_account: Address,
    /// The pool's side, in the pool's order.
    pub token_a_vault: Address,
    pub token_b_vault: Address,
    pub token_a_mint: Address,
    pub token_b_mint: Address,
    pub token_a_program: Address,
    pub token_b_program: Address,
}

/// `swap2` on a pool.
pub fn swap2(a: &Accounts, amounts: Amounts) -> Instruction {
    let readonly = |key: &Address| AccountMeta::new_readonly(*key, false);
    let writable = |key: &Address| AccountMeta::new(*key, false);
    let (first, second, mode) = match amounts {
        Amounts::ExactIn { amount_in, min_out } => (amount_in, min_out, MODE_EXACT_IN),
        Amounts::ExactOut { amount_out, max_in } => (amount_out, max_in, MODE_EXACT_OUT),
    };
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(&instruction::SWAP2);
    data.extend_from_slice(&first.to_le_bytes());
    data.extend_from_slice(&second.to_le_bytes());
    data.push(mode);
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            readonly(&POOL_AUTHORITY),
            writable(&a.pool),
            writable(&a.input_token_account),
            writable(&a.output_token_account),
            writable(&a.token_a_vault),
            writable(&a.token_b_vault),
            readonly(&a.token_a_mint),
            readonly(&a.token_b_mint),
            AccountMeta::new_readonly(a.trader, true),
            readonly(&a.token_a_program),
            readonly(&a.token_b_program),
            // No referral: the program's own address stands for none.
            readonly(&PROGRAM),
            readonly(&EVENT_AUTHORITY),
            readonly(&PROGRAM),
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
            trader: key(2),
            input_token_account: key(3),
            output_token_account: key(4),
            token_a_vault: key(5),
            token_b_vault: key(6),
            token_a_mint: key(7),
            token_b_mint: key(8),
            token_a_program: key(9),
            token_b_program: key(10),
        }
    }

    /// The fourteen accounts in the program's order, with the trader the
    /// only signer and nothing writable but the pool, the trader's two
    /// token accounts and the two vaults.
    #[test]
    fn a_swap_names_fourteen_accounts_in_the_programs_order() {
        let ix = swap2(
            &accounts(),
            Amounts::ExactIn {
                amount_in: 1,
                min_out: 2,
            },
        );
        assert_eq!(ix.program_id, PROGRAM);
        let metas: Vec<(Address, bool, bool)> = ix
            .accounts
            .iter()
            .map(|m| (m.pubkey, m.is_signer, m.is_writable))
            .collect();
        assert_eq!(
            metas,
            [
                (POOL_AUTHORITY, false, false),
                (key(1), false, true),
                (key(3), false, true),
                (key(4), false, true),
                (key(5), false, true),
                (key(6), false, true),
                (key(7), false, false),
                (key(8), false, false),
                (key(2), true, false),
                (key(9), false, false),
                (key(10), false, false),
                (PROGRAM, false, false),
                (EVENT_AUTHORITY, false, false),
                (PROGRAM, false, false),
            ]
        );
    }

    /// The data: the discriminator, the two amounts where the constants
    /// say, and the mode last.
    #[test]
    fn the_data_is_two_amounts_and_a_mode() {
        let pinned_in = swap2(
            &accounts(),
            Amounts::ExactIn {
                amount_in: 0x0102_0304_0506_0708,
                min_out: 0x1112_1314_1516_1718,
            },
        )
        .data;
        let pinned_out = swap2(
            &accounts(),
            Amounts::ExactOut {
                amount_out: 0x0102_0304_0506_0708,
                max_in: 0x1112_1314_1516_1718,
            },
        )
        .data;
        for (data, mode) in [(&pinned_in, MODE_EXACT_IN), (&pinned_out, MODE_EXACT_OUT)] {
            assert_eq!(data.len(), DATA_LEN);
            assert_eq!(data[..8], instruction::SWAP2);
            let (first, second, last) = (
                usize::from(FIRST_AMOUNT_AT),
                usize::from(SECOND_AMOUNT_AT),
                usize::from(MODE_AT),
            );
            assert_eq!(data[first..second], 0x0102_0304_0506_0708u64.to_le_bytes());
            assert_eq!(data[second..last], 0x1112_1314_1516_1718u64.to_le_bytes());
            assert_eq!(data[last], mode);
        }
        assert_eq!((MODE_EXACT_IN, MODE_EXACT_OUT), (0, 2));
        assert_eq!((FIRST_AMOUNT_AT, SECOND_AMOUNT_AT, MODE_AT), (8, 16, 24));
    }
}
