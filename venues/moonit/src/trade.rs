//! **The instructions**: `buy` and `sell`, the same eleven accounts and the
//! same arguments, two amounts and which of them is pinned.
//!
//! ```text
//! token_amount: u64 @8, collateral_amount: u64 @16, fixed_side: u8 @24, slippage_bps: u64 @25
//! ```
//!
//! With the input pinned (`fixed_side` 0) the input's amount is exact and
//! the other is the least the trade may pay; with the output pinned (1)
//! the output's amount is exact and the other is the most the trade may
//! take. The program widens that limit by `slippage_bps` itself, so a leg
//! writes zero there and the limit it carries is the one the program holds
//! the trade to.

use dad_token::address::{ASSOCIATED_TOKEN_PROGRAM, SYSTEM_PROGRAM, TOKEN_PROGRAM};
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, CONFIG, PROGRAM};

/// The length of the data: the name and the four arguments.
pub const DATA_LEN: usize = 33;
/// Where the coin's amount sits in the data.
pub const TOKEN_AMOUNT_AT: u16 = 8;
/// Where the SOL's amount sits.
pub const COLLATERAL_AMOUNT_AT: u16 = 16;
/// Where the side that is pinned sits, and its two values.
pub const FIXED_SIDE_AT: u16 = 24;
pub const PINS_INPUT: u8 = 0;
pub const PINS_OUTPUT: u8 = 1;
/// Where the slippage the program widens the limit by sits.
pub const SLIPPAGE_AT: u16 = 25;

/// The accounts a trade names, in the order the program takes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    /// The trader: signs, pays SOL on a buy and is paid it on a sale.
    pub sender: Address,
    /// The trader's associated account of the coin.
    pub sender_token_account: Address,
    pub curve: Address,
    pub curve_token_account: Address,
    /// The config's two fee wallets.
    pub dex_fee: Address,
    pub helio_fee: Address,
    pub mint: Address,
}

/// What a trade pins, and its two amounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Amounts {
    /// Spend exactly `lamports`, receive `min_tokens` at least.
    BuyExactIn { lamports: u64, min_tokens: u64 },
    /// Receive exactly `tokens`, spend `max_lamports` at most.
    BuyExactOut { tokens: u64, max_lamports: u64 },
    /// Sell exactly `tokens`, receive `min_lamports` at least.
    SellExactIn { tokens: u64, min_lamports: u64 },
    /// Receive exactly `lamports`, sell `max_tokens` at most.
    SellExactOut { lamports: u64, max_tokens: u64 },
}

impl Amounts {
    /// `(discriminator, token_amount, collateral_amount, fixed_side)`.
    const fn words(self) -> ([u8; 8], u64, u64, u8) {
        match self {
            Amounts::BuyExactIn {
                lamports,
                min_tokens,
            } => (instruction::BUY, min_tokens, lamports, PINS_INPUT),
            Amounts::BuyExactOut {
                tokens,
                max_lamports,
            } => (instruction::BUY, tokens, max_lamports, PINS_OUTPUT),
            Amounts::SellExactIn {
                tokens,
                min_lamports,
            } => (instruction::SELL, tokens, min_lamports, PINS_INPUT),
            Amounts::SellExactOut {
                lamports,
                max_tokens,
            } => (instruction::SELL, max_tokens, lamports, PINS_OUTPUT),
        }
    }

    /// Where the input's amount sits, where the input is pinned.
    pub const fn input_at(self) -> Option<u16> {
        match self {
            Amounts::BuyExactIn { .. } => Some(COLLATERAL_AMOUNT_AT),
            Amounts::SellExactIn { .. } => Some(TOKEN_AMOUNT_AT),
            Amounts::BuyExactOut { .. } | Amounts::SellExactOut { .. } => None,
        }
    }
}

/// The data of a trade, with no slippage for the program to widen the
/// limit by.
pub fn data(amounts: Amounts) -> [u8; DATA_LEN] {
    let (name, tokens, lamports, fixed_side) = amounts.words();
    let mut d = [0u8; DATA_LEN];
    d[..8].copy_from_slice(&name);
    d[8..16].copy_from_slice(&tokens.to_le_bytes());
    d[16..24].copy_from_slice(&lamports.to_le_bytes());
    d[24] = fixed_side;
    d
}

