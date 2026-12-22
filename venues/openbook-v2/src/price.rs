//! What a take fills, in the program's lots and rounding.
//!
//! A price is a whole number of quote lots for a base lot, so no fill
//! rounds: what does not make a lot stays with the trader. The program
//! keeps a taker fee's room out of a buy's budget, and settles the trader
//! on what was filled and the makers' rebates alone: a take is charged no
//! more than that (`conformance/tests/openbook_v2.rs`).
//!
//! Nothing here allocates.

use crate::accounts::{Order, Unreadable};

const SCALE: i128 = 1_000_000;
/// The expired orders a take removes on its way. Past them it steps over.
const EXPIRED_REMOVED: u32 = 5;
/// The most resting orders a take fills here. The program counts them in a
/// byte, and a transaction has compute for no more than this.
pub const MAX_FILLS: u32 = 100;

/// The lots and the fees of a market, as [`Terms::of`] accepted them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Terms {
    pub base_lot: i64,
    pub quote_lot: i64,
    taker_fee: i64,
    /// Millionths of a fill that its maker is paid by the taker.
    rebate: i64,
}

impl Terms {
    /// `None` where the program could not have made the market: a lot
    /// below one atom, a fee over the whole, a rebate over the fee.
    pub fn of(base_lot: i64, quote_lot: i64, maker_fee: i64, taker_fee: i64) -> Option<Terms> {
        let rebate = maker_fee.checked_neg()?.max(0);
        (base_lot > 0
            && quote_lot > 0
            && i128::from(taker_fee) <= SCALE
            && rebate <= taker_fee.max(0)
            && taker_fee >= 0)
            .then_some(Terms {
                base_lot,
                quote_lot,
                taker_fee,
                rebate,
            })
    }

    /// The base lots in `atoms`, as the program takes them.
    pub fn base_lots(&self, atoms: u64) -> Option<i64> {
        i64::try_from(atoms / self.base_lot.unsigned_abs())
            .ok()
            .filter(|lots| *lots <= self.max_base_lots())
    }

    /// The quote lots in `atoms`, as the program takes them.
    pub fn quote_lots(&self, atoms: u64) -> Option<i64> {
        i64::try_from(atoms / self.quote_lot.unsigned_abs())
            .ok()
            .filter(|lots| *lots <= self.max_quote_lots())
    }

    /// The most base lots an order may name.
    pub const fn max_base_lots(&self) -> i64 {
        i64::MAX / self.base_lot
    }

    /// The most quote lots an order may name.
    pub const fn max_quote_lots(&self) -> i64 {
        i64::MAX / self.quote_lot
    }

    /// What of a buy's quote lots is matched: the program keeps the taker
    /// fee's room.
    fn budget(&self, lots: i64) -> i64 {
        let kept = i128::from(lots) * SCALE / (SCALE + i128::from(self.taker_fee));
        // No more than `lots`: the fee is not below zero.
        i64::try_from(kept).unwrap_or(lots)
    }
}

/// What a take filled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Take {
    pub base_lots: i64,
    /// What the makers are paid for them, before the rebates.
    pub quote_atoms: u64,
    /// The makers' rebates, in atoms of the quote.
    pub rebate: u64,
    /// The price of the last order filled.
    pub worst: i64,
    pub fills: u32,
    /// The events it adds to the heap: a fill each, and one for each
    /// expired order removed.
    pub events: u32,
}

/// Why a take is not one the module quotes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// The side of the book does not read.
    Unreadable,
    /// The orders do not fill the amount, or more than [`MAX_FILLS`]
    /// would.
    Depth,
}

impl From<Unreadable> for Stop {
    fn from(_: Unreadable) -> Stop {
        Stop::Unreadable
    }
}

/// Sell `lots` of the base into `bids`, all of them.
pub fn sell(
    terms: &Terms,
    bids: impl Iterator<Item = Result<Order, Unreadable>>,
    lots: i64,
) -> Result<Take, Stop> {
    fill(terms, bids, lots, terms.max_quote_lots(), true)
}

/// Buy with `lots` of the quote from `asks`, until no more of the base
/// can be paid.
pub fn buy(
    terms: &Terms,
    asks: impl Iterator<Item = Result<Order, Unreadable>>,
    lots: i64,
) -> Result<Take, Stop> {
    fill(
        terms,
        asks,
        terms.max_base_lots(),
        terms.budget(lots),
        false,
    )
}

fn fill(
    terms: &Terms,
    orders: impl Iterator<Item = Result<Order, Unreadable>>,
    mut base: i64,
    mut quote: i64,
    selling: bool,
) -> Result<Take, Stop> {
    let mut take = Take {
        base_lots: 0,
        quote_atoms: 0,
        rebate: 0,
        worst: 0,
        fills: 0,
        events: 0,
    };
    let mut removed = 0;
    // Whether the walk ended for want of orders.
    let mut dry = true;
    for order in orders {
        if base == 0 || quote == 0 {
            dry = false;
            break;
        }
        let order = order?;
        if order.expired {
            if removed < EXPIRED_REMOVED {
                removed += 1;
                take.events += 1;
            }
            continue;
        }
        let affordable = quote / order.price;
        if affordable == 0 {
            dry = false;
            break;
        }
        if take.fills == MAX_FILLS {
            return Err(Stop::Depth);
        }
        let lots = base.min(order.quantity).min(affordable);
        // Within `quote`, and so are all of them together: their atoms fit
        // an `i64`.
        let paid = lots * order.price;
        base -= lots;
        quote -= paid;
        let atoms = i128::from(paid) * i128::from(terms.quote_lot);
        take.base_lots += lots;
        take.quote_atoms += atoms as u64;
        take.rebate += (atoms * i128::from(terms.rebate) / SCALE) as u64;
        take.worst = order.price;
        take.fills += 1;
        take.events += 1;
    }
    let filled = if selling {
        base == 0
    } else {
        // A buy ends where the next lot costs more than is left. Out of
        // orders, that is a lot at the last price.
        !dry || base == 0 || quote < take.worst
    };
    if filled && take.base_lots > 0 {
        Ok(take)
    } else {
        Err(Stop::Depth)
    }
}

