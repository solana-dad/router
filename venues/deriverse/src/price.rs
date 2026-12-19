//! A swap's output, rounded as the program rounds.
//!
//! The walk is the one the public quote uses, which the program fills to
//! the atom: the pool trades at its constant product and a resting line
//! trades at its price, and the fee is the instrument's.
//!
//! The bytes are the market's, so every arithmetic on them is checked: a
//! reserve, a price, a fee or a book the program would not hold refuses the
//! quote instead of panicking, and a walk takes at most one step per line or
//! order its account can hold, so links that ring do not hold it for ever.

use crate::accounts::{State, BOOK_HEADER, LINE, NULL, ORDER};

const FEE_STEP: f64 = 0.0005;
const ZERO_FEES: u32 = 0x1;
const FIXED_FEES: u32 = 0x2;
const SIMILAR: u32 = 0x4;

/// What a filled exact-in swap pays, and the fee taken from it.
pub struct Fill {
    pub out: u64,
    pub fee: u64,
    /// The price lines and the resting orders the walk visited, which is
    /// what the program's compute grows with.
    pub steps: u32,
}

#[derive(Clone, Copy)]
struct Line {
    price: i64,
    qty: i64,
    next: u32,
    sref: u32,
    begin: u32,
}

struct Amm {
    k: i128,
    a: i64,
    b: i64,
    df: f64,
}

impl Amm {
    /// No pool with a reserve below zero.
    fn new(state: &State) -> Option<Self> {
        if state.asset_tokens < 0 || state.crncy_tokens < 0 {
            return None;
        }
        Some(Self {
            k: i128::from(state.asset_tokens) * i128::from(state.crncy_tokens),
            a: state.asset_tokens,
            b: state.crncy_tokens,
            df: state.dec as f64,
        })
    }

    fn qty_at(&self, price: i64, bid: bool) -> Option<i64> {
        if price <= 0 {
            return None;
        }
        let root = ((self.k as f64 * self.df / price as f64).sqrt()) as i64;
        if bid {
            Some(root.checked_sub(self.a)?.max(0))
        } else {
            Some(self.a.checked_sub(root)?.max(0))
        }
    }

    fn px_of(&self, q: i64, bid: bool) -> Option<i64> {
        if !bid && q >= self.a {
            return Some(i64::MAX >> 1);
        }
        let new = i128::from(if bid {
            self.a.checked_add(q)?
        } else {
            self.a.checked_sub(q)?
        });
        Some((((self.k as f64) * self.df) / new.checked_mul(new)? as f64) as i64)
    }

    fn sum_of(&self, qty: i64, bid: bool) -> Option<i64> {
        if bid {
            if self.a == 0 {
                return Some(0);
            }
            let new = i128::from(self.a).checked_add(i128::from(qty))?;
            if new <= 0 {
                return None;
            }
            let rest = i128::from(self.b).checked_sub(self.k / new)?.max(0);
            let mut sum = i64::try_from(rest).ok()?;
            let left = i128::from(self.b.checked_sub(sum)?);
            if sum > 0 && new.checked_mul(left)? < self.k {
                sum = sum.checked_sub(1)?;
            }
            return Some(sum);
        }
        let new = i128::from(self.a).checked_sub(i128::from(qty))?;
        if new <= 0 {
            return Some(0);
        }
        let mut sum_i = self.k / new;
        if sum_i.checked_mul(new)? != self.k {
            sum_i = sum_i.checked_add(1)?;
        }
        let mut sum = i64::try_from(sum_i.checked_sub(i128::from(self.b))?.max(0)).ok()?;
        let after = i128::from(self.b.checked_add(sum)?);
        if sum > 0 && new.checked_mul(after)? < self.k {
            sum = sum.checked_add(1)?;
        }
        Some(sum)
    }

    fn rev_px(&self, sum: i64) -> Option<i64> {
        if self.b == 0 {
            return Some(i64::MAX >> 1);
        }
        let new = i128::from(self.b).checked_add(i128::from(sum))?;
        Some(((new.checked_mul(new)? as f64 * self.df) / self.k as f64) as i64)
    }

