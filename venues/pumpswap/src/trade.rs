//! **A swap on a pool, as the program's instruction.**
//!
//! Two families of instructions swap on a pool, with the same prices and
//! the same checks:
//!
//! - **the second** (`buy_exact_quote_in_v2`, `buy_v2`, `sell_v2`):
//!   seventeen accounts and 24 bytes. The protocol and creator fees stay
//!   in the pool's quote vault until they are swept, so no fee recipient
//!   is named. Every pool but one of a coin that pays cashback trades with
//!   these;
//! - **the first** (`buy_exact_quote_in`, `buy`, `sell`): the swaps of a
//!   coin that pays cashback, which the second family refuses. They name
//!   the protocol fee recipient and the coin creator's vault, and after
//!   their own accounts the ones the pool's kind asks for.
//!
//! Both sides of a pool are token accounts: a pool quoted in SOL takes and
//! pays wrapped SOL.

use dad_token::address::{ASSOCIATED_TOKEN_PROGRAM, SYSTEM_PROGRAM};
use dad_venue::{AccountMeta, Address, Instruction, TokenAccount};

use crate::program::{
    instruction, EVENT_AUTHORITY, FEE_CONFIG, FEE_PROGRAM, GLOBAL_CONFIG,
    GLOBAL_VOLUME_ACCUMULATOR, PROGRAM,
};

/// Which of the three swaps, with its two amounts as the program reads
/// them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Amounts {
    /// Spend exactly `quote`; receive at least `min_base`.
    BuyExactIn { quote: u64, min_base: u64 },
    /// Receive exactly `base`; spend at most `max_quote`.
    BuyExactOut { base: u64, max_quote: u64 },
    /// Sell exactly `base`; receive at least `min_quote`.
    Sell { base: u64, min_quote: u64 },
}

impl Amounts {
    const fn pair(self) -> (u64, u64) {
        match self {
            Amounts::BuyExactIn { quote, min_base } => (quote, min_base),
            Amounts::BuyExactOut { base, max_quote } => (base, max_quote),
            Amounts::Sell { base, min_quote } => (base, min_quote),
        }
    }

    const fn is_buy(self) -> bool {
        !matches!(self, Amounts::Sell { .. })
    }

    fn data(self, discriminator: [u8; 8]) -> Vec<u8> {
        let (first, second) = self.pair();
        let mut data = Vec::with_capacity(25);
        data.extend_from_slice(&discriminator);
        data.extend_from_slice(&first.to_le_bytes());
        data.extend_from_slice(&second.to_le_bytes());
        data
    }

    /// The 24 bytes of the second family's instruction.
    pub fn second_family(self) -> Vec<u8> {
        self.data(match self {
            Amounts::BuyExactIn { .. } => instruction::BUY_EXACT_QUOTE_IN_V2,
            Amounts::BuyExactOut { .. } => instruction::BUY_V2,
            Amounts::Sell { .. } => instruction::SELL_V2,
        })
    }

    /// The bytes of the first family's instruction: 24 for a sale, and for
    /// a buy one more, which asks the program to count the trader's volume.
    /// It is written clear: the `swap` program's config takes this
    /// instruction's second amount for a minimum only where that byte is
    /// ([`crate::MODULE`]'s row).
    pub fn first_family(self) -> Vec<u8> {
        let mut data = self.data(match self {
            Amounts::BuyExactIn { .. } => instruction::BUY_EXACT_QUOTE_IN,
            Amounts::BuyExactOut { .. } => instruction::BUY,
            Amounts::Sell { .. } => instruction::SELL,
        });
        if self.is_buy() {
            data.push(0);
        }
        data
    }
}

/// Where the first amount of an instruction sits in its data: after the
/// discriminator.
pub const FIRST_AMOUNT_AT: u16 = 8;

/// The accounts of a swap that are not the program's own, each already
/// resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub pool: Address,
    /// The trader: the only signer.
    pub trader: Address,
    pub base_mint: Address,
    pub quote_mint: Address,
    pub base_token_program: Address,
    pub quote_token_program: Address,
    /// The token account of the base the swap takes from (a sale) or pays
    /// into (a buy).
    pub user_base: Address,
    /// The token account of the quote the swap takes from (a buy) or pays
    /// into (a sale).
    pub user_quote: Address,
    /// The pool's two vaults.
    pub pool_base: Address,
    pub pool_quote: Address,
    pub user_volume_accumulator: Address,
    /// The buyback wallet's token account of the quote.
    pub buyback_quote: Address,
}

