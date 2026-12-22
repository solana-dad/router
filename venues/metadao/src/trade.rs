//! **The instruction**: `spot_swap`, an exact input and the least the
//! trader accepts, one instruction for both ways.
//!
//! ```text
//! amount_in: u64 @8, way: u8 @16 (0 buys the base, 1 sells it),
//! minimum_out: u64 @17
//! ```
//!
//! The accounts, the same for both ways, in the program's order: the DAO,
//! the trader's base and quote accounts, the pool's, the trader, who signs,
//! the token program, and the two the program logs its event through.

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, EVENT_AUTHORITY, PROGRAM};

/// The length of the data: the name, two amounts and the way between them.
pub const DATA_LEN: usize = 25;
/// Where the input sits in the data: what a route's step patches.
pub const AMOUNT_IN_AT: u16 = 8;
/// Where the way sits.
pub const WAY_AT: usize = 16;
/// Where the minimum sits: a real minimum, zero included.
pub const MIN_OUT_AT: u16 = 17;

/// The way's byte of a swap that buys the base, and of one that sells it.
pub const BUYS: u8 = 0;
pub const SELLS: u8 = 1;

/// The accounts of a swap, each already resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub dao: Address,
    pub own_base: Address,
    pub own_quote: Address,
    pub base_vault: Address,
    pub quote_vault: Address,
    pub trader: Address,
}

/// `amount_in` swapped for at least `min_out`: of the quote for the base
/// where `buy`, of the base for the quote otherwise.
pub fn swap(a: &Accounts, buy: bool, amount_in: u64, min_out: u64) -> Instruction {
    let readonly = |key: &Address| AccountMeta::new_readonly(*key, false);
    let writable = |key: &Address| AccountMeta::new(*key, false);
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(&instruction::SPOT_SWAP);
    data.extend_from_slice(&amount_in.to_le_bytes());
    data.push(if buy { BUYS } else { SELLS });
    data.extend_from_slice(&min_out.to_le_bytes());
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            writable(&a.dao),
            writable(&a.own_base),
            writable(&a.own_quote),
            writable(&a.base_vault),
            writable(&a.quote_vault),
            AccountMeta::new_readonly(a.trader, true),
            readonly(&TOKEN_PROGRAM),
            readonly(&EVENT_AUTHORITY),
            readonly(&PROGRAM),
        ],
        data,
    }
}