    fn rev_qty(&self, sum: i64) -> Option<i64> {
        if self.b == 0 {
            return Some(0);
        }
        let new = i128::from(self.b).checked_add(i128::from(sum))?;
        if new <= 0 {
            return None;
        }
        let mut qty = self.a.checked_sub(i64::try_from(self.k / new).ok()?)?;
        let left = i128::from(self.a.checked_sub(qty)?);
        if qty > 0 && new.checked_mul(left)? < self.k {
            qty = qty.checked_sub(1)?;
        }
        Some(qty)
    }

    fn rev_sum(&self, price: i64) -> Option<i64> {
        if self.b == 0 {
            return Some(0);
        }
        let root = ((self.k as f64 * price as f64 / self.df).sqrt()) as i64;
        let below = self.b.checked_sub(root)?;
        Some(below.checked_neg()?.max(0))
    }
}

/// The fee rate, or no quote when it is not a rate: below zero, a whole
/// trade or more, or not a number.
pub(crate) fn fee_of(state: &State) -> Option<f64> {
    let fee = if state.mask & FIXED_FEES != 0 {
        state.fixed_fee
    } else if state.mask & ZERO_FEES != 0 {
        0.0
    } else {
        state.day_vol * f64::from(state.spot_fee) * FEE_STEP
    };
    (0.0..1.0).contains(&fee).then_some(fee)
}

/// The most steps a walk over `data` takes: one per record it can hold.
fn steps(data: &[u8], record: usize) -> usize {
    data.len().saturating_sub(BOOK_HEADER) / record + 1
}

fn line_at(data: &[u8], index: u32) -> Option<Line> {
    let at = BOOK_HEADER + index as usize * LINE;
    let s = data.get(at..at + LINE)?;
    Some(Line {
        price: i64::from_le_bytes(s[0..8].try_into().ok()?),
        qty: i64::from_le_bytes(s[8..16].try_into().ok()?),
        next: u32::from_le_bytes(s[16..20].try_into().ok()?),
        sref: u32::from_le_bytes(s[24..28].try_into().ok()?),
        begin: u32::from_le_bytes(s[32..36].try_into().ok()?),
    })
}

fn order_at(data: &[u8], index: u32) -> Option<(i64, i64, u32)> {
    let at = BOOK_HEADER + index as usize * ORDER;
    let s = data.get(at..at + ORDER)?;
    Some((
        i64::from_le_bytes(s[0..8].try_into().ok()?),
        i64::from_le_bytes(s[8..16].try_into().ok()?),
        u32::from_le_bytes(s[40..44].try_into().ok()?),
    ))
}

fn trade_sum(qty: i64, price: i64, rdf: f64, ask: bool) -> Option<i64> {
    let sum = (qty as f64) * (price as f64) * rdf;
    if !sum.is_finite() || sum < 0.0 {
        return None;
    }
    Some(if ask { sum.ceil() as i64 } else { sum as i64 })
}

fn trade_qty(sum: i64, price: i64, df: f64) -> Option<i64> {
    if price <= 0 {
        return None;
    }
    let qty = (sum as f64) * df / price as f64;
    if !qty.is_finite() || qty < 0.0 {
        return None;
    }
    Some(qty as i64)
}

fn line_sum(orders: &[u8], line: Line, remaining: i64, visits: &mut u32) -> Option<i64> {
    let mut index = line.begin;
    let mut sum = 0i64;
    let mut left = steps(orders, ORDER);
    while index != NULL {
        left = left.checked_sub(1)?;
        *visits = visits.saturating_add(1);
        let (_, order_sum, next) = order_at(orders, index)?;
        sum = sum.checked_add(order_sum)?;
        if sum > remaining {
            break;
        }
        if next == index {
            break;
        }
        index = next;
    }
    Some(sum)
}

