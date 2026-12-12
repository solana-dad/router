//! What a swap pays, in the program's rounding.
//!
//! A price is quote atoms per base atom, stored times 10^18. Quote for a
//! base size divides by 10^18; base for a quote size multiplies by 10^18
//! first. A full match of a resting order rounds in the taker's favour.
//! A global order ends the walk: the swap that does not name the global
//! accounts stops there too.

use crate::accounts::{self, Market, Order, NIL};

const D18: u128 = 1_000_000_000_000_000_000;

/// Quote atoms for `base_atoms` at `price`. `round_up` is the taker's
/// favour on a full match of the resting order.
pub fn quote_for_base(price: u128, base_atoms: u64, round_up: bool) -> Option<u64> {
    let product = price.checked_mul(u128::from(base_atoms))?;
    let mut quote = product / D18;
    if round_up && product % D18 != 0 {
        quote = quote.checked_add(1)?;
    }
    u64::try_from(quote).ok()
}

/// Base atoms `quote_atoms` buys at `price`. A zero price buys nothing.
pub fn base_for_quote(price: u128, quote_atoms: u64, round_up: bool) -> Option<u64> {
    if price == 0 {
        return Some(0);
    }
    let dividend = D18.checked_mul(u128::from(quote_atoms))?;
    let base = if round_up {
        dividend.div_ceil(price)
    } else {
        dividend / price
    };
    u64::try_from(base).ok()
}

/// A fill: the atoms the trader receives, how many orders it took, and
/// the atoms of the input it spent. An exact-in swap spends no more than
/// its input and transfers only what it spent: where the book ends, or a
/// global order stops the walk, or the last order's rounding leaves some,
/// the rest stays with the trader.
#[derive(Clone, Copy)]
pub struct Fill {
    pub out: u64,
    pub steps: u16,
    pub spent: u64,
}

/// Selling `base_atoms`: walk the bids. The output is quote atoms.
pub fn sell(data: &[u8], market: &Market, base_atoms: u64, slot: u64) -> Option<Fill> {
    walk(data, market.bids_best, base_atoms, slot, false)
}

/// Buying with `quote_atoms`: walk the asks. The output is base atoms.
pub fn buy(data: &[u8], market: &Market, quote_atoms: u64, slot: u64) -> Option<Fill> {
    walk(data, market.asks_best, quote_atoms, slot, true)
}

fn walk(data: &[u8], mut index: u32, amount: u64, slot: u64, buying: bool) -> Option<Fill> {
    let dynamic = data.get(accounts::HEADER_LEN..)?;
    let mut remaining = amount;
    let mut out: u64 = 0;
    let mut steps: u16 = 0;
    while index != NIL {
        let (order, next) = accounts::order_at(dynamic, index)?;
        index = next;
        if order.is_expired(slot) {
            continue;
        }
        if order.is_global() {
            break;
        }
        let (matched_base, quote, done) = matched(&order, remaining, buying)?;
        out = out.checked_add(if buying { matched_base } else { quote })?;
        steps = steps.saturating_add(1);
        remaining = remaining.checked_sub(if buying { quote } else { matched_base })?;
        if done || remaining == 0 {
            break;
        }
    }
    Some(Fill {
        out,
        steps,
        spent: amount - remaining,
    })
}

/// The base and the quote of this order, and whether the walk stops.
fn matched(order: &Order, remaining: u64, buying: bool) -> Option<(u64, u64, bool)> {
    if buying {
        // Rounding down: a full match of the remaining quote is the limit,
        // and the taker's favour is on the quote side of a full order.
        let limit = base_for_quote(order.price, remaining, false)?;
        let matched_base = order.base_atoms.min(limit);
        let full = limit >= order.base_atoms;
        // A partial is the last order, and that one rounds up.
        let quote = quote_for_base(order.price, matched_base, !full)?;
        let done = !full || quote >= remaining;
        Some((matched_base, quote, done))
    } else {
        let matched_base = order.base_atoms.min(remaining);
        let full = remaining >= order.base_atoms;
        // A full match of the resting bid rounds the quote up, in the taker's favour.
        let quote = quote_for_base(order.price, matched_base, full)?;
        Some((matched_base, quote, !full))
    }
}

/// The best price on the side, if an order there is still live.
pub fn best(data: &[u8], index: u32, slot: u64) -> Option<u128> {
    let dynamic = data.get(accounts::HEADER_LEN..)?;
    let mut index = index;
    while index != NIL {
        let (order, next) = accounts::order_at(dynamic, index)?;
        if !order.is_expired(slot)
            && !order.is_global()
            && order.price != 0
            && order.base_atoms != 0
        {
            return Some(order.price);
        }
        if order.is_global() {
            return None;
        }
        index = next;
    }
    None
}

/// `amount` of the base at `price`, rounded as `up` says, or of the quote
/// the other way (`base_in` false).
pub fn at_rate(price: u128, amount: u64, base_in: bool, up: bool) -> Option<u64> {
    if base_in {
        quote_for_base(price, amount, up)
    } else {
        base_for_quote(price, amount, up)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SLOT: u64 = 478_808_628;

    #[test]
    fn the_recorded_book_pays_the_walk() {
        let data = include_bytes!("../tests/data/market.bin");
        let market = Market::decode(data).unwrap();
        let sold = sell(data, &market, 1_000_000_000, SLOT).unwrap();
        assert_eq!(
            (sold.out, sold.steps, sold.spent),
            (59_135_334, 1, 1_000_000_000)
        );
        let sold = sell(data, &market, 3_000_000_000, SLOT).unwrap();
        assert_eq!(
            (sold.out, sold.steps, sold.spent),
            (177_400_507, 2, 3_000_000_000)
        );
        let bought = buy(data, &market, 10_000_000, SLOT).unwrap();
        assert_eq!(
            (bought.out, bought.steps, bought.spent),
            (168_905_194, 1, 10_000_000)
        );
    }

    #[test]
    fn a_walk_past_the_book_spends_less_than_its_input() {
        let data = include_bytes!("../tests/data/market.bin");
        let market = Market::decode(data).unwrap();
        for amount in [1u64 << 50, 1 << 45] {
            let sold = sell(data, &market, amount, SLOT).unwrap();
            assert!(sold.spent < amount && sold.out > 0);
            let bought = buy(data, &market, amount, SLOT).unwrap();
            assert!(bought.spent < amount && bought.out > 0);
        }
    }
}
