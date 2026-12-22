//! **The instructions**: `buy` and `sell`, each an exact input and the
//! least output accepted.
//!
//! ```text
//! amount_in: u64 @8, min_out: u64 @16
//! ```
//!
//! Their accounts, in the program's order, the same both ways: the trader
//! (who signs), the market, its vault, its creator's claim, the team's vault
//! of the collateral, the market's reflection vault, the coin's mint, the
//! collateral's, the trader's token account of the collateral and of the
//! coin, the collateral's token program, Token-2022, the associated token
//! program, the System program, the event authority and the program.

use dad_token::address::{ASSOCIATED_TOKEN_PROGRAM, SYSTEM_PROGRAM, TOKEN_2022_PROGRAM};
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, EVENT_AUTHORITY, PROGRAM};

/// The length of the data: the name and two amounts.
pub const DATA_LEN: usize = 24;
/// Where the input sits in the data: what a route's step patches.
pub const AMOUNT_IN_AT: u16 = 8;
/// Where the least output accepted sits: a real minimum, zero included.
pub const MIN_OUT_AT: u16 = 16;

/// The accounts of a trade, each already resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub trader: Address,
    pub market: Address,
    pub vault: Address,
    pub creator_claim: Address,
    pub team_vault: Address,
    pub reflection_vault: Address,
    pub coin: Address,
    pub collateral: Address,
    pub collateral_program: Address,
    /// The trader's token account of the collateral.
    pub cash_account: Address,
    /// The trader's token account of the coin.
    pub coin_account: Address,
}

/// The trade: give `amount_in` (collateral on a buy, coins on a sale),
/// receive `min_out` at least.
pub fn swap(a: &Accounts, buy: bool, amount_in: u64, min_out: u64) -> Instruction {
    let readonly = |key: &Address| AccountMeta::new_readonly(*key, false);
    let writable = |key: &Address| AccountMeta::new(*key, false);
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(if buy {
        &instruction::BUY
    } else {
        &instruction::SELL
    });
    data.extend_from_slice(&amount_in.to_le_bytes());
    data.extend_from_slice(&min_out.to_le_bytes());
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            AccountMeta::new(a.trader, true),
            writable(&a.market),
            writable(&a.vault),
            writable(&a.creator_claim),
            writable(&a.team_vault),
            writable(&a.reflection_vault),
            writable(&a.coin),
            readonly(&a.collateral),
            writable(&a.cash_account),
            writable(&a.coin_account),
            readonly(&a.collateral_program),
            readonly(&TOKEN_2022_PROGRAM),
            readonly(&ASSOCIATED_TOKEN_PROGRAM),
            readonly(&SYSTEM_PROGRAM),
            readonly(&EVENT_AUTHORITY),
            readonly(&PROGRAM),
        ],
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The amounts sit where the constants say, and the trader is the one
    /// signer.
    #[test]
    fn the_amounts_sit_where_the_constants_say() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let a = Accounts {
            trader: key(1),
            market: key(2),
            vault: key(3),
            creator_claim: key(4),
            team_vault: key(5),
            reflection_vault: key(6),
            coin: key(7),
            collateral: key(8),
            collateral_program: key(9),
            cash_account: key(10),
            coin_account: key(11),
        };
        for (buy, disc) in [(true, instruction::BUY), (false, instruction::SELL)] {
            let ix = swap(&a, buy, 7, 9);
            assert_eq!(ix.data.len(), DATA_LEN);
            assert_eq!(ix.data[..8], disc);
            let at = usize::from(AMOUNT_IN_AT);
            assert_eq!(ix.data[at..at + 8], 7u64.to_le_bytes());
            let at = usize::from(MIN_OUT_AT);
            assert_eq!(ix.data[at..at + 8], 9u64.to_le_bytes());
            assert_eq!(ix.accounts.iter().filter(|m| m.is_signer).count(), 1);
            assert_eq!(ix.accounts.len(), 16);
        }
    }
}
