//! **What a swap pays, and what the market lets through.**
//!
//! A pool holds nothing of its own. What it supplied to the lending market
//! trades as one constant product, what it owes there as another, each with
//! reserves set out past the ones it has so that its price stays in the
//! pool's range around its center price. A swap is split between the two so
//! that both end at one price; what comes in is supplied or pays debt back,
//! what goes out is withdrawn or borrowed, and the market holds each of the
//! four to its own limits.
//!
//! Amounts are carried with nine decimals and prices of token 0 in token 1
//! with fifteen. The fee is taken from the input. Every rounding is the
//! program's.

use dad_num::{mul_div_ceil, mul_div_floor, sqrt_floor, U256};
use dad_venue::Refusal;

use crate::accounts::{PoolState, Position, Reserve};

/// What a fee is over.
pub const FEE_DEN: u128 = 1_000_000;
/// One, as a price.
const ONE: u128 = 1_000_000_000_000_000;
/// One, as what a unit at the market is worth.
const UNIT: u128 = 1_000_000_000_000;
const BPS: u128 = 10_000;
const YEAR: u128 = 365 * 24 * 60 * 60;
/// What the market's shares of a whole are carried over.
const SHARE: u128 = 100_000_000_000_000_000;
/// What the square roots that split a swap are carried over.
const SPLIT: u128 = 1_000_000_000_000_000_000;
/// The least of an amount, with nine decimals and as it is.
const LEAST: u128 = 1_000_000;
const LEAST_ATOMS: u128 = 100;
/// A reserve keeps at least this part of the other's worth.
const KEPT: u128 = 10_000;
/// The market moves no less than this at once.
const LEAST_MOVED: u128 = 10;

/// The program fails on this swap, or the pool has not the depth for it.
const FAILS: Refusal = Refusal::NoDepth;

/// `a · b · c / d`, rounded down.
fn mul3_div(a: u128, b: u128, c: u128, d: u128) -> Option<U256> {
    U256::mul3(a, b, c)?.div_round(&U256::from(d), false)
}

/// What a unit supplied and a unit owed are worth at `now`, in seconds.
pub fn unit_prices(r: &Reserve, now: u128) -> Option<[u128; 2]> {
    let (supply, borrow) = (r.supply_price, r.borrow_price);
    if supply == 0 || borrow == 0 {
        return None;
    }
    let since = now.checked_sub(r.updated)?;
    let [with, free] = r.borrowed;
    if since == 0 || r.borrow_rate == 0 || with == 0 {
        return Some([supply, borrow]);
    }
    let grown = mul_div_ceil(borrow.checked_mul(r.borrow_rate)?, since, YEAR * BPS)?;
    let borrow = borrow.checked_add(grown)?;
    let ratio = |with: u128, free: u128| {
        let (more, less) = if with > free {
            (with, free)
        } else {
            (free, with)
        };
        (less * BPS).checked_div(more).unwrap_or(0)
    };
    let [supplied, supplied_free] = r.supplied;
    if supplied == 0 {
        return Some([supply, borrow]);
    }
    // How much of what is supplied earns, and how much of what is owed pays.
    let of_supply = ratio(supplied, supplied_free);
    let earns = if supplied < supplied_free {
        if of_supply == 0 {
            return Some([supply, borrow]);
        }
        r.utilization * (SHARE + SHARE * BPS / of_supply) / BPS
    } else {
        r.utilization * SHARE * (BPS + of_supply) / (BPS * BPS)
    };
    let of_borrow = ratio(with, free);
    let part = of_borrow * SHARE / (BPS + of_borrow);
    let pays = if with < free { part } else { SHARE - part };
    let yields = mul_div_floor(earns, pays, SHARE)?.checked_mul(BPS)? / SHARE;
    let rate = r
        .borrow_rate
        .checked_mul(yields)?
        .checked_mul(BPS.checked_sub(r.fee_on_interest)?)?;
    let grown = U256::mul3(supply, rate, since)?
        .div_round(&U256::from(YEAR * BPS), false)?
        .div_round(&U256::from(BPS * BPS), false)?
        .try_u128()?;
    Some([supply.checked_add(grown)?, borrow])
}

/// One of the pool's two products: what it has of each token, and what it
/// trades as if it had.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Product {
    pub real: [u128; 2],
    pub traded: [u128; 2],
}

/// **A pool, priced**: its two products at a second, with the center price
/// they are laid around.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Priced {
    pub supplied: Option<Product>,
    pub owed: Option<Product>,
    center: u128,
}

