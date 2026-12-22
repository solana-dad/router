//! **A swap on a pool, as the program's instruction** (`swap_v2`): an
//! exact input and the least output accepted. The direction is which mint
//! the instruction names first.

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_token::pda;
use dad_venue::{AccountMeta, Address, Instruction, Side};

use crate::accounts::VaultState;

use crate::program::{instruction, PROGRAM, VAULT_PROGRAM};

/// The length of the instruction's data: the discriminator, an input
/// that is there (`Some`) and the least output.
pub const DATA_LEN: usize = 25;
/// Where the tag of the optional input sits: one, an input is named.
pub const SOME_AT: u8 = 8;
/// Where the input sits in the data: what a route's step patches.
pub const AMOUNT_IN_AT: u16 = 9;
/// Where the least output accepted sits: a real minimum, of what reaches
/// the trader.
pub const MIN_OUT_AT: u16 = 17;

/// The accounts of a swap, each already resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    /// The trader: the only signer.
    pub trader: Address,
    pub mint_in: Address,
    pub mint_out: Address,
    /// The token account the swap takes from, and the one it pays into.
    pub source: Address,
    pub destination: Address,
    /// The vault's token accounts of the input and of the output.
    pub vault_in: Address,
    pub vault_out: Address,
    /// The beneficiary's token account of the output: its share of the
    /// fee.
    pub beneficiary_out: Address,
    pub pool: Address,
    /// The address the pool program withdraws from the vault as.
    pub withdraw_authority: Address,
    pub vault: Address,
    /// The address the vault signs its token accounts as.
    pub vault_authority: Address,
}

/// **The accounts of a swap of `gives` for `receives`** on `pool`, whose
/// tokens sit in `vault`: the wallets' and the vault's associated token
/// accounts, and the beneficiary's of the output. `None` where an address
/// cannot be derived.
#[allow(clippy::too_many_arguments)]
pub fn accounts_of(
    trader: Address,
    recipient: Address,
    gives: &Side,
    receives: &Side,
    pool: Address,
    vault: Address,
    state: &VaultState,
    vault_authority: Address,
) -> Option<Accounts> {
    let ata = |owner: &Address, side: &Side| pda::ata(owner, &side.token_program, &side.mint);
    Some(Accounts {
        trader,
        mint_in: gives.mint,
        mint_out: receives.mint,
        source: ata(&trader, gives)?,
        destination: ata(&recipient, receives)?,
        vault_in: ata(&vault_authority, gives)?,
        vault_out: ata(&vault_authority, receives)?,
        beneficiary_out: ata(&state.beneficiary, receives)?,
        pool,
        withdraw_authority: state.withdraw_authority,
        vault,
        vault_authority,
    })
}

/// The swap: give exactly `amount_in`, receive at least `min_out`.
pub fn swap(a: &Accounts, amount_in: u64, min_out: u64) -> Instruction {
    swap_on(PROGRAM, a, amount_in, min_out)
}

/// The swap on `program`: stabble's weighted-swap program takes the same
/// instruction, of the same accounts, as its stable-swap program.
pub fn swap_on(program: Address, a: &Accounts, amount_in: u64, min_out: u64) -> Instruction {
    let readonly = |key: &Address| AccountMeta::new_readonly(*key, false);
    let writable = |key: &Address| AccountMeta::new(*key, false);
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(&instruction::SWAP_V2);
    data.push(1);
    data.extend_from_slice(&amount_in.to_le_bytes());
    data.extend_from_slice(&min_out.to_le_bytes());
    Instruction {
        program_id: program,
        accounts: vec![
            AccountMeta::new_readonly(a.trader, true),
            readonly(&a.mint_in),
            readonly(&a.mint_out),
            writable(&a.source),
            writable(&a.destination),
            writable(&a.vault_in),
            writable(&a.vault_out),
            writable(&a.beneficiary_out),
            writable(&a.pool),
            readonly(&a.withdraw_authority),
            readonly(&a.vault),
            readonly(&a.vault_authority),
            readonly(&VAULT_PROGRAM),
            readonly(&TOKEN_PROGRAM),
            readonly(&TOKEN_2022_PROGRAM),
        ],
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The data: the discriminator, `Some`, then the two amounts where the
    /// constants say; fifteen accounts, the trader the only signer.
    #[test]
    fn the_data_is_a_discriminator_and_two_amounts() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let accounts = Accounts {
            trader: key(1),
            mint_in: key(2),
            mint_out: key(3),
            source: key(4),
            destination: key(5),
            vault_in: key(6),
            vault_out: key(7),
            beneficiary_out: key(8),
            pool: key(9),
            withdraw_authority: key(10),
            vault: key(11),
            vault_authority: key(12),
        };
        let ix = swap(&accounts, 0x0102_0304_0506_0708, 0x1112_1314_1516_1718);
        assert_eq!(ix.data.len(), DATA_LEN);
        assert_eq!(ix.data[..8], instruction::SWAP_V2);
        assert_eq!(ix.data[usize::from(SOME_AT)], 1);
        let (amount, min) = (usize::from(AMOUNT_IN_AT), usize::from(MIN_OUT_AT));
        assert_eq!(
            ix.data[amount..amount + 8],
            0x0102_0304_0506_0708u64.to_le_bytes()
        );
        assert_eq!(
            ix.data[min..min + 8],
            0x1112_1314_1516_1718u64.to_le_bytes()
        );
        assert_eq!(ix.accounts.len(), 15);
        let signers: Vec<_> = ix
            .accounts
            .iter()
            .filter(|m| m.is_signer)
            .map(|m| m.pubkey)
            .collect();
        assert_eq!(signers, [key(1)]);
        assert!(ix.accounts[8].is_writable && !ix.accounts[9].is_writable);
    }
}