fn fill(
    orders: &[u8],
    line: Line,
    mut remaining: i64,
    fee: f64,
    rdf: f64,
    ask: bool,
    visits: &mut u32,
) -> Option<(i64, i64, i64)> {
    let mut index = line.begin;
    let total_qty = remaining;
    let mut total_sum = 0i64;
    let mut fees = 0i64;
    let mut left = steps(orders, ORDER);
    while index != NULL && remaining > 0 {
        left = left.checked_sub(1)?;
        *visits = visits.saturating_add(1);
        let (qty, order_sum, next) = order_at(orders, index)?;
        let (traded_qty, traded_sum) = if qty <= remaining {
            (qty, order_sum)
        } else {
            let part = trade_sum(remaining, line.price, rdf, ask)?.min(order_sum);
            (remaining, part)
        };
        remaining = remaining.checked_sub(traded_qty)?;
        total_sum = total_sum.checked_add(traded_sum)?;
        fees = fees.checked_add((traded_sum as f64 * fee) as i64)?;
        if next == index {
            break;
        }
        index = next;
    }
    Some((total_qty.checked_sub(remaining)?, total_sum, fees))
}

fn reversed_fill(
    orders: &[u8],
    line: Line,
    mut remaining: i64,
    fee: f64,
    df: f64,
    visits: &mut u32,
) -> Option<(i64, i64, i64)> {
    let mut index = line.begin;
    let total_sum = remaining;
    let mut total_qty = 0i64;
    let mut fees = 0i64;
    let mut left = steps(orders, ORDER);
    while index != NULL && remaining > 0 {
        left = left.checked_sub(1)?;
        *visits = visits.saturating_add(1);
        let (qty, order_sum, next) = order_at(orders, index)?;
        let (traded_qty, traded_sum) = if order_sum <= remaining {
            (qty, order_sum)
        } else {
            (trade_qty(remaining, line.price, df)?.min(qty), remaining)
        };
        remaining = remaining.checked_sub(traded_sum)?;
        total_qty = total_qty.checked_add(traded_qty)?;
        fees = fees.checked_add((traded_sum as f64 * fee) as i64)?;
        if next == index {
            break;
        }
        index = next;
    }
    Some((total_qty, total_sum.checked_sub(remaining)?, fees))
}

struct Side<'a> {
    lines: &'a [u8],
    begin: u32,
    left: u32,
    /// The lines and the orders visited.
    visits: u32,
}

impl<'a> Side<'a> {
    fn next_line(&mut self) -> Option<Option<Line>> {
        if self.left == 0 {
            return Some(None);
        }
        let index = self.begin;
        if index == NULL {
            return Some(None);
        }
        let line = line_at(self.lines, index)?;
        self.left -= 1;
        self.visits = self.visits.saturating_add(1);
        let next = line.next;
        self.begin = if next == NULL || next == index {
            NULL
        } else {
            next
        };
        Some(Some(line))
    }
}

fn positive(value: i64) -> Option<u64> {
    u64::try_from(value).ok()
}

