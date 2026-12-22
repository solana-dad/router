//! **What a trade on a curve pays**: the program's arithmetic, on numbers.
//!
//! A curve prices its coin on two reserves, `x` virtual lamports and `y`
//! coins, and `y` is what it holds. The virtual lamports are a function of
//! the lamports raised, `r`: they open at `V₀`, and each lamport raised
//! retires a share `a` of the opening's (the drain, 0.4 on mainnet), until
//! none of the opening's are left and `x = r`:
//!
//! - the tapered shape (1): `V(r) = V₀ + r − ⌈αr(4·10⁴V₀ − αr) / (4·10⁸V₀)⌉`
//!   with `α` the drain in ten-thousandths, until `αr ≥ 2·10⁴V₀`;
//! - the linear shape (60): `V(r) = V₀ + ⌊r(10⁴ − α) / 10⁴⌋`, until
//!   `r > ⌊10⁴V₀ / α⌋`.
//!
//! The fees are three shares of a trade's lamports, the creator's, the
//! program's and the one that stays in the curve, each rate one of two by
//! whether `r` reached a threshold before the trade. Together they are
//! rounded up; the creator's and the program's are each rounded down, and
//! the rest, dust included, stays in `r`.
//!
//! - A buy of `L` lamports puts `n = L − fees` in and is paid
//!   `y − ⌊xy / V(r + n)⌋` coins, those the curve holds at most.
//! - A sale of `T` coins brings the virtual lamports to `⌈xy / (y + T)⌉`,
//!   and is paid `r − q` lamports less the fees, `q` the most lamports
//!   raised whose `V` is not above that.
//!
//! Measured on the program in the conformance bench, both ways, every case.
//! Nothing here reads an account.

use dad_num::U256;

use crate::accounts::{CurveState, Rates};

/// The basis points of a whole.
pub const BPS: u128 = 10_000;

/// The most a curve's drain may be for its price to only worsen with a
/// trade's size, two thirds: past it a buy could be paid more a lamport than
/// a smaller one. Every curve of mainnet drains 4,000.
pub const DRAIN_CAP_BPS: u16 = 6_666;

/// How the virtual lamports drain: the two shapes the program has opened
/// curves with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// The drain slows as lamports are raised.
    Tapered,
    /// The drain is constant, and stops at once.
    Linear,
}

impl Shape {
    /// The shape the program writes as `number`, or `None` for one no curve
    /// was opened with.
    pub const fn of(number: i64) -> Option<Shape> {
        match number {
            1 => Some(Shape::Tapered),
            60 => Some(Shape::Linear),
            _ => None,
        }
    }
}

/// **A curve, as a trade prices it.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Curve {
    pub shape: Shape,
    /// The virtual lamports it opened with, `V₀`.
    pub opening: u128,
    /// The drain, in ten-thousandths, `α`.
    pub drain: u128,
    /// The virtual lamports, `x`, as the account says them.
    pub x: u128,
    /// The coins it is priced as holding, `y`.
    pub y: u128,
    /// The lamports raised, `r`.
    pub raised: u64,
    /// The coins it holds.
    pub held: u64,
    /// The fees a trade is charged, by the lamports raised before it.
    pub rates: Rates,
}

/// What a trade pays, and its fee.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trade {
    /// What the trader receives: coins on a buy, lamports on a sale.
    pub amount: u64,
    /// The three fees together, in lamports.
    pub fee: u64,
}

/// Why a curve's numbers are not priced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unpriced {
    /// A shape no curve of mainnet was opened with.
    Shape,
    /// A drain of nothing, or past [`DRAIN_CAP_BPS`].
    Drain,
    /// The fees are the whole trade.
    Fees,
    /// No virtual lamports, or no coins.
    Empty,
}

impl Curve {
    /// The curve of an account, or why it is not priced.
    pub fn new(s: &CurveState) -> Result<Curve, Unpriced> {
        let shape = Shape::of(s.shape).ok_or(Unpriced::Shape)?;
        if s.drain_bps == 0 || s.drain_bps > DRAIN_CAP_BPS {
            return Err(Unpriced::Drain);
        }
        if s.initial_virtual_sol == 0 || s.virtual_sol == 0 || s.virtual_token == 0 {
            return Err(Unpriced::Empty);
        }
        let rates = s.rates[usize::from(s.real_sol >= s.fee_threshold)];
        let curve = Curve {
            shape,
            opening: u128::from(s.initial_virtual_sol),
            drain: u128::from(s.drain_bps),
            x: u128::from(s.virtual_sol),
            y: u128::from(s.virtual_token),
            raised: s.real_sol,
            held: s.real_token,
            rates,
        };
        if curve.fee_bps() >= BPS {
            return Err(Unpriced::Fees);
        }
        Ok(curve)
    }

