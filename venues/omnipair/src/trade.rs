//! **The swap**, for resolved accounts.

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, AUTHORITY, EVENT_AUTHORITY, PROGRAM};

/// The discriminator and the two amounts.
pub const DATA_LEN: usize = 24;
/// Where the input sits in the data: what a route's step patches.
pub const AMOUNT_IN_AT: u16 = 8;
/// Where the least output sits.
pub const MIN_OUT_AT: u16 = 16;
/// The places of the pair, of its vaults, of the trader's two accounts and
/// of the trader among the instruction's accounts.
pub const PAIR_AT: usize = 0;
pub const VAULT_IN_AT: usize = 3;
pub const VAULT_OUT_AT: usize = 4;
pub const SOURCE_AT: usize = 5;
pub const DESTINATION_AT: usize = 6;
pub const MINT_IN_AT: usize = 7;
pub const MINT_OUT_AT: usize = 8;
pub const TRADER_AT: usize = 9;

/// The accounts of a swap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub pair: Address,
    pub rate_model: Address,
    pub vault_in: Address,
    pub vault_out: Address,
    pub source: Address,
    pub destination: Address,
    pub mint_in: Address,
    pub mint_out: Address,
    pub trader: Address,
}

/// The swap: give exactly `amount_in`, take at least `min_out`.
pub fn swap(a: &Accounts, amount_in: u64, min_out: u64) -> Instruction {
    let readonly = |key: Address| AccountMeta::new_readonly(key, false);
    let writable = |key: Address| AccountMeta::new(key, false);
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(&instruction::SWAP);
    data.extend_from_slice(&amount_in.to_le_bytes());
    data.extend_from_slice(&min_out.to_le_bytes());
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            writable(a.pair),
            writable(a.rate_model),
            readonly(AUTHORITY),
            writable(a.vault_in),
            writable(a.vault_out),
            writable(a.source),
            writable(a.destination),
            readonly(a.mint_in),
            readonly(a.mint_out),
            AccountMeta::new_readonly(a.trader, true),
            readonly(TOKEN_PROGRAM),
            readonly(TOKEN_2022_PROGRAM),
            readonly(EVENT_AUTHORITY),
            readonly(PROGRAM),
        ],
        data,
    }
}
