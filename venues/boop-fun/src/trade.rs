//! **The instructions**: `buy_token` and `sell_token`, each an exact input
//! and the least output accepted.
//!
//! ```text
//! amount: u64 @8, amount_out_min: u64 @16
//! ```
//!
//! A buy's accounts, in the program's order: the coin's mint, the curve,
//! its fee vault, its token vault, its SOL vault, the token account the
//! coins are paid into, the buyer (who signs and pays the lamports), the
//! config, the vault authority, the wrapped-SOL mint, and the system,
//! token and associated token programs. A sale's: the mint, the curve and
//! its three vaults, the seller's token account, the seller (who signs),
//! the wallet the lamports are paid to, the config, and the three
//! programs. The IDL marks a buy's token account read-only; the transfer
//! into it needs it writable, and the leg says so.

use dad_token::address::{
    ASSOCIATED_TOKEN_PROGRAM, SYSTEM_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT,
};
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, CONFIG, PROGRAM, VAULT_AUTHORITY};

/// The length of the data: the name and two amounts.
pub const DATA_LEN: usize = 24;
/// Where the input sits in the data: what a route's step patches.
pub const AMOUNT_IN_AT: u16 = 8;
/// Where the least output accepted sits: a real minimum, zero included.
pub const MIN_OUT_AT: u16 = 16;

/// The accounts of a trade, each already resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub mint: Address,
    pub curve: Address,
    pub curve_vault: Address,
    pub sol_vault: Address,
    pub fees_vault: Address,
    /// The trader: the one signer, who pays a buy's lamports or a sale's
    /// tokens.
    pub trader: Address,
    /// The trader's token account of the coin: a sale's source.
    pub trader_token_account: Address,
    /// Where the output goes: a buy's token account of the coin, a sale's
    /// wallet.
    pub destination: Address,
}

fn data(disc: [u8; 8], amount_in: u64, min_out: u64) -> Vec<u8> {
    let mut d = Vec::with_capacity(DATA_LEN);
    d.extend_from_slice(&disc);
    d.extend_from_slice(&amount_in.to_le_bytes());
    d.extend_from_slice(&min_out.to_le_bytes());
    d
}

/// The buy: pay exactly `lamports` (less where they fill the curve),
/// receive `min_tokens` at least.
pub fn buy(a: &Accounts, lamports: u64, min_tokens: u64) -> Instruction {
    let readonly = |key: &Address| AccountMeta::new_readonly(*key, false);
    let writable = |key: &Address| AccountMeta::new(*key, false);
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            readonly(&a.mint),
            writable(&a.curve),
            writable(&a.fees_vault),
            writable(&a.curve_vault),
            writable(&a.sol_vault),
            writable(&a.destination),
            AccountMeta::new(a.trader, true),
            readonly(&CONFIG),
            readonly(&VAULT_AUTHORITY),
            readonly(&WRAPPED_SOL_MINT),
            readonly(&SYSTEM_PROGRAM),
            readonly(&TOKEN_PROGRAM),
            readonly(&ASSOCIATED_TOKEN_PROGRAM),
        ],
        data: data(instruction::BUY, lamports, min_tokens),
    }
}

/// The sale: give exactly `tokens`, receive `min_lamports` at least.
pub fn sell(a: &Accounts, tokens: u64, min_lamports: u64) -> Instruction {
    let readonly = |key: &Address| AccountMeta::new_readonly(*key, false);
    let writable = |key: &Address| AccountMeta::new(*key, false);
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            readonly(&a.mint),
            writable(&a.curve),
            writable(&a.fees_vault),
            writable(&a.curve_vault),
            writable(&a.sol_vault),
            writable(&a.trader_token_account),
            AccountMeta::new(a.trader, true),
            writable(&a.destination),
            readonly(&CONFIG),
            readonly(&SYSTEM_PROGRAM),
            readonly(&TOKEN_PROGRAM),
            readonly(&ASSOCIATED_TOKEN_PROGRAM),
        ],
        data: data(instruction::SELL, tokens, min_lamports),
    }
}

/// `lamports` sent from `payer` to `to`: the System program's `Transfer`.
pub fn send(payer: &Address, to: &Address, lamports: u64) -> Instruction {
    let mut data = Vec::with_capacity(12);
    data.extend_from_slice(&2u32.to_le_bytes());
    data.extend_from_slice(&lamports.to_le_bytes());
    Instruction {
        program_id: SYSTEM_PROGRAM,
        accounts: vec![AccountMeta::new(*payer, true), AccountMeta::new(*to, false)],
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accounts() -> Accounts {
        let key = |n: u8| Address::new_from_array([n; 32]);
        Accounts {
            mint: key(1),
            curve: key(2),
            curve_vault: key(3),
            sol_vault: key(4),
            fees_vault: key(5),
            trader: key(6),
            trader_token_account: key(7),
            destination: key(8),
        }
    }

    /// The amounts sit where the constants say, and the trader is the one
    /// signer of each instruction.
    #[test]
    fn the_amounts_and_the_signer_are_where_they_are_said_to_be() {
        let a = accounts();
        for (ix, disc) in [
            (buy(&a, 7, 9), instruction::BUY),
            (sell(&a, 7, 9), instruction::SELL),
        ] {
            assert_eq!(ix.data.len(), DATA_LEN);
            assert_eq!(ix.data[..8], disc);
            let at = |at: u16| u64::from_le_bytes(ix.data[at as usize..][..8].try_into().unwrap());
            assert_eq!((at(AMOUNT_IN_AT), at(MIN_OUT_AT)), (7, 9));
            let signers: Vec<_> = ix.accounts.iter().filter(|m| m.is_signer).collect();
            assert_eq!(signers.len(), 1);
            assert_eq!(signers[0].pubkey, a.trader);
        }
        assert_eq!(buy(&a, 1, 1).accounts.len(), 13);
        assert_eq!(sell(&a, 1, 1).accounts.len(), 12);
    }
}
