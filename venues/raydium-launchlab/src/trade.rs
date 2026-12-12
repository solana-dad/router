//! **A swap on a curve, as the program's instructions.**
//!
//! The program has four, one a side and a pin: `buy_exact_in`,
//! `buy_exact_out`, `sell_exact_in` and `sell_exact_out`. Each takes two
//! amounts and a sharer's fee rate: with the input pinned the first
//! amount is what the trader gives and the second the least it accepts;
//! with the output pinned the first is what the trader receives and the
//! second the most it gives. The rate is a sharer's cut on top of the
//! venue's fees, paid into an account named first among the accounts that
//! follow the instruction's own; the module's legs write zero and name
//! none.
//!
//! The fifteen accounts are the same for all four, the coin's side first:
//! the direction is the instruction, not the order of the trader's token
//! accounts. Three more follow, which the program asks of every swap now:
//! the System program, and the two token accounts the platform's fee and
//! the creator's are paid into.

use dad_token::address::SYSTEM_PROGRAM;
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, AUTHORITY, EVENT_AUTHORITY, PROGRAM};

/// The length of a swap's data: the discriminator, two amounts, the rate.
pub const DATA_LEN: usize = 32;
/// Where the first amount sits in the data: after the discriminator.
pub const FIRST_AMOUNT_AT: u16 = 8;
/// Where the second amount sits.
pub const SECOND_AMOUNT_AT: u16 = 16;
/// Where the sharer's fee rate sits.
pub const SHARE_FEE_RATE_AT: u16 = 24;

/// The two amounts of a swap, as the program reads them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Amounts {
    /// Give exactly `amount_in`; receive at least `min_out`.
    ExactIn { amount_in: u64, min_out: u64 },
    /// Receive exactly `amount_out`; give at most `max_in`.
    ExactOut { amount_out: u64, max_in: u64 },
}

/// The accounts of a swap that are not the program's own, each already
/// resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    /// The trader: the only signer.
    pub trader: Address,
    pub global_config: Address,
    pub platform_config: Address,
    pub pool: Address,
    /// The trader's side: the token account of the coin, then the one of
    /// the quote, whichever of the two the swap takes from.
    pub base_token_account: Address,
    pub quote_token_account: Address,
    /// The curve's side: the coin, then the quote.
    pub base_vault: Address,
    pub quote_vault: Address,
    pub base_mint: Address,
    pub quote_mint: Address,
    pub base_token_program: Address,
    pub quote_token_program: Address,
    /// Where the platform's fee and the creator's are paid.
    pub platform_fee_vault: Address,
    pub creator_fee_vault: Address,
}

/// The accounts of a swap, in the program's order.
pub fn metas(a: &Accounts) -> Vec<AccountMeta> {
    let readonly = |key: &Address| AccountMeta::new_readonly(*key, false);
    let writable = |key: &Address| AccountMeta::new(*key, false);
    vec![
        AccountMeta::new(a.trader, true),
        readonly(&AUTHORITY),
        readonly(&a.global_config),
        readonly(&a.platform_config),
        writable(&a.pool),
        writable(&a.base_token_account),
        writable(&a.quote_token_account),
        writable(&a.base_vault),
        writable(&a.quote_vault),
        readonly(&a.base_mint),
        readonly(&a.quote_mint),
        readonly(&a.base_token_program),
        readonly(&a.quote_token_program),
        readonly(&EVENT_AUTHORITY),
        readonly(&PROGRAM),
        readonly(&SYSTEM_PROGRAM),
        writable(&a.platform_fee_vault),
        writable(&a.creator_fee_vault),
    ]
}

/// **A swap**: a buy where `buy`, a sale otherwise, with its amounts and
/// no sharer.
pub fn swap(a: &Accounts, buy: bool, amounts: Amounts) -> Instruction {
    let (discriminator, first, second) = match (buy, amounts) {
        (true, Amounts::ExactIn { amount_in, min_out }) => {
            (instruction::BUY_EXACT_IN, amount_in, min_out)
        }
        (true, Amounts::ExactOut { amount_out, max_in }) => {
            (instruction::BUY_EXACT_OUT, amount_out, max_in)
        }
        (false, Amounts::ExactIn { amount_in, min_out }) => {
            (instruction::SELL_EXACT_IN, amount_in, min_out)
        }
        (false, Amounts::ExactOut { amount_out, max_in }) => {
            (instruction::SELL_EXACT_OUT, amount_out, max_in)
        }
    };
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(&discriminator);
    data.extend_from_slice(&first.to_le_bytes());
    data.extend_from_slice(&second.to_le_bytes());
    data.extend_from_slice(&0u64.to_le_bytes());
    Instruction {
        program_id: PROGRAM,
        accounts: metas(a),
        data,
    }
}