/// What nine decimals make of `amount`.
fn scaled(amount: u128, decimals: u8) -> Option<u128> {
    amount.checked_mul(10u128.checked_pow(9u32.checked_sub(u32::from(decimals))?)?)
}

fn atoms(amount: u128, decimals: u8, up: bool) -> Option<u128> {
    let unit = 10u128.checked_pow(9u32.checked_sub(u32::from(decimals))?)?;
    Some(if up {
        amount.div_ceil(unit)
    } else {
        amount / unit
    })
}

/// What `position` is in the token, at what a unit is worth.
fn worth(position: &Position, unit: u128) -> Option<u128> {
    if position.with_interest {
        mul_div_floor(position.amount, unit, UNIT)
    } else {
        Some(position.amount)
    }
}

/// **What a product trades past the two amounts it has**, for a price that
/// stays under `edge` of `mean`, the geometric mean of its range.
fn past(mean: u128, edge: u128, x: u128, y: u128) -> Option<[u128; 2]> {
    let wide = edge.checked_sub(mean).filter(|wide| *wide > 0)?;
    let half = mean
        .checked_mul(x)?
        .checked_add(y.checked_mul(ONE)?)?
        .checked_div(2 * wide)?;
    let under = mul3_div(x, y, ONE, wide)?.checked_add(&U256::mul(half, half))?;
    let x_past = half.checked_add(sqrt_floor(&under)?)?;
    Some([x_past, mul_div_floor(x_past, mean, ONE)?])
}

/// **What a product trades for the two debts it is**, down to the price
/// `edge` of a range whose geometric mean is `mean`: what it has of each
/// token, then what it trades of each.
fn against(mean: u128, edge: u128, x: u128, y: u128) -> Option<Product> {
    let (by_x, by_y) = (x.checked_mul(mean)?, y.checked_mul(ONE)?);
    let half = by_x.abs_diff(by_y) / (2 * ONE);
    let under = mul3_div(x, y, edge, ONE)?.checked_add(&U256::mul(half, half))?;
    let root = sqrt_floor(&under)?;
    let real_y = if by_x >= by_y {
        root.checked_add(half)?
    } else {
        root.checked_sub(half)?
    };
    let over = real_y
        .checked_mul(ONE)?
        .checked_sub(x.checked_mul(edge)?)
        .filter(|over| *over >= 1_000_000)?;
    let traded_y = mul3_div(real_y, real_y, ONE, over)?.try_u128()?;
    let traded_x = mul_div_floor(traded_y, x, real_y)?.checked_sub(x)?;
    Some(Product {
        real: [
            mul_div_floor(traded_x, y, traded_y.checked_add(y)?)?,
            real_y,
        ],
        traded: [traded_x, traded_y],
    })
}

impl Priced {
    /// The pool's products, from what each of its tokens' units are worth
    /// (`units`, supplied then owed) and its positions, supplied then owed.
    pub fn of(
        pool: &PoolState,
        units: [[u128; 2]; 2],
        positions: &[[Option<Position>; 2]; 2],
    ) -> Option<Priced> {
        let [least, most] = pool.center_bounds;
        // Over the most first, as the program holds it.
        let center = if pool.center_price > most {
            most
        } else {
            pool.center_price.max(least)
        };
        let upper = mul_div_floor(center, FEE_DEN, FEE_DEN.checked_sub(pool.upper)?)?;
        let lower = mul_div_floor(center, FEE_DEN.checked_sub(pool.lower)?, FEE_DEN)?;
        let mean = upper.checked_mul(lower)?.isqrt();
        // Past a price of one the two tokens change places.
        let turned = mean >= ONE;
        let inverse = |price: u128| (ONE * ONE).checked_div(price);
        let (mean, upper, lower) = if turned {
            (inverse(mean)?, inverse(lower)?, inverse(upper)?)
        } else {
            (mean, upper, lower)
        };
        let amounts = |kind: usize| -> Option<[u128; 2]> {
            let [of_0, of_1] = positions;
            let mut held = [0; 2];
            for (slot, ((of, units), decimals)) in held
                .iter_mut()
                .zip([of_0, of_1].into_iter().zip(units).zip(pool.decimals))
            {
                let position = of.get(kind)?.as_ref()?;
                *slot = scaled(worth(position, *units.get(kind)?)?, decimals)?;
            }
            Some(if turned { [held[1], held[0]] } else { held })
        };
        let placed = |p: Product| {
            let swap = |[a, b]: [u128; 2]| if turned { [b, a] } else { [a, b] };
            Product {
                real: swap(p.real),
                traded: swap(p.traded),
            }
        };
        let supplied = if pool.supplies {
            let [x, y] = amounts(0)?;
            let [x_past, y_past] = past(mean, upper, x, y)?;
            Some(placed(Product {
                real: [x, y],
                traded: [x.checked_add(x_past)?, y.checked_add(y_past)?],
            }))
        } else {
            None
        };
        let owed = if pool.owes {
            let [x, y] = amounts(1)?;
            Some(placed(against(mean, lower, x, y)?))
        } else {
            None
        };
        Some(Priced {
            supplied,
            owed,
            center,
        })
    }

