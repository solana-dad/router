//! An exact-input token-swap instruction, without an optional host fee.

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::SWAP;

pub const DATA_LEN: usize = 17;
pub const AMOUNT_IN_AT: u16 = 1;
pub const MIN_OUT_AT: u16 = 9;

pub struct Accounts {
    pub pool: Address,
    pub authority: Address,
    pub trader: Address,
    pub source: Address,
    pub vault_in: Address,
    pub vault_out: Address,
    pub destination: Address,
    pub pool_mint: Address,
    pub fee_account: Address,
}

/// The swap of `program`'s deploy.
pub fn swap(program: Address, a: &Accounts, amount: u64, min_out: u64) -> Instruction {
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(&SWAP);
    data.extend_from_slice(&amount.to_le_bytes());
    data.extend_from_slice(&min_out.to_le_bytes());
    Instruction {
        program_id: program,
        accounts: vec![
            AccountMeta::new_readonly(a.pool, false),
            AccountMeta::new_readonly(a.authority, false),
            AccountMeta::new_readonly(a.trader, true),
            AccountMeta::new(a.source, false),
            AccountMeta::new(a.vault_in, false),
            AccountMeta::new(a.vault_out, false),
            AccountMeta::new(a.destination, false),
            AccountMeta::new(a.pool_mint, false),
            AccountMeta::new(a.fee_account, false),
            AccountMeta::new_readonly(TOKEN_PROGRAM, false),
        ],
        data,
    }
}
