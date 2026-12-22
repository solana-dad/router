//! **What a trade on a market pays**: the program's arithmetic, on numbers.
//!
//! A market stands at its supply `S` on a curve of prices `C(x)`, in atoms
//! of the collateral for an atom of the coin. Its shape, the
//! *characteristic* `M`:
//!
//! - a line, `p + m·x`; or
//! - a line and an exponential past a hinge `h`:
//!   `p + m·x + g(eᵘ − 1 − u)`, `u = k(x − h)`, nothing before it;
//!
//! moved by the market's shift. Over it lie a floor, the price of every coin
//! up to the ramp's start, and a ramp, `floor + s(M(x) − M(start))` up to its
//! end, where `M` takes over.
//!
//! - A buy of `L` atoms puts `n = L − fees` in and is paid the most coins
//!   whose cost, the area under `M` alone from `S`, rounds up to `n` at
//!   most. It is never paid more than `n` buys at what the market's floor is
//!   backed for.
//! - A sale of `T` coins is worth the area from `S − T` to `S`, rounded down,
//!   and no more than the market's two reserves can pay with the floor of
//!   the coins left kept; it is paid that less the fees.
//! - A trade is of the market's least at least: what a buy gives, and what a
//!   sale is worth.
//!
//! The fees are two, each rounded up: the market's, in millionths, and the
//! tax of a coin that pays its holders, in basis points.
//!
//! Prices and areas are Q64.64, slopes for each atom Q64.96, and every
//! product is cut where the program cuts it: `None` is where the program
//! stops for an overflow. The program finds what a buy pays by halving; here
//! it is found from the price, and held to the same condition.
//!
//! Measured on the program in the conformance bench, both ways, every case.
//! Nothing here reads an account.

use dad_num::U256;

use crate::accounts::MarketState;

const ONE: u128 = 1 << 64;
/// The parts of a whole a fee is counted in, and a share.
const MILLION: u128 = 1_000_000;
const BPS: u128 = 10_000;
/// `ln 2`, Q64.64: under one, a word.
const LN2: u64 = 12_786_308_645_202_655_660;

fn ceil(v: u128) -> u128 {
    (v >> 64) + u128::from(v << 64 != 0)
}

/// `⌊a·b / 2ⁿ⌋`.
fn mul_shr(a: u128, b: u128, n: u32) -> Option<u128> {
    U256::mul(a, b).shr(n).try_u128()
}

/// A slope for each atom, Q64.96, by a count: Q64.64.
fn slope(a: u128, by: u128) -> Option<u128> {
    mul_shr(a, by, 32)
}

/// `a·b` of two prices, the low halves' product cut before it is added.
fn mul(a: u128, b: u128) -> Option<u128> {
    let (ai, af) = (a >> 64, a & (ONE - 1));
    let (bi, bf) = (b >> 64, b & (ONE - 1));
    let hi = ai * bi;
    if hi >> 64 != 0 {
        return None;
    }
    let mid = (ai * bf).checked_add(af * bi)?;
    (hi << 64).checked_add(mid)?.checked_add((af * bf) >> 64)
}

/// `eᵘ`, Q64.64, for `u` up to 32: the powers of two taken out, then the
/// series, twenty terms at most.
fn exp(u: u128) -> Option<u128> {
    if u > 32 << 64 {
        return None;
    }
    let n = u / u128::from(LN2);
    // Under `ln 2`: a word.
    let r = u - n * u128::from(LN2);
    let mut sum = ONE + r;
    let mut term = r;
    for i in 2..=20 {
        term = u128::from(((term * r) >> 64) as u64 / i);
        if term == 0 {
            break;
        }
        sum += term;
    }
    // Under 2⁶⁶, by 2⁴⁶ at most.
    Some(sum << n)
}

/// **A characteristic**, without its shift.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shape {
    base: u128,
    slope: u128,
    /// The exponential's part, where the curve has one.
    growth: Option<Growth>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Growth {
    g: u128,
    /// `g / k`.
    area_g: u128,
    k: u128,
    hinge: u64,
}