    /// What a swap that gives token 0 (`zero_for_one`) or token 1 finds on
    /// each side of the two products, the input's first.
    fn sides(&self, zero_for_one: bool) -> [Product; 2] {
        [self.supplied, self.owed].map(|product| {
            let p = product.unwrap_or_default();
            if zero_for_one {
                p
            } else {
                Product {
                    real: [p.real[1], p.real[0]],
                    traded: [p.traded[1], p.traded[0]],
                }
            }
        })
    }

    /// **The best of the two products' prices**, as the output's reserve and
    /// the input's: what an amount goes at before it moves anything.
    pub fn best(&self, zero_for_one: bool) -> Option<[u128; 2]> {
        self.sides(zero_for_one)
            .into_iter()
            .map(|p| [p.traded[1], p.traded[0]])
            .filter(|[y, x]| *x > 0 && *y > 0)
            .reduce(|a, b| {
                if U256::mul(b[0], a[1]) > U256::mul(a[0], b[1]) {
                    b
                } else {
                    a
                }
            })
    }
}

/// `⌊√(x · y · 10¹⁸)⌋`.
fn root(p: &Product) -> Option<u128> {
    sqrt_floor(&U256::mul3(p.traded[0], p.traded[1], SPLIT)?)
}

/// How much of `amount` goes to the supplied product: all of it, none, or
/// what leaves both at one price. `fixed_in`: the amount is the input's.
fn split(supplied: &Product, owed: &Product, amount: u128, fixed_in: bool) -> Option<u128> {
    let (a, b) = (root(supplied)?, root(owed)?);
    let whole = U256::from(a.checked_add(b)?);
    let (gains, loses) = if fixed_in {
        (
            U256::mul(owed.traded[0].checked_add(amount)?, a),
            U256::mul(supplied.traded[0], b),
        )
    } else {
        (
            U256::mul(amount, a).checked_add(&U256::mul(supplied.traded[1], b))?,
            U256::mul(owed.traded[1], a),
        )
    };
    match gains.checked_sub(&loses) {
        Some(gain) => Some(gain.div_round(&whole, false)?.try_u128()?.min(amount)),
        None => Some(0),
    }
}

/// What a swap moves at the market, in atoms: supplied and paid back of its
/// input, withdrawn and borrowed of its output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moved {
    pub amount_in: u64,
    pub amount_out: u64,
    pub fee: u64,
    pub into: [u128; 2],
    pub out_of: [u128; 2],
}

/// The swap a request asks of a pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Asked {
    pub zero_for_one: bool,
    pub exact_in: bool,
    pub amount: u64,
}

/// **What the pool does with a swap**, its market apart.
pub fn swap(pool: &PoolState, priced: &Priced, asked: &Asked) -> Result<Moved, Refusal> {
    run(pool, priced, asked).ok_or(FAILS)
}