/// **The lamports another payer sends the trader ahead of the swap**:
/// what the swap takes from the trader as the rent of the fee vaults it
/// creates. The System program's `Transfer`.
pub fn pay_ahead(payer: &Address, trader: &Address, lamports: u64) -> Instruction {
    let mut data = Vec::with_capacity(12);
    data.extend_from_slice(&2u32.to_le_bytes());
    data.extend_from_slice(&lamports.to_le_bytes());
    Instruction {
        program_id: SYSTEM_PROGRAM,
        accounts: vec![
            AccountMeta::new(*payer, true),
            AccountMeta::new(*trader, false),
        ],
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    fn accounts() -> Accounts {
        Accounts {
            trader: key(1),
            global_config: key(2),
            platform_config: key(3),
            pool: key(4),
            base_token_account: key(5),
            quote_token_account: key(6),
            base_vault: key(7),
            quote_vault: key(8),
            base_mint: key(9),
            quote_mint: key(10),
            base_token_program: key(11),
            quote_token_program: key(12),
            platform_fee_vault: key(13),
            creator_fee_vault: key(14),
        }
    }

    /// The eighteen accounts in the program's order, with the trader the
    /// only signer and nothing writable but the trader, the curve, the
    /// four token accounts that move and the two fee vaults.
    #[test]
    fn a_swap_names_eighteen_accounts_in_the_programs_order() {
        let ix = swap(
            &accounts(),
            true,
            Amounts::ExactIn {
                amount_in: 1,
                min_out: 2,
            },
        );
        let named: Vec<(Address, bool, bool)> = ix
            .accounts
            .iter()
            .map(|m| (m.pubkey, m.is_signer, m.is_writable))
            .collect();
        assert_eq!(
            named,
            [
                (key(1), true, true),
                (AUTHORITY, false, false),
                (key(2), false, false),
                (key(3), false, false),
                (key(4), false, true),
                (key(5), false, true),
                (key(6), false, true),
                (key(7), false, true),
                (key(8), false, true),
                (key(9), false, false),
                (key(10), false, false),
                (key(11), false, false),
                (key(12), false, false),
                (EVENT_AUTHORITY, false, false),
                (PROGRAM, false, false),
                (SYSTEM_PROGRAM, false, false),
                (key(13), false, true),
                (key(14), false, true),
            ]
        );
        assert_eq!(ix.program_id, PROGRAM);
    }

    /// Each side and pin is its own instruction, with its two amounts in
    /// their places and a sharer's rate of zero.
    #[test]
    fn each_side_and_pin_is_its_instruction() {
        for (buy, amounts, discriminator) in [
            (
                true,
                Amounts::ExactIn {
                    amount_in: 7,
                    min_out: 9,
                },
                instruction::BUY_EXACT_IN,
            ),
            (
                true,
                Amounts::ExactOut {
                    amount_out: 7,
                    max_in: 9,
                },
                instruction::BUY_EXACT_OUT,
            ),
            (
                false,
                Amounts::ExactIn {
                    amount_in: 7,
                    min_out: 9,
                },
                instruction::SELL_EXACT_IN,
            ),
            (
                false,
                Amounts::ExactOut {
                    amount_out: 7,
                    max_in: 9,
                },
                instruction::SELL_EXACT_OUT,
            ),
        ] {
            let ix = swap(&accounts(), buy, amounts);
            assert_eq!(ix.data.len(), DATA_LEN);
            assert_eq!(ix.data[..8], discriminator);
            let word = |at: u16| {
                let at = usize::from(at);
                u64::from_le_bytes(ix.data[at..at + 8].try_into().unwrap())
            };
            assert_eq!(
                (
                    word(FIRST_AMOUNT_AT),
                    word(SECOND_AMOUNT_AT),
                    word(SHARE_FEE_RATE_AT)
                ),
                (7, 9, 0)
            );
        }
    }
}
