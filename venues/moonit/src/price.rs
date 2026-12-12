//! **What a trade pays on a curve, on numbers**: the curve's state as its
//! account holds it, the config's fee, and an amount. No account is read
//! here.
//!
//! A curve's price is a function of its **position**, what it has sold of
//! the coin: `total_supply − curve_amount`, the account's field and not
//! the token account's balance. Each shape prices a stretch of positions
//! as the program does:
//!
//! - **a constant product** (`ConstantProductV1`, `V2`) on reserves the
//!   program fixes for the shape: `t₀` atoms of the coin and `c₀` lamports,
//!   `k = t₀ · c₀`. At a position `p` the coin reserve is `T = t₀ − p` and
//!   the SOL reserve `C = ⌊k / T⌋`, and a trade is the difference of two
//!   such floors;
//! - **a line** (`LinearV1`): the price per token rises from `coef_b`
//!   lamports at an empty curve to `threshold · 10^d / m` at `m`, 55 % of
//!   the supply, where the market cap meets the threshold; what a stretch
//!   from `a₀` to `a₀ + Δ` costs is the integral,
//!   `Δ · (2 · coef_b · m² + K · (2a₀ + Δ)) / (2 · m² · 10^d)`,
//!   `K = threshold · 10^d − coef_b · m`;
//! - **a flat curve** (`FlatCurveV1`, and the sales of
//!   `FlatCurveV1AntiSnipe`): one price per atom, `threshold / m` at `m`,
//!   49 % of the supply, which the program holds as a decimal of 28
//!   places rounded half up: `P = ⌊threshold · 10³⁰ / (49 · supply)⌉`
//!   over 10²⁸.
//!
//! The fee is the config's, in basis points of the SOL a trade moves,
//! rounded down: a buy's off its input before the curve, a sale's off what
//! the curve pays, a buy that pins its tokens on top of what they cost.
//!
//! Two walls stop a trade. At the market cap threshold (the curve's price
//! at its position times the position) the curve trades no more, either
//! way: it is complete. And a buy may not take the position past a share
//! of the supply, by shape: 82.01 % on a constant product, 67 % on the
//! line, 50.01 % on a flat curve.

use dad_num::{mul_div_floor, U256};
use dad_venue::Refusal;
use rust_decimal::{prelude::ToPrimitive as _, Decimal, MathematicalOps as _};

use crate::accounts::{CurveAccount, CurveType};

/// The whole, in basis points.
pub const BPS: u128 = 10_000;
/// The 28 places of the program's decimals.
pub const DECIMAL_SCALE: u128 = 10_000_000_000_000_000_000_000_000_000;
/// A decimal's mantissa is 96 bits: a flat price past it keeps fewer
/// places than 28, how many is not measured.
const DECIMAL_MANTISSA_END: u128 = 1 << 96;

/// The constant product's reserves at an empty curve, in atoms of a coin
/// of nine places and in lamports, by shape.
pub const PRODUCT_V1: (u128, u128) = (1_073_000_000_000_000_000, 30_000_000_000);
pub const PRODUCT_V2: (u128, u128) = (1_060_000_000_000_000_000, 14_000_000_000);
/// **The one supply and the one number of places the module prices a
/// curve at**: a billion tokens of nine places. The program makes a
/// constant product with these and no other. Its config lets a line or a
/// flat curve be made of six to nine places and of 10⁷ to 10⁹ tokens, and
/// it holds such a curve's price per whole token, which only at nine
/// places is the price per atom: at seven places a lamport of a flat
/// curve buys 97 atoms where the price per atom says 98 (on the bench).
/// Every recorded curve is a billion tokens of nine places; the module
/// does not open another.
pub const SUPPLY: u128 = 1_000_000_000_000_000_000;
pub const DECIMALS: u8 = 9;

/// The position at which the market cap meets the threshold, in basis
/// points of the supply: it fixes the line and the flat price.
pub const LINE_THRESHOLD_BPS: u128 = 5_500;
pub const FLAT_THRESHOLD_BPS: u128 = 4_900;

/// How near its threshold a line is taken to be complete: from a market
/// cap of `threshold · (1 − 1 / LINE_THRESHOLD_MARGIN)` on.
pub const LINE_THRESHOLD_MARGIN: u128 = 1 << 30;

