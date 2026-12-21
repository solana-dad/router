//! **A swap on a pool, as the program's instruction** (`Swap`, tag 1):
//! an exact input and the least output accepted, after a transfer fee of
//! the output's mint.
//!
//! Its accounts, in the program's order: the pool, its authority, the
//! trader (the one signer), the trader's source, the pool's vault of the
//! input then of the output, the trader's destination, the pool mint and
//! the fee account the owner's fee is minted into, the input's mint and
//! the output's, the token program of each, and the pool mint's. A host
//! account that would take part of the owner's fee may follow; the module
//! names none. The direction is which vault comes first.

use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::instruction;

/// The length of the instruction's data: the tag and two amounts.
pub const DATA_LEN: usize = 17;
/// Where the input sits in the data: what a route's step patches.
pub const AMOUNT_IN_AT: u16 = 1;
/// Where the least output accepted sits: a real minimum, of what reaches
/// the destination after the output mint's transfer fee.
pub const MIN_OUT_AT: u16 = 9;
/// The places of the pool, of the input's mint and of the output's, among
/// the instruction's accounts.
pub const POOL_AT: usize = 0;
pub const MINT_IN_AT: usize = 9;
pub const MINT_OUT_AT: usize = 10;

/// The accounts of a swap, each already resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub pool: Address,
    /// The authority of the pool's vaults.
    pub authority: Address,
    /// The trader: the only signer, the owner of `source`.
    pub trader: Address,
    /// The token account the swap takes from, and the one it pays into.
    pub source: Address,
    pub destination: Address,
    /// The pool's vault of the input, and of the output.
    pub vault_in: Address,
    pub vault_out: Address,
    pub pool_mint: Address,
    pub fee_account: Address,
    pub mint_in: Address,
    pub mint_out: Address,
    pub token_program_in: Address,
    pub token_program_out: Address,
    pub pool_token_program: Address,
}

/// The swap of `program`'s deploy: give exactly `amount_in`, receive at
/// least `min_out`.
pub fn swap(program: Address, a: &Accounts, amount_in: u64, min_out: u64) -> Instruction {
    let readonly = |key: &Address| AccountMeta::new_readonly(*key, false);
    let writable = |key: &Address| AccountMeta::new(*key, false);
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(&instruction::SWAP);
    data.extend_from_slice(&amount_in.to_le_bytes());
    data.extend_from_slice(&min_out.to_le_bytes());
    Instruction {
        program_id: program,
        accounts: vec![
            readonly(&a.pool),
            readonly(&a.authority),
            AccountMeta::new_readonly(a.trader, true),
            writable(&a.source),
            writable(&a.vault_in),
            writable(&a.vault_out),
            writable(&a.destination),
            writable(&a.pool_mint),
            writable(&a.fee_account),
            readonly(&a.mint_in),
            readonly(&a.mint_out),
            readonly(&a.token_program_in),
            readonly(&a.token_program_out),
            readonly(&a.pool_token_program),
        ],
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The data: the tag, then the two amounts where the constants say.
    #[test]
    fn the_data_is_a_tag_and_two_amounts() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let accounts = Accounts {
            pool: key(1),
            authority: key(2),
            trader: key(3),
            source: key(4),
            destination: key(5),
            vault_in: key(6),
            vault_out: key(7),
            pool_mint: key(8),
            fee_account: key(9),
            mint_in: key(10),
            mint_out: key(11),
            token_program_in: key(12),
            token_program_out: key(13),
            pool_token_program: key(14),
        };
        let ix = swap(
            key(15),
            &accounts,
            0x0102_0304_0506_0708,
            0x1112_1314_1516_1718,
        );
        assert_eq!(ix.accounts.len(), 14);
        // The pool is named where the module says, and not written.
        assert_eq!(ix.accounts[POOL_AT].pubkey, accounts.pool);
        assert!(!ix.accounts[POOL_AT].is_writable);
        assert_eq!(ix.accounts[MINT_IN_AT].pubkey, accounts.mint_in);
        assert_eq!(ix.accounts[MINT_OUT_AT].pubkey, accounts.mint_out);
        let data = ix.data;
        assert_eq!(data.len(), DATA_LEN);
        assert_eq!(data[..1], instruction::SWAP);
        let (amount, min) = (usize::from(AMOUNT_IN_AT), usize::from(MIN_OUT_AT));
        assert_eq!(
            data[amount..amount + 8],
            0x0102_0304_0506_0708u64.to_le_bytes()
        );
        assert_eq!(data[min..min + 8], 0x1112_1314_1516_1718u64.to_le_bytes());
    }
}
