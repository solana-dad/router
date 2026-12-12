//! **A swap on a pool, as the program's instruction.**
//!
//! The program has two, with the same arguments. `swap` moves both tokens
//! under the token program; `swap_v2` names a token program for each side,
//! the two mints and the memo program, and is the one a pool with a mint
//! under Token-2022 trades by. Each serves both directions and both modes:
//! one byte says which amount is pinned, the input with a minimum of the
//! output next to it or the output with a ceiling of the input, and one
//! says which token goes in.
//!
//! ```text
//! discriminator 8 | amount u64 | other amount threshold u64 |
//! square-root price limit u128 | amount is input u8 | a to b u8 |
//! swap_v2 only: no remaining accounts u8
//! ```
//!
//! The price limit is sent as zero: none. The program then walks to the
//! end of its scale, and refuses a swap that pins its output and cannot
//! deliver all of it; under any limit a caller writes, the end of the
//! scale included, it delivers what it can and takes that for the swap.
//! A swap that pins its input is filled in part at the end of the scale
//! whatever the limit: the program takes less than it was given. The
//! module quotes neither (`no_depth`), so no leg is built for one from
//! its quote.

use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, MEMO_PROGRAM, PROGRAM};

/// Which amount a swap pins, with its two amounts as the program reads
/// them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Amounts {
    /// Give exactly `amount_in`; receive at least `min_out`.
    ExactIn { amount_in: u64, min_out: u64 },
    /// Receive exactly `amount_out`; give at most `max_in`.
    ExactOut { amount_out: u64, max_in: u64 },
}

/// The length of `swap`'s data.
pub const DATA_LEN: usize = 42;
/// The length of `swap_v2`'s data: one byte more, which says the swap
/// names no account after its own.
pub const DATA_LEN_V2: usize = DATA_LEN + 1;
/// Where the first amount sits: after the discriminator.
pub const FIRST_AMOUNT_AT: u16 = 8;
/// Where the second amount sits: a minimum of the output when the input is
/// pinned.
pub const SECOND_AMOUNT_AT: u16 = 16;
/// Where the byte that says which amount is pinned sits, and its value when
/// it is the input.
pub const MODE_AT: u8 = 40;
pub const MODE_EXACT_IN: u8 = 1;
/// Where the byte that says which token goes in sits: 1 for token A.
pub const DIRECTION_AT: usize = 41;

/// Which of the program's two instructions a swap is sent as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// `swap`: both mints under the token program.
    Swap,
    /// `swap_v2`: a token program for each side.
    SwapV2,
}

impl Amounts {
    /// The bytes of the instruction: 42 for `swap`, 43 for `swap_v2`.
    pub fn data(self, form: Form, a_to_b: bool) -> Vec<u8> {
        let (first, second, exact_in) = match self {
            Amounts::ExactIn { amount_in, min_out } => (amount_in, min_out, MODE_EXACT_IN),
            Amounts::ExactOut { amount_out, max_in } => (amount_out, max_in, 0),
        };
        let mut data = Vec::with_capacity(DATA_LEN_V2);
        data.extend_from_slice(match form {
            Form::Swap => &instruction::SWAP,
            Form::SwapV2 => &instruction::SWAP_V2,
        });
        data.extend_from_slice(&first.to_le_bytes());
        data.extend_from_slice(&second.to_le_bytes());
        data.extend_from_slice(&0u128.to_le_bytes());
        data.push(exact_in);
        data.push(u8::from(a_to_b));
        if form == Form::SwapV2 {
            data.push(0);
        }
        data
    }
}

/// The accounts of a swap, each already resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accounts {
    /// The trader: the only signer.
    pub trader: Address,
    pub pool: Address,
    pub token_program_a: Address,
    pub token_program_b: Address,
    pub mint_a: Address,
    pub mint_b: Address,
    /// The token account of token A the swap takes from or pays into, and
    /// the pool's vault of it.
    pub owner_account_a: Address,
    pub vault_a: Address,
    pub owner_account_b: Address,
    pub vault_b: Address,
    /// The three tick arrays the swap may walk, in its order. A swap that
    /// has fewer names its last one again.
    pub arrays: [Address; 3],
    pub oracle: Address,
    /// The pool has an adaptive fee: the swap writes its oracle.
    pub oracle_written: bool,
}

fn readonly(key: &Address) -> AccountMeta {
    AccountMeta::new_readonly(*key, false)
}

fn writable(key: &Address) -> AccountMeta {
    AccountMeta::new(*key, false)
}

/// **`swap`: eleven accounts.** The trader signs and is not written; the
/// token program and, on a pool without an adaptive fee, the oracle's
/// address are the only others a swap does not write.
pub fn swap(a: &Accounts, amounts: Amounts, a_to_b: bool) -> Instruction {
    let oracle = if a.oracle_written {
        writable(&a.oracle)
    } else {
        readonly(&a.oracle)
    };
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            readonly(&a.token_program_a),
            AccountMeta::new_readonly(a.trader, true),
            writable(&a.pool),
            writable(&a.owner_account_a),
            writable(&a.vault_a),
            writable(&a.owner_account_b),
            writable(&a.vault_b),
            writable(&a.arrays[0]),
            writable(&a.arrays[1]),
            writable(&a.arrays[2]),
            oracle,
        ],
        data: amounts.data(Form::Swap, a_to_b),
    }
}