/// The share of the supply a buy may not take the position to, by shape,
/// in basis points: it must leave it under.
pub const PRODUCT_LIMIT_BPS: u128 = 8_201;
pub const LINE_LIMIT_BPS: u128 = 6_700;
pub const FLAT_LIMIT_BPS: u128 = 5_001;

/// How a curve prices, with the numbers its shape fixes worked out once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// `k` and the reserves at the position.
    Product {
        k: u128,
        token: u128,
        collateral: u128,
    },
    /// `m²` and `K`.
    Line { m2: u128, k: u128 },
    /// The price's mantissa over 10²⁸.
    Flat { price: u128 },
}

/// **A curve at its position**, ready to price.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Curve {
    pub kind: CurveType,
    pub supply: u128,
    /// What the curve has not sold, the account's field.
    pub curve_amount: u128,
    /// What it has sold.
    pub position: u128,
    /// `10^decimals`.
    pub unit: u128,
    pub threshold: u128,
    pub coef_b: u128,
    pub shape: Shape,
}

/// What a trade does, at the curve: what it pays or takes, its fee, and the
/// position it leaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trade {
    /// Exact-in: what the trader receives. Exact-out: what it gives.
    pub amount: u64,
    /// In lamports.
    pub fee: u64,
    pub position: u128,
}

/// The fee on `lamports`, rounded down.
pub fn fee_of(lamports: u128, fee_bps: u16) -> u128 {
    lamports * u128::from(fee_bps) / BPS
}

const LINE: Refusal = Refusal::Degenerate("the line's numbers do not compute");
const FLAT: Refusal = Refusal::Degenerate("the flat price does not compute");

impl Curve {
    /// **The curve its account describes.** A currency other than SOL, a
    /// curve of another supply than a billion tokens or other places than
    /// nine ([`SUPPLY`], [`DECIMALS`]), or one whose numbers leave a u128,
    /// is not priced.
    pub fn of(account: &CurveAccount) -> Result<Curve, Refusal> {
        if account.collateral_currency != 0 || account.marketcap_currency != 0 {
            return Err(Refusal::Unsupported("a curve not priced in SOL"));
        }
        let supply = u128::from(account.total_supply);
        let curve_amount = u128::from(account.curve_amount);
        let position = supply.checked_sub(curve_amount).ok_or(Refusal::Degenerate(
            "a curve with more unsold than its supply",
        ))?;
        let unit = 10u128
            .checked_pow(u32::from(account.decimals))
            .filter(|_| account.decimals <= 18)
            .ok_or(Refusal::Degenerate(
                "a coin of more places than a curve has",
            ))?;
        let threshold = u128::from(account.marketcap_threshold);
        if threshold == 0 {
            return Err(Refusal::Degenerate("a curve with no threshold"));
        }
        let coef_b = u128::from(account.coef_b);
        // The program holds a curve's price per whole token. At nine places
        // and a billion tokens that is the price per atom this module
        // computes; at others it is not, and the program pays otherwise.
        if supply != SUPPLY || account.decimals != DECIMALS {
            return Err(Refusal::Unsupported(
                "a curve of another supply than a billion tokens, or other places than nine",
            ));
        }
        let shape = match account.curve_type {
            CurveType::ConstantProductV1 | CurveType::ConstantProductV2 => {
                let (t0, c0) = if account.curve_type == CurveType::ConstantProductV1 {
                    PRODUCT_V1
                } else {
                    PRODUCT_V2
                };
                let k = t0 * c0;
                // The supply is under `t₀`: the reserve never empties.
                let token = t0 - position;
                Shape::Product {
                    k,
                    token,
                    collateral: k / token,
                }
            }
            CurveType::Linear => {
                // 55 % of a billion tokens: a whole number of atoms.
                let m = supply * LINE_THRESHOLD_BPS / BPS;
                let m2 = m.checked_mul(m).ok_or(LINE)?;
                let k = threshold
                    .checked_mul(unit)
                    .and_then(|t| t.checked_sub(coef_b.checked_mul(m)?))
                    .filter(|k| *k != 0 && m != 0)
                    .ok_or(LINE)?;
                Shape::Line { m2, k }
            }
            CurveType::Flat | CurveType::FlatAntiSnipe => Shape::Flat {
                price: flat_price(supply, threshold)?,
            },
        };
        Ok(Curve {
            kind: account.curve_type,
            supply,
            curve_amount,
            position,
            unit,
            threshold,
            coef_b,
            shape,
        })
    }

