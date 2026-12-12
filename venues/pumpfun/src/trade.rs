//! **A trade on a curve, as the program's instruction.**
//!
//! Two families of instructions trade a curve, with the same prices and the
//! same checks:
//!
//! - **V3** (`buy_exact_quote_in_v3`, `buy_v3`, `sell_v3`): seventeen
//!   accounts. The fees stay on the curve until they are swept, so no fee
//!   recipient is named. Every coin but one that pays cashback trades with
//!   these, and only these go on past a curve's last token.
//! - **V2** (`buy_exact_quote_in_v2`, `buy_v2`, `sell_v2`): the trades of a
//!   coin that pays cashback, which the V3 ones refuse. They name the fee
//!   recipient and the creator's vault.
//!
//! Every instruction is built as 24 bytes: the discriminator and two
//! amounts. The buys have a third, optional argument that lets a buy past
//! the curve's last token be filled in part; it is left off, which the
//! program reads as not given.

use dad_token::address::{ASSOCIATED_TOKEN_PROGRAM, SYSTEM_PROGRAM};
use dad_venue::{AccountMeta, Address, Instruction, TokenAccount};

use crate::program::{
    instruction, EVENT_AUTHORITY, FEE_CONFIG, FEE_PROGRAM, GLOBAL, GLOBAL_VOLUME_ACCUMULATOR,
    PROGRAM,
};

/// Which of the three trades, with its two amounts as the program reads
/// them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Amounts {
    /// Spend exactly `quote`; receive at least `min_tokens`.
    BuyExactIn { quote: u64, min_tokens: u64 },
    /// Receive exactly `tokens`; spend at most `max_quote`.
    BuyExactOut { tokens: u64, max_quote: u64 },
    /// Sell exactly `tokens`; receive at least `min_quote`.
    Sell { tokens: u64, min_quote: u64 },
}

impl Amounts {
    /// The 24 bytes of the instruction, for the V3 family or the V2 one.
    pub fn data(self, v3: bool) -> Vec<u8> {
        let (discriminator, first, second) = match (self, v3) {
            (Amounts::BuyExactIn { quote, min_tokens }, true) => {
                (instruction::BUY_EXACT_QUOTE_IN_V3, quote, min_tokens)
            }
            (Amounts::BuyExactIn { quote, min_tokens }, false) => {
                (instruction::BUY_EXACT_QUOTE_IN_V2, quote, min_tokens)
            }
            (Amounts::BuyExactOut { tokens, max_quote }, true) => {
                (instruction::BUY_V3, tokens, max_quote)
            }
            (Amounts::BuyExactOut { tokens, max_quote }, false) => {
                (instruction::BUY_V2, tokens, max_quote)
            }
            (Amounts::Sell { tokens, min_quote }, true) => {
                (instruction::SELL_V3, tokens, min_quote)
            }
            (Amounts::Sell { tokens, min_quote }, false) => {
                (instruction::SELL_V2, tokens, min_quote)
            }
        };
        let mut data = Vec::with_capacity(24);
        data.extend_from_slice(&discriminator);
        data.extend_from_slice(&first.to_le_bytes());
        data.extend_from_slice(&second.to_le_bytes());
        data
    }

    const fn is_buy(self) -> bool {
        !matches!(self, Amounts::Sell { .. })
    }
}

/// Where the first amount of an instruction sits in its data: after the
/// discriminator.
pub const FIRST_AMOUNT_AT: u16 = 8;

/// The accounts of a trade that are not the program's own, each already
/// resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub mint: Address,
    /// Wrapped SOL on a curve quoted in SOL.
    pub quote_mint: Address,
    pub base_token_program: Address,
    pub quote_token_program: Address,
    pub curve: Address,
    /// The curve's token accounts of the mint and of the quote.
    pub curve_base: Address,
    pub curve_quote: Address,
    /// The trader: the only signer.
    pub trader: Address,
    /// The token account of the mint the trade takes from (a sale) or pays
    /// into (a buy).
    pub user_base: Address,
    /// The token account of the quote the trade takes from (a buy) or pays
    /// into (a sale). On a curve quoted in SOL the program does not use it.
    pub user_quote: Address,
    pub user_volume_accumulator: Address,
    /// The buyback wallet itself on a curve quoted in SOL, its token
    /// account of the quote elsewhere.
    pub buyback: Address,
}

