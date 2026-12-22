//! **The instruction**: `swap`, an exact input and the least output
//! accepted, either way.
//!
//! ```text
//! amount_in: u64 @8, min_amount_out: u64 @16, quote_to_base: bool @24
//! ```
//!
//! Its accounts, in the program's order: the curve, its token vault, its SOL
//! vault, the token account the input is taken from, the one the output is
//! paid into, the wallet that may move the input (who signs), the coin's
//! mint, the wrapped-SOL mint, Token-2022 and the token program. The program
//! has `buy` and `sell` besides, which price alike and pay the signer's own
//! accounts alone.

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, PROGRAM};

/// The length of the data: the name, two amounts and the way.
pub const DATA_LEN: usize = 25;
/// Where the input sits in the data: what a route's step patches.
pub const AMOUNT_IN_AT: u16 = 8;
/// Where the least output accepted sits: a real minimum, zero included.
pub const MIN_OUT_AT: u16 = 16;

/// The accounts of a trade, each already resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub curve: Address,
    pub token_vault: Address,
    pub sol_vault: Address,
    pub source: Address,
    pub destination: Address,
    pub trader: Address,
    pub mint: Address,
}

/// The trade: give exactly `amount_in`, SOL where `buy`, and receive
/// `min_out` at least.
pub fn swap(a: &Accounts, buy: bool, amount_in: u64, min_out: u64) -> Instruction {
    let readonly = |key: &Address| AccountMeta::new_readonly(*key, false);
    let writable = |key: &Address| AccountMeta::new(*key, false);
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(&instruction::SWAP);
    data.extend_from_slice(&amount_in.to_le_bytes());
    data.extend_from_slice(&min_out.to_le_bytes());
    data.push(u8::from(buy));
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            writable(&a.curve),
            writable(&a.token_vault),
            writable(&a.sol_vault),
            writable(&a.source),
            writable(&a.destination),
            AccountMeta::new_readonly(a.trader, true),
            readonly(&a.mint),
            readonly(&WRAPPED_SOL_MINT),
            readonly(&TOKEN_2022_PROGRAM),
            readonly(&TOKEN_PROGRAM),
        ],
        data,
    }
}