    /// **Whether the curve trades**: its market cap, the price at its
    /// position times the position, is under its threshold. At it the
    /// program refuses every trade, either way, and before a trade only: a
    /// buy may take the cap past the threshold.
    ///
    /// - On a constant product the price is the SOL reserve over the coin
    ///   reserve, `C / T`, and the cap `C · p / T`, exactly.
    /// - On a flat curve it is `⌊p · P / 10²⁸⌋`, exactly.
    /// - On a line it is `p · (coef_b · m² + K · p) / (m² · 10^d)`, which the
    ///   program works out in decimals: its last places make the curve
    ///   stop a few thousand atoms of position either side of where the
    ///   exact cap meets the threshold (4,321 after it and 7,881 before it,
    ///   measured on two lines). The module takes a line to be complete
    ///   from a cap of [`LINE_THRESHOLD_MARGIN`] under its threshold: some
    ///   hundred million atoms of position before, where the program still
    ///   trades and the module declines.
    pub fn trades(&self) -> bool {
        match self.shape {
            Shape::Product {
                token, collateral, ..
            } => U256::mul(collateral, self.position) < U256::mul(self.threshold, token),
            Shape::Flat { price } => {
                U256::mul(self.position, price) < U256::mul(self.threshold, DECIMAL_SCALE)
            }
            Shape::Line { m2, k } => {
                let cap = U256::mul(self.coef_b, m2)
                    .checked_add(&U256::mul(k, self.position))
                    .and_then(|inner| inner.scale(self.position))
                    .and_then(|cap| cap.scale(LINE_THRESHOLD_MARGIN));
                let under = U256::mul3(m2, self.unit, LINE_THRESHOLD_MARGIN - 1)
                    .and_then(|den| den.scale(self.threshold));
                matches!((cap, under), (Some(cap), Some(under)) if cap < under)
            }
        }
    }

    /// The position a buy must leave the curve under.
    pub fn limit(&self) -> u128 {
        let bps = match self.kind {
            CurveType::ConstantProductV1 | CurveType::ConstantProductV2 => PRODUCT_LIMIT_BPS,
            CurveType::Linear => LINE_LIMIT_BPS,
            CurveType::Flat | CurveType::FlatAntiSnipe => FLAT_LIMIT_BPS,
        };
        self.supply.saturating_mul(bps) / BPS
    }

    /// Whether a buy of `tokens` stays inside the curve: what it has not
    /// sold, and the limit of its shape.
    fn sells(&self, tokens: u128) -> bool {
        tokens <= self.curve_amount
            && self
                .position
                .checked_add(tokens)
                .is_some_and(|after| after < self.limit())
    }

    /// The lamports the stretch of `tokens` atoms below the position cost,
    /// rounded down: what the curve pays for them on a sale.
    pub fn below(&self, tokens: u128) -> Option<u128> {
        let from = self.position.checked_sub(tokens)?;
        match self.shape {
            Shape::Product {
                k,
                token,
                collateral,
            } => collateral.checked_sub(k / token.checked_add(tokens)?),
            Shape::Line { m2, k } => {
                let (num, den) = self.line_cost(m2, k, from, tokens)?;
                num.div_rem(&den)?.0.try_u128()
            }
            Shape::Flat { price } => mul_div_floor(tokens, price, DECIMAL_SCALE),
        }
    }

    /// The lamports the stretch of `tokens` atoms above the position cost,
    /// rounded down: what a buy that pins its tokens pays the curve, to the
    /// atom on a constant product and a flat curve. On a line the program
    /// charges some large buys a lamport less.
    pub fn above(&self, tokens: u128) -> Option<u128> {
        match self.shape {
            Shape::Product {
                k,
                token,
                collateral,
            } => {
                let left = token.checked_sub(tokens).filter(|left| *left != 0)?;
                (k / left).checked_sub(collateral)
            }
            Shape::Line { m2, k } => {
                let (num, den) = self.line_cost(m2, k, self.position, tokens)?;
                num.div_rem(&den)?.0.try_u128()
            }
            Shape::Flat { price } => mul_div_floor(tokens, price, DECIMAL_SCALE),
        }
    }