/// What the first family names on top of [`Accounts`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FirstFamily {
    pub protocol_fee_recipient: Address,
    pub protocol_fee_recipient_quote: Address,
    /// Who owns the coin creator's vault, and the vault: its token account
    /// of the quote.
    pub creator_vault_authority: Address,
    pub creator_vault_quote: Address,
    pub buyback_wallet: Address,
    /// The token account of the quote of the trader's volume accumulator,
    /// on a pool of a coin that pays cashback.
    pub accumulator_quote: Option<Address>,
    /// [`pool_v2`](crate::program::pool_v2), on a pool with a coin
    /// creator.
    pub pool_v2: Option<Address>,
}

fn readonly(key: &Address) -> AccountMeta {
    AccountMeta::new_readonly(*key, false)
}

fn writable(key: &Address) -> AccountMeta {
    AccountMeta::new(*key, false)
}

/// The most accounts an instruction of either family names.
const ACCOUNTS_MOST: usize = 28;

/// The nine accounts both families start with, in a list with room for
/// the rest.
fn head(a: &Accounts) -> Vec<AccountMeta> {
    let mut accounts = Vec::with_capacity(ACCOUNTS_MOST);
    accounts.extend([
        writable(&a.pool),
        AccountMeta::new(a.trader, true),
        readonly(&GLOBAL_CONFIG),
        readonly(&a.base_mint),
        readonly(&a.quote_mint),
        writable(&a.user_base),
        writable(&a.user_quote),
        writable(&a.pool_base),
        writable(&a.pool_quote),
    ]);
    accounts
}

/// A swap of the second family: `buy_exact_quote_in_v2`, `buy_v2` or
/// `sell_v2`, the same seventeen accounts in the same order.
pub fn second_family(a: &Accounts, amounts: Amounts) -> Instruction {
    let mut accounts = head(a);
    accounts.extend([
        readonly(&a.base_token_program),
        readonly(&a.quote_token_program),
        readonly(&SYSTEM_PROGRAM),
        writable(&a.user_volume_accumulator),
        readonly(&FEE_CONFIG),
        writable(&a.buyback_quote),
        readonly(&EVENT_AUTHORITY),
        readonly(&PROGRAM),
    ]);
    Instruction {
        program_id: PROGRAM,
        accounts,
        data: amounts.second_family(),
    }
}

/// A swap of the first family. A buy names twenty-three accounts of its
/// own and a sale twenty-one: the same list without the two volume
/// accumulators. After them, in this order: on a pool of a coin that pays
/// cashback the accumulator's token account of the quote (and, on a sale,
/// the accumulator); on a pool with a coin creator, its
/// [`pool_v2`](crate::program::pool_v2); the buyback wallet and its token
/// account of the quote.
pub fn first_family(a: &Accounts, more: &FirstFamily, amounts: Amounts) -> Instruction {
    let mut accounts = head(a);
    accounts.extend([
        readonly(&more.protocol_fee_recipient),
        writable(&more.protocol_fee_recipient_quote),
        readonly(&a.base_token_program),
        readonly(&a.quote_token_program),
        readonly(&SYSTEM_PROGRAM),
        readonly(&ASSOCIATED_TOKEN_PROGRAM),
        readonly(&EVENT_AUTHORITY),
        readonly(&PROGRAM),
        writable(&more.creator_vault_quote),
        readonly(&more.creator_vault_authority),
    ]);
    if amounts.is_buy() {
        accounts.extend([
            readonly(&GLOBAL_VOLUME_ACCUMULATOR),
            writable(&a.user_volume_accumulator),
        ]);
    }
    accounts.extend([readonly(&FEE_CONFIG), readonly(&FEE_PROGRAM)]);
    if let Some(accumulator_quote) = &more.accumulator_quote {
        accounts.push(writable(accumulator_quote));
        if !amounts.is_buy() {
            accounts.push(writable(&a.user_volume_accumulator));
        }
    }
    if let Some(pool_v2) = &more.pool_v2 {
        accounts.push(readonly(pool_v2));
    }
    accounts.extend([readonly(&more.buyback_wallet), writable(&a.buyback_quote)]);
    Instruction {
        program_id: PROGRAM,
        accounts,
        data: amounts.first_family(),
    }
}

/// `init_user_volume_accumulator`: creates the account the program keeps
/// of `trader`'s volume, paid by `payer`. A wallet's first swap needs it.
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

/// **What a pool's account lacks of the rent of its whole length, sent to
/// it ahead of the swap**: a transfer of `lamports` from `payer` to
/// `pool`, by the System program. A swap that extends a pool of an
/// earlier layout takes what the account then lacks from the trader's
/// lamports; an account that lacks nothing by then is extended at no
/// cost, and the payer has paid it.
pub fn pay_the_pools_rent(payer: &Address, pool: &Address, lamports: u64) -> Instruction {
    // The System program's `Transfer`: its number, then the lamports.
    let mut data = Vec::with_capacity(12);
    data.extend_from_slice(&2u32.to_le_bytes());
    data.extend_from_slice(&lamports.to_le_bytes());
    Instruction {
        program_id: SYSTEM_PROGRAM,
        accounts: vec![AccountMeta::new(*payer, true), writable(pool)],
        data,
    }
}

