//! **The instruction**: `swap`, an exact input and the least output
//! accepted, either way.
//!
//! ```text
//! amount_in: u64 @8, min_amount_out: u64 @16
//! ```
//!
//! Its accounts, in the program's order: the config, the curve, the vaults'
//! authority, the token account the input is taken from, whose mint says
//! the way, the one the output is paid into, the coin's mint, the
//! wrapped-SOL mint, the curve's two vaults, the trader (who signs), the two
//! token programs, a wrapped-SOL account paid three tenths of the program's
//! fee, the event authority and the program. The leg names no account for
//! that share (the program itself in its place), and the program keeps it.

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, AUTHORITY, CONFIG, EVENT_AUTHORITY, PROGRAM};

/// The length of the data: the name and two amounts.
pub const DATA_LEN: usize = 24;
/// Where the input sits in the data: what a route's step patches.
pub const AMOUNT_IN_AT: u16 = 8;
/// Where the least output accepted sits: a real minimum, zero included.
pub const MIN_OUT_AT: u16 = 16;

/// The accounts of a trade, each already resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub curve: Address,
    pub source: Address,
    pub destination: Address,
    pub mint: Address,
    pub base_vault: Address,
    pub quote_vault: Address,
    pub trader: Address,
}

/// The trade: give `amount_in` of the source's mint (less where it fills
/// the curve), receive `min_out` at least.
pub fn swap(a: &Accounts, amount_in: u64, min_out: u64) -> Instruction {
    let readonly = |key: &Address| AccountMeta::new_readonly(*key, false);
    let writable = |key: &Address| AccountMeta::new(*key, false);
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(&instruction::SWAP);
    data.extend_from_slice(&amount_in.to_le_bytes());
    data.extend_from_slice(&min_out.to_le_bytes());
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            readonly(&CONFIG),
            writable(&a.curve),
            readonly(&AUTHORITY),
            writable(&a.source),
            writable(&a.destination),
            readonly(&a.mint),
            readonly(&WRAPPED_SOL_MINT),
            writable(&a.base_vault),
            writable(&a.quote_vault),
            AccountMeta::new_readonly(a.trader, true),
            readonly(&TOKEN_2022_PROGRAM),
            readonly(&TOKEN_PROGRAM),
            readonly(&PROGRAM),
            readonly(&EVENT_AUTHORITY),
            readonly(&PROGRAM),
        ],
        data,
    }
}