fn run(pool: &PoolState, priced: &Priced, asked: &Asked) -> Option<Moved> {
    let Asked {
        zero_for_one,
        exact_in,
        amount,
    } = *asked;
    let [of_0, of_1] = pool.decimals;
    let (of_in, of_out) = if zero_for_one {
        (of_0, of_1)
    } else {
        (of_1, of_0)
    };
    let amount = u128::from(amount);
    let wanted = scaled(amount, if exact_in { of_in } else { of_out })?;
    if wanted < LEAST || amount < LEAST_ATOMS {
        return None;
    }
    let sides = priced.sides(zero_for_one);
    let fixed = usize::from(!exact_in);
    // No swap takes more than half of what trades.
    let depth: u128 = sides.iter().map(|p| p.traded[fixed]).sum();
    if wanted > depth / 2 {
        return None;
    }
    let [supplied, owed] = &sides;
    let first = match (pool.supplies, pool.owes) {
        (true, true) => split(supplied, owed, wanted, exact_in)?,
        (true, false) => wanted,
        (false, true) => 0,
        (false, false) => return None,
    };
    let kept = FEE_DEN.checked_sub(pool.fee)?;
    let cut = 100_000_000u128.checked_sub(pool.revenue_cut.checked_mul(pool.fee)?)?;
    // What each product takes and gives, with nine decimals.
    let (mut takes, mut gives) = ([0; 2], [0; 2]);
    for (at, (p, part)) in sides.iter().zip([first, wanted - first]).enumerate() {
        if part == 0 {
            continue;
        }
        let [x, y] = p.traded;
        let (taken, given) = if exact_in {
            let net = mul_div_floor(part, kept, FEE_DEN)?;
            (part, mul_div_floor(net, y, x.checked_add(net)?)?)
        } else {
            let net = mul_div_ceil(part, x, y.checked_sub(part).filter(|left| *left > 0)?)?;
            (mul_div_ceil(net, FEE_DEN, kept)?, part)
        };
        // The output's reserve keeps a ten-thousandth of the other's worth.
        let (real_in, real_out) = (p.real[0].checked_add(taken)?, p.real[1].checked_sub(given)?);
        let least = if zero_for_one {
            mul_div_floor(real_in, priced.center, ONE * KEPT)?
        } else {
            mul_div_floor(real_in, ONE, priced.center.checked_mul(KEPT)?)?
        };
        if real_out < least {
            return None;
        }
        (takes[at], gives[at]) = (taken, given);
    }
    let into = takes.map(|taken| mul_div_floor(taken, cut, 100_000_000));
    let [supplies, pays] = [into[0]?, into[1]?];
    // The price it leaves, on the product that took more.
    let (p, deposited, given) = if supplies > pays {
        (supplied, supplies, gives[0])
    } else {
        (owed, pays, gives[1])
    };
    let (x, y) = (
        p.traded[0].checked_add(deposited)?,
        p.traded[1].checked_sub(given)?,
    );
    let price = if zero_for_one {
        mul_div_floor(y, ONE, x)?
    } else {
        mul_div_floor(x, ONE, y)?
    };
    // No swap leaves the price a twentieth away from the last one's.
    for last in pool.last_prices {
        if last != 0 && price.abs_diff(last) > last / 20 {
            return None;
        }
    }
    let up = !exact_in;
    let of = |amount: u128, decimals: u8| atoms(amount, decimals, up);
    let total: u128 = takes.iter().sum();
    let amount_in = if exact_in {
        amount
    } else {
        atoms(total, of_in, true)?
    };
    let withdrawn = atoms(gives[0], of_out, false)?;
    let borrowed = if exact_in {
        atoms(gives[1], of_out, false)?
    } else {
        amount.checked_sub(withdrawn)?
    };
    let fee = if exact_in {
        wanted - mul_div_floor(wanted, kept, FEE_DEN)?
    } else {
        total - mul_div_floor(total, kept, FEE_DEN)?
    };
    Some(Moved {
        amount_in: u64::try_from(amount_in).ok()?,
        amount_out: u64::try_from(withdrawn.checked_add(borrowed)?).ok()?,
        fee: u64::try_from(atoms(fee, of_in, false)?).ok()?,
        into: [of(supplies, of_in)?, of(pays, of_in)?],
        out_of: [withdrawn, borrowed],
    })
}

/// What `amount` of the token is in the position's units.
fn units_of(position: &Position, amount: u128, unit: u128, up: bool) -> Option<u128> {
    if !position.with_interest {
        return Some(amount);
    }
    let units = if up {
        mul_div_ceil(amount, UNIT, unit)?
    } else {
        mul_div_floor(amount, UNIT, unit)?
    };
    (units != 0).then_some(units)
}

/// How far `position`'s limit has opened at `now`.
fn opened(position: &Position, now: u128) -> Option<[u128; 2]> {
    let whole = position.amount.checked_mul(position.expand_bps)? / BPS;
    let since = now.checked_sub(position.updated)?;
    Some([
        whole,
        whole
            .checked_mul(since)?
            .checked_div(position.expand_seconds)?,
    ])
}

