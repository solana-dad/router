//! **The instruction**: a buy or a sale, of a standard pool or of a Pro
//! pool, sixteen accounts and 28 bytes.
//!
//! The data is the discriminator, the amount the trader gives, the least
//! the trader takes, and a string the program logs, empty: four bytes of
//! length. A buy's amount is the most of SOL it spends, and it spends all
//! of it; a sale's is the coin it sells.
//!
//! The accounts, in order: the coin's token program, SOL's, the
//! associated token program, the System program, the pool (written), the
//! trader (signs, written), the coin's mint and SOL's, the token accounts
//! the swap takes from and pays into (the coin's first), the pool's two
//! vaults, its config (written), the instructions sysvar, the feed
//! program and the feed. The program checks each against the pool's
//! account, but for the two token accounts, which it takes for the
//! trader's coin and SOL whoever owns them.

use dad_token::address::{ASSOCIATED_TOKEN_PROGRAM, INSTRUCTIONS_SYSVAR, SYSTEM_PROGRAM};
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{FEED_PROGRAM, PROGRAM, SOL_USD_FEED};

/// The length of the instruction's data.
pub const DATA_LEN: usize = 28;
/// Where the amount the trader gives sits.
pub const AMOUNT_AT: u16 = 8;
/// Where the least the trader takes sits.
pub const MIN_OUT_AT: u16 = 16;

/// The accounts of a swap that are not the program's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub trader: Address,
    pub pool: Address,
    pub config: Address,
    pub base_mint: Address,
    pub quote_mint: Address,
    pub base_token_program: Address,
    pub quote_token_program: Address,
    pub base_vault: Address,
    pub quote_vault: Address,
    /// The token account of the coin the swap takes from (a sale) or pays
    /// into (a buy).
    pub base_account: Address,
    /// The token account of SOL the swap takes from (a buy) or pays into
    /// (a sale).
    pub quote_account: Address,
}

/// **The swap**: `discriminator` (a buy or a sale, of the pool's kind),
/// `amount` in and at least `min_out` out.
pub fn swap(discriminator: [u8; 8], accounts: &Accounts, amount: u64, min_out: u64) -> Instruction {
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(&discriminator);
    data.extend_from_slice(&amount.to_le_bytes());
    data.extend_from_slice(&min_out.to_le_bytes());
    // The string the program logs: its length, nothing.
    data.extend_from_slice(&0u32.to_le_bytes());
    let read = |key: Address| AccountMeta::new_readonly(key, false);
    let write = |key: Address| AccountMeta::new(key, false);
    let a = accounts;
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            read(a.base_token_program),
            read(a.quote_token_program),
            read(ASSOCIATED_TOKEN_PROGRAM),
            read(SYSTEM_PROGRAM),
            write(a.pool),
            AccountMeta::new(a.trader, true),
            read(a.base_mint),
            read(a.quote_mint),
            write(a.base_account),
            write(a.quote_account),
            write(a.base_vault),
            write(a.quote_vault),
            write(a.config),
            read(INSTRUCTIONS_SYSVAR),
            read(FEED_PROGRAM),
            read(SOL_USD_FEED),
        ],
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::program::instruction;

    fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    #[test]
    fn the_data_is_the_discriminator_two_amounts_and_an_empty_string() {
        let accounts = Accounts {
            trader: key(1),
            pool: key(2),
            config: key(3),
            base_mint: key(4),
            quote_mint: key(5),
            base_token_program: key(6),
            quote_token_program: key(7),
            base_vault: key(8),
            quote_vault: key(9),
            base_account: key(10),
            quote_account: key(11),
        };
        let ix = swap(instruction::BUY, &accounts, 7, 5);
        assert_eq!(ix.data.len(), DATA_LEN);
        assert_eq!(&ix.data[..8], &instruction::BUY);
        let at = usize::from(AMOUNT_AT);
        assert_eq!(&ix.data[at..at + 8], &7u64.to_le_bytes());
        let at = usize::from(MIN_OUT_AT);
        assert_eq!(&ix.data[at..at + 8], &5u64.to_le_bytes());
        assert_eq!(&ix.data[24..], &[0, 0, 0, 0]);
        assert_eq!(ix.accounts.len(), 16);
        let signers: Vec<_> = ix.accounts.iter().filter(|m| m.is_signer).collect();
        assert_eq!(signers.len(), 1);
        assert_eq!(signers[0].pubkey, key(1));
        let written: Vec<Address> = ix
            .accounts
            .iter()
            .filter(|m| m.is_writable)
            .map(|m| m.pubkey)
            .collect();
        assert_eq!(
            written,
            [key(2), key(1), key(10), key(11), key(8), key(9), key(3)]
        );
    }
}
