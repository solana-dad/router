//! **A swap on a pool, as the program's instruction.**
//!
//! The made-up program's swap takes an exact input and the least output
//! accepted, and reads the direction from the mints of the trader's two
//! token accounts. Template: the venue's instruction, its accounts in the
//! program's order with their signer and writable flags as the program
//! checks them, and its data.

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, PROGRAM};

/// The length of the instruction's data: the discriminator and two
/// amounts.
pub const DATA_LEN: usize = 24;
/// Where the input sits in the data: what a route's step patches.
pub const AMOUNT_IN_AT: u16 = 8;
/// Where the least output accepted sits: a real minimum.
pub const MIN_OUT_AT: u16 = 16;

/// The accounts of a swap, each already resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub pool: Address,
    /// The authority of the pool's vaults.
    pub authority: Address,
    /// The pool's two vaults, in the pool's order.
    pub base_vault: Address,
    pub quote_vault: Address,
    /// The token account the swap takes from, and the one it pays into.
    pub source: Address,
    pub destination: Address,
    /// The trader: the only signer.
    pub trader: Address,
}

/// The swap: give exactly `amount_in`, receive at least `min_out`.
pub fn swap(a: &Accounts, amount_in: u64, min_out: u64) -> Instruction {
    let readonly = |key: &Address| AccountMeta::new_readonly(*key, false);
    let writable = |key: &Address| AccountMeta::new(*key, false);
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(&instruction::SWAP);
    data.extend_from_slice(&amount_in.to_le_bytes());
    data.extend_from_slice(&min_out.to_le_bytes());
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            writable(&a.pool),
            readonly(&a.authority),
            writable(&a.base_vault),
            writable(&a.quote_vault),
            writable(&a.source),
            writable(&a.destination),
            AccountMeta::new_readonly(a.trader, true),
            readonly(&TOKEN_PROGRAM),
        ],
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The data: the discriminator, then the two amounts where the
    /// constants say.
    #[test]
    fn the_data_is_a_discriminator_and_two_amounts() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let accounts = Accounts {
            pool: key(1),
            authority: key(2),
            base_vault: key(3),
            quote_vault: key(4),
            source: key(5),
            destination: key(6),
            trader: key(7),
        };
        let data = swap(&accounts, 0x0102_0304_0506_0708, 0x1112_1314_1516_1718).data;
        assert_eq!(data.len(), DATA_LEN);
        assert_eq!(data[..8], instruction::SWAP);
        let (amount, min) = (usize::from(AMOUNT_IN_AT), usize::from(MIN_OUT_AT));
        assert_eq!(
            data[amount..amount + 8],
            0x0102_0304_0506_0708u64.to_le_bytes()
        );
        assert_eq!(data[min..min + 8], 0x1112_1314_1516_1718u64.to_le_bytes());
    }
}