/// What the V2 trades name on top of [`Accounts`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V2Accounts {
    pub fee_recipient: Address,
    pub fee_recipient_quote: Address,
    /// The buyback wallet, and its token account of the quote.
    pub buyback_wallet: Address,
    pub buyback_quote: Address,
    pub creator_vault: Address,
    pub creator_vault_quote: Address,
    pub sharing_config: Address,
    pub user_volume_accumulator_quote: Address,
}

fn readonly(key: &Address) -> AccountMeta {
    AccountMeta::new_readonly(*key, false)
}

fn writable(key: &Address) -> AccountMeta {
    AccountMeta::new(*key, false)
}

/// A V3 trade: `buy_exact_quote_in_v3`, `buy_v3` or `sell_v3`, the same
/// seventeen accounts in the same order.
pub fn v3(a: &Accounts, amounts: Amounts) -> Instruction {
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            readonly(&GLOBAL),
            readonly(&a.mint),
            readonly(&a.quote_mint),
            readonly(&a.base_token_program),
            readonly(&a.quote_token_program),
            writable(&a.curve),
            writable(&a.curve_base),
            writable(&a.curve_quote),
            AccountMeta::new(a.trader, true),
            writable(&a.user_base),
            writable(&a.user_quote),
            writable(&a.user_volume_accumulator),
            readonly(&FEE_CONFIG),
            writable(&a.buyback),
            readonly(&SYSTEM_PROGRAM),
            readonly(&EVENT_AUTHORITY),
            readonly(&PROGRAM),
        ],
        data: amounts.data(true),
    }
}

/// A V2 trade: `buy_exact_quote_in_v2` and `buy_v2` take twenty-seven
/// accounts, `sell_v2` the same without the global volume accumulator.
pub fn v2(a: &Accounts, more: &V2Accounts, amounts: Amounts) -> Instruction {
    let mut accounts = vec![
        readonly(&GLOBAL),
        readonly(&a.mint),
        readonly(&a.quote_mint),
        readonly(&a.base_token_program),
        readonly(&a.quote_token_program),
        readonly(&ASSOCIATED_TOKEN_PROGRAM),
        writable(&more.fee_recipient),
        writable(&more.fee_recipient_quote),
        writable(&more.buyback_wallet),
        writable(&more.buyback_quote),
        writable(&a.curve),
        writable(&a.curve_base),
        writable(&a.curve_quote),
        AccountMeta::new(a.trader, true),
        writable(&a.user_base),
        writable(&a.user_quote),
        writable(&more.creator_vault),
        writable(&more.creator_vault_quote),
        readonly(&more.sharing_config),
    ];
    if amounts.is_buy() {
        accounts.push(readonly(&GLOBAL_VOLUME_ACCUMULATOR));
    }
    accounts.extend([
        writable(&a.user_volume_accumulator),
        writable(&more.user_volume_accumulator_quote),
        readonly(&FEE_CONFIG),
        readonly(&FEE_PROGRAM),
        readonly(&SYSTEM_PROGRAM),
        readonly(&EVENT_AUTHORITY),
        readonly(&PROGRAM),
    ]);
    Instruction {
        program_id: PROGRAM,
        accounts,
        data: amounts.data(false),
    }
}

/// `init_user_volume_accumulator`: creates the account the program keeps
/// of `trader`'s volume, paid by `payer`. A wallet's first trade needs it.
pub fn init_user_volume_accumulator(
    payer: &Address,
    trader: &Address,
    accumulator: &Address,
) -> Instruction {
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            AccountMeta::new(*payer, true),
            readonly(trader),
            writable(accumulator),
            readonly(&SYSTEM_PROGRAM),
            readonly(&EVENT_AUTHORITY),
            readonly(&PROGRAM),
        ],
        data: instruction::INIT_USER_VOLUME_ACCUMULATOR.to_vec(),
    }
}