/// The price of the best order that still stands.
pub fn best(
    orders: impl Iterator<Item = Result<Order, Unreadable>>,
) -> Result<Option<i64>, Unreadable> {
    for order in orders {
        let order = order?;
        if !order.expired {
            return Ok(Some(order.price));
        }
    }
    Ok(None)
}

/// What `atoms` are worth at `price`, rounded up or down: atoms of the
/// base in quote, or of the quote in base. `None` past a `u64`.
pub fn at_rate(terms: &Terms, price: i64, atoms: u64, of_base: bool, up: bool) -> Option<u64> {
    let base = u128::from(terms.base_lot.unsigned_abs());
    // Below 2^126.
    let quote = u128::from(price.unsigned_abs()) * u128::from(terms.quote_lot.unsigned_abs());
    let (by, over) = if of_base {
        (quote, base)
    } else {
        (base, quote)
    };
    let scaled = u128::from(atoms).checked_mul(by)?;
    let worth = if up {
        scaled.div_ceil(over)
    } else {
        scaled / over
    };
    u64::try_from(worth).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FREE: Terms = Terms {
        base_lot: 1_000,
        quote_lot: 1,
        taker_fee: 0,
        rebate: 0,
    };

    fn order(price: i64, quantity: i64) -> Result<Order, Unreadable> {
        Ok(Order {
            price,
            quantity,
            expired: false,
        })
    }

    const EXPIRED: Result<Order, Unreadable> = Ok(Order {
        price: 1,
        quantity: 1,
        expired: true,
    });

    #[test]
    fn a_sale_fills_every_lot_or_is_no_take() {
        let bids = || [order(10, 5), order(9, 5)].into_iter();
        let take = sell(&FREE, bids(), 7).unwrap();
        assert_eq!((take.base_lots, take.quote_atoms, take.worst), (7, 68, 9));
        assert_eq!((take.fills, take.events), (2, 2));
        assert_eq!(sell(&FREE, bids(), 10).unwrap().quote_atoms, 95);
        assert_eq!(sell(&FREE, bids(), 11), Err(Stop::Depth));
        assert_eq!(sell(&FREE, bids(), 0), Err(Stop::Depth));
    }

    #[test]
    fn a_buy_ends_where_the_next_lot_is_not_paid() {
        let asks = || [order(10, 5), order(20, 5)].into_iter();
        let bought = |lots| buy(&FREE, asks(), lots).map(|t| (t.base_lots, t.quote_atoms));
        assert_eq!(bought(9), Err(Stop::Depth));
        assert_eq!(bought(69), Ok((5, 50)));
        assert_eq!(bought(70), Ok((6, 70)));
        assert_eq!(bought(169), Ok((10, 150)));
        // One more lot would be paid, and no order is left to sell it.
        assert_eq!(bought(170), Err(Stop::Depth));
    }

    /// Five expired orders are removed, an event each. The others are
    /// stepped over.
    #[test]
    fn expired_orders_add_five_events_at_most() {
        let bids = std::iter::repeat_n(EXPIRED, 8).chain([order(10, 5)]);
        let take = sell(&FREE, bids, 5).unwrap();
        assert_eq!((take.fills, take.events), (1, 6));
        // Behind the last fill none is reached.
        let take = sell(&FREE, [order(10, 5), EXPIRED].into_iter(), 5).unwrap();
        assert_eq!(take.events, 1);
    }

    #[test]
    fn a_take_past_the_most_fills_is_no_take() {
        let bids = |n| std::iter::repeat_n(order(10, 1), n);
        assert!(sell(&FREE, bids(200), 100).is_ok());
        assert_eq!(sell(&FREE, bids(200), 101), Err(Stop::Depth));
    }

    #[test]
    fn a_market_the_program_does_not_make_has_no_terms() {
        assert!(Terms::of(1, 1, -200, 400).is_some());
        assert!(Terms::of(1, 1, 1_000_000, 1_000_000).is_some());
        for (base, quote, maker, taker) in [
            (0, 1, 0, 0),
            (1, 0, 0, 0),
            (1, 1, 0, -1),
            (1, 1, -5, 4),
            (1, 1, 0, 1_000_001),
            (1, 1, i64::MIN, 0),
        ] {
            assert_eq!(Terms::of(base, quote, maker, taker), None);
        }
    }

    #[test]
    fn a_rate_rounds_the_way_it_is_asked() {
        let terms = Terms {
            quote_lot: 3,
            ..FREE
        };
        // 21 atoms of the quote for 1,000 of the base.
        assert_eq!(at_rate(&terms, 7, 100, true, true), Some(3));
        assert_eq!(at_rate(&terms, 7, 100, true, false), Some(2));
        assert_eq!(at_rate(&terms, 7, 1, false, true), Some(48));
        assert_eq!(at_rate(&terms, 7, 1, false, false), Some(47));
        assert_eq!(at_rate(&terms, i64::MAX, u64::MAX, true, true), None);
    }
}