    /// **The exact cost of `delta` atoms from `from` on a line**, as a
    /// fraction of two numbers: `Δ · (2 · coef_b · m² + K · (2a₀ + Δ))` over
    /// `2 · m² · 10^d`.
    pub fn line_cost(&self, m2: u128, k: u128, from: u128, delta: u128) -> Option<(U256, U256)> {
        let span = from.checked_mul(2)?.checked_add(delta)?;
        let inner = U256::mul3(2, self.coef_b, m2)?.checked_add(&U256::mul(k, span))?;
        Some((inner.scale(delta)?, U256::mul3(2, m2, self.unit)?))
    }

    fn whole(atoms: u128) -> Option<Decimal> {
        Decimal::try_from_i128_with_scale(i128::try_from(atoms).ok()?, u32::from(DECIMALS)).ok()
    }

    /// The program's current price and slope in SOL and whole tokens.
    pub(crate) fn line_terms(&self) -> Option<(Decimal, Decimal)> {
        let m = Self::whole(self.supply * LINE_THRESHOLD_BPS / BPS)?;
        let b = Self::whole(self.coef_b)?;
        let slope = Self::whole(self.threshold)?
            .checked_div(m)?
            .checked_sub(b)?
            .checked_div(m)?;
        let price = slope
            .checked_mul(Self::whole(self.position)?)?
            .checked_add(b)?;
        Some((price, slope))
    }

    fn line_discriminant(price: Decimal, slope: Decimal, sol: Decimal) -> Option<Decimal> {
        price
            .checked_mul(price)?
            .checked_add(Decimal::TWO.checked_mul(slope)?.checked_mul(sol)?)
    }

    /// Bound the output gained in rounding the discriminant and root.
    /// A positive error `e` in the discriminant moves the root by at
    /// most `e / (2·price)`. In the small-number range each intermediate
    /// keeps 28 places. The full u64 input and threshold range can use
    /// up to four more integer places instead.
    pub(crate) fn line_buy_rounding(&self, gross: u64) -> Option<u64> {
        let (price, slope) = self.line_terms()?;
        let radicand = Self::line_discriminant(price, slope, Self::whole(gross.into())?)?;
        let ulp = Decimal::new(1, if radicand < Decimal::ONE { 28 } else { 24 });
        let err = ulp.checked_div(price)?.checked_add(ulp)?;
        // Convert the difference in roots into token atoms before the
        // division, so a product of two very small decimals cannot vanish.
        err.checked_mul(Decimal::from(self.unit as u64))?
            .checked_div(slope)?
            .ceil()
            .to_u64()?
            .checked_add(2)
    }

    /// Invert the line in the program's units: whole tokens and SOL.
    /// It rounds each term of `p² + 2s·net` separately before taking the
    /// square root, where `p` is the current price and `s` the slope.
    /// Inverting the exact integral instead doesn't reproduce that rounding.
    fn line_bought(&self, net: u128) -> Option<u128> {
        let (price, slope) = self.line_terms()?;
        let radicand = Self::line_discriminant(price, slope, Self::whole(net)?)?;
        radicand
            .sqrt()?
            .checked_sub(price)?
            .checked_div(slope)?
            .checked_mul(Decimal::from(self.unit as u64))?
            .to_u128()
    }

    /// **The tokens `net` lamports buy at the curve**, the fee off already.
    pub fn bought(&self, net: u128) -> Result<u128, Refusal> {
        match self.shape {
            Shape::Product {
                k,
                token,
                collateral,
            } => {
                let reserve = collateral.checked_add(net).ok_or(Refusal::NoDepth)?;
                Ok(token.saturating_sub(k / reserve))
            }
            Shape::Line { .. } => self.line_bought(net).ok_or(LINE),
            Shape::Flat { price } => mul_div_floor(net, DECIMAL_SCALE, price).ok_or(FLAT),
        }
    }

    /// **An exact-in buy of `amount` lamports**: the fee off the input,
    /// what is left buys at the curve.
    pub fn buy_in(&self, amount: u64, fee_bps: u16) -> Result<Trade, Refusal> {
        let amount = u128::from(amount);
        let fee = fee_of(amount, fee_bps);
        let net = amount - fee;
        if net == 0 {
            return Err(Refusal::NoDepth);
        }
        let tokens = self.bought(net)?;
        if tokens == 0 || !self.sells(tokens) {
            return Err(Refusal::NoDepth);
        }
        Ok(Trade {
            amount: u64::try_from(tokens).map_err(|_| Refusal::NoDepth)?,
            fee: u64::try_from(fee).map_err(|_| Refusal::NoDepth)?,
            position: self.position + tokens,
        })
    }

