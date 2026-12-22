//! **The swap**, for resolved accounts.

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{ASK, BID, PROGRAM, SWAP};

/// The discriminator, the amount, the minimum output and the side.
pub const DATA_LEN: usize = 25;
/// Where the input sits in the data: what a route's step patches.
pub const AMOUNT_IN_AT: u16 = 8;
/// Where the minimum output sits.
pub const MIN_OUT_AT: u16 = 16;
/// Where the side sits.
pub const SIDE_AT: usize = 24;
/// The places of the pool, of its vaults, and of the trader and its two
/// token accounts among the instruction's accounts.
pub const POOL_AT: usize = 0;
pub const BASE_VAULT_AT: usize = 3;
pub const QUOTE_VAULT_AT: usize = 4;
pub const TRADER_AT: usize = 6;
pub const TRADER_BASE_AT: usize = 7;
pub const TRADER_QUOTE_AT: usize = 8;
pub const TOKEN_PROGRAM_AT: usize = 9;

/// The accounts of a swap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub pool: Address,
    pub signer: Address,
    pub pool_mint: Address,
    pub base_vault: Address,
    pub quote_vault: Address,
    pub fee_account: Address,
    pub trader: Address,
    /// The token accounts of the base mint and of the quote mint: the one
    /// that gives is the trader's.
    pub base: Address,
    pub quote: Address,
}

/// Give exactly `amount_in`, take no less than `min_out`.
pub fn swap(a: &Accounts, amount_in: u64, min_out: u64, base_in: bool) -> Instruction {
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(&SWAP);
    data.extend_from_slice(&amount_in.to_le_bytes());
    data.extend_from_slice(&min_out.to_le_bytes());
    data.push(if base_in { ASK } else { BID });
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            AccountMeta::new_readonly(a.pool, false),
            AccountMeta::new_readonly(a.signer, false),
            AccountMeta::new(a.pool_mint, false),
            AccountMeta::new(a.base_vault, false),
            AccountMeta::new(a.quote_vault, false),
            AccountMeta::new(a.fee_account, false),
            AccountMeta::new_readonly(a.trader, true),
            AccountMeta::new(a.base, false),
            AccountMeta::new(a.quote, false),
            AccountMeta::new_readonly(TOKEN_PROGRAM, false),
        ],
        data,
    }
}
