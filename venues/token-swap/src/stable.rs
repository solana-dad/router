//! **The stable curve** (`StableCurve`, curve type 2), as the program works
//! it out: the invariant `D` of the two reserves by Newton's method, the
//! output's new reserve from the input's by Newton's method again, on what
//! the two fees leave of the input.
//!
//! `leverage = 2 · amp`. Each loop stops where a turn changes nothing, or
//! after [`TURNS`] of them, with what it has. The invariant is taken from
//! above and never passes the sum of the reserves, so it is held in 128
//! bits; the products are taken in 256, as the program's.

use dad_num::U256;

use crate::accounts::Fees;
use crate::price::{fee, left, Swapped};

/// The most turns of Newton's method each loop takes (`ITERATIONS`).
pub const TURNS: u8 = 32;

/// **An invariant, and the turns it took to find.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Invariant {
    pub d: u128,
    pub turns: u8,
}

/// **The invariant of `source` and `destination` at `amp`** (`compute_d`),
/// in that order: the program floors a division by the source's reserve,
/// then one by the destination's. `None` where the program has none, and
/// for a pool with a reserve of zero, which swaps nothing.
pub fn invariant(amp: u64, source: u64, destination: u64) -> Option<Invariant> {
    if source == 0 || destination == 0 {
        return None;
    }
    let leverage = u128::from(amp.checked_mul(2)?);
    let (source, destination) = (u128::from(source), u128::from(destination));
    let sum = source + destination;
    let leveraged = U256::mul(leverage, sum);
    let less_one = leverage.checked_sub(1)?;
    let (source, destination) = (U256::from(source * 2 + 1), U256::from(destination * 2 + 1));
    let mut d = sum;
    let mut turns = 0;
    while turns < TURNS {
        turns += 1;
        let product = U256::mul(d, d).div_rem(&source)?.0;
        let product = product.scale(d)?.div_rem(&destination)?.0;
        let top = leveraged.checked_add(&product.scale(2)?)?.scale(d)?;
        let bottom = U256::mul(d, less_one).checked_add(&product.scale(3)?)?;
        let next = top.div_rem(&bottom)?.0.try_u128()?;
        if next == d {
            break;
        }
        d = next;
    }
    Some(Invariant { d, turns })
}

/// **The destination's reserve where the source's is `x`**, on the
/// invariant `d` (`compute_new_destination_amount`), each turn rounded up;
/// and the turns. `None` where a turn's quotient is under one: an input
/// that would drain the pool, which the program refuses.
fn other(amp: u64, x: u128, d: u128) -> Option<(u128, u8)> {
    let leverage = u128::from(amp.checked_mul(2)?);
    let c = U256::mul(d, d)
        .scale(d)?
        .div_rem(&U256::mul(x.checked_mul(4)?, leverage))?
        .0;
    let b = x.checked_add(d.checked_div(leverage)?)?;
    let mut y = d;
    let mut turns = 0;
    while turns < TURNS {
        turns += 1;
        let top = U256::mul(y, y).checked_add(&c)?;
        let bottom = y.checked_mul(2)?.checked_add(b)?.checked_sub(d)?;
        let (floor, rest) = top.div_rem(&U256::from(bottom))?;
        let floor = floor.try_u128()?;
        if floor == 0 {
            return None;
        }
        let next = floor.checked_add(u128::from(!rest.is_zero()))?;
        if next == y {
            break;
        }
        y = next;
    }
    Some((y, turns))
}

/// **`amount` reaches a stable pool** of `reserve_in` and `reserve_out`,
/// on their invariant in that order: what the program takes and pays, and
/// the turns its second loop takes. The curve keeps all the fees leave.
/// `None` where the fees are the whole of it, where nothing would be paid,
/// or where the program has no number.
pub fn swap(
    amp: u64,
    amount: u64,
    reserve_in: u64,
    reserve_out: u64,
    invariant: &Invariant,
    fees: &Fees,
) -> Option<(Swapped, u8)> {
    let wide = u128::from(amount);
    let trade_fee = fee(wide, fees.trade)?;
    let owner_fee = fee(wide, fees.owner_trade)?;
    let net = wide.checked_sub(trade_fee.checked_add(owner_fee)?)?;
    let (y, turns) = other(amp, u128::from(reserve_in).checked_add(net)?, invariant.d)?;
    let pays = u128::from(reserve_out).checked_sub(y)?;
    if net == 0 || pays == 0 {
        return None;
    }
    Some((
        Swapped {
            takes: amount,
            pays: u64::try_from(pays).ok()?,
            trade_fee: u64::try_from(trade_fee).ok()?,
            owner_fee: u64::try_from(owner_fee).ok()?,
        },
        turns,
    ))
}

