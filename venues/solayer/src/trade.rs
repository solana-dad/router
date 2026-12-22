//! **The two instructions**, the same ten accounts and one amount.
//!
//! ```text
//! discriminator @0, amount: u64 @8
//! ```
//!
//! Neither carries a least output, and none is needed: a swap pays its
//! amount or fails.

use dad_token::address::{ASSOCIATED_TOKEN_PROGRAM, SYSTEM_PROGRAM, TOKEN_PROGRAM};
use dad_venue::{AccountMeta, Address, Instruction};

use crate::accounts::Vault;
use crate::program::{instruction, PROGRAM};

pub const AMOUNT_IN_AT: u16 = 8;

/// Where the vault and its two mints are among the accounts.
pub const VAULT_AT: usize = 1;
pub const TOKEN_AT: usize = 2;
pub const ASSET_AT: usize = 4;

/// Which way a swap goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// The vault's asset in, its token out.
    Delegate,
    /// Its token in, the asset out.
    Undelegate,
}

/// **A swap of `amount`**, by `trader` between its accounts of the asset
/// and of the vault's token.
pub fn swap(
    vault: Address,
    state: &Vault,
    way: Way,
    trader: Address,
    trader_asset: Address,
    trader_token: Address,
    amount: u64,
) -> Instruction {
    let write = |key| AccountMeta::new(key, false);
    let read = |key| AccountMeta::new_readonly(key, false);
    let name = match way {
        Way::Delegate => instruction::DELEGATE,
        Way::Undelegate => instruction::UNDELEGATE,
    };
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            AccountMeta::new(trader, true),
            read(vault),
            write(state.token),
            write(state.holding),
            read(state.asset),
            write(trader_asset),
            write(trader_token),
            read(TOKEN_PROGRAM),
            read(ASSOCIATED_TOKEN_PROGRAM),
            read(SYSTEM_PROGRAM),
        ],
        data: [&name[..], &amount.to_le_bytes()].concat(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The name and the amount are where the program reads them, and the
    /// trader signs.
    #[test]
    fn the_amount_is_where_the_program_reads_it() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let state = Vault {
            token: key(1),
            asset: key(2),
            holding: key(3),
        };
        for (way, name) in [
            (Way::Delegate, instruction::DELEGATE),
            (Way::Undelegate, instruction::UNDELEGATE),
        ] {
            let ix = swap(key(4), &state, way, key(5), key(6), key(7), 0x0102);
            assert_eq!(ix.data[..8], name);
            assert_eq!(ix.data[8..], 0x0102u64.to_le_bytes());
            assert_eq!((ix.accounts.len(), ix.accounts[0].is_signer), (10, true));
            let named = [VAULT_AT, TOKEN_AT, ASSET_AT].map(|at| ix.accounts[at].pubkey);
            assert_eq!(named, [key(4), key(1), key(2)]);
        }
    }
}
