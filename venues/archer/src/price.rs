//! What a swap pays, in the program's lots and rounding.
//!
//! A taker walks the seated books' resting levels, best price first. Selling
//! the base hits bids and is paid the floor of each fill; buying the base
//! hits asks and pays the ceiling. A taker fee is taken out of the quote,
//! rounded up. Two books at one price pay the taker the same either way the
//! fill is split, so the walk takes each book's size in the registry's order.
//!
//! Nothing here allocates.

use crate::accounts::Market;

const PPM: u128 = 1_000_000;
/// The levels one side of a book stores.
pub const LEVELS: usize = 16;
/// The books one swap names.
pub const BOOKS: usize = 48;

/// One resting level: its size in base lots, its absolute price in ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Level {
    pub size: u64,
    pub price: u64,
}

/// A book the auction will fill, its levels best-first.
#[derive(Debug, Clone, Copy)]
pub struct Book {
    pub bids: [Level; LEVELS],
    pub n_bids: usize,
    pub asks: [Level; LEVELS],
    pub n_asks: usize,
}

impl Book {
    pub const EMPTY: Book = Book {
        bids: [Level { size: 0, price: 0 }; LEVELS],
        n_bids: 0,
        asks: [Level { size: 0, price: 0 }; LEVELS],
        n_asks: 0,
    };
}

/// What the trader receives, the quote atoms the taker fee took, and how
/// many levels the fill crossed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fill {
    pub out_atoms: u64,
    pub fee_atoms: u64,
    pub steps: u32,
}

fn div(n: u128, d: u128, ceil: bool) -> Option<u128> {
    if d == 0 {
        return None;
    }
    let q = n / d;
    if !ceil || n.is_multiple_of(d) {
        Some(q)
    } else {
        q.checked_add(1)
    }
}

/// Quote lots `base_lots` at `price` ticks are worth. `ceil` is what a buy
/// pays; a sell floors.
fn quote_lots(market: &Market, base_lots: u64, price: u64, ceil: bool) -> Option<u64> {
    if base_lots == 0 {
        return Some(0);
    }
    let unit = market.base_atoms_per_unit()?;
    let per_lot = u128::from(market.quote_atoms_per_quote_lot);
    if unit == 0 || per_lot == 0 || market.base_atoms_per_base_lot == 0 || market.tick_size == 0 {
        return None;
    }
    let atoms = u128::from(base_lots)
        .checked_mul(u128::from(market.base_atoms_per_base_lot))?
        .checked_mul(u128::from(price))?
        .checked_mul(u128::from(market.tick_size))?;
    let lots = div(div(atoms, unit, ceil)?, per_lot, ceil)?;
    u64::try_from(lots).ok()
}

/// The most base lots whose quote cost, rounded `ceil`, is within `budget`.
fn affordable(market: &Market, price: u64, budget: u64, size: u64, ceil: bool) -> Option<u64> {
    if size == 0 || budget == 0 {
        return Some(0);
    }
    let mut lo = 0u64;
    let mut hi = size;
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        match quote_lots(market, mid, price, ceil)? {
            cost if cost <= budget => lo = mid,
            _ => hi = mid - 1,
        }
    }
    Some(lo)
}

/// The quote budget a buy matches against. A taker fee is charged on top of
/// the notional, so the budget keeps room for it. A rebate is not taken
/// before the match.
fn buy_budget(quote_lots_in: u64, taker_fee_ppm: i32) -> Option<u64> {
    let add = u128::from(taker_fee_ppm.max(0) as u32);
    if add == 0 {
        return Some(quote_lots_in);
    }
    let den = PPM.checked_add(add)?;
    u64::try_from(u128::from(quote_lots_in).checked_mul(PPM)? / den).ok()
}

/// The taker fee in quote lots. A charge rounds up; a rebate truncates
/// toward zero.
pub fn fee_lots(quote_lots_traded: u64, fee_ppm: i32) -> Option<i64> {
    let raw = (quote_lots_traded as i128).checked_mul(i128::from(fee_ppm))?;
    let fee = if raw > 0 {
        raw.checked_add(PPM as i128 - 1)? / PPM as i128
    } else {
        raw / PPM as i128
    };
    i64::try_from(fee).ok()
}