/// A token account a swap needs to exist.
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
            pool: key(1),
            trader: key(2),
            base_mint: key(3),
            quote_mint: key(4),
            base_token_program: key(5),
            quote_token_program: key(6),
            user_base: key(7),
            user_quote: key(8),
            pool_base: key(9),
            pool_quote: key(10),
            user_volume_accumulator: key(11),
            buyback_quote: key(12),
        }
    }

    fn more(cashback: bool, coin_creator: bool) -> FirstFamily {
        FirstFamily {
            protocol_fee_recipient: key(20),
            protocol_fee_recipient_quote: key(21),
            creator_vault_authority: key(22),
            creator_vault_quote: key(23),
            buyback_wallet: key(24),
            accumulator_quote: cashback.then_some(key(25)),
            pool_v2: coin_creator.then_some(key(26)),
        }
    }

    /// (key, signer, writable) of every account, in order.
    fn metas(ix: &Instruction) -> Vec<(Address, bool, bool)> {
        ix.accounts
            .iter()
            .map(|m| (m.pubkey, m.is_signer, m.is_writable))
            .collect()
    }

    const R: (bool, bool) = (false, false);
    const W: (bool, bool) = (false, true);

    fn flat(list: &[(Address, (bool, bool))]) -> Vec<(Address, bool, bool)> {
        list.iter().map(|(k, (s, w))| (*k, *s, *w)).collect()
    }

    const BUY_IN: Amounts = Amounts::BuyExactIn {
        quote: 0x0102,
        min_base: 0x0304,
    };
    const BUY_OUT: Amounts = Amounts::BuyExactOut {
        base: 0x0102,
        max_quote: 0x0304,
    };
    const SELL: Amounts = Amounts::Sell {
        base: 0x0102,
        min_quote: 0x0304,
    };

    /// The bytes of each of the six instructions: its discriminator, then
    /// the amount the swap pins, then its limit; and on a buy of the first
    /// family one byte more, clear.
    #[test]
    fn the_data_is_the_discriminator_and_the_two_amounts() {
        let cases = [
            (
                BUY_IN,
                instruction::BUY_EXACT_QUOTE_IN_V2,
                instruction::BUY_EXACT_QUOTE_IN,
            ),
            (BUY_OUT, instruction::BUY_V2, instruction::BUY),
            (SELL, instruction::SELL_V2, instruction::SELL),
        ];
        for (amounts, second, first) in cases {
            let data = amounts.second_family();
            assert_eq!(data.len(), 24);
            assert_eq!(data[..8], second);
            assert_eq!(data[8..16], 0x0102u64.to_le_bytes());
            assert_eq!(data[16..24], 0x0304u64.to_le_bytes());
            let at = usize::from(FIRST_AMOUNT_AT);
            assert_eq!(data[at..at + 8], 0x0102u64.to_le_bytes());
            let older = amounts.first_family();
            assert_eq!(older[..8], first);
            assert_eq!(older[8..24], data[8..24]);
            if amounts.is_buy() {
                assert_eq!(older[24..], [0]);
            } else {
                assert_eq!(older.len(), 24);
            }
        }
        assert!(BUY_IN.is_buy() && BUY_OUT.is_buy() && !SELL.is_buy());
    }

    /// The seventeen accounts of the second family, in the program's
    /// order: the trader is the only signer, and the eight accounts the
    /// swap moves are the only ones it may write.
    #[test]
    fn a_swap_of_the_second_family_names_its_seventeen_accounts_in_order() {
        let a = accounts();
        let expected = flat(&[
            (a.pool, W),
            (a.trader, (true, true)),
            (GLOBAL_CONFIG, R),
            (a.base_mint, R),
            (a.quote_mint, R),
            (a.user_base, W),
            (a.user_quote, W),
            (a.pool_base, W),
            (a.pool_quote, W),
            (a.base_token_program, R),
            (a.quote_token_program, R),
            (SYSTEM_PROGRAM, R),
            (a.user_volume_accumulator, W),
            (FEE_CONFIG, R),
            (a.buyback_quote, W),
            (EVENT_AUTHORITY, R),
            (PROGRAM, R),
        ]);
        assert_eq!(expected.len(), 17);
        for amounts in [BUY_IN, BUY_OUT, SELL] {
            let ix = second_family(&a, amounts);
            assert_eq!(ix.program_id, PROGRAM);
            assert_eq!(metas(&ix), expected);
            assert_eq!(ix.data, amounts.second_family());
        }
    }

    /// A buy of the first family on a pool with a coin creator and no
    /// cashback: its twenty-three accounts, then the pool's second address
    /// and the buyback wallet with its token account.
    #[test]
    fn a_buy_of_the_first_family_names_its_accounts_in_order() {
        let (a, m) = (accounts(), more(false, true));
        let own = [
            (a.pool, W),
            (a.trader, (true, true)),
            (GLOBAL_CONFIG, R),
            (a.base_mint, R),
            (a.quote_mint, R),
            (a.user_base, W),
            (a.user_quote, W),
            (a.pool_base, W),
            (a.pool_quote, W),
            (m.protocol_fee_recipient, R),
            (m.protocol_fee_recipient_quote, W),
            (a.base_token_program, R),
            (a.quote_token_program, R),
            (SYSTEM_PROGRAM, R),
            (ASSOCIATED_TOKEN_PROGRAM, R),
            (EVENT_AUTHORITY, R),
            (PROGRAM, R),
            (m.creator_vault_quote, W),
            (m.creator_vault_authority, R),
            (GLOBAL_VOLUME_ACCUMULATOR, R),
            (a.user_volume_accumulator, W),
            (FEE_CONFIG, R),
            (FEE_PROGRAM, R),
        ];
        assert_eq!(own.len(), 23);
        let tail = [(key(26), R), (m.buyback_wallet, R), (a.buyback_quote, W)];
        for amounts in [BUY_IN, BUY_OUT] {
            let ix = first_family(&a, &m, amounts);
            assert_eq!(ix.program_id, PROGRAM);
            assert_eq!(metas(&ix), flat(&[&own[..], &tail[..]].concat()));
            assert_eq!(ix.data, amounts.first_family());
        }
        // A coin that pays cashback: the accumulator's token account
        // first, writable. A pool with no coin creator: no second address.
        let ix = first_family(&a, &more(true, true), BUY_IN);
        let cashback = [
            (key(25), W),
            (key(26), R),
            (m.buyback_wallet, R),
            (a.buyback_quote, W),
        ];
        assert_eq!(metas(&ix), flat(&[&own[..], &cashback[..]].concat()));
        let ix = first_family(&a, &more(false, false), BUY_IN);
        assert_eq!(metas(&ix), flat(&[&own[..], &tail[1..]].concat()));
        assert_eq!(ix.accounts.len(), 25);
    }

    /// A sale of the first family: twenty-one accounts of its own, the
    /// buy's without the two volume accumulators; on a pool of a coin that
    /// pays cashback the accumulator's token account and the accumulator
    /// follow them.
    #[test]
    fn a_sale_of_the_first_family_names_its_accounts_in_order() {
        let (a, m) = (accounts(), more(true, true));
        let own = [
            (a.pool, W),
            (a.trader, (true, true)),
            (GLOBAL_CONFIG, R),
            (a.base_mint, R),
            (a.quote_mint, R),
            (a.user_base, W),
            (a.user_quote, W),
            (a.pool_base, W),
            (a.pool_quote, W),
            (m.protocol_fee_recipient, R),
            (m.protocol_fee_recipient_quote, W),
            (a.base_token_program, R),
            (a.quote_token_program, R),
            (SYSTEM_PROGRAM, R),
            (ASSOCIATED_TOKEN_PROGRAM, R),
            (EVENT_AUTHORITY, R),
            (PROGRAM, R),
            (m.creator_vault_quote, W),
            (m.creator_vault_authority, R),
            (FEE_CONFIG, R),
            (FEE_PROGRAM, R),
        ];
        assert_eq!(own.len(), 21);
        let cashback = [
            (key(25), W),
            (a.user_volume_accumulator, W),
            (key(26), R),
            (m.buyback_wallet, R),
            (a.buyback_quote, W),
        ];
        let ix = first_family(&a, &m, SELL);
        assert_eq!(metas(&ix), flat(&[&own[..], &cashback[..]].concat()));
        assert_eq!(ix.data, SELL.first_family());
        // No cashback: neither of the two; no coin creator: no second
        // address.
        let ix = first_family(&a, &more(false, true), SELL);
        assert_eq!(metas(&ix), flat(&[&own[..], &cashback[2..]].concat()));
        let ix = first_family(&a, &more(false, false), SELL);
        assert_eq!(metas(&ix), flat(&[&own[..], &cashback[3..]].concat()));
        assert_eq!(ix.accounts.len(), 23);
    }

    /// What a pool lacks is sent by the System program's transfer: the
    /// payer signs and gives, the pool's account receives, twelve bytes
    /// say how much.
    #[test]
    fn the_pools_rent_is_a_transfer_from_the_payer() {
        let ix = pay_the_pools_rent(&key(40), &key(5), 0x0102_0304_0506_0708);
        assert_eq!(ix.program_id, SYSTEM_PROGRAM);
        assert_eq!(metas(&ix), [(key(40), true, true), (key(5), false, true)]);
        assert_eq!(ix.data, [2, 0, 0, 0, 8, 7, 6, 5, 4, 3, 2, 1]);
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