/// Sell the asset. `amount` is asset atoms. The output is currency atoms.
#[allow(unused_assignments)]
fn sell(state: &State, lines: &[u8], orders: &[u8], amount: i64) -> Option<Fill> {
    let px = state.market_px();
    let max_diff = if state.mask & SIMILAR != 0 {
        px >> 4
    } else {
        px >> 3
    };
    let price = px.checked_sub(max_diff)?;
    let crossed = line_at(lines, state.bid_begin)
        .filter(|line| line.sref != NULL)
        .is_some_and(|line| price <= line.price);
    if !(price < px || crossed) {
        return None;
    }
    let fee = fee_of(state)?;
    let df = state.dec as f64;
    let rdf = 1.0 / df;
    let mut amm = Amm::new(state)?;
    let mut remaining = amount;
    let mut sum = 0i64;
    let mut fees = 0i64;
    let mut side = Side {
        lines,
        begin: state.bid_begin,
        left: state.bid_count.min(u32::try_from(steps(lines, LINE)).ok()?),
        visits: 0,
    };
    loop {
        let line = side.next_line()?;
        let amm_px = amm.px_of(remaining, true)?;
        let mut traded_qty = 0i64;
        let mut traded = 0i64;
        if line.is_none() {
            if amm_px < price {
                traded_qty = amm.qty_at(price, true)?;
                traded = amm.sum_of(traded_qty, true)?;
                if traded_qty == 0 || traded == 0 {
                    break;
                }
            } else {
                traded = amm.sum_of(remaining, true)?;
                if traded == 0 {
                    break;
                }
                traded_qty = remaining;
            }
            remaining = remaining.checked_sub(traded_qty)?;
            sum = sum.checked_add(traded)?;
            amm.a = amm.a.checked_add(traded_qty)?;
            amm.b = amm.b.checked_sub(traded)?;
            fees = fees.checked_add((traded as f64 * fee) as i64)?;
            break;
        }
        let line = line.unwrap();
        if remaining <= line.qty {
            if amm_px >= line.price {
                if amm_px < price {
                    traded_qty = amm.qty_at(price, true)?;
                    traded = amm.sum_of(traded_qty, true)?;
                    if traded_qty == 0 || traded == 0 {
                        break;
                    }
                } else {
                    traded = amm.sum_of(remaining, true)?;
                    if traded == 0 {
                        break;
                    }
                    traded_qty = remaining;
                }
                remaining = remaining.checked_sub(traded_qty)?;
                sum = sum.checked_add(traded)?;
                amm.a = amm.a.checked_add(traded_qty)?;
                amm.b = amm.b.checked_sub(traded)?;
            } else if price > line.price {
                traded_qty = amm.qty_at(price, true)?;
                traded = amm.sum_of(traded_qty, true)?;
                if traded_qty == 0 || traded == 0 {
                    break;
                }
                remaining = remaining.checked_sub(traded_qty)?;
                sum = sum.checked_add(traded)?;
                amm.a = amm.a.checked_add(traded_qty)?;
                amm.b = amm.b.checked_sub(traded)?;
            } else {
                traded_qty = amm.qty_at(line.price, true)?;
                traded = amm.sum_of(traded_qty, true)?;
                if traded_qty != 0 && traded != 0 {
                    remaining = remaining.checked_sub(traded_qty)?;
                    sum = sum.checked_add(traded)?;
                    amm.a = amm.a.checked_add(traded_qty)?;
                    amm.b = amm.b.checked_sub(traded)?;
                }
                if remaining > 0 {
                    let (q, s, f) =
                        fill(orders, line, remaining, fee, rdf, false, &mut side.visits)?;
                    fees = fees.checked_add(f)?;
                    sum = sum.checked_add(s)?;
                    remaining = remaining.checked_sub(q)?;
                }
            }
            if traded != 0 && traded_qty != 0 {
                fees = fees.checked_add((traded as f64 * fee) as i64)?;
            }
            break;
        }
        let next_px = amm.px_of(remaining.checked_sub(line.qty)?, true)?;
        if next_px.max(price) <= line.price {
            let (q, s, f) = fill(orders, line, remaining, fee, rdf, false, &mut side.visits)?;
            fees = fees.checked_add(f)?;
            sum = sum.checked_add(s)?;
            remaining = remaining.checked_sub(q)?;
            continue;
        }
        traded_qty = amm.qty_at(line.price.max(price), true)?.min(remaining);
        traded = amm.sum_of(traded_qty, true)?;
        if traded_qty != 0 && traded != 0 {
            remaining = remaining.checked_sub(traded_qty)?;
            sum = sum.checked_add(traded)?;
            amm.a = amm.a.checked_add(traded_qty)?;
            amm.b = amm.b.checked_sub(traded)?;
            fees = fees.checked_add((traded as f64 * fee) as i64)?;
        }
        if amm_px.max(price) <= line.price {
            let (q, s, f) = fill(orders, line, remaining, fee, rdf, false, &mut side.visits)?;
            fees = fees.checked_add(f)?;
            sum = sum.checked_add(s)?;
            remaining = remaining.checked_sub(q)?;
        }
        break;
    }
    let spent = amount.checked_sub(remaining)?;
    if spent != amount {
        return None;
    }
    let out = sum.checked_sub(fees)?;
    Some(Fill {
        out: positive(out)?,
        fee: positive(fees)?,
        steps: side.visits,
    })
}

