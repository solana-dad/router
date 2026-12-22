//! **The instructions**: `buy`, an exact output and the most the trader
//! pays for it, and `sell`, an exact input and the least it accepts.
//!
//! ```text
//! amount: u64 @8, limit: u64 @16
//! ```
//!
//! `amount` is the coin's, both ways. A buy's limit is on what the trader
//! pays, the fee in it; a sale's is on what leaves the curve, before the
//! fee ([`crate::price::gross_of`]).
//!
//! The accounts, the same for both, in the program's order: the trader, who
//! signs, the curve, the coin's mint, the trader's VIRTUAL and coin
//! accounts, the curve's coins, the fee's owner and its VIRTUAL account, the
//! curve's VIRTUAL and the token program.

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, PLATFORM, PLATFORM_VAULT, PROGRAM};

/// The length of the data: the name and two amounts.
pub const DATA_LEN: usize = 24;
/// Where a sale's input sits in the data: what a route's step patches.
pub const AMOUNT_IN_AT: u16 = 8;
/// Where the limit sits: a sale's minimum, a real one, zero included, and
/// the most a buy pays, which a route's step patches.
pub const LIMIT_AT: u16 = 16;

/// The accounts of a trade, each already resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub trader: Address,
    pub curve: Address,
    pub mint: Address,
    /// The trader's accounts of VIRTUAL and of the coin.
    pub own_quote: Address,
    pub own_coins: Address,
    pub coin_vault: Address,
    pub quote_vault: Address,
}

/// `coins` bought for at most `max_in`.
pub fn buy(a: &Accounts, coins: u64, max_in: u64) -> Instruction {
    trade(a, instruction::BUY, coins, max_in)
}

/// `coins` sold for at least `min_gross`, before the fee.
pub fn sell(a: &Accounts, coins: u64, min_gross: u64) -> Instruction {
    trade(a, instruction::SELL, coins, min_gross)
}

fn trade(a: &Accounts, name: [u8; 8], coins: u64, limit: u64) -> Instruction {
    let readonly = |key: &Address| AccountMeta::new_readonly(*key, false);
    let writable = |key: &Address| AccountMeta::new(*key, false);
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(&name);
    data.extend_from_slice(&coins.to_le_bytes());
    data.extend_from_slice(&limit.to_le_bytes());
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            AccountMeta::new_readonly(a.trader, true),
            writable(&a.curve),
            readonly(&a.mint),
            writable(&a.own_quote),
            writable(&a.own_coins),
            writable(&a.coin_vault),
            writable(&PLATFORM),
            writable(&PLATFORM_VAULT),
            writable(&a.quote_vault),
            readonly(&TOKEN_PROGRAM),
        ],
        data,
    }
}
