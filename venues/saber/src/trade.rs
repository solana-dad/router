//! **A swap on a pool, as the program's instruction** (`Swap`, tag 1): an
//! exact input and the least output accepted. The direction is which of
//! the pool's vaults the instruction names first.

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, PROGRAM};

/// The length of the instruction's data: the tag and two amounts.
pub const DATA_LEN: usize = 17;
/// Where the input sits in the data: what a route's step patches.
pub const AMOUNT_IN_AT: u16 = 1;
/// Where the least output accepted sits: a real minimum, of what reaches
/// the trader.
pub const MIN_OUT_AT: u16 = 9;

/// The accounts of a swap, each already resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub pool: Address,
    /// The authority of the pool's vaults.
    pub authority: Address,
    /// The trader: the only signer.
    pub trader: Address,
    /// The token account the swap takes from.
    pub source: Address,
    /// The pool's vault of the input, then of the output.
    pub vault_in: Address,
    pub vault_out: Address,
    /// The token account the swap pays into.
    pub destination: Address,
    /// The account the admin's share of the fee goes to: the pool's, of
    /// the output's mint.
    pub admin_fees: Address,
}

/// The swap: give exactly `amount_in`, receive at least `min_out`. The
/// pool and its authority are only read.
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
            readonly(&a.pool),
            readonly(&a.authority),
            AccountMeta::new_readonly(a.trader, true),
            writable(&a.source),
            writable(&a.vault_in),
            writable(&a.vault_out),
            writable(&a.destination),
            writable(&a.admin_fees),
            readonly(&TOKEN_PROGRAM),
        ],
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The data: the tag, then the two amounts where the constants say;
    /// nine accounts, the trader the only signer.
    #[test]
    fn the_data_is_a_tag_and_two_amounts() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let accounts = Accounts {
            pool: key(1),
            authority: key(2),
            trader: key(3),
            source: key(4),
            vault_in: key(5),
            vault_out: key(6),
            destination: key(7),
            admin_fees: key(8),
        };
        let ix = swap(&accounts, 0x0102_0304_0506_0708, 0x1112_1314_1516_1718);
        assert_eq!(ix.data.len(), DATA_LEN);
        assert_eq!(ix.data[..1], instruction::SWAP);
        let (amount, min) = (usize::from(AMOUNT_IN_AT), usize::from(MIN_OUT_AT));
        assert_eq!(
            ix.data[amount..amount + 8],
            0x0102_0304_0506_0708u64.to_le_bytes()
        );
        assert_eq!(
            ix.data[min..min + 8],
            0x1112_1314_1516_1718u64.to_le_bytes()
        );
        assert_eq!(ix.accounts.len(), 9);
        let signers: Vec<_> = ix
            .accounts
            .iter()
            .filter(|m| m.is_signer)
            .map(|m| m.pubkey)
            .collect();
        assert_eq!(signers, [key(3)]);
        assert!(!ix.accounts[0].is_writable && !ix.accounts[1].is_writable);
    }
}
