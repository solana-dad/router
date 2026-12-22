//! **The two swaps**, for resolved accounts.

use dad_token::address::SYSTEM_PROGRAM;
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, CONFIG, PROGRAM};

/// The discriminator, the amount in and the least amount out.
pub const DATA_LEN: usize = 24;
/// Where the input sits in the data: what a route's step patches.
pub const AMOUNT_IN_AT: u16 = 8;
/// Where the least output sits.
pub const MIN_OUT_AT: u16 = 16;
/// The places of the pool, of the trader, of its two token accounts and of
/// the two vaults among the instruction's accounts.
pub const POOL_AT: usize = 0;
pub const TRADER_AT: usize = 1;
pub const TRADER_A_AT: usize = 5;
pub const TRADER_B_AT: usize = 6;
pub const VAULT_A_AT: usize = 7;
pub const VAULT_B_AT: usize = 8;

/// One mint's part of a swap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Side {
    pub mint: Address,
    pub token_program: Address,
    /// The trader's token account.
    pub trader: Address,
    pub vault: Address,
}

/// The accounts of a swap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts<'a> {
    pub pool: Address,
    pub owner: Address,
    pub trader: Address,
    pub a: Side,
    pub b: Side,
    /// The platform's account of mint A.
    pub platform: Address,
    /// The beneficiaries', in the pool's order.
    pub beneficiaries: &'a [Address],
}

/// The swap: give exactly `amount_in`, take at least `min_out`; of mint A
/// where `a_in`, else of mint B.
pub fn swap(accounts: &Accounts<'_>, amount_in: u64, min_out: u64, a_in: bool) -> Instruction {
    let s = accounts;
    let readonly = |key: Address| AccountMeta::new_readonly(key, false);
    let writable = |key: Address| AccountMeta::new(key, false);
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(if a_in {
        &instruction::BUY
    } else {
        &instruction::SELL
    });
    data.extend_from_slice(&amount_in.to_le_bytes());
    data.extend_from_slice(&min_out.to_le_bytes());
    let mut metas = Vec::with_capacity(14 + s.beneficiaries.len());
    metas.extend([
        writable(s.pool),
        AccountMeta::new(s.trader, true),
        readonly(s.owner),
        readonly(s.a.mint),
        readonly(s.b.mint),
        writable(s.a.trader),
        writable(s.b.trader),
        writable(s.a.vault),
        writable(s.b.vault),
        writable(s.platform),
        readonly(s.a.token_program),
        readonly(s.b.token_program),
        readonly(SYSTEM_PROGRAM),
        readonly(CONFIG),
    ]);
    metas.extend(s.beneficiaries.iter().map(|key| writable(*key)));
    Instruction {
        program_id: PROGRAM,
        accounts: metas,
        data,
    }
}
