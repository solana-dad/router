//! **The instructions**: `buy_exact_in` and `sell_exact_in`, each an exact
//! input and the least output accepted.
//!
//! ```text
//! amount_in: u64 @8, min_amount_out: u64 @16
//! ```
//!
//! Their accounts, in the program's order, the same both ways: the trader
//! (who signs), the payer (who signs, and pays the rent of any account the
//! program creates), the curve, the coin's mint, the wrapped-SOL mint, the
//! curve's two vaults, the trader's two token accounts, the partner (none:
//! [`crate::program::NO_PARTNER`]) and its partner config, the two token
//! programs, the associated token program, the System program, the event
//! authority and the program.

use dad_token::address::{
    ASSOCIATED_TOKEN_PROGRAM, SYSTEM_PROGRAM, TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT,
};
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, EVENT_AUTHORITY, NO_PARTNER, PROGRAM};

/// The length of the data: the name and two amounts.
pub const DATA_LEN: usize = 24;
/// Where the input sits in the data: what a route's step patches.
pub const AMOUNT_IN_AT: u16 = 8;
/// Where the least output accepted sits: a real minimum, zero included.
pub const MIN_OUT_AT: u16 = 16;

/// The accounts of a trade, each already resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub curve: Address,
    pub base_mint: Address,
    pub base_vault: Address,
    pub quote_vault: Address,
    /// The trader's token account of the coin.
    pub base_account: Address,
    /// The trader's token account of wrapped SOL.
    pub quote_account: Address,
    pub partner_config: Address,
    pub trader: Address,
    pub payer: Address,
}

/// The trade: give `amount_in` (lamports on a buy, coins on a sale),
/// receive `min_out` at least.
pub fn swap(a: &Accounts, buy: bool, amount_in: u64, min_out: u64) -> Instruction {
    let readonly = |key: &Address| AccountMeta::new_readonly(*key, false);
    let writable = |key: &Address| AccountMeta::new(*key, false);
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(if buy {
        &instruction::BUY_EXACT_IN
    } else {
        &instruction::SELL_EXACT_IN
    });
    data.extend_from_slice(&amount_in.to_le_bytes());
    data.extend_from_slice(&min_out.to_le_bytes());
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            AccountMeta::new_readonly(a.trader, true),
            AccountMeta::new(a.payer, true),
            writable(&a.curve),
            readonly(&a.base_mint),
            readonly(&WRAPPED_SOL_MINT),
            writable(&a.base_vault),
            writable(&a.quote_vault),
            writable(&a.base_account),
            writable(&a.quote_account),
            readonly(&NO_PARTNER),
            readonly(&a.partner_config),
            readonly(&TOKEN_2022_PROGRAM),
            readonly(&TOKEN_PROGRAM),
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
    use crate::program::PARTNER_AT;

    /// The amounts sit where the constants say, and the trader and the
    /// payer are the two signers.
    #[test]
    fn the_amounts_sit_where_the_constants_say() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let a = Accounts {
            curve: key(1),
            base_mint: key(2),
            base_vault: key(3),
            quote_vault: key(4),
            base_account: key(5),
            quote_account: key(6),
            partner_config: key(7),
            trader: key(8),
            payer: key(9),
        };
        for (buy, disc) in [
            (true, instruction::BUY_EXACT_IN),
            (false, instruction::SELL_EXACT_IN),
        ] {
            let ix = swap(&a, buy, 7, 9);
            assert_eq!(ix.data.len(), DATA_LEN);
            assert_eq!(ix.data[..8], disc);
            let at = usize::from(AMOUNT_IN_AT);
            assert_eq!(ix.data[at..at + 8], 7u64.to_le_bytes());
            let at = usize::from(MIN_OUT_AT);
            assert_eq!(ix.data[at..at + 8], 9u64.to_le_bytes());
            let signers: Vec<_> = ix.accounts.iter().filter(|m| m.is_signer).collect();
            assert_eq!(signers.len(), 2);
            assert_eq!(ix.accounts.len(), 17);
            assert_eq!(ix.accounts[PARTNER_AT].pubkey, NO_PARTNER);
        }
    }
}
