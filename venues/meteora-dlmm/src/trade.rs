//! **A swap on a pair, as the program's instruction.**
//!
//! The program has a swap that pins its input, `swap`, and one that pins
//! its output, `swap_exact_out`, each in two forms. The first names the
//! token program once for both sides and only takes mints under it; the
//! second, `swap2` and `swap_exact_out2`, names a token program for each
//! side and the memo program, and says in its data which of the accounts
//! after its own belong to a mint's transfer hook: none, here. Every
//! account after the program's own is a bin array, in the order the swap
//! goes to them.
//!
//! ```text
//! swap, swap2:                     discriminator 8 | amount_in u64 | min_amount_out u64
//! swap_exact_out, swap_exact_out2: discriminator 8 | max_in_amount u64 | out_amount u64
//! the second form, after both:     no remaining accounts of a hook, a u32 count of 0
//! ```
//!
//! Neither names a price limit: the program walks the arrays it is given
//! until the swap is done, and refuses it where they end first.

use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, EVENT_AUTHORITY, MEMO_PROGRAM, PROGRAM};

/// Which amount a swap pins, with its two amounts as the program reads
/// them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Amounts {
    /// Give exactly `amount_in`; receive at least `min_out`.
    ExactIn { amount_in: u64, min_out: u64 },
    /// Receive exactly `amount_out`; give at most `max_in`.
    ExactOut { amount_out: u64, max_in: u64 },
}

/// Which of the program's two forms a swap is sent as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// `swap` and `swap_exact_out`: both mints under the token program.
    One,
    /// `swap2` and `swap_exact_out2`: a token program for each side.
    Two,
}

/// The length of the first form's data.
pub const DATA_LEN: usize = 24;
/// The length of the second form's data: the count of a hook's accounts.
pub const DATA_LEN_2: usize = DATA_LEN + 4;
/// Where the first amount sits: after the discriminator.
pub const FIRST_AMOUNT_AT: u16 = 8;
/// Where the second amount sits: a minimum of the output when the input is
/// pinned.
pub const SECOND_AMOUNT_AT: u16 = 16;

impl Amounts {
    /// The bytes of the instruction.
    pub fn data(self, form: Form) -> Vec<u8> {
        let (discriminator, first, second) = match (self, form) {
            (Amounts::ExactIn { amount_in, min_out }, Form::One) => {
                (instruction::SWAP, amount_in, min_out)
            }
            (Amounts::ExactIn { amount_in, min_out }, Form::Two) => {
                (instruction::SWAP2, amount_in, min_out)
            }
            (Amounts::ExactOut { amount_out, max_in }, Form::One) => {
                (instruction::SWAP_EXACT_OUT, max_in, amount_out)
            }
            (Amounts::ExactOut { amount_out, max_in }, Form::Two) => {
                (instruction::SWAP_EXACT_OUT2, max_in, amount_out)
            }
        };
        let mut data = Vec::with_capacity(DATA_LEN_2);
        data.extend_from_slice(&discriminator);
        data.extend_from_slice(&first.to_le_bytes());
        data.extend_from_slice(&second.to_le_bytes());
        if form == Form::Two {
            data.extend_from_slice(&0u32.to_le_bytes());
        }
        data
    }
}

/// The accounts of a swap, each already resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accounts<'a> {
    /// The trader: the only signer.
    pub trader: Address,
    pub pair: Address,
    /// The pair's bitmap extension, where the chain has one; the program's
    /// own address for none.
    pub extension: Option<Address>,
    pub reserve_x: Address,
    pub reserve_y: Address,
    /// The trader's token account the swap takes from, and the one it pays
    /// into.
    pub user_in: Address,
    pub user_out: Address,
    pub mint_x: Address,
    pub mint_y: Address,
    pub oracle: Address,
    pub token_program_x: Address,
    pub token_program_y: Address,
    /// The bin arrays the swap may go to, in its order.
    pub arrays: &'a [Address],
}

fn readonly(key: &Address) -> AccountMeta {
    AccountMeta::new_readonly(*key, false)
}

fn writable(key: &Address) -> AccountMeta {
    AccountMeta::new(*key, false)
}