impl Growth {
    /// `u` and `eᵘ − 1 − u` at `x`.
    fn at(&self, x: u64) -> Option<(u128, u128)> {
        if x <= self.hinge {
            return Some((0, 0));
        }
        let u = slope(self.k, u128::from(x - self.hinge))?;
        Some((u, exp(u)?.checked_sub(ONE)?.checked_sub(u)?))
    }
}

impl Shape {
    fn price(&self, x: u64) -> Option<u128> {
        let line = self.base.checked_add(slope(self.slope, u128::from(x))?)?;
        match &self.growth {
            Some(growth) => line.checked_add(mul_shr(growth.g, growth.at(x)?.1, 64)?),
            None => Some(line),
        }
    }

    /// The area under it up to `x`.
    fn area(&self, x: u64) -> Option<u128> {
        let x_ = u128::from(x);
        let line = self
            .base
            .checked_mul(x_)?
            .checked_add(slope(self.slope, x_ * x_ / 2)?)?;
        let Some(growth) = &self.growth else {
            return Some(line);
        };
        let (u, past) = growth.at(x)?;
        let past = past.saturating_sub(mul_shr(u, u, 64)? / 2);
        line.checked_add(mul_shr(growth.area_g, past, 64)?)
    }
}

/// What a trade pays, and its fees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trade {
    /// What the trader receives: coins on a buy, collateral on a sale.
    pub amount: u64,
    /// The fees together, in the collateral.
    pub fee: u64,
}

/// **What a sale makes the program find again** past pricing it
/// ([`Curve::found_again`]): the end of the ramp, for a market left on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    Nothing,
    /// The end, on a curve that is a line.
    OnALine,
    Ramp,
    /// The end, for a market left past the hinge.
    RampPastTheHinge,
}

/// **A market, as a trade prices it**: its numbers, and the areas every
/// trade starts from, worked out once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Curve {
    shape: Shape,
    shift: i128,
    floor: u128,
    start: u64,
    /// The ramp's end; no ramp where it is not past its start.
    end: u64,
    scalar: u128,
    start_price: u128,
    supply: u64,
    /// The shape's area up to the ramp's start, its end and the supply.
    areas: [Option<u128>; 3],
    /// The curve's area up to the ramp's end, and up to the supply.
    to_end: Option<u128>,
    to_supply: Option<u128>,
    buy_fee: u32,
    sell_fee: u32,
    shares: [u16; 2],
    reflection_bps: u16,
    min_trade: u64,
    floor_reserve: u64,
    price_reserve: u64,
    debt: u64,
    debt_from_price: u64,
}

impl Curve {
    /// `None` for a curve of a kind the module does not price, or of
    /// parameters the program does not take, or fees that leave nothing.
    pub fn new(s: &MarketState) -> Option<Curve> {
        let param = |i: usize| u128::try_from(s.params[i]).ok();
        let growth = match s.curve_kind {
            0 => None,
            1 => {
                let (g, k) = (param(2)?, param(3)?);
                if k == 0 || k >> 96 != 0 {
                    return None;
                }
                let (area_g, _) = U256::mul(g, 1 << 96).div_rem(&U256::from_parts(0, k))?;
                Some(Growth {
                    g,
                    area_g: area_g.try_u128()?,
                    k,
                    hinge: s.hinge,
                })
            }
            _ => return None,
        };
        let whole =
            |fee: u32| u128::from(fee) + u128::from(s.reflection_bps) * (MILLION / BPS) >= MILLION;
        if whole(s.buy_fee)
            || whole(s.sell_fee)
            || u128::from(s.team_share) + u128::from(s.creator_share) > BPS
            || s.floor_price == 0
        {
            return None;
        }
        let shape = Shape {
            base: param(0)?,
            slope: param(1)?,
            growth,
        };
        let mut curve = Curve {
            shape,
            shift: s.shift,
            floor: s.floor_price,
            start: s.ramp_start,
            end: s.ramp_end,
            scalar: s.ramp_scalar,
            start_price: s.start_price,
            supply: s.supply,
            areas: [s.ramp_start, s.ramp_end, s.supply].map(|x| shape.area(x)),
            to_end: None,
            to_supply: None,
            buy_fee: s.buy_fee,
            sell_fee: s.sell_fee,
            shares: [s.creator_share, s.team_share],
            reflection_bps: s.reflection_bps,
            min_trade: s.min_trade,
            floor_reserve: s.floor_reserve,
            price_reserve: s.price_reserve,
            debt: s.debt,
            debt_from_price: s.debt_from_price,
        };
        curve.to_end = curve.ramp_area(curve.end, curve.areas[1]);
        curve.to_supply = curve.area(curve.supply);
        Some(curve)
    }