    /// **An exact-in sale of `tokens`**: the curve pays the stretch below
    /// its position, and the fee comes off that.
    pub fn sell_in(&self, tokens: u64, _fee_bps: u16) -> Result<Trade, Refusal> {
        let tokens = u128::from(tokens);
        let gross = self.below(tokens).ok_or(Refusal::NoDepth)?;
        let fee = fee_of(gross, _fee_bps);
        let paid = gross - fee;
        if gross == 0 || paid == 0 {
            return Err(Refusal::NoDepth);
        }
        Ok(Trade {
            amount: u64::try_from(paid).map_err(|_| Refusal::NoDepth)?,
            fee: u64::try_from(fee).map_err(|_| Refusal::NoDepth)?,
            position: self.position - tokens,
        })
    }

    /// **A buy that pins `tokens`**: what they cost, and the fee on top.
    pub fn buy_out(&self, tokens: u64, fee_bps: u16) -> Result<Trade, Refusal> {
        let tokens = u128::from(tokens);
        if !self.sells(tokens) {
            return Err(Refusal::NoDepth);
        }
        let cost = self.above(tokens).ok_or(Refusal::NoDepth)?;
        if cost == 0 {
            return Err(Refusal::NoDepth);
        }
        let fee = fee_of(cost, fee_bps);
        Ok(Trade {
            amount: u64::try_from(cost + fee).map_err(|_| Refusal::NoDepth)?,
            fee: u64::try_from(fee).map_err(|_| Refusal::NoDepth)?,
            position: self.position + tokens,
        })
    }
}

impl Curve {
    /// **A sale that pins `lamports`**: the fee is the config's share of
    /// what the trader receives, the curve pays that and the fee, and the
    /// tokens it takes for them are worked back from the curve, rounded
    /// down. On a line the program works them back in decimals whose last
    /// places this module does not reproduce: no number.
    pub fn sell_out(&self, lamports: u64, fee_bps: u16) -> Result<Trade, Refusal> {
        let lamports = u128::from(lamports);
        let fee = fee_of(lamports, fee_bps);
        let gross = lamports + fee;
        let tokens = match self.shape {
            Shape::Product {
                k,
                token,
                collateral,
            } => {
                let left = collateral
                    .checked_sub(gross)
                    .filter(|left| *left != 0)
                    .ok_or(Refusal::NoDepth)?;
                (k / left).checked_sub(token).ok_or(Refusal::NoDepth)?
            }
            Shape::Flat { price } => {
                mul_div_floor(gross, DECIMAL_SCALE, price).ok_or(Refusal::NoDepth)?
            }
            Shape::Line { .. } => {
                return Err(Refusal::Unsupported(
                    "a sale of a line with its SOL pinned: the program works the tokens back \
                     in decimals whose last places the module does not reproduce",
                ))
            }
        };
        if tokens == 0 || tokens > self.position {
            return Err(Refusal::NoDepth);
        }
        Ok(Trade {
            amount: u64::try_from(tokens).map_err(|_| Refusal::NoDepth)?,
            fee: u64::try_from(fee).map_err(|_| Refusal::NoDepth)?,
            position: self.position - tokens,
        })
    }
}

/// The flat price as the program holds it: the mantissa of a decimal of 28
/// places, `threshold · 10³⁰ / (49 · supply)` rounded half up. A tie on the
/// last place, which no curve on chain has, is not priced: the program's
/// rule there is not measured.
pub fn flat_price(supply: u128, threshold: u128) -> Result<u128, Refusal> {
    let den = supply.checked_mul(FLAT_THRESHOLD_BPS / 100).ok_or(FLAT)?;
    let (q, r) = U256::mul(threshold, DECIMAL_SCALE * 100)
        .div_rem(&U256::from(den))
        .ok_or(FLAT)?;
    let (q, r) = (q.try_u128().ok_or(FLAT)?, r.try_u128().ok_or(FLAT)?);
    if den % 2 == 0 && r == den / 2 {
        return Err(Refusal::Unsupported(
            "a flat price on a tie of its last place",
        ));
    }
    let price = q + u128::from(r >= den.div_ceil(2));
    if price == 0 || price >= DECIMAL_MANTISSA_END {
        return Err(Refusal::Unsupported(
            "a flat price the program's decimals do not hold to 28 places",
        ));
    }
    Ok(price)
}