/// **`swap_v2`: fifteen accounts.** The trader signs and is not written;
/// the three programs and the two mints are the only others a swap does
/// not write. The program asks for the oracle's address writable on every
/// pool.
pub fn swap_v2(a: &Accounts, amounts: Amounts, a_to_b: bool) -> Instruction {
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            readonly(&a.token_program_a),
            readonly(&a.token_program_b),
            readonly(&MEMO_PROGRAM),
            AccountMeta::new_readonly(a.trader, true),
            writable(&a.pool),
            readonly(&a.mint_a),
            readonly(&a.mint_b),
            writable(&a.owner_account_a),
            writable(&a.vault_a),
            writable(&a.owner_account_b),
            writable(&a.vault_b),
            writable(&a.arrays[0]),
            writable(&a.arrays[1]),
            writable(&a.arrays[2]),
            writable(&a.oracle),
        ],
        data: amounts.data(Form::SwapV2, a_to_b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};

    const fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    fn accounts(oracle_written: bool) -> Accounts {
        Accounts {
            trader: key(1),
            pool: key(2),
            token_program_a: TOKEN_PROGRAM,
            token_program_b: TOKEN_2022_PROGRAM,
            mint_a: key(3),
            mint_b: key(4),
            owner_account_a: key(5),
            vault_a: key(6),
            owner_account_b: key(7),
            vault_b: key(8),
            arrays: [key(20), key(21), key(22)],
            oracle: key(9),
            oracle_written,
        }
    }

    /// The bytes of each form in each mode and each direction: the amount
    /// the swap pins, its limit, no price limit, the byte that says which
    /// is pinned, the byte that says which token goes in, and for
    /// `swap_v2` the byte that says nothing follows.
    #[test]
    fn the_data_is_the_two_amounts_the_mode_and_the_direction() {
        for (form, discriminator, len) in [
            (Form::Swap, instruction::SWAP, 42),
            (Form::SwapV2, instruction::SWAP_V2, 43),
        ] {
            for a_to_b in [true, false] {
                let exact_in = Amounts::ExactIn {
                    amount_in: 0x0102,
                    min_out: 0x0304,
                }
                .data(form, a_to_b);
                let exact_out = Amounts::ExactOut {
                    amount_out: 0x0102,
                    max_in: 0x0304,
                }
                .data(form, a_to_b);
                for (data, mode) in [(&exact_in, 1u8), (&exact_out, 0)] {
                    assert_eq!(data.len(), len);
                    assert_eq!(data[..8], discriminator);
                    let first = usize::from(FIRST_AMOUNT_AT);
                    let second = usize::from(SECOND_AMOUNT_AT);
                    assert_eq!(data[first..first + 8], 0x0102u64.to_le_bytes());
                    assert_eq!(data[second..second + 8], 0x0304u64.to_le_bytes());
                    assert_eq!(data[24..40], [0u8; 16]);
                    assert_eq!(data[usize::from(MODE_AT)], mode);
                    assert_eq!(data[DIRECTION_AT], u8::from(a_to_b));
                    assert_eq!(data[42..], [0u8][..len - 42]);
                }
            }
        }
        assert_eq!((DATA_LEN, DATA_LEN_V2, MODE_EXACT_IN), (42, 43, 1));
        assert_eq!((FIRST_AMOUNT_AT, SECOND_AMOUNT_AT, MODE_AT), (8, 16, 40));
    }

    fn metas(ix: &Instruction) -> Vec<(Address, bool, bool)> {
        ix.accounts
            .iter()
            .map(|m| (m.pubkey, m.is_signer, m.is_writable))
            .collect()
    }

    /// `swap`'s eleven accounts in the program's order: the trader is the
    /// only signer and is not written, and the oracle is written only on
    /// a pool with an adaptive fee.
    #[test]
    fn a_swap_names_its_accounts_in_order() {
        let (r, w, s) = ((false, false), (false, true), (true, false));
        for oracle_written in [false, true] {
            let a = accounts(oracle_written);
            let ix = swap(
                &a,
                Amounts::ExactIn {
                    amount_in: 1,
                    min_out: 1,
                },
                true,
            );
            assert_eq!(ix.program_id, PROGRAM);
            let expected: Vec<(Address, bool, bool)> = [
                (TOKEN_PROGRAM, r),
                (a.trader, s),
                (a.pool, w),
                (a.owner_account_a, w),
                (a.vault_a, w),
                (a.owner_account_b, w),
                (a.vault_b, w),
                (key(20), w),
                (key(21), w),
                (key(22), w),
                (a.oracle, if oracle_written { w } else { r }),
            ]
            .into_iter()
            .map(|(key, (signer, writable))| (key, signer, writable))
            .collect();
            assert_eq!(metas(&ix), expected);
        }
    }

    /// `swap_v2`'s fifteen accounts in the program's order: the two token
    /// programs each on its side, the memo program, the mints read, and
    /// the oracle written whatever the pool.
    #[test]
    fn a_swap_v2_names_its_accounts_in_order() {
        let (r, w, s) = ((false, false), (false, true), (true, false));
        for oracle_written in [false, true] {
            let a = accounts(oracle_written);
            let ix = swap_v2(
                &a,
                Amounts::ExactOut {
                    amount_out: 1,
                    max_in: 1,
                },
                false,
            );
            assert_eq!(ix.program_id, PROGRAM);
            let expected: Vec<(Address, bool, bool)> = [
                (TOKEN_PROGRAM, r),
                (TOKEN_2022_PROGRAM, r),
                (MEMO_PROGRAM, r),
                (a.trader, s),
                (a.pool, w),
                (a.mint_a, r),
                (a.mint_b, r),
                (a.owner_account_a, w),
                (a.vault_a, w),
                (a.owner_account_b, w),
                (a.vault_b, w),
                (key(20), w),
                (key(21), w),
                (key(22), w),
                (a.oracle, w),
            ]
            .into_iter()
            .map(|(key, (signer, writable))| (key, signer, writable))
            .collect();
            assert_eq!(metas(&ix), expected);
        }
    }
}