/// **The turns the owner's fee takes**: the program mints it for what the
/// invariant falls by when it leaves the pool the swap made, so it finds
/// that pool's invariant, its base's reserve first, and the one without
/// the fee, the input's first. What leaves is half the fee (at least an
/// atom), and what a swap of the other half would be before its own two
/// fees, rounded up.
pub fn owner_fee_turns(
    amp: u64,
    base_in: bool,
    reserve_in: u64,
    reserve_out: u64,
    owner_fee: u64,
    fees: &Fees,
) -> Option<u32> {
    let half = (owner_fee / 2).max(1);
    let (kept, whole) = left(fees)?;
    let before_fees = u128::from(half).checked_mul(whole)?.div_ceil(kept);
    let leaves = u64::try_from(before_fees).ok()?.checked_add(half)?;
    let whole = if base_in {
        invariant(amp, reserve_in, reserve_out)
    } else {
        invariant(amp, reserve_out, reserve_in)
    }?;
    let less = invariant(amp, reserve_in.checked_sub(leaves)?, reserve_out)?;
    Some(u32::from(whole.turns) + u32::from(less.turns))
}

/// **The curve's slope where it stands**, over 2⁶⁴ and rounded up: of the
/// output's reserve `y` an atom of the input's `x` takes `(q + y) / (q +
/// x)` as an amount goes to nothing, with `q = 4 · leverage · (x · y)² /
/// d³`. `q` is held in 64 fractional bits, rounded up in the numerator and
/// down in the denominator, so that the fraction is never under the slope.
fn slope(amp: u64, x: u64, y: u64, d: u128) -> Option<U256> {
    let leverage4 = u128::from(amp).checked_mul(8)?;
    let product = u128::from(x).checked_mul(u128::from(y))?;
    let (squared, d) = (U256::mul(product, product), U256::from(d));
    let q = |up: bool| -> Option<U256> {
        squared
            .div_round(&d, up)?
            .scale(leverage4)?
            .div_round(&d, up)?
            .checked_shl64()?
            .div_round(&d, up)
    };
    let top = q(true)?.checked_add(&U256::from(y).checked_shl64()?)?;
    let bottom = q(false)?.checked_add(&U256::from(x).checked_shl64()?)?;
    top.checked_shl64()?.div_round(&bottom, true)
}

/// **The rate of a pool before a swap moves it**: an atom of the input is
/// worth `top / (whole · 2⁶⁴)` of the output, the two fees taken at their
/// fractions.
#[derive(Debug, Clone, Copy)]
pub struct Rate {
    slope: U256,
    kept: u64,
    whole: u64,
}

impl Rate {
    /// `None` where there is no rate: fees that leave nothing, or whose
    /// fractions have more than 64 bits together.
    pub fn of(amp: u64, reserve_in: u64, reserve_out: u64, d: u128, fees: &Fees) -> Option<Rate> {
        let (kept, whole) = left(fees)?;
        Some(Rate {
            slope: slope(amp, reserve_in, reserve_out, d)?,
            kept: u64::try_from(kept).ok()?,
            whole: u64::try_from(whole).ok()?,
        })
    }

    /// `amount · part / whole` of the input at the slope, rounded up and
    /// [`u64::MAX`] past a u64.
    fn worth(&self, amount: u64, part: u64, whole: u64) -> Option<u64> {
        let Some(top) = self.slope.scale(u128::from(amount) * u128::from(part)) else {
            return Some(u64::MAX);
        };
        Some(saturate(
            top.div_round(&U256::from(whole).checked_shl64()?, true)?,
        ))
    }

    /// **`amount` at the rate**: exact-in what it is worth, rounded up;
    /// otherwise what it costs, rounded down.
    pub fn at(&self, amount: u64, exact_in: bool) -> Option<u64> {
        if exact_in {
            return self.worth(amount, self.kept, self.whole);
        }
        let top = U256::from(u128::from(amount) * u128::from(self.whole)).checked_shl64()?;
        let bottom = self.slope.scale(u128::from(self.kept))?;
        Some(saturate(top.div_round(&bottom, false)?))
    }
}

fn saturate(v: U256) -> u64 {
    v.try_u128()
        .and_then(|v| u64::try_from(v).ok())
        .unwrap_or(u64::MAX)
}

/// **The small-trade bound**: the most a swap of `amount` is paid over
/// [`Rate::at`]'s answer. Three roundings pay it: the invariant's, which
/// is what the curve would pay for nothing at all; the two loops', an atom
/// each; and the fees', each rounded down, worth what they leave over
/// their fractions at the rate.
pub fn small_trade_bound(
    amp: u64,
    amount: u64,
    reserve_in: u64,
    reserve_out: u64,
    d: u128,
    fees: &Fees,
) -> u64 {
    let bound = || -> Option<u64> {
        let rate = Rate::of(amp, reserve_in, reserve_out, d, fees)?;
        let wide = u128::from(amount);
        let taken = fee(wide, fees.trade)?.checked_add(fee(wide, fees.owner_trade)?)?;
        let net = u64::try_from(wide.checked_sub(taken)?).ok()?;
        let over = rate
            .worth(net, 1, 1)?
            .saturating_sub(rate.worth(amount, rate.kept, rate.whole)?);
        let (y, _) = other(amp, u128::from(reserve_in), d)?;
        let free = u64::try_from(u128::from(reserve_out).saturating_sub(y)).ok()?;
        free.checked_add(over)?.checked_add(2)
    };
    bound().unwrap_or(0)
}
