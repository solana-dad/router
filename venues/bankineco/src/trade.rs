//! **A swap, as the program's instruction**: `execute_deposit` buys shares,
//! `execute_withdraw` sells them. Both name the same thirteen accounts in
//! the same order, and take one amount: no minimum.

use dad_venue::{AccountMeta, Address, Instruction, Side};

use crate::price::Way;
use crate::program::{instruction, Kept, PROGRAM};

/// The length of the instruction's data: the discriminator, an amount.
pub const DATA_LEN: usize = 16;
/// Where the amount sits in the data: what a route's step patches.
pub const AMOUNT_IN_AT: u16 = 8;

/// The accounts of a swap, each already resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub vault: Address,
    pub kept: Kept,
    /// Whether two tranches hold a part of the vault's value.
    pub tranched: bool,
    pub asset: Side,
    pub share: Side,
    /// The trader: the only signer.
    pub trader: Address,
    /// The trader's own accounts of the asset and of the share.
    pub trader_asset: Address,
    pub trader_share: Address,
}

/// The swap of exactly `amount` that `way` says.
pub fn swap(a: &Accounts, way: Way, amount: u64) -> Instruction {
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(match way {
        Way::Deposit => &instruction::DEPOSIT,
        Way::Withdraw => &instruction::WITHDRAW,
    });
    data.extend_from_slice(&amount.to_le_bytes());
    let read = |key| AccountMeta::new_readonly(key, false);
    let write = |key| AccountMeta::new(key, false);
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            AccountMeta::new_readonly(a.trader, true),
            write(a.vault),
            read(a.kept.oracle),
            // The program's own address says there are none.
            read(if a.tranched { a.kept.tranches } else { PROGRAM }),
            read(a.asset.mint),
            write(a.share.mint),
            write(a.trader_asset),
            write(a.kept.vault_asset),
            write(a.kept.fee_vault),
            write(a.kept.fee_asset),
            write(a.trader_share),
            read(a.asset.token_program),
            read(a.share.token_program),
        ],
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The data is the discriminator and the amount; thirteen accounts,
    /// the trader the only signer; the tranches named where there are
    /// some.
    #[test]
    fn the_data_is_a_discriminator_and_an_amount() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let side = |n| Side {
            mint: key(n),
            token_program: key(n + 1),
            native: false,
        };
        let accounts = Accounts {
            vault: key(1),
            kept: Kept {
                oracle: key(2),
                tranches: key(3),
                fee_vault: key(4),
                vault_asset: key(5),
                fee_asset: key(6),
                tries: 0,
            },
            tranched: true,
            asset: side(10),
            share: side(20),
            trader: key(30),
            trader_asset: key(31),
            trader_share: key(32),
        };
        for (way, tag) in [
            (Way::Deposit, instruction::DEPOSIT),
            (Way::Withdraw, instruction::WITHDRAW),
        ] {
            let ix = swap(&accounts, way, 0x0102_0304_0506_0708);
            assert_eq!(ix.data.len(), DATA_LEN);
            assert_eq!(ix.data[..8], tag);
            assert_eq!(
                ix.data[usize::from(AMOUNT_IN_AT)..],
                0x0102_0304_0506_0708u64.to_le_bytes()
            );
            let signers: Vec<usize> = (0..13).filter(|i| ix.accounts[*i].is_signer).collect();
            let written: Vec<usize> = (0..13).filter(|i| ix.accounts[*i].is_writable).collect();
            assert_eq!(
                (signers, written),
                (vec![0], vec![1, 5, 6, 7, 8, 9, 10]),
                "{way:?}"
            );
            assert_eq!(ix.accounts[3].pubkey, accounts.kept.tranches);
        }
        let plain = Accounts {
            tranched: false,
            ..accounts
        };
        assert_eq!(swap(&plain, Way::Deposit, 1).accounts[3].pubkey, PROGRAM);
    }
}
