//! **A swap on a pair, as the program's instruction.**
//!
//! The program's one `swap` pins either side:
//!
//! ```text
//! discriminator 8 | amount u64 | other_amount_threshold u64 | swap_for_y u8 | swap_type u8
//! ```
//!
//! With `swap_type` 0 the amount is the input and the threshold the least
//! output; with 1 the amount is the output and the threshold the most
//! input. It names two bin arrays side by side, the lower first, and walks
//! no bin outside them. A pair with a hook names the hook, and after the
//! program's own accounts the hook's two arrays of the same indices; a pair
//! without names itself where the hook goes.

use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, EVENT_AUTHORITY, HOOKS_PROGRAM, MEMO_PROGRAM, PROGRAM};

/// The length of the instruction's data.
pub const DATA_LEN: usize = 26;
/// Where the amount sits: the input with `swap_type` 0.
pub const AMOUNT_AT: u16 = 8;
/// Where the other side's limit sits: the least output with `swap_type` 0.
pub const LIMIT_AT: u16 = 16;
/// Where the direction sits: 1 where X goes in.
pub const SWAP_FOR_Y_AT: u16 = 24;
/// Where the side pinned sits.
pub const MODE_AT: u8 = 25;
/// `swap_type` with the input pinned.
pub const MODE_EXACT_IN: u8 = 0;
/// `swap_type` with the output pinned.
pub const MODE_EXACT_OUT: u8 = 1;

/// The accounts of a swap, each already resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accounts {
    pub pair: Address,
    pub mint_x: Address,
    pub mint_y: Address,
    /// The lower array and the one above it.
    pub arrays: [Address; 2],
    /// The pair's token accounts of X and of Y.
    pub vault_x: Address,
    pub vault_y: Address,
    /// The trader's token accounts of X and of Y: one gives, the other
    /// receives.
    pub user_x: Address,
    pub user_y: Address,
    /// The trader: the only signer.
    pub trader: Address,
    pub token_program_x: Address,
    pub token_program_y: Address,
    /// The pair's hook and its two arrays, where it has one.
    pub hook: Option<Address>,
    pub hook_arrays: Option<[Address; 2]>,
}

/// What a swap asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Args {
    /// The input where `exact_in`, the output otherwise.
    pub amount: u64,
    /// The least output where `exact_in`, the most input otherwise.
    pub limit: u64,
    /// `true` where X goes in.
    pub swap_for_y: bool,
    pub exact_in: bool,
}

/// **The swap**: seventeen accounts, and the hook's two arrays where the
/// pair has a hook.
pub fn swap(a: &Accounts, args: &Args) -> Instruction {
    let readonly = |key: &Address| AccountMeta::new_readonly(*key, false);
    let writable = |key: &Address| AccountMeta::new(*key, false);
    let mut accounts = Vec::with_capacity(19);
    accounts.extend([
        writable(&a.pair),
        readonly(&a.mint_x),
        readonly(&a.mint_y),
        writable(&a.arrays[0]),
        writable(&a.arrays[1]),
        writable(&a.vault_x),
        writable(&a.vault_y),
        writable(&a.user_x),
        writable(&a.user_y),
        AccountMeta::new_readonly(a.trader, true),
        readonly(&a.token_program_x),
        readonly(&a.token_program_y),
        readonly(&MEMO_PROGRAM),
        writable(a.hook.as_ref().unwrap_or(&a.pair)),
        readonly(&HOOKS_PROGRAM),
        readonly(&EVENT_AUTHORITY),
        readonly(&PROGRAM),
    ]);
    if let (Some(_), Some(arrays)) = (&a.hook, &a.hook_arrays) {
        accounts.extend(arrays.iter().map(writable));
    }
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(&instruction::SWAP);
    data.extend_from_slice(&args.amount.to_le_bytes());
    data.extend_from_slice(&args.limit.to_le_bytes());
    data.push(u8::from(args.swap_for_y));
    data.push(if args.exact_in {
        MODE_EXACT_IN
    } else {
        MODE_EXACT_OUT
    });
    Instruction {
        program_id: PROGRAM,
        accounts,
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    fn accounts(hook: bool) -> Accounts {
        Accounts {
            pair: key(1),
            mint_x: key(2),
            mint_y: key(3),
            arrays: [key(4), key(5)],
            vault_x: key(6),
            vault_y: key(7),
            user_x: key(8),
            user_y: key(9),
            trader: key(10),
            token_program_x: key(11),
            token_program_y: key(12),
            hook: hook.then(|| key(13)),
            hook_arrays: hook.then(|| [key(14), key(15)]),
        }
    }

    /// The data is the discriminator, the two amounts, the direction and
    /// the side pinned, at the offsets the floor rule reads.
    #[test]
    fn the_data_holds_the_amounts_the_direction_and_the_mode() {
        let ix = swap(
            &accounts(false),
            &Args {
                amount: 7,
                limit: 9,
                swap_for_y: true,
                exact_in: false,
            },
        );
        assert_eq!(ix.data.len(), DATA_LEN);
        assert_eq!(ix.data[..8], instruction::SWAP);
        assert_eq!(ix.data[usize::from(AMOUNT_AT)], 7);
        assert_eq!(ix.data[usize::from(LIMIT_AT)], 9);
        assert_eq!(ix.data[usize::from(SWAP_FOR_Y_AT)], 1);
        assert_eq!(ix.data[usize::from(MODE_AT)], MODE_EXACT_OUT);
    }

    /// Without a hook the pair stands where the hook goes; with one, the
    /// hook's arrays follow the program's own accounts.
    #[test]
    fn a_hook_and_its_arrays_are_named_where_the_pair_has_one() {
        let args = Args {
            amount: 1,
            limit: 0,
            swap_for_y: false,
            exact_in: true,
        };
        let without = swap(&accounts(false), &args);
        assert_eq!(without.accounts.len(), 17);
        assert_eq!(without.accounts[13].pubkey, key(1));
        let with = swap(&accounts(true), &args);
        assert_eq!(with.accounts.len(), 19);
        assert_eq!(with.accounts[13].pubkey, key(13));
        assert_eq!(with.accounts[17].pubkey, key(14));
        assert!(with.accounts[9].is_signer);
    }
}
