//! **A swap on a pool, as the program's instruction.**
//!
//! `Swap` (tag 0) takes a side and a swap type, borsh-encoded: the side a
//! byte (buy the base 0, sell it 1), the type a byte (an exact input 0,
//! an exact output 1) and its two amounts, the pinned one first and its
//! limit second. Its accounts, in the program's order (`PlasmaInstruction`
//! in `sdk/rust/src/instructions.rs`): the program, the log authority, the
//! pool, the trader who signs, the trader's base and quote token accounts,
//! the pool's two vaults and the token program. The program checks both of
//! the trader's accounts to be the trader's own, of the pool's mints, under
//! the token program.

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, LOG_AUTHORITY, PROGRAM};

/// The length of the instruction's data: the tag, the side, the type and
/// two amounts.
pub const DATA_LEN: usize = 19;
/// Where the side sits.
pub const SIDE_AT: usize = 1;
/// Where the swap type sits: what a floor rule reads as the mode.
pub const MODE_AT: u8 = 2;
/// The type that pins the input.
pub const EXACT_IN: u8 = 0;
/// The type that pins the output.
pub const EXACT_OUT: u8 = 1;
/// Where the pinned amount sits: with the input pinned, what a route's
/// step patches.
pub const AMOUNT_AT: u16 = 3;
/// Where its limit sits: with the input pinned, a real minimum.
pub const LIMIT_AT: u16 = 11;

/// The side of a swap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// The quote in, the base out.
    Buy = 0,
    /// The base in, the quote out.
    Sell = 1,
}

/// The accounts of a swap, each already resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub pool: Address,
    pub trader: Address,
    /// The trader's token accounts of the pool's base and quote.
    pub base_account: Address,
    pub quote_account: Address,
    /// The pool's two vaults, as its account names them.
    pub base_vault: Address,
    pub quote_vault: Address,
}

/// **The swap**: on `side`, pin `amount` (of the input where `exact_in`,
/// of the output otherwise) with `limit` the least output or the most
/// input.
pub fn swap(a: &Accounts, side: Side, exact_in: bool, amount: u64, limit: u64) -> Instruction {
    let readonly = |key: &Address| AccountMeta::new_readonly(*key, false);
    let writable = |key: &Address| AccountMeta::new(*key, false);
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(&instruction::SWAP);
    data.push(side as u8);
    data.push(if exact_in { EXACT_IN } else { EXACT_OUT });
    data.extend_from_slice(&amount.to_le_bytes());
    data.extend_from_slice(&limit.to_le_bytes());
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            readonly(&PROGRAM),
            readonly(&LOG_AUTHORITY),
            writable(&a.pool),
            AccountMeta::new_readonly(a.trader, true),
            writable(&a.base_account),
            writable(&a.quote_account),
            writable(&a.base_vault),
            writable(&a.quote_vault),
            readonly(&TOKEN_PROGRAM),
        ],
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The data: the tag, the side, the type, then the two amounts where
    /// the constants say.
    #[test]
    fn the_data_is_a_tag_a_side_a_type_and_two_amounts() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let accounts = Accounts {
            pool: key(1),
            trader: key(2),
            base_account: key(3),
            quote_account: key(4),
            base_vault: key(5),
            quote_vault: key(6),
        };
        let ix = swap(
            &accounts,
            Side::Sell,
            false,
            0x0102_0304_0506_0708,
            0x1112_1314_1516_1718,
        );
        let data = ix.data;
        assert_eq!(data.len(), DATA_LEN);
        assert_eq!(data[0], instruction::SWAP[0]);
        assert_eq!(data[SIDE_AT], 1);
        assert_eq!(data[usize::from(MODE_AT)], EXACT_OUT);
        let (amount, limit) = (usize::from(AMOUNT_AT), usize::from(LIMIT_AT));
        assert_eq!(
            data[amount..amount + 8],
            0x0102_0304_0506_0708u64.to_le_bytes()
        );
        assert_eq!(
            data[limit..limit + 8],
            0x1112_1314_1516_1718u64.to_le_bytes()
        );
        assert_eq!(ix.accounts.len(), 9);
        assert!(ix.accounts[3].is_signer && !ix.accounts[3].is_writable);
        assert!(ix.accounts[2].is_writable && !ix.accounts[0].is_writable);
    }
}
