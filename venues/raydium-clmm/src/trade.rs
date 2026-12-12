//! **A swap on a pool, as the program's instruction.**
//!
//! `swap_v2` serves both directions and both modes. One byte says which
//! amount is pinned: the input, with a minimum of the output next to it, or
//! the output, with a ceiling of the input.
//!
//! ```text
//! discriminator 8 | amount u64 | other amount threshold u64 |
//! square-root price limit u128 | is base input u8
//! ```
//!
//! The price limit is sent as zero: none.

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, MEMO_PROGRAM};

/// Which amount a swap pins, with its two amounts as the program reads
/// them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Amounts {
    /// Give exactly `amount_in`; receive at least `min_out`.
    ExactIn { amount_in: u64, min_out: u64 },
    /// Receive exactly `amount_out`; give at most `max_in`.
    ExactOut { amount_out: u64, max_in: u64 },
}

/// The length of the instruction's data.
pub const DATA_LEN: usize = 41;
/// Where the first amount sits: after the discriminator.
pub const FIRST_AMOUNT_AT: u16 = 8;
/// Where the second amount sits: a minimum of the output when the input is
/// pinned.
pub const SECOND_AMOUNT_AT: u16 = 16;
/// Where the byte that says which amount is pinned sits, and its value when
/// it is the input.
pub const MODE_AT: u8 = 40;
pub const MODE_EXACT_IN: u8 = 1;

impl Amounts {
    /// The 41 bytes of the instruction.
    pub fn data(self) -> Vec<u8> {
        let (first, second, exact_in) = match self {
            Amounts::ExactIn { amount_in, min_out } => (amount_in, min_out, MODE_EXACT_IN),
            Amounts::ExactOut { amount_out, max_in } => (amount_out, max_in, 0),
        };
        let mut data = Vec::with_capacity(DATA_LEN);
        data.extend_from_slice(&instruction::SWAP_V2);
        data.extend_from_slice(&first.to_le_bytes());
        data.extend_from_slice(&second.to_le_bytes());
        data.extend_from_slice(&0u128.to_le_bytes());
        data.push(exact_in);
        data
    }
}

/// The accounts of a swap, each already resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accounts {
    /// The trader: the only signer.
    pub trader: Address,
    pub amm_config: Address,
    pub pool: Address,
    /// The token account the swap takes from.
    pub source: Address,
    /// The token account the swap pays into.
    pub destination: Address,
    pub input_vault: Address,
    pub output_vault: Address,
    pub observation: Address,
    pub input_mint: Address,
    pub output_mint: Address,
    /// The tick arrays the swap walks, in its order.
    pub arrays: Vec<Address>,
    /// The pool's bitmap extension: an address, whether an account is
    /// there or not. It is named after the tick arrays, writable as they
    /// are ([`swap_v2`]).
    pub extension: Address,
}

fn readonly(key: &Address) -> AccountMeta {
    AccountMeta::new_readonly(*key, false)
}

fn writable(key: &Address) -> AccountMeta {
    AccountMeta::new(*key, false)
}