    /// The three fees together, in basis points.
    pub fn fee_bps(&self) -> u128 {
        u128::from(self.rates.creator)
            + u128::from(self.rates.protocol)
            + u128::from(self.rates.liquidity)
    }

    /// The fees of `lamports`, rounded up together.
    fn fee(&self, lamports: u128) -> u128 {
        (lamports * self.fee_bps()).div_ceil(BPS)
    }

    /// The lamports raised past which the linear shape's drain has stopped.
    fn linear_end(&self) -> u128 {
        self.opening * BPS / self.drain
    }

    /// **The virtual lamports of `raised` lamports**, `V(r)`. `None` where
    /// the program's arithmetic does not hold the numbers.
    pub fn virtual_sol(&self, raised: u128) -> Option<u128> {
        match self.shape {
            Shape::Tapered => {
                let drained = raised.checked_mul(self.drain)?;
                if drained >= 2 * BPS * self.opening {
                    return Some(raised);
                }
                let whole = 4 * BPS * BPS * self.opening;
                let gone = drained
                    .checked_mul(4 * BPS * self.opening - drained)?
                    .div_ceil(whole);
                (self.opening + raised).checked_sub(gone)
            }
            Shape::Linear if raised > self.linear_end() => Some(raised),
            Shape::Linear => Some(self.opening + raised.checked_mul(BPS - self.drain)? / BPS),
        }
    }