/// **What a curve lacks of its rent, sent to it ahead of the trade**: a
/// transfer of `lamports` from `payer` to `curve`, by the System program.
/// A trade takes what its curve lacks from the trader's lamports; a curve
/// that lacks nothing by then takes none, and the payer has paid it.
pub fn pay_the_curves_rent(payer: &Address, curve: &Address, lamports: u64) -> Instruction {
    // The System program's `Transfer`: its number, then the lamports.
    let mut data = Vec::with_capacity(12);
    data.extend_from_slice(&2u32.to_le_bytes());
    data.extend_from_slice(&lamports.to_le_bytes());
    Instruction {
        program_id: SYSTEM_PROGRAM,
        accounts: vec![AccountMeta::new(*payer, true), writable(curve)],
        data,
    }
}

/// A token account a trade needs to exist.
pub(crate) fn token_account(
    address: Address,
    owner: Address,
    mint: Address,
    token_program: Address,
) -> TokenAccount {
    TokenAccount {
        address,
        owner,
        mint,
        token_program,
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
            mint: key(1),
            quote_mint: key(2),
            base_token_program: key(3),
            quote_token_program: key(4),
            curve: key(5),
            curve_base: key(6),
            curve_quote: key(7),
            trader: key(8),
            user_base: key(9),
            user_quote: key(10),
            user_volume_accumulator: key(11),
            buyback: key(12),
        }
    }

    fn more() -> V2Accounts {
        V2Accounts {
            fee_recipient: key(20),
            fee_recipient_quote: key(21),
            buyback_wallet: key(22),
            buyback_quote: key(23),
            creator_vault: key(24),
            creator_vault_quote: key(25),
            sharing_config: key(26),
            user_volume_accumulator_quote: key(27),
        }
    }

    /// (key, signer, writable) of every account, in order.
    fn metas(ix: &Instruction) -> Vec<(Address, bool, bool)> {
        ix.accounts
            .iter()
            .map(|m| (m.pubkey, m.is_signer, m.is_writable))
            .collect()
    }

    /// What a curve lacks is sent by the System program's transfer: the
    /// payer signs and gives, the curve receives, twelve bytes say how
    /// much.
    #[test]
    fn the_curves_rent_is_a_transfer_from_the_payer() {
        let ix = pay_the_curves_rent(&key(40), &key(5), 0x0102_0304_0506_0708);
        assert_eq!(ix.program_id, SYSTEM_PROGRAM);
        assert_eq!(metas(&ix), [(key(40), true, true), (key(5), false, true)]);
        assert_eq!(ix.data, [2, 0, 0, 0, 8, 7, 6, 5, 4, 3, 2, 1]);
    }

    /// The 24 bytes of each of the six instructions: its discriminator,
    /// then the amount the trade pins, then its limit.
    #[test]
    fn the_data_is_the_discriminator_and_the_two_amounts() {
        let cases = [
            (
                Amounts::BuyExactIn {
                    quote: 0x0102,
                    min_tokens: 0x0304,
                },
                instruction::BUY_EXACT_QUOTE_IN_V3,
                instruction::BUY_EXACT_QUOTE_IN_V2,
            ),
            (
                Amounts::BuyExactOut {
                    tokens: 0x0102,
                    max_quote: 0x0304,
                },
                instruction::BUY_V3,
                instruction::BUY_V2,
            ),
            (
                Amounts::Sell {
                    tokens: 0x0102,
                    min_quote: 0x0304,
                },
                instruction::SELL_V3,
                instruction::SELL_V2,
            ),
        ];
        for (amounts, v3_discriminator, v2_discriminator) in cases {
            for (is_v3, discriminator) in [(true, v3_discriminator), (false, v2_discriminator)] {
                let data = amounts.data(is_v3);
                assert_eq!(data.len(), 24);
                assert_eq!(data[..8], discriminator);
                assert_eq!(data[8..16], 0x0102u64.to_le_bytes());
                assert_eq!(data[16..24], 0x0304u64.to_le_bytes());
                let at = usize::from(FIRST_AMOUNT_AT);
                assert_eq!(data[at..at + 8], 0x0102u64.to_le_bytes());
            }
        }
    }

    /// The seventeen accounts of a V3 trade, in the program's order: the
    /// trader is the only signer, and the eight accounts the trade moves
    /// are the only ones it may write.
    #[test]
    fn a_v3_trade_names_its_seventeen_accounts_in_order() {
        let a = accounts();
        let (r, w) = ((false, false), (false, true));
        let expected: Vec<(Address, bool, bool)> = [
            (GLOBAL, r),
            (a.mint, r),
            (a.quote_mint, r),
            (a.base_token_program, r),
            (a.quote_token_program, r),
            (a.curve, w),
            (a.curve_base, w),
            (a.curve_quote, w),
            (a.trader, (true, true)),
            (a.user_base, w),
            (a.user_quote, w),
            (a.user_volume_accumulator, w),
            (FEE_CONFIG, r),
            (a.buyback, w),
            (SYSTEM_PROGRAM, r),
            (EVENT_AUTHORITY, r),
            (PROGRAM, r),
        ]
        .into_iter()
        .map(|(key, (signer, writable))| (key, signer, writable))
        .collect();
        for amounts in [
            Amounts::BuyExactIn {
                quote: 1,
                min_tokens: 1,
            },
            Amounts::Sell {
                tokens: 1,
                min_quote: 1,
            },
        ] {
            let ix = v3(&a, amounts);
            assert_eq!(ix.program_id, PROGRAM);
            assert_eq!(metas(&ix), expected);
        }
    }

    /// A V2 buy names twenty-seven accounts and a V2 sale twenty-six: the
    /// same list without the global volume accumulator.
    #[test]
    fn a_v2_trade_names_its_accounts_in_order() {
        let (a, m) = (accounts(), more());
        let (r, w) = ((false, false), (false, true));
        let head = [
            (GLOBAL, r),
            (a.mint, r),
            (a.quote_mint, r),
            (a.base_token_program, r),
            (a.quote_token_program, r),
            (ASSOCIATED_TOKEN_PROGRAM, r),
            (m.fee_recipient, w),
            (m.fee_recipient_quote, w),
            (m.buyback_wallet, w),
            (m.buyback_quote, w),
            (a.curve, w),
            (a.curve_base, w),
            (a.curve_quote, w),
            (a.trader, (true, true)),
            (a.user_base, w),
            (a.user_quote, w),
            (m.creator_vault, w),
            (m.creator_vault_quote, w),
            (m.sharing_config, r),
        ];
        let tail = [
            (a.user_volume_accumulator, w),
            (m.user_volume_accumulator_quote, w),
            (FEE_CONFIG, r),
            (FEE_PROGRAM, r),
            (SYSTEM_PROGRAM, r),
            (EVENT_AUTHORITY, r),
            (PROGRAM, r),
        ];
        let flat = |list: Vec<(Address, (bool, bool))>| -> Vec<(Address, bool, bool)> {
            list.into_iter().map(|(k, (s, w))| (k, s, w)).collect()
        };
        let mut buy = head.to_vec();
        buy.push((GLOBAL_VOLUME_ACCUMULATOR, r));
        buy.extend(tail);
        let bought = v2(
            &a,
            &m,
            Amounts::BuyExactOut {
                tokens: 1,
                max_quote: 1,
            },
        );
        assert_eq!(bought.accounts.len(), 27);
        assert_eq!(metas(&bought), flat(buy));
        let mut sale = head.to_vec();
        sale.extend(tail);
        let sold = v2(
            &a,
            &m,
            Amounts::Sell {
                tokens: 1,
                min_quote: 1,
            },
        );
        assert_eq!(sold.accounts.len(), 26);
        assert_eq!(metas(&sold), flat(sale));
    }

    #[test]
    fn the_accumulator_is_created_by_the_payer_for_the_trader() {
        let ix = init_user_volume_accumulator(&key(1), &key(2), &key(3));
        assert_eq!(ix.program_id, PROGRAM);
        assert_eq!(ix.data, instruction::INIT_USER_VOLUME_ACCUMULATOR);
        assert_eq!(
            metas(&ix),
            vec![
                (key(1), true, true),
                (key(2), false, false),
                (key(3), false, true),
                (SYSTEM_PROGRAM, false, false),
                (EVENT_AUTHORITY, false, false),
                (PROGRAM, false, false),
            ]
        );
    }
}
