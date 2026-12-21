//! **The swap**, for resolved accounts.

use dad_token::address::{ASSOCIATED_TOKEN_PROGRAM, RENT_SYSVAR, SYSTEM_PROGRAM, TOKEN_PROGRAM};
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::instruction;

/// The discriminator, the amount, the price limit and the direction.
pub const DATA_LEN: usize = 33;
/// Where the input sits in the data: what a route's step patches.
pub const AMOUNT_IN_AT: u16 = 8;
/// The places of the pool, of its mints and of its vaults among the
/// instruction's accounts, and of the trader and its accounts; the
/// referrer's two accounts, then the referrer.
pub const POOL_AT: usize = 1;
pub const MINT_X_AT: usize = 2;
pub const MINT_Y_AT: usize = 3;
pub const VAULT_X_AT: usize = 4;
pub const VAULT_Y_AT: usize = 5;
pub const TRADER_X_AT: usize = 6;
pub const TRADER_Y_AT: usize = 7;
pub const TRADER_AT: usize = 8;
pub const REFERRER_X_AT: usize = 9;
pub const REFERRER_Y_AT: usize = 10;
pub const REFERRER_AT: usize = 11;

/// The accounts of a swap whose trader is its own referrer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub state: Address,
    pub pool: Address,
    pub mint_x: Address,
    pub mint_y: Address,
    pub vault_x: Address,
    pub vault_y: Address,
    pub trader_x: Address,
    pub trader_y: Address,
    pub trader: Address,
    pub authority: Address,
}

/// The swap of `program`'s deploy: give exactly `amount_in`, leave the
/// pool's price no worse than `limit`.
pub fn swap(
    program: Address,
    a: &Accounts,
    amount_in: u64,
    limit: u128,
    x_in: bool,
) -> Instruction {
    let readonly = |key: Address| AccountMeta::new_readonly(key, false);
    let writable = |key: Address| AccountMeta::new(key, false);
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(&instruction::SWAP);
    data.extend_from_slice(&amount_in.to_le_bytes());
    data.extend_from_slice(&limit.to_le_bytes());
    data.push(u8::from(x_in));
    Instruction {
        program_id: program,
        accounts: vec![
            readonly(a.state),
            writable(a.pool),
            readonly(a.mint_x),
            readonly(a.mint_y),
            writable(a.vault_x),
            writable(a.vault_y),
            writable(a.trader_x),
            writable(a.trader_y),
            AccountMeta::new(a.trader, true),
            writable(a.trader_x),
            writable(a.trader_y),
            writable(a.trader),
            readonly(a.authority),
            readonly(SYSTEM_PROGRAM),
            readonly(TOKEN_PROGRAM),
            readonly(ASSOCIATED_TOKEN_PROGRAM),
            readonly(RENT_SYSVAR),
        ],
        data,
    }
}