fn atoms_of(lots: u64, per_lot: u64) -> Option<u64> {
    lots.checked_mul(per_lot)
}

#[derive(Clone, Copy)]
struct Seat {
    at: usize,
}

fn side(book: &Book, bids: bool) -> (&[Level], usize) {
    if bids {
        (&book.bids, book.n_bids)
    } else {
        (&book.asks, book.n_asks)
    }
}

fn best_price(books: &[Book], seat: &[Seat], bids: bool) -> Option<u64> {
    let mut best: Option<u64> = None;
    for (book, seat) in books.iter().zip(seat) {
        let (levels, n) = side(book, bids);
        let Some(level) = levels.get(seat.at..n).and_then(|rest| rest.first()) else {
            continue;
        };
        let price = level.price;
        best = Some(match best {
            Some(have) if bids => have.max(price),
            Some(have) => have.min(price),
            None => price,
        });
    }
    best
}

/// Sell `base_atoms` of the base. `vault_quote_atoms` is what the market
/// can pay.
pub fn sell(
    market: &Market,
    books: &[Book],
    base_atoms: u64,
    vault_quote_atoms: u64,
) -> Option<Fill> {
    let per = market.base_atoms_per_base_lot;
    let quote_per = market.quote_atoms_per_quote_lot;
    if per == 0 || quote_per == 0 {
        return None;
    }
    let mut remaining = base_atoms / per;
    if remaining == 0 {
        return None;
    }
    let mut room = vault_quote_atoms / quote_per;
    let mut gross = 0u64;
    let mut seat = [Seat { at: 0 }; BOOKS];
    let mut steps = 0u32;
    let n = books.len().min(BOOKS);
    while remaining > 0 && room > 0 {
        let Some(price) = best_price(&books[..n], &seat[..n], true) else {
            break;
        };
        let mut progressed = false;
        for i in 0..n {
            let (levels, count) = side(&books[i], true);
            if seat[i].at >= count {
                continue;
            }
            let level = levels[seat[i].at];
            if level.price != price {
                continue;
            }
            let take = affordable(market, price, room, remaining.min(level.size), false)?;
            seat[i].at += 1;
            progressed = true;
            if take == 0 {
                if quote_lots(market, 1, price, false)? > room {
                    room = 0;
                }
                break;
            }
            let paid = quote_lots(market, take, price, false)?;
            gross = gross.checked_add(paid)?;
            room = room.saturating_sub(paid);
            remaining -= take;
            steps = steps.saturating_add(1);
            if remaining == 0 || room == 0 {
                break;
            }
        }
        if !progressed {
            break;
        }
    }
    if gross == 0 {
        return None;
    }
    let fee = fee_lots(gross, market.taker_fee_ppm)?;
    let net = (gross as i128).checked_sub(i128::from(fee))?;
    if net <= 0 {
        return None;
    }
    Some(Fill {
        out_atoms: atoms_of(u64::try_from(net as u128).ok()?, quote_per)?,
        fee_atoms: atoms_of(fee.max(0) as u64, quote_per).unwrap_or(u64::MAX),
        steps,
    })
}

/// Buy the base with at most `quote_atoms`. `vault_base_atoms` is what the
/// market can pay.
pub fn buy(
    market: &Market,
    books: &[Book],
    quote_atoms: u64,
    vault_base_atoms: u64,
) -> Option<Fill> {
    let per = market.quote_atoms_per_quote_lot;
    let base_per = market.base_atoms_per_base_lot;
    if per == 0 || base_per == 0 {
        return None;
    }
    let mut budget = buy_budget(quote_atoms / per, market.taker_fee_ppm)?;
    let mut room = vault_base_atoms / base_per;
    let mut out_lots = 0u64;
    let mut spent = 0u64;
    let mut seat = [Seat { at: 0 }; BOOKS];
    let mut steps = 0u32;
    let n = books.len().min(BOOKS);
    while budget > 0 && room > 0 {
        let Some(price) = best_price(&books[..n], &seat[..n], false) else {
            break;
        };
        let mut progressed = false;
        for i in 0..n {
            let (levels, count) = side(&books[i], false);
            if seat[i].at >= count {
                continue;
            }
            let level = levels[seat[i].at];
            if level.price != price {
                continue;
            }
            let take = affordable(market, price, budget, room.min(level.size), true)?;
            seat[i].at += 1;
            progressed = true;
            if take == 0 {
                continue;
            }
            let cost = quote_lots(market, take, price, true)?;
            budget = budget.saturating_sub(cost);
            spent = spent.checked_add(cost)?;
            out_lots = out_lots.checked_add(take)?;
            room -= take;
            steps = steps.saturating_add(1);
            if budget == 0 || room == 0 {
                break;
            }
        }
        if !progressed {
            break;
        }
    }
    if out_lots == 0 {
        return None;
    }
    let fee = fee_lots(spent, market.taker_fee_ppm)?;
    Some(Fill {
        out_atoms: atoms_of(out_lots, base_per)?,
        fee_atoms: atoms_of(fee.max(0) as u64, per).unwrap_or(u64::MAX),
        steps,
    })
}