/// **Whether the market takes what a swap gives a token of**: `amounts`
/// supplied and paid back.
pub fn lets_in(
    amounts: [u128; 2],
    positions: &[Option<Position>; 2],
    units: [u128; 2],
) -> Result<(), Refusal> {
    let lets = || -> Option<()> {
        if amounts.iter().all(|amount| *amount < LEAST_MOVED) {
            return None;
        }
        for (at, ((amount, position), unit)) in
            amounts.into_iter().zip(positions).zip(units).enumerate()
        {
            if amount == 0 {
                continue;
            }
            let position = position.as_ref().filter(|position| position.active)?;
            let moved = units_of(position, amount, unit, false)?;
            // It pays back no more than it owes.
            if at == 1 {
                position.amount.checked_sub(moved)?;
            }
        }
        Some(())
    };
    lets().ok_or(FAILS)
}

/// **Whether the market lets out what a swap pays**: `amounts` withdrawn
/// and borrowed, each under the pool's own limit there, the token not
/// borrowed past the most the market lends of it. What is there to pay
/// them is what was supplied less what is lent: the vault holds that and
/// what the market earned on it, which is not counted on.
pub fn lets_out(
    amounts: [u128; 2],
    positions: &[Option<Position>; 2],
    units: [u128; 2],
    reserve: &Reserve,
    now: u128,
) -> Result<(), Refusal> {
    let lets = || -> Option<()> {
        let [withdrawn, borrowed] = amounts;
        let worth = |[with, free]: [u128; 2], unit: u128| {
            with.checked_mul(unit)?.checked_add(free.checked_mul(UNIT)?)
        };
        let free = worth(reserve.supplied, units[0])?
            .checked_sub(worth(reserve.borrowed, units[1])?)?
            / UNIT;
        if amounts.iter().all(|amount| *amount < LEAST_MOVED)
            || withdrawn.checked_add(borrowed)? > free
        {
            return None;
        }
        let [supplies, owes] = positions;
        let (mut supplied, mut lent) = (reserve.supplied, reserve.borrowed);
        if withdrawn > 0 {
            let position = supplies.as_ref().filter(|position| position.active)?;
            let moved = units_of(position, withdrawn, units[0], true)?;
            let left = position.amount.checked_sub(moved)?;
            if position.limit != 0 {
                let [whole, open] = opened(position, now)?;
                let least = position
                    .limit
                    .saturating_sub(open)
                    .max(position.amount.checked_sub(whole)?);
                if left < least {
                    return None;
                }
            }
            let slot = usize::from(!position.with_interest);
            supplied[slot] = supplied[slot].checked_sub(moved)?;
        }
        if borrowed > 0 {
            let position = owes.as_ref().filter(|position| position.active)?;
            let moved = units_of(position, borrowed, units[1], true)?;
            let owed = position.amount.checked_add(moved)?;
            let whole = position.amount.checked_mul(position.expand_bps)? / BPS;
            let widest = position.amount.checked_add(whole)?;
            let most = if widest < position.base {
                position.base
            } else {
                let [_, open] = opened(position, now)?;
                position
                    .limit
                    .checked_add(open)?
                    .min(widest)
                    .min(position.most)
            };
            if owed > most {
                return None;
            }
            let slot = usize::from(!position.with_interest);
            lent[slot] = lent[slot].checked_add(moved)?;
            let supplied = worth(supplied, units[0])?;
            let used = worth(lent, units[1])?
                .checked_mul(BPS)?
                .checked_div(supplied)
                .unwrap_or(0);
            if used > reserve.most_utilization {
                return None;
            }
        }
        Some(())
    };
    lets().ok_or(FAILS)
}

/// **`amount` at the best price there is** before a swap moves it, the fee
/// taken: what `amount` of the input is worth, rounded up, or what `amount`
/// of the output costs, rounded down. [`u64::MAX`] past a u64.
pub fn at_spot(pool: &PoolState, priced: &Priced, asked: &Asked) -> Option<u64> {
    let [y, x] = priced.best(asked.zero_for_one)?;
    let kept = FEE_DEN.checked_sub(pool.fee).filter(|kept| *kept > 0)?;
    let [of_0, of_1] = pool.decimals;
    let (of_in, of_out) = if asked.zero_for_one {
        (of_0, of_1)
    } else {
        (of_1, of_0)
    };
    // What an atom of each token is with nine decimals.
    let (one_in, one_out) = (scaled(1, of_in)?, scaled(1, of_out)?);
    let amount = u128::from(asked.amount);
    if asked.exact_in {
        let n = amount.checked_mul(kept)?.checked_mul(one_in)?;
        dad_num::rate::at_ratio(n, y, x, FEE_DEN * one_out, true)
    } else {
        let n = amount.checked_mul(FEE_DEN)?.checked_mul(one_out)?;
        dad_num::rate::at_ratio(n, x, y, kept * one_in, false)
    }
}