/// Buy the asset. `amount` is currency atoms. The output is asset atoms.
#[allow(unused_assignments)]
fn buy(state: &State, lines: &[u8], orders: &[u8], amount: i64) -> Option<Fill> {
    let px = state.market_px();
    let max_diff = if state.mask & SIMILAR != 0 {
        px >> 4
    } else {
        px >> 3
    };
    let price = px.checked_add(max_diff)?;
    let crossed = line_at(lines, state.ask_begin)
        .filter(|line| line.sref != NULL)
        .is_some_and(|line| price >= line.price);
    if !(price > px || crossed) {
        return None;
    }
    let fee = fee_of(state)?;
    let df = state.dec as f64;
    let input_sum = (amount as f64 / (1.0 + fee)) as i64;
    let estimated = amount.checked_sub(input_sum)?.max(0);
    let mut amm = Amm::new(state)?;
    let mut remaining = input_sum;
    let mut qty = 0i64;
    let mut fees = 0i64;
    let mut exhausted = false;
    let mut side = Side {
        lines,
        begin: state.ask_begin,
        left: state.ask_count.min(u32::try_from(steps(lines, LINE)).ok()?),
        visits: 0,
    };
    loop {
        let line = side.next_line()?;
        let amm_px = amm.rev_px(remaining)?;
        let mut traded_qty = 0i64;
        let mut traded = 0i64;
        if line.is_none() {
            if amm_px > price {
                exhausted = true;
                traded = amm.rev_sum(price)?.min(remaining);
                traded_qty = amm.rev_qty(traded)?;
                if traded_qty == 0 || traded == 0 {
                    break;
                }
            } else {
                traded_qty = amm.rev_qty(remaining)?;
                if traded_qty == 0 {
                    break;
                }
                traded = remaining;
            }
            remaining = remaining.checked_sub(traded)?;
            qty = qty.checked_add(traded_qty)?;
            amm.a = amm.a.checked_sub(traded_qty)?;
            amm.b = amm.b.checked_add(traded)?;
            fees = fees.checked_add((traded as f64 * fee) as i64)?;
            break;
        }
        let line = line.unwrap();
        let covered = line_sum(orders, line, remaining, &mut side.visits)?;
        if remaining <= covered {
            if amm_px <= line.price {
                if amm_px > price {
                    traded = amm.rev_sum(price)?.min(remaining);
                    traded_qty = amm.rev_qty(traded)?;
                    if traded_qty == 0 || traded == 0 {
                        break;
                    }
                } else {
                    traded_qty = amm.rev_qty(remaining)?;
                    if traded_qty == 0 {
                        break;
                    }
                    traded = remaining;
                }
                remaining = remaining.checked_sub(traded)?;
                qty = qty.checked_add(traded_qty)?;
                amm.a = amm.a.checked_sub(traded_qty)?;
                amm.b = amm.b.checked_add(traded)?;
            } else if price < line.price {
                traded = amm.rev_sum(price)?.min(remaining);
                traded_qty = amm.rev_qty(traded)?;
                if traded_qty == 0 || traded == 0 {
                    break;
                }
                remaining = remaining.checked_sub(traded)?;
                qty = qty.checked_add(traded_qty)?;
                amm.a = amm.a.checked_sub(traded_qty)?;
                amm.b = amm.b.checked_add(traded)?;
            } else {
                traded = amm.rev_sum(line.price)?.min(remaining);
                traded_qty = amm.rev_qty(traded)?;
                if traded_qty != 0 && traded != 0 {
                    remaining = remaining.checked_sub(traded)?;
                    qty = qty.checked_add(traded_qty)?;
                    amm.a = amm.a.checked_sub(traded_qty)?;
                    amm.b = amm.b.checked_add(traded)?;
                }
                if remaining > 0 {
                    let (q, _, f) =
                        reversed_fill(orders, line, remaining, fee, df, &mut side.visits)?;
                    qty = qty.checked_add(q)?;
                    fees = fees.checked_add(f)?;
                    remaining = 0;
                }
            }
            if traded_qty != 0 && traded != 0 {
                fees = fees.checked_add((traded as f64 * fee) as i64)?;
            }
            break;
        }
        let next_px = amm.rev_px(remaining.checked_sub(covered)?)?;
        if next_px.min(price) >= line.price {
            let (q, s, f) = reversed_fill(orders, line, remaining, fee, df, &mut side.visits)?;
            qty = qty.checked_add(q)?;
            fees = fees.checked_add(f)?;
            remaining = remaining.checked_sub(s)?;
            continue;
        }
        traded = amm.rev_sum(line.price.min(price))?.min(remaining);
        traded_qty = amm.rev_qty(traded)?;
        if traded_qty != 0 && traded != 0 {
            remaining = remaining.checked_sub(traded)?;
            qty = qty.checked_add(traded_qty)?;
            amm.a = amm.a.checked_sub(traded_qty)?;
            amm.b = amm.b.checked_add(traded)?;
            fees = fees.checked_add((traded as f64 * fee) as i64)?;
        }
        if amm_px.min(price) >= line.price {
            let (q, s, f) = reversed_fill(orders, line, remaining, fee, df, &mut side.visits)?;
            qty = qty.checked_add(q)?;
            fees = fees.checked_add(f)?;
            remaining = remaining.checked_sub(s)?;
            if remaining > 0 && amm_px <= price {
                remaining = 0;
            }
        }
        break;
    }
    if remaining == 1 {
        fees = if estimated > 0 {
            estimated.checked_add(1)?
        } else {
            0
        };
        if estimated == 0 {
            remaining = 0;
        }
    } else if remaining == 0 {
        fees = estimated;
    }
    let traded_sum = input_sum.checked_sub(remaining)?;
    let protocol = (traded_sum as f64 * fee) as i64;
    if fees < protocol {
        fees = protocol;
    }
    if remaining > 1 && exhausted && fee > 0.0 {
        fees = fees.checked_add(1)?;
    }
    let spent = traded_sum.checked_add(fees)?;
    if spent != amount {
        return None;
    }
    Some(Fill {
        out: positive(qty)?,
        fee: positive(fees)?,
        steps: side.visits,
    })
}