/// `swap_v2` of `program`: thirteen accounts, then the tick arrays and, after them,
/// the bitmap extension, all writable.
///
/// **The extension goes last**, whatever the caller holds of it. The
/// program reads the accounts after the thirteenth in order. Its own
/// account at the extension's address it takes as the extension wherever
/// it is named, before or after the arrays. At an address that holds no
/// account of the program's (one not on chain, one somebody sent lamports
/// to) it stops reading: the tick arrays named after it are not walked.
/// Named last,
/// the extension is read where there is one and stops nothing where
/// there is none, so one order serves a caller that holds the extension,
/// one that knows it is not on chain and one that does not hold it. An
/// account as long as an extension under another owner, which nobody can
/// put at that address, it takes for the extension and refuses, wherever
/// it is named.
///
/// **The extension is writable**, in every leg. A swap that leaves a
/// tick array with no initialized tick clears the array's bit, and the
/// bit of an array past the 1,024 the pool's own bitmap covers is in the
/// extension: a swap that takes whole the limit orders of the only
/// initialized tick of such an array, a tick with no liquidity, writes
/// the extension. Named read-only, the program refuses that swap
/// (`AccountNotMutable`), which the module quoted. A leg does not say
/// which swap it carries, its amount being written again for a step
/// inside a route, so the address is writable in every leg: a swap that
/// writes nothing to the extension runs the same with it writable,
/// where an account is there and where none is.
pub fn swap_v2(program: Address, a: &Accounts, amounts: Amounts) -> Instruction {
    let fixed = [
        AccountMeta::new(a.trader, true),
        readonly(&a.amm_config),
        writable(&a.pool),
        writable(&a.source),
        writable(&a.destination),
        writable(&a.input_vault),
        writable(&a.output_vault),
        writable(&a.observation),
        readonly(&TOKEN_PROGRAM),
        readonly(&TOKEN_2022_PROGRAM),
        readonly(&MEMO_PROGRAM),
        readonly(&a.input_mint),
        readonly(&a.output_mint),
    ];
    let mut accounts = Vec::with_capacity(fixed.len() + a.arrays.len() + 1);
    accounts.extend(fixed);
    accounts.extend(a.arrays.iter().map(writable));
    accounts.push(writable(&a.extension));
    Instruction {
        program_id: program,
        accounts,
        data: amounts.data(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::program::PROGRAM;

    const fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    fn accounts() -> Accounts {
        Accounts {
            trader: key(1),
            amm_config: key(2),
            pool: key(3),
            source: key(4),
            destination: key(5),
            input_vault: key(6),
            output_vault: key(7),
            observation: key(8),
            input_mint: key(9),
            output_mint: key(10),
            arrays: vec![key(20), key(21), key(22)],
            extension: key(30),
        }
    }

    /// The 41 bytes of each mode: the amount the swap pins, its limit, no
    /// price limit, and the byte that says which is which.
    #[test]
    fn the_data_is_the_two_amounts_and_the_mode() {
        let exact_in = Amounts::ExactIn {
            amount_in: 0x0102,
            min_out: 0x0304,
        }
        .data();
        let exact_out = Amounts::ExactOut {
            amount_out: 0x0102,
            max_in: 0x0304,
        }
        .data();
        for (data, mode) in [(&exact_in, 1u8), (&exact_out, 0)] {
            assert_eq!(data.len(), DATA_LEN);
            assert_eq!(data[..8], instruction::SWAP_V2);
            let first = usize::from(FIRST_AMOUNT_AT);
            let second = usize::from(SECOND_AMOUNT_AT);
            assert_eq!(data[first..first + 8], 0x0102u64.to_le_bytes());
            assert_eq!(data[second..second + 8], 0x0304u64.to_le_bytes());
            assert_eq!(data[24..40], [0u8; 16]);
            assert_eq!(data[usize::from(MODE_AT)], mode);
        }
        assert_eq!(MODE_EXACT_IN, 1);
    }

    /// The thirteen accounts in the program's order, then the arrays and,
    /// last, the bitmap extension: the trader is the only signer, and the
    /// config, the three programs and the two mints are the only ones a
    /// swap does not write.
    #[test]
    fn a_swap_names_its_accounts_in_order() {
        let a = accounts();
        let ix = swap_v2(
            PROGRAM,
            &a,
            Amounts::ExactIn {
                amount_in: 1,
                min_out: 1,
            },
        );
        assert_eq!(ix.program_id, PROGRAM);
        let (r, w) = ((false, false), (false, true));
        let expected: Vec<(Address, bool, bool)> = [
            (a.trader, (true, true)),
            (a.amm_config, r),
            (a.pool, w),
            (a.source, w),
            (a.destination, w),
            (a.input_vault, w),
            (a.output_vault, w),
            (a.observation, w),
            (TOKEN_PROGRAM, r),
            (TOKEN_2022_PROGRAM, r),
            (MEMO_PROGRAM, r),
            (a.input_mint, r),
            (a.output_mint, r),
            (key(20), w),
            (key(21), w),
            (key(22), w),
            (key(30), w),
        ]
        .into_iter()
        .map(|(key, (signer, writable))| (key, signer, writable))
        .collect();
        let built: Vec<(Address, bool, bool)> = ix
            .accounts
            .iter()
            .map(|m| (m.pubkey, m.is_signer, m.is_writable))
            .collect();
        assert_eq!(built, expected);
    }
}
