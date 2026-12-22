//! **What a trade on a curve pays**: the program's arithmetic, on numbers.
//!
//! A curve is a constant product of its two virtual reserves, `x` lamports
//! and `y` coins, which open at 20 SOL and a billion coins or, on the older
//! curves, at 30 SOL and 1.073 billion. Two fees of the same rate, the
//! creator's and the program's, are taken off a trade's lamports, each
//! rounded down: `f` basis points each, by the curve's market value before
//! the trade ([`fee_bps`]).
//!
//! - A buy of `L` lamports puts `n = L − 2⌊Lf / 10⁴⌋` in and is paid
//!   `⌊yn / (x + n)⌋` coins. Past what brings the lamports raised to
//!   [`TARGET`], `⌊10⁴ · left / (10⁴ − 2f)⌋`, the program takes that much
//!   alone: the rest of the amount stays with the trader.
//! - A sale of `T` coins is paid `g = ⌊xT / (y + T)⌋` lamports, less
//!   `2⌊gf / 10⁴⌋`.
//!
//! Measured on the program in the conformance bench, both ways, every case.
//! Nothing here reads an account.

use dad_num::U256;

use crate::accounts::CurveState;

/// The basis points of a whole.
pub const BPS: u128 = 10_000;

/// The lamports raised at which a curve is complete: the program trades it
/// no more, and its operator moves it to its pool.
pub const TARGET: u64 = 85_000_000_000;

/// The coins every coin has, a billion of six decimals: what a curve's
/// market value is counted on.
pub const SUPPLY: u128 = 1_000_000_000_000_000;

/// **Each fee's rate by the curve's market value in lamports**, the highest
/// value a rate holds for, inclusive; past the last, [`LAST_FEE_BPS`]. A
/// curve that opened where mainnet's did completes inside the first.
pub const FEES: [(u128, u16); 10] = [
    (800_000_000_000, 100),
    (4_000_000_000_000, 95),
    (12_000_000_000_000, 90),
    (24_000_000_000_000, 85),
    (40_000_000_000_000, 80),
    (64_000_000_000_000, 75),
    (120_000_000_000_000, 70),
    (200_000_000_000_000, 65),
    (280_000_000_000_000, 60),
    (400_000_000_000_000, 55),
];

/// Each fee's rate past the last value of [`FEES`].
pub const LAST_FEE_BPS: u16 = 50;

/// **The rate of each of the two fees** of a curve worth `value` lamports.
pub fn fee_bps(value: u128) -> u16 {
    FEES.iter()
        .find(|(up_to, _)| value <= *up_to)
        .map_or(LAST_FEE_BPS, |(_, bps)| *bps)
}

/// **A curve, as a trade prices it.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Curve {
    /// The virtual lamports, `x`.
    pub x: u128,
    /// The virtual coins, `y`.
    pub y: u128,
    /// The lamports raised.
    pub raised: u64,
    /// The coins held.
    pub held: u64,
    /// The rate of each of the two fees, in basis points.
    pub fee_bps: u16,
}

/// What a trade pays, and its fee.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trade {
    /// What the trader receives: coins on a buy, lamports on a sale.
    pub amount: u64,
    /// What leaves the trader: the amount asked, less where a buy fills the
    /// curve.
    pub takes: u64,
    /// The two fees together, in lamports.
    pub fee: u64,
}

impl Curve {
    /// The curve of an account; `None` for one with no virtual reserves.
    pub fn new(s: &CurveState) -> Option<Curve> {
        let (x, y) = (u128::from(s.virtual_quote), u128::from(s.virtual_base));
        if x == 0 {
            return None;
        }
        let value = (x * SUPPLY).checked_div(y)? + u128::from(!(x * SUPPLY).is_multiple_of(y));
        Some(Curve {
            x,
            y,
            raised: s.quote_reserve,
            held: s.base_reserve,
            fee_bps: fee_bps(value),
        })
    }

    /// The lamports a buy can still put in before the curve's target.
    pub const fn room(&self) -> u64 {
        TARGET.saturating_sub(self.raised)
    }

    /// The two fees of `lamports`.
    fn fee(&self, lamports: u128) -> u128 {
        lamports * u128::from(self.fee_bps) / BPS * 2
    }

    /// What is left of ten thousand lamports after the two fees.
    fn kept(&self) -> u128 {
        BPS - 2 * u128::from(self.fee_bps)
    }

    /// **A buy of `lamports`**: the coins it pays, what it takes and its
    /// fees. `None` for a complete curve, or a buy that pays no coin.
    pub fn buy(&self, lamports: u64) -> Option<Trade> {
        let fills = u128::from(self.room()) * BPS / self.kept();
        let takes = u128::from(lamports).min(fills);
        let fee = self.fee(takes);
        let put = takes - fee;
        let out = self.y * put / (self.x + put);
        if out == 0 || out > u128::from(self.held) {
            return None;
        }
        Some(Trade {
            amount: u64::try_from(out).ok()?,
            takes: u64::try_from(takes).ok()?,
            fee: u64::try_from(fee).ok()?,
        })
    }

    /// **A sale of `coins`**: the lamports it pays and its fees. `None` for
    /// a sale that is paid nothing, or that the lamports raised do not
    /// cover.
    pub fn sell(&self, coins: u64) -> Option<Trade> {
        let given = u128::from(coins);
        let gross = self.x * given / (self.y + given);
        let fee = self.fee(gross);
        let out = gross - fee;
        if out == 0 || gross > u128::from(self.raised) {
            return None;
        }
        Some(Trade {
            amount: u64::try_from(out).ok()?,
            takes: coins,
            fee: u64::try_from(fee).ok()?,
        })
    }

    /// **The rate before a trade moves the curve**, its fees taken or not:
    /// `(numerator, denominator)`, output over input.
    pub fn rate(&self, buy: bool, with_fee: bool) -> (U256, U256) {
        let keep = if with_fee { self.kept() } else { BPS };
        let (n, d) = if buy {
            (self.y, self.x)
        } else {
            (self.x, self.y)
        };
        (U256::mul(n, keep), U256::mul(d, BPS))
    }

    /// **What a trade of `amount` is paid over the rate at most**: on a buy,
    /// what the two fees' floors leave of a lamport each, `(Lf) mod 10⁴`
    /// ten-thousandths of one, at the rate before the fees; on a sale,
    /// a lamport: their floors leave less than two.
    pub fn over_the_rate(&self, buy: bool, amount: u64) -> u64 {
        if !buy {
            return 1;
        }
        let kept = 2 * (u128::from(amount) * u128::from(self.fee_bps) % BPS);
        let (n, d) = self.rate(true, false);
        d.scale(BPS)
            .and_then(|d| at_rate(kept as u64, &n, &d, true))
            .unwrap_or(u64::MAX)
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