/// The output of spending `amount` of the asset (`base_in`) or the currency.
pub fn exact_in(
    state: &State,
    lines: &[u8],
    bids: &[u8],
    asks: &[u8],
    base_in: bool,
    amount: u64,
) -> Option<Fill> {
    let amount = i64::try_from(amount).ok()?;
    if state.dec <= 0 {
        return None;
    }
    if base_in {
        sell(state, lines, bids, amount)
    } else {
        buy(state, lines, asks, amount)
    }
}

/// The other side of `amount` at the market price. Exact in rounds up.
/// The other side of `amount` at `price`. Exact in rounds up.
pub fn at_rate(price: i64, dec: i64, amount: u64, base_to_quote: bool, up: bool) -> Option<u64> {
    if price <= 0 || dec <= 0 {
        return None;
    }
    let amount = u128::from(amount);
    let price = price as u128;
    let dec = dec as u128;
    let (num, den) = if base_to_quote {
        (amount.checked_mul(price)?, dec)
    } else {
        (amount.checked_mul(dec)?, price)
    };
    let mut out = num.checked_div(den)?;
    if up && !num.is_multiple_of(den) {
        out = out.checked_add(1)?;
    }
    let out = u64::try_from(out).ok()?;
    if up && out == 0 {
        None
    } else {
        Some(out)
    }
}