/// The best price on the side `bids`, if a book rests there.
pub fn best(books: &[Book], bids: bool) -> Option<u64> {
    let seat = [Seat { at: 0 }; BOOKS];
    best_price(&books[..books.len().min(BOOKS)], &seat, bids)
}

/// What `atoms` of the input are worth at the best price. An exact input
/// rounds up; an exact output rounds down, and the two are one rate.
pub fn at_rate(
    market: &Market,
    price: u64,
    atoms: u64,
    base_in: bool,
    exact_in: bool,
) -> Option<u64> {
    let unit = market.base_atoms_per_unit()?;
    let tick = u128::from(market.tick_size);
    let px = u128::from(price);
    if unit == 0 || tick == 0 || px == 0 {
        return None;
    }
    let (num, den) = if base_in {
        (u128::from(atoms).checked_mul(px)?.checked_mul(tick)?, unit)
    } else {
        (u128::from(atoms).checked_mul(unit)?, px.checked_mul(tick)?)
    };
    let rounded = div(num, den, exact_in)?;
    u64::try_from(rounded).ok().or(Some(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn market() -> Market {
        Market {
            base_mint: dad_venue::Address::new_from_array([1; 32]),
            quote_mint: dad_venue::Address::new_from_array([2; 32]),
            base_vault: dad_venue::Address::new_from_array([3; 32]),
            quote_vault: dad_venue::Address::new_from_array([4; 32]),
            base_atoms_per_base_lot: 1_000_000,
            quote_atoms_per_quote_lot: 1,
            tick_size: 1_000,
            raw_base_units: 1,
            maker_fee_ppm: 0,
            taker_fee_ppm: 0,
            base_decimals: 9,
            status: 0,
        }
    }

    fn book() -> Book {
        let mut book = Book::EMPTY;
        let bids = [
            (985u64, 59180u64),
            (4925, 58932),
            (7388, 58754),
            (12314, 58310),
        ];
        let asks = [
            (2897u64, 59216u64),
            (14487, 59464),
            (21731, 59642),
            (36219, 60086),
        ];
        for (i, (size, price)) in bids.into_iter().enumerate() {
            book.bids[i] = Level { size, price };
        }
        book.n_bids = 4;
        for (i, (size, price)) in asks.into_iter().enumerate() {
            book.asks[i] = Level { size, price };
        }
        book.n_asks = 4;
        book
    }

    #[test]
    fn a_sell_of_one_sol_pays_the_book() {
        let fill = sell(&market(), &[book()], 1_000_000_000, u64::MAX).unwrap();
        assert_eq!(fill.out_atoms, 59_176_280);
        assert_eq!(fill.steps, 2);
    }

    #[test]
    fn a_buy_of_ten_usdc_pays_the_book() {
        let fill = buy(&market(), &[book()], 10_000_000, u64::MAX).unwrap();
        assert_eq!(fill.out_atoms, 168_000_000);
    }

    #[test]
    fn a_taker_fee_rounds_up_out_of_the_quote() {
        let mut market = market();
        market.taker_fee_ppm = 100;
        let fill = sell(&market, &[book()], 1_000_000_000, u64::MAX).unwrap();
        assert_eq!(fill.out_atoms, 59_170_362);
        assert_eq!(fill.fee_atoms, 5_918);
    }
}
