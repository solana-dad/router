//! **A swap on a pool, as the program's instruction.**
//!
//! ```text
//! swap_in:  discriminator 8 | zero_for_one u8 | amount_in u64  | amount_out_min u64
//! swap_out: discriminator 8 | zero_for_one u8 | amount_out u64 | amount_in_max u64
//! ```

use dad_token::address::ASSOCIATED_TOKEN_PROGRAM;
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, MARKET, MARKET_PROGRAM, ORACLE_PROGRAM, PROGRAM};

/// The length of either instruction's data.
pub const DATA_LEN: usize = 25;
/// Where the pinned amount sits, and where its limit does.
pub const AMOUNT_AT: u16 = 9;
pub const LIMIT_AT: u16 = 17;

/// What a swap names of one of the pool's tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub mint: Address,
    pub token_program: Address,
    /// The trader's account of it.
    pub user: Address,
    pub reserve: Address,
    pub rate_model: Address,
    pub vault: Address,
    pub supply_position: Address,
    pub borrow_position: Address,
}

/// **A swap that gives token 0 or token 1** and pays the trader: the
/// program's address stands for the recipient and its two accounts, which
/// are not named.
pub fn swap(
    pool: &Address,
    trader: &Address,
    [a, b]: &[Token; 2],
    zero_for_one: bool,
    exact_in: bool,
    amount: u64,
    limit: u64,
) -> Instruction {
    let readonly = |key: &Address| AccountMeta::new_readonly(*key, false);
    let writable = |key: &Address| AccountMeta::new(*key, false);
    let accounts = vec![
        AccountMeta::new(*trader, true),
        writable(pool),
        writable(&a.user),
        writable(&b.user),
        readonly(&PROGRAM),
        readonly(&PROGRAM),
        readonly(&PROGRAM),
        readonly(&a.mint),
        readonly(&b.mint),
        writable(&a.reserve),
        writable(&b.reserve),
        readonly(&a.rate_model),
        readonly(&b.rate_model),
        writable(&a.vault),
        writable(&b.vault),
        writable(&a.supply_position),
        writable(&b.supply_position),
        writable(&a.borrow_position),
        writable(&b.borrow_position),
        readonly(&MARKET),
        readonly(&MARKET_PROGRAM),
        readonly(&a.token_program),
        readonly(&b.token_program),
        readonly(&ORACLE_PROGRAM),
        readonly(&ASSOCIATED_TOKEN_PROGRAM),
    ];
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(if exact_in {
        &instruction::SWAP_IN
    } else {
        &instruction::SWAP_OUT
    });
    data.push(u8::from(zero_for_one));
    data.extend_from_slice(&amount.to_le_bytes());
    data.extend_from_slice(&limit.to_le_bytes());
    Instruction {
        program_id: PROGRAM,
        accounts,
        data,
    }
}
