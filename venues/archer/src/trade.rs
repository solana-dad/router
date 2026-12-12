//! A swap, as the program's instruction (`Swap`, tag 15).
//!
//! The program counts lots, not atoms. A maximum input rounds down to a
//! whole lot, so the taker never spends more than asked. A minimum output
//! rounds up, so the taker never accepts less. The builder fee is none.
//!
//! Accounts, in the program's order: the taker (the one signer), the
//! market, the builder-fee wallet (the taker's quote account; the fee is
//! zero), the base mint and the quote mint, the market's two vaults, the
//! taker's base account and quote account, the two token programs, then
//! each maker book the swap may fill.

use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, PROGRAM};

/// The tag, two amounts, the side, the mode and the builder fee.
pub const DATA_LEN: usize = 23;
/// Where the input, in lots, sits.
pub const AMOUNT_IN_AT: u16 = 1;
/// Where the least output, in lots, sits.
pub const MIN_OUT_AT: u16 = 9;

/// Sell the base.
pub const SIDE_ASK: u8 = 1;
/// Buy the base.
pub const SIDE_BID: u8 = 0;
/// Spend at most `amount`, take at least `threshold`.
pub const MODE_MAX_IN: u8 = 0;

/// The accounts of a swap, each already resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accounts {
    pub market: Address,
    /// The taker: the only signer.
    pub taker: Address,
    /// The quote account the builder fee would be paid to. The fee is zero.
    pub fee_wallet: Address,
    pub base_mint: Address,
    pub quote_mint: Address,
    pub base_vault: Address,
    pub quote_vault: Address,
    pub taker_base: Address,
    pub taker_quote: Address,
    pub base_token_program: Address,
    pub quote_token_program: Address,
    pub books: Vec<Address>,
}

/// The swap: give at most `amount_lots`, receive at least `min_lots`.
pub fn swap(a: &Accounts, amount_lots: u64, min_lots: u64, side: u8) -> Instruction {
    let ro = |key: &Address| AccountMeta::new_readonly(*key, false);
    let wr = |key: &Address| AccountMeta::new(*key, false);
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(&instruction::SWAP);
    data.extend_from_slice(&amount_lots.to_le_bytes());
    data.extend_from_slice(&min_lots.to_le_bytes());
    data.push(side);
    data.push(MODE_MAX_IN);
    data.extend_from_slice(&0u32.to_le_bytes());
    let mut accounts = Vec::with_capacity(11 + a.books.len());
    accounts.push(AccountMeta::new_readonly(a.taker, true));
    accounts.push(wr(&a.market));
    accounts.push(wr(&a.fee_wallet));
    accounts.push(ro(&a.base_mint));
    accounts.push(ro(&a.quote_mint));
    accounts.push(wr(&a.base_vault));
    accounts.push(wr(&a.quote_vault));
    accounts.push(wr(&a.taker_base));
    accounts.push(wr(&a.taker_quote));
    accounts.push(ro(&a.base_token_program));
    accounts.push(ro(&a.quote_token_program));
    accounts.extend(a.books.iter().map(wr));
    Instruction {
        program_id: PROGRAM,
        accounts,
        data,
    }
}

/// Lots of a maximum input: never more than `atoms`.
pub fn lots_down(atoms: u64, per_lot: u64) -> Option<u64> {
    if per_lot == 0 {
        return None;
    }
    Some(atoms / per_lot)
}

/// Lots of a minimum output: never less than `atoms`. Zero stays zero; a
/// positive amount below one lot is one lot.
pub fn lots_up(atoms: u64, per_lot: u64) -> Option<u64> {
    if per_lot == 0 {
        return None;
    }
    if atoms == 0 {
        return Some(0);
    }
    Some(atoms.div_ceil(per_lot).max(1))
}
