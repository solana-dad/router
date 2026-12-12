//! **A swap on a curve, as the program's instructions.**
//!
//! The program has two for a curve whose coin calls no program on
//! transfer, and they run the same swap:
//!
//! - `swap2` takes two amounts and a mode. With the input pinned
//!   (mode 0) the first amount is what the trader gives and the second
//!   the least it accepts. In a partial fill (mode 1) the first is the
//!   most the trader gives, of which the curve takes what it can, and the
//!   second the least it accepts for what was taken. With the output
//!   pinned (mode 2) the first is what the trader receives and the second
//!   the most it gives;
//! - `swap` takes an input and the least it accepts: `swap2` in mode 0.
//!
//! The fifteen accounts are the same for both and either way, the
//! vaults, the mints and the token programs in the curve's own order,
//! the coin first: the direction is which of the trader's token accounts
//! is named as the input. Inside the rate limiter's window the program
//! takes a buy only with the instructions sysvar named after them, where
//! it looks for another swap of the curve in the transaction.

use dad_token::address::INSTRUCTIONS_SYSVAR;
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, EVENT_AUTHORITY, POOL_AUTHORITY, PROGRAM};

/// The length of `swap2`'s data, and of `swap`'s.
pub const DATA_LEN: usize = 25;
pub const SWAP_DATA_LEN: usize = 24;
/// Where the first amount sits in the data of either: after the
/// discriminator.
pub const FIRST_AMOUNT_AT: u16 = 8;
/// Where the second amount sits.
pub const SECOND_AMOUNT_AT: u16 = 16;
/// Where `swap2`'s mode sits, and its three values.
pub const MODE_AT: u8 = 24;
pub const MODE_EXACT_IN: u8 = 0;
pub const MODE_PARTIAL_FILL: u8 = 1;
pub const MODE_EXACT_OUT: u8 = 2;

/// The two amounts of a swap, as the program reads them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Amounts {
    /// Give exactly `amount_in`; receive at least `min_out`.
    ExactIn { amount_in: u64, min_out: u64 },
    /// Give `amount_in` at most, as much of it as the curve takes; receive
    /// at least `min_out` for what it took.
    PartialFill { amount_in: u64, min_out: u64 },
    /// Receive exactly `amount_out`; give at most `max_in`.
    ExactOut { amount_out: u64, max_in: u64 },
}

/// The accounts of a swap that are not the program's own, each already
/// resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub config: Address,
    pub pool: Address,
    /// The trader: the only signer.
    pub trader: Address,
    /// The token account the swap takes from, and the one it pays into.
    pub input_token_account: Address,
    pub output_token_account: Address,
    /// The curve's side: the coin, then the quote.
    pub base_vault: Address,
    pub quote_vault: Address,
    pub base_mint: Address,
    pub quote_mint: Address,
    pub base_token_program: Address,
    pub quote_token_program: Address,
    /// The token account a referral is paid into, of the token the fee
    /// is taken in; `None` for a swap that names none.
    pub referral_token_account: Option<Address>,
    /// Whether the instructions sysvar is named after the program's own
    /// accounts: what a buy inside the rate limiter's window needs.
    pub instructions_sysvar: bool,
}

fn metas(a: &Accounts) -> Vec<AccountMeta> {
    let readonly = |key: &Address| AccountMeta::new_readonly(*key, false);
    let writable = |key: &Address| AccountMeta::new(*key, false);
    let mut metas = Vec::with_capacity(16);
    metas.extend([
        readonly(&POOL_AUTHORITY),
        readonly(&a.config),
        writable(&a.pool),
        writable(&a.input_token_account),
        writable(&a.output_token_account),
        writable(&a.base_vault),
        writable(&a.quote_vault),
        readonly(&a.base_mint),
        readonly(&a.quote_mint),
        AccountMeta::new_readonly(a.trader, true),
        readonly(&a.base_token_program),
        readonly(&a.quote_token_program),
        // No referral: the program's own address stands for none.
        match &a.referral_token_account {
            Some(account) => writable(account),
            None => readonly(&PROGRAM),
        },
        readonly(&EVENT_AUTHORITY),
        readonly(&PROGRAM),
    ]);
    if a.instructions_sysvar {
        metas.push(readonly(&INSTRUCTIONS_SYSVAR));
    }
    metas
}

/// `swap2` on a curve.
pub fn swap2(a: &Accounts, amounts: Amounts) -> Instruction {
    let (first, second, mode) = match amounts {
        Amounts::ExactIn { amount_in, min_out } => (amount_in, min_out, MODE_EXACT_IN),
        Amounts::PartialFill { amount_in, min_out } => (amount_in, min_out, MODE_PARTIAL_FILL),
        Amounts::ExactOut { amount_out, max_in } => (amount_out, max_in, MODE_EXACT_OUT),
    };
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(&instruction::SWAP2);
    data.extend_from_slice(&first.to_le_bytes());
    data.extend_from_slice(&second.to_le_bytes());
    data.push(mode);
    Instruction {
        program_id: PROGRAM,
        accounts: metas(a),
        data,
    }
}

