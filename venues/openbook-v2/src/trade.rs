//! The take instruction, byte for byte.

use dad_token::address::{SYSTEM_PROGRAM, TOKEN_PROGRAM};
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, PROGRAM};

/// Discriminator, side, three lot amounts, order type, fill limit.
pub const DATA_LEN: usize = 35;
/// Where the side sits.
pub const SIDE_AT: usize = 8;
/// Where `max_base_lots` and `max_quote_lots` sit in the take.
pub const BASE_LOTS_AT: u16 = 17;
pub const QUOTE_LOTS_AT: u16 = 25;

/// Takes what it can and leaves the rest: a take that fills less, or
/// nothing, succeeds. The build on chain has no order type that fails it
/// (`FillOrKill` came to the source after it: number 5 does not
/// deserialize there).
const IMMEDIATE_OR_CANCEL: u8 = 1;

/// The accounts of a take, in the program's order.
#[derive(Debug, Clone, Copy)]
pub struct Accounts {
    pub trader: Address,
    /// Pays the lamports the program asks of a take that adds events.
    pub payer: Address,
    pub market: Address,
    pub authority: Address,
    pub bids: Address,
    pub asks: Address,
    pub base_vault: Address,
    pub quote_vault: Address,
    pub event_heap: Address,
    pub user_base: Address,
    pub user_quote: Address,
}

/// What a take asks for, in lots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// Sell `lots`, at any price.
    Sell { lots: i64 },
    /// Buy what `quote_lots` pay for, at any price, `most` lots at the
    /// most.
    Buy { most: i64, quote_lots: i64 },
}

/// The take of `order`. `max_quote_lots` is the most a sale may name.
pub fn take(a: &Accounts, order: Order, max_quote_lots: i64) -> Instruction {
    let (side, price, base, quote) = match order {
        Order::Buy { most, quote_lots } => (0, i64::MAX, most, quote_lots),
        Order::Sell { lots } => (1, 1, lots, max_quote_lots),
    };
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(&instruction::PLACE_TAKE_ORDER);
    data.push(side);
    data.extend_from_slice(&price.to_le_bytes());
    data.extend_from_slice(&base.to_le_bytes());
    data.extend_from_slice(&quote.to_le_bytes());
    data.push(IMMEDIATE_OR_CANCEL);
    data.push(u8::MAX);
    // An account the market does not have is named as the program itself.
    let none = AccountMeta::new_readonly(PROGRAM, false);
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            AccountMeta::new(a.trader, true),
            AccountMeta::new(a.payer, true),
            AccountMeta::new(a.market, false),
            AccountMeta::new_readonly(a.authority, false),
            AccountMeta::new(a.bids, false),
            AccountMeta::new(a.asks, false),
            AccountMeta::new(a.base_vault, false),
            AccountMeta::new(a.quote_vault, false),
            AccountMeta::new(a.event_heap, false),
            AccountMeta::new(a.user_base, false),
            AccountMeta::new(a.user_quote, false),
            none.clone(),
            none.clone(),
            AccountMeta::new_readonly(TOKEN_PROGRAM, false),
            AccountMeta::new_readonly(SYSTEM_PROGRAM, false),
            none,
        ],
        data,
    }
}