    /// The shape's price at `x`, shifted.
    fn main_price(&self, x: u64) -> Option<u128> {
        self.shape.price(x)?.checked_add_signed(self.shift)
    }

    /// The shape's area from `lo`, whose own is `below`, to `hi`, whose own
    /// is `above`, shifted.
    fn main_area(
        &self,
        lo: u64,
        below: Option<u128>,
        hi: u64,
        above: Option<u128>,
    ) -> Option<u128> {
        let area = above?.checked_sub(below?)?;
        let moved = self
            .shift
            .unsigned_abs()
            .checked_mul(u128::from(hi.checked_sub(lo)?))?;
        if self.shift >= 0 {
            area.checked_add(moved)
        } else {
            area.checked_sub(moved)
        }
    }

    const fn ramps(&self) -> bool {
        self.end > self.start
    }

    /// The curve's area up to `x`, at the ramp's start or past it on the
    /// ramp, where the shape's own is `above`.
    fn ramp_area(&self, x: u64, above: Option<u128>) -> Option<u128> {
        let width = u128::from(x.checked_sub(self.start)?);
        let under = self.main_area(self.start, self.areas[0], x, above)?;
        let more = self
            .floor
            .checked_mul(width)?
            .checked_add(mul(self.scalar, under)?)?;
        let less = mul(self.scalar, self.start_price)?.checked_mul(width)?;
        self.floor
            .checked_mul(u128::from(self.start))?
            .checked_add(more.checked_sub(less)?)
    }

    /// **The curve's price at `x`.**
    fn price(&self, x: u64) -> Option<u128> {
        if x <= self.start {
            return Some(self.floor);
        }
        let main = self.main_price(x)?;
        if self.ramps() && x <= self.end {
            let past = main.saturating_sub(self.start_price);
            return self.floor.checked_add(mul(self.scalar, past)?);
        }
        Some(main)
    }

    /// **The area under the curve up to `x`.**
    fn area(&self, x: u64) -> Option<u128> {
        if x <= self.start {
            return self.floor.checked_mul(u128::from(x));
        }
        let above = self.shape.area(x);
        if self.ramps() {
            if x <= self.end {
                return self.ramp_area(x, above);
            }
            return self
                .to_end?
                .checked_add(self.main_area(self.end, self.areas[1], x, above)?);
        }
        self.floor
            .checked_mul(u128::from(self.start))?
            .checked_add(self.main_area(self.start, self.areas[0], x, above)?)
    }

    /// What the coins from the supply up to `to` cost a buyer, Q64.64.
    fn cost(&self, to: u64) -> Option<u128> {
        self.main_area(self.supply, self.areas[2], to, self.shape.area(to))
    }

    /// What the next coin costs a buyer at the supply `at`.
    fn ask(&self, at: u64) -> Option<u128> {
        self.main_price(at)
    }

    /// The coins `cash` buys at the price of the next one, and two: no coin
    /// is cheaper. The program halves what is under it.
    fn most(&self, cash: u64) -> Option<u64> {
        let left = u64::MAX - self.supply;
        let coins = (u128::from(cash) << 64).checked_div(self.ask(self.supply)?);
        Some(coins.map_or(left, |coins| {
            u64::try_from(coins + 2).unwrap_or(left).min(left)
        }))
    }