/// `swap` on a curve: give exactly `amount_in`, receive at least
/// `min_out`.
pub fn swap(a: &Accounts, amount_in: u64, min_out: u64) -> Instruction {
    let mut data = Vec::with_capacity(SWAP_DATA_LEN);
    data.extend_from_slice(&instruction::SWAP);
    data.extend_from_slice(&amount_in.to_le_bytes());
    data.extend_from_slice(&min_out.to_le_bytes());
    Instruction {
        program_id: PROGRAM,
        accounts: metas(a),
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
            config: key(1),
            pool: key(2),
            trader: key(3),
            input_token_account: key(4),
            output_token_account: key(5),
            base_vault: key(6),
            quote_vault: key(7),
            base_mint: key(8),
            quote_mint: key(9),
            base_token_program: key(10),
            quote_token_program: key(11),
            referral_token_account: None,
            instructions_sysvar: false,
        }
    }

    fn named(ix: &Instruction) -> Vec<(Address, bool, bool)> {
        ix.accounts
            .iter()
            .map(|m| (m.pubkey, m.is_signer, m.is_writable))
            .collect()
    }

    /// The fifteen accounts in the program's order, with the trader the
    /// only signer and nothing writable but the curve, the trader's two
    /// token accounts and the two vaults.
    #[test]
    fn a_swap_names_fifteen_accounts_in_the_programs_order() {
        let fifteen = [
            (POOL_AUTHORITY, false, false),
            (key(1), false, false),
            (key(2), false, true),
            (key(4), false, true),
            (key(5), false, true),
            (key(6), false, true),
            (key(7), false, true),
            (key(8), false, false),
            (key(9), false, false),
            (key(3), true, false),
            (key(10), false, false),
            (key(11), false, false),
            (PROGRAM, false, false),
            (EVENT_AUTHORITY, false, false),
            (PROGRAM, false, false),
        ];
        let second = swap2(
            &accounts(),
            Amounts::ExactIn {
                amount_in: 1,
                min_out: 2,
            },
        );
        assert_eq!(second.program_id, PROGRAM);
        assert_eq!(named(&second), fifteen);
        let first = swap(&accounts(), 1, 2);
        assert_eq!(first.program_id, PROGRAM);
        assert_eq!(named(&first), fifteen);
    }

    /// A referral's token account takes the place of the program's
    /// address, writable; the instructions sysvar comes after the
    /// fifteen, read-only; and neither moves any other account.
    #[test]
    fn a_referral_and_the_sysvar_are_named_where_the_program_reads_them() {
        let plain = named(&swap2(
            &accounts(),
            Amounts::ExactOut {
                amount_out: 1,
                max_in: 2,
            },
        ));
        let with = Accounts {
            referral_token_account: Some(key(12)),
            instructions_sysvar: true,
            ..accounts()
        };
        for ix in [
            swap2(
                &with,
                Amounts::ExactOut {
                    amount_out: 1,
                    max_in: 2,
                },
            ),
            swap(&with, 1, 2),
        ] {
            let got = named(&ix);
            assert_eq!(got.len(), 16);
            assert_eq!(got[12], (key(12), false, true));
            assert_eq!(got[15], (INSTRUCTIONS_SYSVAR, false, false));
            for at in (0..15).filter(|at| *at != 12) {
                assert_eq!(got[at], plain[at], "account {at}");
            }
        }
        // Each alone.
        let referred = named(&swap2(
            &Accounts {
                referral_token_account: Some(key(12)),
                ..accounts()
            },
            Amounts::ExactOut {
                amount_out: 1,
                max_in: 2,
            },
        ));
        assert_eq!(referred.len(), 15);
        assert_eq!(referred[12], (key(12), false, true));
        let watched = named(&swap2(
            &Accounts {
                instructions_sysvar: true,
                ..accounts()
            },
            Amounts::ExactOut {
                amount_out: 1,
                max_in: 2,
            },
        ));
        assert_eq!(watched.len(), 16);
        assert_eq!(watched[12], (PROGRAM, false, false));
    }

    /// The data of `swap2`: the discriminator, the two amounts where the
    /// constants say, and the mode last.
    #[test]
    fn the_data_of_swap2_is_two_amounts_and_a_mode() {
        let (first, second) = (0x0102_0304_0506_0708u64, 0x1112_1314_1516_1718u64);
        for (amounts, mode) in [
            (
                Amounts::ExactIn {
                    amount_in: first,
                    min_out: second,
                },
                MODE_EXACT_IN,
            ),
            (
                Amounts::PartialFill {
                    amount_in: first,
                    min_out: second,
                },
                MODE_PARTIAL_FILL,
            ),
            (
                Amounts::ExactOut {
                    amount_out: first,
                    max_in: second,
                },
                MODE_EXACT_OUT,
            ),
        ] {
            let data = swap2(&accounts(), amounts).data;
            assert_eq!(data.len(), DATA_LEN);
            assert_eq!(data[..8], instruction::SWAP2);
            let (a, b, last) = (
                usize::from(FIRST_AMOUNT_AT),
                usize::from(SECOND_AMOUNT_AT),
                usize::from(MODE_AT),
            );
            assert_eq!(data[a..b], first.to_le_bytes());
            assert_eq!(data[b..last], second.to_le_bytes());
            assert_eq!(data[last], mode);
        }
        assert_eq!(
            (MODE_EXACT_IN, MODE_PARTIAL_FILL, MODE_EXACT_OUT),
            (0, 1, 2)
        );
        assert_eq!((FIRST_AMOUNT_AT, SECOND_AMOUNT_AT, MODE_AT), (8, 16, 24));
    }

    /// The data of `swap`: its own discriminator and the two amounts, and
    /// no mode.
    #[test]
    fn the_data_of_swap_is_two_amounts() {
        let data = swap(&accounts(), 0x0102_0304_0506_0708, 0x1112_1314_1516_1718).data;
        assert_eq!(data.len(), SWAP_DATA_LEN);
        assert_eq!(data[..8], instruction::SWAP);
        assert_eq!(data[8..16], 0x0102_0304_0506_0708u64.to_le_bytes());
        assert_eq!(data[16..24], 0x1112_1314_1516_1718u64.to_le_bytes());
        assert_ne!(instruction::SWAP, instruction::SWAP2);
    }
}