    /// **The most lamports raised whose virtual lamports are not above
    /// `x`**, what a sale leaves in the curve; `None` for an `x` under the
    /// opening's, which the program refuses.
    pub fn raised_at(&self, x: u128) -> Option<u128> {
        if self.shape == Shape::Linear {
            if x > self.linear_end() {
                return Some(x);
            }
            return Some(x.checked_sub(self.opening)? * BPS / (BPS - self.drain));
        }
        if x.checked_mul(self.drain)? >= 2 * BPS * self.opening {
            return Some(x);
        }
        let past = x.checked_sub(self.opening)?;
        // `V(r) ≤ x` is a quadratic of `r`: its root, then the atom or two
        // its floor is away.
        if let Some(mut r) = self.root(past) {
            for _ in 0..4 {
                if self.virtual_sol(r)? > x {
                    r = r.checked_sub(1)?;
                } else if self.virtual_sol(r + 1)? <= x {
                    r += 1;
                } else {
                    return Some(r);
                }
            }
        }
        // Numbers past the root's: the same answer by halves, as the
        // program finds it.
        let (mut low, mut high) = (0, x);
        while low < high {
            let middle = low + (high - low).div_ceil(2);
            if self.virtual_sol(middle)? <= x {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        Some(low)
    }

    /// The root of the tapered shape at `past` virtual lamports over the
    /// opening's, near to an atom where the drain is not a hundredth.
    fn root(&self, past: u128) -> Option<u128> {
        let square = self.drain * self.drain;
        let kept = self.opening * (BPS - self.drain);
        let under = square
            .checked_mul(self.opening)?
            .checked_mul(past + 1)?
            .checked_add(kept.checked_mul(kept)?)?;
        Some((under.isqrt().saturating_sub(kept)).checked_mul(2 * BPS)? / square)
    }

    /// **A buy of `lamports`**: the coins it pays and its fees. `None` for a
    /// buy that pays no coin.
    pub fn buy(&self, lamports: u64) -> Option<Trade> {
        let amount = u128::from(lamports);
        let fee = self.fee(amount);
        let after = self.virtual_sol(u128::from(self.raised) + (amount - fee))?;
        let left = (self.x * self.y).checked_div(after)?;
        let out = self.y.checked_sub(left)?.min(u128::from(self.held));
        if out == 0 {
            return None;
        }
        Some(Trade {
            amount: u64::try_from(out).ok()?,
            fee: u64::try_from(fee).ok()?,
        })
    }

    /// **A sale of `coins`**: the lamports it pays and its fees. `None` for
    /// a sale that is paid nothing, or takes the curve under its opening.
    pub fn sell(&self, coins: u64) -> Option<Trade> {
        let after = self.y + u128::from(coins);
        let left = self.raised_at((self.x * self.y).div_ceil(after))?;
        let gross = u128::from(self.raised).checked_sub(left)?;
        let fee = self.fee(gross);
        let out = gross - fee;
        if out == 0 {
            return None;
        }
        Some(Trade {
            amount: u64::try_from(out).ok()?,
            fee: u64::try_from(fee).ok()?,
        })
    }

    /// `V′` where the curve stands, as a fraction: the virtual lamports the
    /// next lamport raised adds (`up`), or the last one took.
    fn slope(&self, up: bool) -> (u128, u128) {
        let raised = u128::from(self.raised);
        match self.shape {
            Shape::Tapered => {
                let whole = 2 * BPS * BPS * self.opening;
                let drained = self.drain * raised;
                if drained >= 2 * BPS * self.opening {
                    return (1, 1);
                }
                let gone = self.drain * (2 * BPS * self.opening - drained);
                (whole - gone, whole)
            }
            Shape::Linear => {
                let end = self.linear_end();
                if raised > end || (up && raised == end) {
                    (1, 1)
                } else {
                    (BPS - self.drain, BPS)
                }
            }
        }
    }

    /// **The rate before a trade moves the curve**, its fees taken:
    /// `(numerator, denominator)`, output over input. Coins a lamport,
    /// `y · V′ / x`; lamports a coin, the other way up. `None` for numbers
    /// past 256 bits.
    pub fn rate(&self, buy: bool) -> Option<(U256, U256)> {
        let keep = BPS - self.fee_bps();
        let (n, d) = self.slope(buy);
        let coins = U256::mul(self.y, n);
        let lamports = U256::mul(self.x, d);
        Some(if buy {
            (coins.scale(keep)?, lamports.scale(BPS)?)
        } else {
            (lamports.scale(keep)?, coins.scale(BPS)?)
        })
    }

    /// **What a trade of `amount` is paid over the rate at most.**
    ///
    /// A buy: a coin for the floor of the coins left, and what a virtual
    /// lamport buys, `x` being floored. A sale: a lamport for the floor of
    /// the lamports left, and those a virtual lamport stands for,
    /// `10⁴ / (10⁴ − α)` at the most. On the linear shape a trade that
    /// crosses the point where the drain stops is paid a better rate on the
    /// far side: that part at the difference of the two rates.
    pub fn over_the_rate(&self, buy: bool, amount: u64) -> u64 {
        let rounding = if buy {
            1 + self.y.div_ceil(self.x)
        } else {
            1 + BPS.div_ceil(BPS - self.drain)
        };
        let crossed = match self.shape {
            Shape::Tapered => 0,
            Shape::Linear => self
                .crossed(buy, u128::from(amount))
                .unwrap_or(u128::from(u64::MAX)),
        };
        u64::try_from(rounding.saturating_add(crossed)).unwrap_or(u64::MAX)
    }

    /// The part of a linear curve's trade past the point where its drain
    /// stops, at the difference of the rates there.
    fn crossed(&self, buy: bool, amount: u128) -> Option<u128> {
        let end = self.linear_end();
        let raised = u128::from(self.raised);
        let k = self.x.checked_mul(self.y)?;
        let (part, over, under) = if buy {
            if raised >= end {
                return Some(0);
            }
            let part = (raised + amount).saturating_sub(end);
            // `k / end²` a lamport past it, `(1 − α)` of that before.
            let coins = k.div_ceil(end).checked_mul(self.drain)?;
            (part, U256::mul(coins, 1), U256::mul(end, BPS))
        } else {
            if raised <= end {
                return Some(0);
            }
            let part = (self.y + amount + 1).saturating_sub(k / end);
            // `end² / k` a coin above it, `1 / (1 − α)` of that below.
            (
                part,
                U256::mul(end.checked_mul(end)?, self.drain),
                U256::mul(k, BPS - self.drain),
            )
        };
        let (q, rest) = over.scale(part)?.div_rem(&under)?;
        q.try_u128()?.checked_add(u128::from(!rest.is_zero()))
    }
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
