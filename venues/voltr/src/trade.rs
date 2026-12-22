//! **The two instructions of a swap.** Neither carries a least output.
//!
//! ```text
//! deposit_vault          @0, asset: u64 @8
//! instant_withdraw_vault @0, shares: u64 @8, in shares: u8, all: u8
//! ```

use dad_token::address::{SYSTEM_PROGRAM, TOKEN_PROGRAM};
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, PROGRAM, PROTOCOL};

pub const AMOUNT_IN_AT: u16 = 8;

/// The accounts of a vault, the same for every trader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fixed {
    pub vault: Address,
    pub asset: Address,
    pub asset_program: Address,
    pub share: Address,
    pub idle: Address,
    /// What signs for the idle asset, and what mints the shares.
    pub idle_authority: Address,
    pub minter: Address,
}

/// **`amount` deposited, or withdrawn**, by `trader`, from `source` into
/// `destination`.
pub fn swap(
    at: &Fixed,
    deposit: bool,
    trader: Address,
    [source, destination]: [Address; 2],
    amount: u64,
) -> Instruction {
    let write = |key| AccountMeta::new(key, false);
    let read = |key| AccountMeta::new_readonly(key, false);
    let mut accounts = Vec::with_capacity(13);
    accounts.extend([
        AccountMeta::new_readonly(trader, true),
        read(PROTOCOL),
        write(at.vault),
        read(at.asset),
        write(at.share),
        write(source),
        write(at.idle),
    ]);
    let mut data = Vec::with_capacity(18);
    if deposit {
        accounts.extend([read(at.idle_authority), write(destination), read(at.minter)]);
        data.extend(instruction::DEPOSIT);
        data.extend(amount.to_le_bytes());
    } else {
        accounts.extend([write(at.idle_authority), write(destination)]);
        data.extend(instruction::INSTANT_WITHDRAW);
        data.extend(amount.to_le_bytes());
        // The amount is of shares, and not all of the trader's.
        data.extend([1, 0]);
    }
    accounts.extend([
        read(at.asset_program),
        read(TOKEN_PROGRAM),
        read(SYSTEM_PROGRAM),
    ]);
    Instruction {
        program_id: PROGRAM,
        accounts,
        data,
    }
}