/// **A trade**: `buy` or `sell` as `amounts` says.
pub fn trade(accounts: &Accounts, amounts: Amounts) -> Instruction {
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            AccountMeta::new(accounts.sender, true),
            AccountMeta::new(accounts.sender_token_account, false),
            AccountMeta::new(accounts.curve, false),
            AccountMeta::new(accounts.curve_token_account, false),
            AccountMeta::new(accounts.dex_fee, false),
            AccountMeta::new(accounts.helio_fee, false),
            AccountMeta::new_readonly(accounts.mint, false),
            AccountMeta::new_readonly(CONFIG, false),
            AccountMeta::new_readonly(TOKEN_PROGRAM, false),
            AccountMeta::new_readonly(ASSOCIATED_TOKEN_PROGRAM, false),
            AccountMeta::new_readonly(SYSTEM_PROGRAM, false),
        ],
        data: data(amounts).to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(d: &[u8], at: u16) -> u64 {
        let at = usize::from(at);
        u64::from_le_bytes(d[at..at + 8].try_into().unwrap())
    }

    /// Each of the four trades writes its two amounts where the program
    /// reads them, the side it pins, and no slippage.
    #[test]
    fn the_amounts_are_where_the_program_reads_them() {
        for (amounts, name, tokens, lamports, side) in [
            (
                Amounts::BuyExactIn {
                    lamports: 7,
                    min_tokens: 9,
                },
                instruction::BUY,
                9,
                7,
                PINS_INPUT,
            ),
            (
                Amounts::BuyExactOut {
                    tokens: 11,
                    max_lamports: 13,
                },
                instruction::BUY,
                11,
                13,
                PINS_OUTPUT,
            ),
            (
                Amounts::SellExactIn {
                    tokens: 17,
                    min_lamports: 19,
                },
                instruction::SELL,
                17,
                19,
                PINS_INPUT,
            ),
            (
                Amounts::SellExactOut {
                    lamports: 23,
                    max_tokens: 29,
                },
                instruction::SELL,
                29,
                23,
                PINS_OUTPUT,
            ),
        ] {
            let d = data(amounts);
            assert_eq!(d[..8], name);
            assert_eq!(word(&d, TOKEN_AMOUNT_AT), tokens);
            assert_eq!(word(&d, COLLATERAL_AMOUNT_AT), lamports);
            assert_eq!(d[usize::from(FIXED_SIDE_AT)], side);
            assert_eq!(word(&d, SLIPPAGE_AT), 0);
            assert_eq!(d.len(), usize::from(SLIPPAGE_AT) + 8);
            // The input's amount is where a route writes it.
            match amounts.input_at() {
                Some(at) => assert_eq!(side, PINS_INPUT, "{at}"),
                None => assert_eq!(side, PINS_OUTPUT),
            }
        }
        assert_eq!(
            Amounts::BuyExactIn {
                lamports: 1,
                min_tokens: 0
            }
            .input_at(),
            Some(COLLATERAL_AMOUNT_AT)
        );
        assert_eq!(
            Amounts::SellExactIn {
                tokens: 1,
                min_lamports: 0
            }
            .input_at(),
            Some(TOKEN_AMOUNT_AT)
        );
    }

    /// The eleven accounts, the trader the one signer.
    #[test]
    fn a_trade_names_its_eleven_accounts() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let named = Accounts {
            sender: key(1),
            sender_token_account: key(2),
            curve: key(3),
            curve_token_account: key(4),
            dex_fee: key(5),
            helio_fee: key(6),
            mint: key(7),
        };
        let ix = trade(
            &named,
            Amounts::SellExactIn {
                tokens: 1,
                min_lamports: 0,
            },
        );
        assert_eq!(ix.program_id, PROGRAM);
        let keys: Vec<Address> = ix.accounts.iter().map(|m| m.pubkey).collect();
        assert_eq!(
            keys,
            [
                key(1),
                key(2),
                key(3),
                key(4),
                key(5),
                key(6),
                key(7),
                CONFIG,
                TOKEN_PROGRAM,
                ASSOCIATED_TOKEN_PROGRAM,
                SYSTEM_PROGRAM
            ]
        );
        let signers: Vec<bool> = ix.accounts.iter().map(|m| m.is_signer).collect();
        assert_eq!(
            signers,
            [true, false, false, false, false, false, false, false, false, false, false]
        );
        let writable: Vec<bool> = ix.accounts.iter().map(|m| m.is_writable).collect();
        assert_eq!(
            writable,
            [true, true, true, true, true, true, false, false, false, false, false]
        );
    }
}