    /// **What a buy of `given` makes the program work**: the times it halves
    /// the coins it may pay, and whether it prices any past the hinge (a
    /// hundredth before it is taken for past it, for the trades that land
    /// before). The most of both for a buy the module does not price.
    pub fn halvings(&self, given: u64) -> (u32, bool) {
        let hinge = self.shape.growth.map(|growth| growth.hinge);
        self.most(given)
            .map_or((u64::BITS, hinge.is_some()), |most| {
                (
                    u64::BITS - most.leading_zeros(),
                    hinge.is_some_and(|hinge| {
                        self.supply.saturating_add(most) > hinge - hinge / 100
                    }),
                )
            })
    }

    /// **What a sale of `coins` makes the program find again**, by where it
    /// leaves the market.
    pub fn found_again(&self, coins: u64) -> Found {
        let after = self.supply.saturating_sub(coins);
        if !self.ramps() || after <= self.start || after >= self.end {
            return Found::Nothing;
        }
        match &self.shape.growth {
            None => Found::OnALine,
            Some(growth) if after > growth.hinge => Found::RampPastTheHinge,
            Some(_) => Found::Ramp,
        }
    }

    /// **The most coins whose cost rounds up to `cash` at most.** `None`
    /// where the curve stops at one more, as the program does.
    fn fill(&self, cash: u64) -> Option<u64> {
        let left = u64::MAX - self.supply;
        let given = u128::from(cash) << 64;
        let most = self.most(cash)?;
        let fits = |coins: u64| {
            self.cost(self.supply + coins)
                .is_some_and(|cost| ceil(cost) <= u128::from(cash))
        };
        let coins = self
            .fill_from_above(most, given)
            .unwrap_or_else(|| halved(most, &fits));
        if coins < left {
            self.cost(self.supply + coins + 1)?;
        }
        Some(coins)
    }

    /// The same, from `most` down: the cost past `given`, at the price of the
    /// last coin, is no more coins than there are too many, prices never
    /// falling. `None` where the curve stops before `most`, or where that
    /// takes too long.
    fn fill_from_above(&self, most: u64, given: u128) -> Option<u64> {
        let mut coins = most;
        for _ in 0..STEPS {
            let at = self.supply + coins;
            let cost = self.cost(at)?;
            let Some(over) = cost.checked_sub(given).filter(|over| *over > 0) else {
                // Few enough: the next is one too many, or is taken.
                if coins == most {
                    return Some(coins);
                }
                if self.cost(at + 1)? > given {
                    return Some(coins);
                }
                coins += 1;
                continue;
            };
            let step = u64::try_from(over / self.ask(at)?.max(1)).ok()?;
            coins = coins.checked_sub(step.max(1))?;
        }
        None
    }

    /// The market's fee on `amount`, and the holders' tax.
    fn fees(&self, amount: u64, rate: u32) -> u128 {
        let amount = u128::from(amount);
        (amount * u128::from(rate)).div_ceil(MILLION)
            + (amount * u128::from(self.reflection_bps)).div_ceil(BPS)
    }

    /// The part of the market's fee on `amount` that goes to the floor.
    fn floors_share(&self, amount: u128, rate: u32) -> u128 {
        let fee = (amount * u128::from(rate)).div_ceil(MILLION);
        self.shares
            .iter()
            .fold(fee, |left, share| left - fee * u128::from(*share) / BPS)
    }

    /// **The least a buyer pays for a coin**: the floor, or more where what
    /// backs it is worth more to each coin, a two-hundredth kept back.
    fn least_ask(&self) -> u128 {
        let drawn = self.debt.saturating_sub(self.debt_from_price);
        let backing = (u128::from(self.floor_reserve) + u128::from(drawn)) * 9_950 / BPS;
        // Under 2⁶⁵ less a two-hundredth: a word.
        (backing.min(u128::from(u64::MAX)) << 64)
            .checked_div(u128::from(self.supply))
            .map_or(0, |backed| backed.max(self.floor))
    }