/// **A swap of either form**: fifteen accounts in the first form, sixteen
/// in the second, and the arrays. The trader signs and is not written; the
/// pair, the extension where there is one, the two reserves, the trader's
/// two accounts, the oracle and the arrays are written. A host's account
/// of the fee is not named: the program's address stands for none, as for
/// a pair without an extension.
pub fn swap(a: &Accounts<'_>, amounts: Amounts, form: Form) -> Instruction {
    let mut accounts = Vec::with_capacity(16 + a.arrays.len());
    accounts.push(writable(&a.pair));
    accounts.push(match &a.extension {
        Some(extension) => writable(extension),
        None => readonly(&PROGRAM),
    });
    accounts.extend([
        writable(&a.reserve_x),
        writable(&a.reserve_y),
        writable(&a.user_in),
        writable(&a.user_out),
        readonly(&a.mint_x),
        readonly(&a.mint_y),
        writable(&a.oracle),
        readonly(&PROGRAM),
        AccountMeta::new_readonly(a.trader, true),
        readonly(&a.token_program_x),
        readonly(&a.token_program_y),
    ]);
    if form == Form::Two {
        accounts.push(readonly(&MEMO_PROGRAM));
    }
    accounts.extend([readonly(&EVENT_AUTHORITY), readonly(&PROGRAM)]);
    accounts.extend(a.arrays.iter().map(writable));
    Instruction {
        program_id: PROGRAM,
        accounts,
        data: amounts.data(form),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};

    const fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    fn accounts(arrays: &[Address], extension: Option<Address>) -> Accounts<'_> {
        Accounts {
            trader: key(1),
            pair: key(2),
            extension,
            reserve_x: key(3),
            reserve_y: key(4),
            user_in: key(5),
            user_out: key(6),
            mint_x: key(7),
            mint_y: key(8),
            oracle: key(9),
            token_program_x: TOKEN_PROGRAM,
            token_program_y: TOKEN_2022_PROGRAM,
            arrays,
        }
    }

    /// The data: the discriminator of the form and the mode, the two
    /// amounts in the order the program reads them, and the empty count of
    /// a hook's accounts in the second form.
    #[test]
    fn the_data_is_the_programs() {
        let exact_in = Amounts::ExactIn {
            amount_in: 7,
            min_out: 9,
        };
        let exact_out = Amounts::ExactOut {
            amount_out: 9,
            max_in: 7,
        };
        for (amounts, form, discriminator) in [
            (exact_in, Form::One, instruction::SWAP),
            (exact_in, Form::Two, instruction::SWAP2),
            (exact_out, Form::One, instruction::SWAP_EXACT_OUT),
            (exact_out, Form::Two, instruction::SWAP_EXACT_OUT2),
        ] {
            let data = amounts.data(form);
            assert_eq!(
                data.len(),
                if form == Form::One {
                    DATA_LEN
                } else {
                    DATA_LEN_2
                }
            );
            assert_eq!(data[..8], discriminator);
            let at = |at: u16| {
                u64::from_le_bytes(data[at as usize..at as usize + 8].try_into().unwrap())
            };
            assert_eq!((at(FIRST_AMOUNT_AT), at(SECOND_AMOUNT_AT)), (7, 9));
            if form == Form::Two {
                assert_eq!(data[24..], [0, 0, 0, 0]);
            }
        }
    }

    /// The accounts, in the program's order, with the flags a swap needs.
    #[test]
    fn the_accounts_are_in_the_programs_order() {
        let arrays = [key(20), key(21)];
        let ix = swap(
            &accounts(&arrays, Some(key(10))),
            Amounts::ExactIn {
                amount_in: 1,
                min_out: 0,
            },
            Form::Two,
        );
        assert_eq!(ix.program_id, PROGRAM);
        let keys: Vec<Address> = ix.accounts.iter().map(|m| m.pubkey).collect();
        assert_eq!(
            keys,
            [
                key(2),
                key(10),
                key(3),
                key(4),
                key(5),
                key(6),
                key(7),
                key(8),
                key(9),
                PROGRAM,
                key(1),
                TOKEN_PROGRAM,
                TOKEN_2022_PROGRAM,
                MEMO_PROGRAM,
                EVENT_AUTHORITY,
                PROGRAM,
                key(20),
                key(21),
            ]
        );
        let writable: Vec<bool> = ix.accounts.iter().map(|m| m.is_writable).collect();
        assert_eq!(
            writable,
            [
                true, true, true, true, true, true, false, false, true, false, false, false, false,
                false, false, false, true, true
            ]
        );
        let signers: Vec<Address> = ix
            .accounts
            .iter()
            .filter(|m| m.is_signer)
            .map(|m| m.pubkey)
            .collect();
        assert_eq!(signers, [key(1)]);
        // Without an extension the program's address stands for it, read
        // only; the first form names no memo program.
        let ix = swap(
            &accounts(&arrays, None),
            Amounts::ExactIn {
                amount_in: 1,
                min_out: 0,
            },
            Form::One,
        );
        assert_eq!(ix.accounts.len(), 17);
        assert_eq!(
            (ix.accounts[1].pubkey, ix.accounts[1].is_writable),
            (PROGRAM, false)
        );
        assert!(ix.accounts.iter().all(|m| m.pubkey != MEMO_PROGRAM));
        assert_eq!(ix.accounts[13].pubkey, EVENT_AUTHORITY);
    }
}
