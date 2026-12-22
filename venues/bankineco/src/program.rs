//! **The program's address, the addresses it keeps a vault's accounts at,
//! and the discriminators of its swaps**, from the IDL it published on
//! chain.

use dad_token::pda;
use dad_venue::{Address, Side};

/// The program.
pub const PROGRAM: Address = Address::from_str_const("save8RQVPMWNTzU18t3GBvBkN9hT7jsGjiCQ28FpD9H");

/// The first eight bytes of each instruction's data.
pub mod instruction {
    /// `execute_deposit`: the asset in, shares out.
    pub const DEPOSIT: [u8; 8] = [247, 103, 46, 184, 88, 188, 56, 46];
    /// `execute_withdraw`: shares in, the asset out.
    pub const WITHDRAW: [u8; 8] = [255, 93, 15, 141, 187, 94, 246, 162];
}

/// **What the program keeps of a vault besides its own account**, each at
/// an address the vault's makes, and what the program's search for the
/// token accounts among them takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kept {
    /// What its prices were last written from. A swap names it.
    pub oracle: Address,
    /// The value of its two tranches, where it has them.
    pub tranches: Address,
    pub fee_vault: Address,
    /// The accounts of the asset: the vault's and the fee vault's.
    pub vault_asset: Address,
    pub fee_asset: Address,
    /// How many addresses the program tries beyond the first on its way
    /// to those two, at every swap.
    pub tries: u32,
}

impl Kept {
    pub fn of(vault: &Address, asset: &Side) -> Option<Kept> {
        let at = |seed: &[u8]| Some(pda::find(&[seed, vault.as_ref()], &PROGRAM)?.0);
        let fee_vault = at(b"VFEEVAULT")?;
        let (vault_asset, first) = pda::ata_with_bump(vault, &asset.token_program, &asset.mint)?;
        let (fee_asset, second) =
            pda::ata_with_bump(&fee_vault, &asset.token_program, &asset.mint)?;
        Some(Kept {
            oracle: at(b"vault_oracle")?,
            tranches: at(b"vault_tranche")?,
            fee_vault,
            vault_asset,
            fee_asset,
            tries: beyond(first) + beyond(second),
        })
    }
}

/// How many addresses a program tries beyond the first on its way to one
/// of `bump`.
pub fn beyond(bump: u8) -> u32 {
    u32::from(u8::MAX - bump)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_token::address::TOKEN_PROGRAM;

    /// The accounts mainnet's vault of USD* keeps.
    #[test]
    fn a_vaults_accounts_are_at_their_addresses() {
        let key = Address::from_str_const;
        let usdc = Side {
            mint: key("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"),
            token_program: TOKEN_PROGRAM,
            native: false,
        };
        assert_eq!(
            Kept::of(&key("ECJGrTZ6QYMEwiEAnL4oReWF126uc22e9Lojy9qyCjHT"), &usdc),
            Some(Kept {
                oracle: key("2YH9QB7qmEBgekeXH4C36L2dwMPfLdoPi5DDxeTi1kyP"),
                tranches: key("FbsiAonbNrC3EKWMrZxx9iSc5Q7e7zSAkro4tD8dQQJS"),
                fee_vault: key("EAf7PeuCxhMN9gEhE1Gagmj28krmu3wEqCLMbqpSTVqg"),
                vault_asset: key("EgewZEt58TFvMBKKXpfoCT2Vg7JBUAtXXLdzcgmMvh5U"),
                fee_asset: key("CSYjpGjrZZVUDshaCcMZYNB7JNnVHFwNFgzbUeFScSXj"),
                tries: 7,
            })
        );
    }
}
