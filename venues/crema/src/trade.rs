//! **A swap on a pool, as the program's instruction.**
//!
//! The program's one `swap` pins either side:
//!
//! ```text
//! discriminator 8 | a_to_b u8 | by_amount_in u8 | amount u64 | amount_limit u64 | sqrt_price_limit u128
//! ```
//!
//! With `by_amount_in` 1 the amount is the input and the limit the least
//! output; with 0 the amount is the output and the limit the most input.
//! After its eleven accounts a swap names the tick arrays it may come to.

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, PROGRAM};

/// The length of the instruction's data.
pub const DATA_LEN: usize = 42;
/// Where the direction sits: 1 where token A goes in.
pub const A_TO_B_AT: u16 = 8;
/// Where the side pinned sits.
pub const MODE_AT: u8 = 9;
/// Where the amount sits: the input with `by_amount_in` 1.
pub const AMOUNT_AT: u16 = 10;
/// Where the other side's limit sits: the least output with `by_amount_in`
/// 1.
pub const LIMIT_AT: u16 = 18;
/// Where the price limit sits.
pub const SQRT_PRICE_LIMIT_AT: u16 = 26;
/// The places of the trader's token accounts of A and of B among the
/// instruction's accounts.
pub const USER_A_AT: usize = 4;
pub const USER_B_AT: usize = 5;
/// `by_amount_in` with the input pinned.
pub const MODE_EXACT_IN: u8 = 1;
/// `by_amount_in` with the output pinned.
pub const MODE_EXACT_OUT: u8 = 0;

/// The accounts of a swap, each already resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accounts<'a> {
    pub config: Address,
    pub pool: Address,
    pub mint_a: Address,
    pub mint_b: Address,
    /// The trader's token accounts of A and of B: one gives, the other
    /// receives.
    pub user_a: Address,
    pub user_b: Address,
    pub vault_a: Address,
    pub vault_b: Address,
    pub map: Address,
    /// The trader: the only signer.
    pub trader: Address,
    /// The tick arrays, in the swap's order.
    pub arrays: &'a [Address],
}

/// What a swap asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Args {
    /// The input where `exact_in`, the output otherwise.
    pub amount: u64,
    /// The least output where `exact_in`, the most input otherwise.
    pub limit: u64,
    pub sqrt_price_limit: u128,
    /// `true` where token A goes in.
    pub a_to_b: bool,
    pub exact_in: bool,
}

/// **The swap**: eleven accounts, then the tick arrays.
pub fn swap(a: &Accounts<'_>, args: &Args) -> Instruction {
    let readonly = |key: &Address| AccountMeta::new_readonly(*key, false);
    let writable = |key: &Address| AccountMeta::new(*key, false);
    let mut accounts = Vec::with_capacity(11 + a.arrays.len());
    accounts.extend([
        readonly(&a.config),
        writable(&a.pool),
        readonly(&a.mint_a),
        readonly(&a.mint_b),
        writable(&a.user_a),
        writable(&a.user_b),
        writable(&a.vault_a),
        writable(&a.vault_b),
        writable(&a.map),
        AccountMeta::new_readonly(a.trader, true),
        readonly(&TOKEN_PROGRAM),
    ]);
    accounts.extend(a.arrays.iter().map(writable));
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(&instruction::SWAP);
    data.push(u8::from(args.a_to_b));
    data.push(if args.exact_in {
        MODE_EXACT_IN
    } else {
        MODE_EXACT_OUT
    });
    data.extend_from_slice(&args.amount.to_le_bytes());
    data.extend_from_slice(&args.limit.to_le_bytes());
    data.extend_from_slice(&args.sqrt_price_limit.to_le_bytes());
    Instruction {
        program_id: PROGRAM,
        accounts,
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The data is the discriminator, the direction, the side pinned, the
    /// two amounts and the price limit, at the offsets the floor rule
    /// reads; the arrays follow the program's own accounts.
    #[test]
    fn the_instruction_holds_what_the_program_reads() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let ix = swap(
            &Accounts {
                config: key(1),
                pool: key(2),
                mint_a: key(3),
                mint_b: key(4),
                user_a: key(5),
                user_b: key(6),
                vault_a: key(7),
                vault_b: key(8),
                map: key(9),
                trader: key(10),
                arrays: &[key(11), key(12)],
            },
            &Args {
                amount: 7,
                limit: 9,
                sqrt_price_limit: 11,
                a_to_b: true,
                exact_in: true,
            },
        );
        assert_eq!(ix.data.len(), DATA_LEN);
        assert_eq!(ix.data[..8], instruction::SWAP);
        assert_eq!(ix.data[usize::from(A_TO_B_AT)], 1);
        assert_eq!(ix.data[usize::from(MODE_AT)], MODE_EXACT_IN);
        assert_eq!(ix.data[usize::from(AMOUNT_AT)], 7);
        assert_eq!(ix.data[usize::from(LIMIT_AT)], 9);
        assert_eq!(ix.data[usize::from(SQRT_PRICE_LIMIT_AT)], 11);
        assert_eq!(ix.accounts.len(), 13);
        assert!(ix.accounts[9].is_signer && !ix.accounts[9].is_writable);
        assert_eq!(ix.accounts[12].pubkey, key(12));
    }
}
