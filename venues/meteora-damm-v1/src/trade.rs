//! **A swap on a pool, as the program's instruction.**
//!
//! `swap` takes the input, exactly, and the least it may pay. Its fifteen
//! accounts name both sides whichever way the swap goes, in the pool's
//! own order: the vaults, their token accounts, their share mints and
//! the pool's share accounts. The direction is which of the trader's
//! token accounts is named first, and the protocol's account is the one
//! of the input's side.

use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, PROGRAM, VAULT_PROGRAM};

/// The length of the instruction's data.
pub const DATA_LEN: usize = 24;
/// Where the input sits in the data: after the discriminator.
pub const AMOUNT_IN_AT: u16 = 8;
/// Where the least the swap may pay sits.
pub const MIN_OUT_AT: u16 = 16;

/// One side of the pool, as the instruction names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Side {
    pub vault: Address,
    /// The vault's token account.
    pub token_vault: Address,
    /// The mint of the vault's shares.
    pub lp_mint: Address,
    /// The pool's token account of those shares.
    pub pool_lp: Address,
}

/// The accounts of a swap that are not the programs', each already
/// resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub pool: Address,
    /// The trader: the only signer.
    pub trader: Address,
    /// The token account the swap takes from, and the one it pays into.
    pub source: Address,
    pub destination: Address,
    /// The pool's two sides, in its own order.
    pub a: Side,
    pub b: Side,
    /// The protocol's token account of the input's mint.
    pub protocol_fee: Address,
    pub token_program: Address,
}

/// `swap` on a pool: give exactly `amount_in`, receive at least
/// `min_out`.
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
            writable(&a.source),
            writable(&a.destination),
            writable(&a.a.vault),
            writable(&a.b.vault),
            writable(&a.a.token_vault),
            writable(&a.b.token_vault),
            writable(&a.a.lp_mint),
            writable(&a.b.lp_mint),
            writable(&a.a.pool_lp),
            writable(&a.b.pool_lp),
            writable(&a.protocol_fee),
            AccountMeta::new_readonly(a.trader, true),
            readonly(&VAULT_PROGRAM),
            readonly(&a.token_program),
        ],
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    fn side(n: u8) -> Side {
        Side {
            vault: key(n),
            token_vault: key(n + 1),
            lp_mint: key(n + 2),
            pool_lp: key(n + 3),
        }
    }

    #[test]
    fn the_amounts_sit_where_the_program_reads_them() {
        let ix = swap(
            &Accounts {
                pool: key(1),
                trader: key(2),
                source: key(3),
                destination: key(4),
                a: side(10),
                b: side(20),
                protocol_fee: key(30),
                token_program: key(31),
            },
            0x0102_0304_0506_0708,
            0x1112_1314_1516_1718,
        );
        assert_eq!(ix.program_id, PROGRAM);
        assert_eq!(ix.data.len(), DATA_LEN);
        assert_eq!(ix.data[..8], instruction::SWAP);
        let at =
            |n: u16| u64::from_le_bytes(ix.data[n as usize..n as usize + 8].try_into().unwrap());
        assert_eq!(at(AMOUNT_IN_AT), 0x0102_0304_0506_0708);
        assert_eq!(at(MIN_OUT_AT), 0x1112_1314_1516_1718);
        let keys: Vec<Address> = ix.accounts.iter().map(|m| m.pubkey).collect();
        assert_eq!(
            keys,
            [
                key(1),
                key(3),
                key(4),
                key(10),
                key(20),
                key(11),
                key(21),
                key(12),
                key(22),
                key(13),
                key(23),
                key(30),
                key(2),
                VAULT_PROGRAM,
                key(31)
            ]
        );
        // The trader alone signs, and is not written; the two programs are
        // read; every other account is written.
        for (n, meta) in ix.accounts.iter().enumerate() {
            assert_eq!(meta.is_signer, n == 12, "{n}");
            assert_eq!(meta.is_writable, n < 12, "{n}");
        }
    }
}
