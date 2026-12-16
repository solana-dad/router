//! **A swap on a pool, as the program's instruction.**
//!
//! The program's `swap` takes an exact input:
//!
//! ```text
//! discriminator 8 | input_amount u64 | minimum_output_amount u64 | count u32 of a hook's accounts: 0
//! ```
//!
//! Every account after the program's own is a tick array, in the order the
//! swap goes to them. It names no price limit: a swap the arrays cannot fill
//! fails.

use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, EVENT_AUTHORITY, MEMO_PROGRAM, POOL_AUTHORITY, PROGRAM};

/// The length of the instruction's data.
pub const DATA_LEN: usize = 28;
/// Where the input's amount sits.
pub const AMOUNT_IN_AT: u16 = 8;
/// Where the least output sits.
pub const MIN_OUT_AT: u16 = 16;

/// The accounts of a swap, each already resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accounts<'a> {
    /// The trader: the only signer.
    pub trader: Address,
    pub pool: Address,
    /// The pool's bitmap extension, where it has one.
    pub extension: Option<Address>,
    pub reserve_x: Address,
    pub reserve_y: Address,
    /// The token account the swap takes from, and the one it pays into.
    pub user_in: Address,
    pub user_out: Address,
    pub mint_x: Address,
    pub mint_y: Address,
    pub oracle: Address,
    pub token_program_x: Address,
    pub token_program_y: Address,
    /// The tick arrays the swap may go to, in its order.
    pub arrays: &'a [Address],
}

/// **The swap**: seventeen accounts and the arrays. A referral account is
/// not named: the program's address stands for none, as for a pool without
/// an extension.
pub fn swap(a: &Accounts<'_>, amount_in: u64, min_out: u64) -> Instruction {
    let readonly = |key: &Address| AccountMeta::new_readonly(*key, false);
    let writable = |key: &Address| AccountMeta::new(*key, false);
    let mut accounts = Vec::with_capacity(17 + a.arrays.len());
    accounts.extend([
        writable(&a.pool),
        readonly(&POOL_AUTHORITY),
        match &a.extension {
            Some(extension) => writable(extension),
            None => readonly(&PROGRAM),
        },
        writable(&a.reserve_x),
        writable(&a.reserve_y),
        writable(&a.user_in),
        writable(&a.user_out),
        readonly(&PROGRAM),
        readonly(&a.mint_x),
        readonly(&a.mint_y),
        writable(&a.oracle),
        AccountMeta::new_readonly(a.trader, true),
        readonly(&a.token_program_x),
        readonly(&a.token_program_y),
        readonly(&MEMO_PROGRAM),
        readonly(&EVENT_AUTHORITY),
        readonly(&PROGRAM),
    ]);
    accounts.extend(a.arrays.iter().map(writable));
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(&instruction::SWAP);
    data.extend_from_slice(&amount_in.to_le_bytes());
    data.extend_from_slice(&min_out.to_le_bytes());
    data.extend_from_slice(&0u32.to_le_bytes());
    Instruction {
        program_id: PROGRAM,
        accounts,
        data,
    }
}