    /// **A buy of `given` collateral.** `None` for one under the market's
    /// least, or that is paid nothing, or past what the curve can price.
    pub fn buy(&self, given: u64) -> Option<Trade> {
        if given < self.min_trade {
            return None;
        }
        let fee = u64::try_from(self.fees(given, self.buy_fee)).ok()?;
        let put = given.checked_sub(fee).filter(|put| *put > 0)?;
        let coins = self.fill(put)?;
        let most = (u128::from(put) << 64)
            .checked_div(self.least_ask())
            .unwrap_or(u128::MAX);
        let amount = u64::try_from(most).map_or(coins, |most| coins.min(most));
        (amount > 0).then_some(Trade { amount, fee })
    }

    /// **A sale of `coins`.** `None` for more than there are, or one worth
    /// less than the market's least, its fees in it.
    pub fn sell(&self, coins: u64) -> Option<Trade> {
        let after = self.supply.checked_sub(coins)?;
        let worth = self.to_supply?.checked_sub(self.area(after)?)? >> 64;
        // What the market can pay: all but the floor of the coins left, less
        // what is owed to it.
        let kept =
            ceil(self.floor.checked_mul(u128::from(after))?).saturating_sub(u128::from(self.debt));
        let mut most =
            u128::from(self.floor_reserve).saturating_sub(kept) + u128::from(self.price_reserve);
        if worth > most {
            most += self.fee_come_back(most, worth - most);
        }
        let gross = u64::try_from(worth.min(most)).ok()?;
        if gross < self.min_trade {
            return None;
        }
        let fee = u64::try_from(self.fees(gross, self.sell_fee)).ok()?;
        let amount = gross.checked_sub(fee).filter(|paid| *paid > 0)?;
        Some(Trade { amount, fee })
    }

    /// What the floor's own share of a sale's fee lets the sale be paid past
    /// `most`, `short` at most: found by adding it until it adds nothing.
    fn fee_come_back(&self, most: u128, short: u128) -> u128 {
        let mut more = 0;
        for _ in 0..32 {
            let next = self
                .floors_share(most + more, self.sell_fee)
                .saturating_sub(2)
                .min(short);
            if next <= more {
                break;
            }
            more = next;
        }
        more
    }

    /// **The rate before a trade moves the market**, its fees taken:
    /// `(numerator, denominator)`, output over input. `None` for a market
    /// with no price that way.
    pub fn rate(&self, buy: bool) -> Option<(U256, U256)> {
        let fee = if buy { self.buy_fee } else { self.sell_fee };
        let keep = MILLION - u128::from(fee) - u128::from(self.reflection_bps) * (MILLION / BPS);
        if buy {
            let ask = self.ask(self.supply)?.max(self.least_ask());
            (ask > 0).then(|| (U256::mul(keep, ONE), U256::mul(ask, MILLION)))
        } else {
            let bid = self.price(self.supply)?;
            (self.supply > 0 && bid > 0).then(|| (U256::mul(bid, keep), U256::mul(ONE, MILLION)))
        }
    }
}

/// The steps down a price is followed for before the halving takes over.
const STEPS: usize = 64;

/// The most of `0..=most` that fits, by halving.
fn halved(most: u64, fits: &dyn Fn(u64) -> bool) -> u64 {
    let (mut lo, mut hi) = (0, most);
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        if fits(mid) {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    lo
}

/// `⌈n · a / d⌉` or `⌊…⌋`, the most a u64 holds past one; `None` for a
/// divisor of nothing.
pub fn at_rate(amount: u64, n: &U256, d: &U256, up: bool) -> Option<u64> {
    let Some(product) = n.scale(u128::from(amount)) else {
        return Some(u64::MAX);
    };
    let (q, r) = product.div_rem(d)?;
    let q = q
        .try_u128()
        .and_then(|q| u64::try_from(q).ok())
        .unwrap_or(u64::MAX);
    Some(if up && !r.is_zero() {
        q.saturating_add(1)
    } else {
        q
    })
}
