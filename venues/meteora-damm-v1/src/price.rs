//! **What a swap pays, on numbers**: the vaults' shares, the fee, the two
//! curves, and what an amount is worth at a pool's price.
//!
//! A pool holds no tokens. It holds shares of two vaults, and its reserve
//! of a token is what its shares of that token's vault are worth: `pool_lp
//! · unlocked / supply`, rounded down, where `unlocked` is all the vault
//! holds less the profit it still keeps locked at the clock. A swap runs in
//! three steps, and the curve is only the middle one:
//!
//! 1. **the deposit.** The trade fee is `⌊amount · n / d⌋` of the input, at
//!    least one atom where the pool has one, and the protocol's part of it
//!    is `⌊fee · n' / d'⌋` of that, at least one atom where there is a
//!    part. The protocol's part goes to its account; the rest of the input
//!    is deposited in the input's vault, which mints `⌊deposit · supply /
//!    unlocked⌋` shares to the pool. What the curve is given is what the
//!    pool's reserve grew by, less the rest of the fee;
//! 2. **the curve**, on the two reserves as they were before the deposit:
//!    a constant product, or a stable curve;
//! 3. **the withdrawal.** The output's vault burns `⌊out · supply /
//!    unlocked⌋` of the pool's shares and pays what they are worth,
//!    rounded down: up to an atom or two under what the curve gave. The
//!    program holds the swap's minimum against what the pool's reserve
//!    of the output fell by, which is what the trader receives or one
//!    atom more ([`Swap::released`]).
//!
//! Every step is the program's own arithmetic, checked: where it would
//! overflow, divide by zero or go below zero, the program refuses the
//! swap, and there is no number here either.

use dad_num::U256;

use crate::accounts::{Curve, DepegKind, Fees, LockedProfit, Stable, Vault};

/// The scale of a vault's rate of unlocking: 10¹² is all of it a second.
pub const LOCKED_PROFIT_DEGRADATION_DENOMINATOR: u128 = 1_000_000_000_000;
/// The scale of a depeg pool's cached price, and what its token A is
/// multiplied by to stand beside token B at that price.
pub const DEPEG_PRECISION: u128 = 1_000_000;
/// How old, in the chain's seconds, the price a depeg pool caches may be
/// for the program to swap on it without its stake pool: past it the
/// program wants the stake pool's account to refresh it.
pub const BASE_CACHE_EXPIRES: u64 = 600;
/// The most turns of Newton's method the stable curve takes, for its
/// invariant and for the balance a swap leaves.
pub const STABLE_TURNS: u16 = 256;

/// **A fee of `amount` at `numerator / denominator`**: `⌊amount ·
/// numerator / denominator⌋`, and one atom where that is nothing but the
/// fee and the amount are not. `None` where the program's own arithmetic
/// fails: a denominator of zero.
pub fn fee_of(amount: u64, numerator: u64, denominator: u64) -> Option<u64> {
    if numerator == 0 || amount == 0 {
        return Some(0);
    }
    let fee = u128::from(amount)
        .checked_mul(u128::from(numerator))?
        .checked_div(u128::from(denominator))?;
    if fee == 0 {
        Some(1)
    } else {
        u64::try_from(fee).ok()
    }
}

impl LockedProfit {
    /// **What is still locked at `now`**, the chain's second: what was
    /// locked at the last report, less the part of it that has unlocked
    /// since, `locked · (10¹² − elapsed · rate) / 10¹²`, and nothing once
    /// all of it has. `None` before the last report, where the program's
    /// subtraction fails.
    pub fn at(&self, now: u64) -> Option<u64> {
        let elapsed = u128::from(now.checked_sub(self.last_report)?);
        let ratio = elapsed * u128::from(self.locked_profit_degradation);
        if ratio > LOCKED_PROFIT_DEGRADATION_DENOMINATOR {
            return Some(0);
        }
        u64::try_from(
            u128::from(self.last_updated_locked_profit)
                * (LOCKED_PROFIT_DEGRADATION_DENOMINATOR - ratio)
                / LOCKED_PROFIT_DEGRADATION_DENOMINATOR,
        )
        .ok()
    }
}

impl Vault {
    /// **What the vault's shares are worth at `now`**: all it holds, less
    /// what it still keeps locked. `None` where the program's subtraction
    /// fails.
    pub fn unlocked(&self, now: u64) -> Option<u64> {
        self.total_amount.checked_sub(self.locked_profit.at(now)?)
    }
}

/// **One side of a pool, as a swap sees it**: the pool's shares of the
/// side's vault, what the vault's shares are worth in all at the clock,
/// and how many shares there are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Share {
    pub pool_lp: u64,
    pub unlocked: u64,
    pub supply: u64,
}

/// `a · b / c`, rounded down, as a u64.
fn mul_div(a: u64, b: u64, c: u64) -> Option<u64> {
    u64::try_from(
        u128::from(a)
            .checked_mul(u128::from(b))?
            .checked_div(u128::from(c))?,
    )
    .ok()
}

impl Share {
    /// What `shares` of the vault are worth: `⌊shares · unlocked /
    /// supply⌋`.
    pub fn worth(&self, shares: u64) -> Option<u64> {
        mul_div(shares, self.unlocked, self.supply)
    }

    /// The shares `amount` of the vault's token is: `⌊amount · supply /
    /// unlocked⌋`. What a deposit mints, and what a withdrawal burns.
    pub fn shares(&self, amount: u64) -> Option<u64> {
        mul_div(amount, self.supply, self.unlocked)
    }

    /// **The pool's reserve of this side**: what its shares are worth.
    pub fn reserve(&self) -> Option<u64> {
        self.worth(self.pool_lp)
    }

    /// **The side after `amount` is deposited**: the vault holds `amount`
    /// more, and mints the pool the shares it is. Where the vault has no
    /// shares yet, as many as the amount.
    pub fn deposit(&self, amount: u64) -> Option<(Share, u64)> {
        let minted = if self.supply == 0 {
            amount
        } else {
            self.shares(amount)?
        };
        Some((
            Share {
                pool_lp: self.pool_lp.checked_add(minted)?,
                unlocked: self.unlocked.checked_add(amount)?,
                supply: self.supply.checked_add(minted)?,
            },
            minted,
        ))
    }
}

/// A swap, priced whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swap {
    /// What the trader receives.
    pub output: u64,
    /// The trade fee, of the input: what the venue charged. The
    /// protocol's part is in it.
    pub trade_fee: u64,
    /// The protocol's part of the trade fee: what its account receives.
    pub protocol_fee: u64,
    /// What the input's vault is given: the input less the protocol's
    /// part.
    pub deposit: u64,
    /// The shares the deposit mints to the pool.
    pub shares_in: u64,
    /// What the curve priced: what the pool's reserve grew by, less the
    /// rest of the fee.
    pub curve_in: u64,
    /// What the curve gave, before the withdrawal.
    pub curve_out: u64,
    /// The shares the withdrawal burns from the pool.
    pub shares_out: u64,
    /// What the pool's reserve of the output fell by: what the trader
    /// receives, or one atom more ([`Swap::output`]). The program holds a
    /// swap's minimum against it.
    pub released: u64,
    /// The turns of Newton's method a stable curve took, for its
    /// invariant and for the balance the swap leaves: what its compute
    /// grows with. None on a constant product.
    pub turns: u16,
    /// Whether both loops settled within [`STABLE_TURNS`] turns. Where
    /// one does not, the program's swap runs out of compute.
    pub settled: bool,
    /// Whether the loop of the invariant settled: it depends on the
    /// pool's state alone, where the other loop depends on the amount.
    pub invariant_settled: bool,
}

/// **The swap of `amount` of a side into a pool**: `input` the side it
/// goes into, `output` the side it comes out of, `a_to_b` whether the
/// input is token A. `None` where the program refuses it: its arithmetic
/// fails, or the curve gives nothing.
pub fn exact_in(
    amount: u64,
    fees: &Fees,
    curve: &Curve,
    a_to_b: bool,
    input: &Share,
    output: &Share,
) -> Option<Swap> {
    let trade_fee = fee_of(amount, fees.trade_numerator, fees.trade_denominator)?;
    let protocol_fee = fee_of(
        trade_fee,
        fees.protocol_numerator,
        fees.protocol_denominator,
    )?;
    let lp_fee = trade_fee.checked_sub(protocol_fee)?;
    let deposit = amount.checked_sub(protocol_fee)?;
    let (reserve_in, reserve_out) = (input.reserve()?, output.reserve()?);
    let (after, shares_in) = input.deposit(deposit)?;
    let curve_in = after
        .reserve()?
        .checked_sub(reserve_in)?
        .checked_sub(lp_fee)?;
    // Nothing for the curve is no swap, whatever a stable curve's
    // rounding would give for it.
    if curve_in == 0 {
        return None;
    }
    let (curve_out, turns, invariant_settled, settled) = match curve {
        Curve::ConstantProduct => (
            constant_product(curve_in, reserve_in, reserve_out)?,
            0,
            true,
            true,
        ),
        Curve::Stable(stable) => {
            let (reserve_a, reserve_b) = if a_to_b {
                (reserve_in, reserve_out)
            } else {
                (reserve_out, reserve_in)
            };
            stable_swap(stable, curve_in, a_to_b, reserve_a, reserve_b)?
        }
    };
    let shares_out = output.shares(curve_out)?;
    let paid = output.worth(shares_out)?;
    let left = Share {
        pool_lp: output.pool_lp.checked_sub(shares_out)?,
        unlocked: output.unlocked.checked_sub(paid)?,
        supply: output.supply.checked_sub(shares_out)?,
    };
    let released = reserve_out.checked_sub(left.reserve()?)?;
    Some(Swap {
        output: paid,
        trade_fee,
        protocol_fee,
        deposit,
        shares_in,
        curve_in,
        curve_out,
        shares_out,
        released,
        turns,
        settled,
        invariant_settled,
    })
}

/// **The constant product**: what `net` into a pool of `reserve_in` and
/// `reserve_out` gives, `reserve_out − ⌈reserve_in · reserve_out /
/// (reserve_in + net)⌉`, which is `⌊net · reserve_out / (reserve_in +
/// net)⌋`. `None` where the program's curve has no answer: the product
/// smaller than the new reserve, which a reserve of zero is, or nothing
/// to give.
pub fn constant_product(net: u64, reserve_in: u64, reserve_out: u64) -> Option<u64> {
    let invariant = u128::from(reserve_in) * u128::from(reserve_out);
    let new_in = u128::from(reserve_in) + u128::from(net);
    // Nothing in and nothing to swap into is no curve: the program
    // divides by it.
    if invariant.checked_div(new_in)? == 0 {
        return None;
    }
    let new_out = invariant.div_ceil(new_in);
    let out = u128::from(reserve_out).checked_sub(new_out)?;
    if out == 0 {
        return None;
    }
    u64::try_from(out).ok()
}

/// How a stable pool brings its two tokens to one scale: each by its
/// multiplier, and on a depeg pool token A by [`DEPEG_PRECISION`] and
/// token B by the price it caches.
#[derive(Debug, Clone, Copy)]
struct Scale {
    a: u128,
    b: u128,
}

impl Scale {
    fn of(stable: &Stable) -> Option<Scale> {
        let (a, b) = (
            u128::from(stable.multiplier_a),
            u128::from(stable.multiplier_b),
        );
        let scale = match stable.depeg.kind {
            DepegKind::None => Scale { a, b },
            _ => Scale {
                a: a.checked_mul(DEPEG_PRECISION)?,
                b: b.checked_mul(u128::from(stable.depeg.base_virtual_price))?,
            },
        };
        // The program divides by both on the way down.
        (scale.a != 0 && scale.b != 0).then_some(scale)
    }

    fn up(&self, amount: u64, a: bool) -> Option<u128> {
        u128::from(amount).checked_mul(if a { self.a } else { self.b })
    }

    fn down(&self, amount: u128, a: bool) -> Option<u64> {
        u64::try_from(amount / if a { self.a } else { self.b }).ok()
    }
}

/// **The stable curve**: what `net` of token A (`a_to_b`) or of token B
/// gives of the other, on reserves `reserve_a` and `reserve_b`. Both sides
/// are brought to one scale, the invariant is found from the input's side
/// and the output's, the output's new balance from the input's new one,
/// and the output is what that balance fell by, less one, brought back to
/// its token's scale and rounded down. With the turns the two loops took,
/// whether the invariant's settled, and whether both did.
pub fn stable_swap(
    stable: &Stable,
    net: u64,
    a_to_b: bool,
    reserve_a: u64,
    reserve_b: u64,
) -> Option<(u64, u16, bool, bool)> {
    let scale = Scale::of(stable)?;
    let ann = u128::from(stable.amp).checked_mul(2)?;
    let (reserve_in, reserve_out) = if a_to_b {
        (reserve_a, reserve_b)
    } else {
        (reserve_b, reserve_a)
    };
    let x = scale.up(reserve_in, a_to_b)?;
    let y = scale.up(reserve_out, !a_to_b)?;
    let (d, d_turns, d_settled) = invariant(ann, x, y)?;
    let (new_y, y_turns, y_settled) = stable_y(ann, x.checked_add(scale.up(net, a_to_b)?)?, d)?;
    let dy = y.checked_sub(new_y)?.checked_sub(1)?;
    Some((
        scale.down(dy, !a_to_b)?,
        d_turns + y_turns,
        d_settled,
        d_settled && y_settled,
    ))
}

/// `n` as a 256-bit number.
fn wide(n: u128) -> U256 {
    U256::from(n)
}

/// `a / b` of two 256-bit numbers, as a u128: `None` past one, or for a
/// divisor of zero.
fn narrow_div(a: &U256, b: &U256) -> Option<u128> {
    a.div_rem(b)?.0.try_u128()
}

/// The invariant this thread found last, and what it was found of:
/// `(ann, x, y)` and [`stable_d`]'s answer.
type Found = ((u128, u128, u128), Option<(u128, u16, bool)>);

thread_local! {
    static LAST_INVARIANT: std::cell::Cell<Option<Found>> = const { std::cell::Cell::new(None) };
}

/// **[`stable_d`], remembered once a thread**: the invariant depends on
/// the pool's amplification and its two balances alone, and a search
/// quotes a pool many times at one state, each amount and each split of
/// it. The same three give the same answer, so the last one is kept
/// with them and given again for them; anything else is worked out.
fn invariant(ann: u128, x: u128, y: u128) -> Option<(u128, u16, bool)> {
    LAST_INVARIANT.with(|last| {
        if let Some((of, found)) = last.get() {
            if of == (ann, x, y) {
                return found;
            }
        }
        let found = stable_d(ann, x, y);
        last.set(Some(((ann, x, y), found)));
        found
    })
}

/// **The invariant of a stable pool of balances `x` and `y`** (at one
/// scale), by Newton's method from their sum: `D_P = ⌊⌊D · D / 2x⌋ · D /
/// 2y⌋`, then `D ← ⌊(ann · S + 2 · D_P) · D / ((ann − 1) · D + 3 ·
/// D_P)⌋`, until it moves by one at most. With the turns it took, and
/// whether it settled within [`STABLE_TURNS`].
pub fn stable_d(ann: u128, x: u128, y: u128) -> Option<(u128, u16, bool)> {
    let s = x.checked_add(y)?;
    if s == 0 {
        return Some((0, 0, true));
    }
    let (two_x, two_y) = (wide(x.checked_mul(2)?), wide(y.checked_mul(2)?));
    let ann_s = wide(ann.checked_mul(s)?);
    let ann_less_one = ann.checked_sub(1)?;
    let mut d = s;
    for turn in 1..=STABLE_TURNS {
        let d_p = U256::mul(d, d)
            .div_rem(&two_x)?
            .0
            .scale(d)?
            .div_rem(&two_y)?
            .0;
        let previous = d;
        let numerator = ann_s.checked_add(&d_p.scale(2)?)?.scale(d)?;
        let denominator = U256::mul(ann_less_one, d).checked_add(&d_p.scale(3)?)?;
        d = narrow_div(&numerator, &denominator)?;
        if d.abs_diff(previous) <= 1 {
            return Some((d, turn, true));
        }
    }
    Some((d, STABLE_TURNS, false))
}

/// **The other balance of a stable pool, `y`, where one is `x`** and the
/// invariant `d`: `c = ⌊⌊d · d / 2x⌋ · d / 2·ann⌋`, `b = x + ⌊d / ann⌋`,
/// then `y ← ⌊(y² + c) / (2y + b − d)⌋` from `d`, until it moves by one
/// at most. With the turns it took, and whether it settled within
/// [`STABLE_TURNS`].
pub fn stable_y(ann: u128, x: u128, d: u128) -> Option<(u128, u16, bool)> {
    let c = U256::mul(d, d)
        .div_rem(&wide(x.checked_mul(2)?))?
        .0
        .scale(d)?
        .div_rem(&wide(ann.checked_mul(2)?))?
        .0;
    let b = x.checked_add(d.checked_div(ann)?)?;
    let mut y = d;
    for turn in 1..=STABLE_TURNS {
        let previous = y;
        let denominator = y.checked_mul(2)?.checked_add(b)?.checked_sub(d)?;
        y = narrow_div(&U256::mul(y, y).checked_add(&c)?, &wide(denominator))?;
        if y.abs_diff(previous) <= 1 {
            return Some((y, turn, true));
        }
    }
    Some((y, STABLE_TURNS, false))
}

/// The quotient as a u64, [`u64::MAX`] past one, and one more where it
/// rounds up and left a remainder.
fn rounded(numerator: &U256, denominator: &U256, round_up: bool) -> Option<u64> {
    let (quotient, remainder) = numerator.div_rem(denominator)?;
    let floor = quotient
        .try_u128()
        .and_then(|q| u64::try_from(q).ok())
        .unwrap_or(u64::MAX);
    Some(if round_up && !remainder.is_zero() {
        floor.saturating_add(1)
    } else {
        floor
    })
}

/// **A stable pool's price at balances `x` (the input's) and `y` (the
/// output's) on the invariant `d`**, all at one scale, as a fraction over
/// 2⁶⁴ rounded up: of the input's balance the output's falls by `(4 ·
/// ann · x² · y² + d³ · y) / (4 · ann · x² · y² + d³ · x)` an atom, as an
/// amount goes to nothing. The three are cut to 40 bits by one shift, up
/// in the numerator and down in the denominator: the fraction is never
/// under the price.
fn stable_price_q64(ann: u128, x: u128, y: u128, d: u128) -> Option<U256> {
    let top = 128 - x.max(y).max(d).leading_zeros();
    let shift = top.saturating_sub(40);
    let down = |v: u128| v >> shift;
    let up = |v: u128| (v >> shift) + u128::from(v & ((1u128 << shift) - 1) != 0);
    let terms = |x: u128, y: u128, d: u128| -> Option<(U256, U256, U256)> {
        let product = U256::mul(x * y, x * y).scale(ann.checked_mul(4)?)?;
        let cube = U256::mul(d * d, d);
        Some((product, cube.scale(y)?, cube.scale(x)?))
    };
    let (product, by_y, _) = terms(up(x), up(y), up(d))?;
    let numerator = product.checked_add(&by_y)?;
    let (product, _, by_x) = terms(down(x), down(y), down(d))?;
    let denominator = product.checked_add(&by_x)?;
    numerator.checked_shl64()?.div_round(&denominator, true)
}

/// Why a pool has no spot rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoSpot {
    /// A reserve of zero, a fee of the whole or more, or a stable curve
    /// whose arithmetic the program could not do.
    NoRate,
    /// A stable curve whose invariant does not settle within
    /// [`STABLE_TURNS`] turns, where the program runs out of compute.
    Unsettled,
}

/// **The rate of a pool before a swap moves it, with no fee in it**: the
/// output an atom of the input is worth, as a fraction, and the pool's
/// reserve of the input. The reserves' own on a constant product, and the
/// curve's slope where it stands on a stable pool, `(4 · ann · x² · y² +
/// d³ · y) / (4 · ann · x² · y² + d³ · x)` at one scale, as a fraction over
/// 2⁶⁴ rounded up from the three cut to forty bits. A fee of the whole or
/// more leaves no rate; a numerator of zero is no fee, whatever the
/// denominator, as the program charges it.
fn rate(
    fees: &Fees,
    curve: &Curve,
    a_to_b: bool,
    input: &Share,
    output: &Share,
) -> Result<(U256, U256), NoSpot> {
    let no_rate = NoSpot::NoRate;
    let (reserve_in, reserve_out) = (
        input.reserve().ok_or(no_rate)?,
        output.reserve().ok_or(no_rate)?,
    );
    let no_fee = fees.trade_numerator == 0;
    if reserve_in == 0
        || reserve_out == 0
        || (!no_fee && fees.trade_numerator >= fees.trade_denominator)
    {
        return Err(no_rate);
    }
    Ok(match curve {
        Curve::ConstantProduct => (wide(u128::from(reserve_out)), wide(u128::from(reserve_in))),
        Curve::Stable(stable) => {
            let scale = Scale::of(stable).ok_or(no_rate)?;
            let ann = u128::from(stable.amp).checked_mul(2).ok_or(no_rate)?;
            let x = scale.up(reserve_in, a_to_b).ok_or(no_rate)?;
            let y = scale.up(reserve_out, !a_to_b).ok_or(no_rate)?;
            let (d, _, settled) = stable_d(ann, x, y).ok_or(no_rate)?;
            if !settled {
                return Err(NoSpot::Unsettled);
            }
            let price = stable_price_q64(ann, x, y, d).ok_or(no_rate)?;
            let (scale_in, scale_out) = if a_to_b {
                (scale.a, scale.b)
            } else {
                (scale.b, scale.a)
            };
            (
                price.scale(scale_in).ok_or(no_rate)?,
                U256::mul(scale_out, 1u128 << 64),
            )
        }
    })
}

/// The trade fee's fraction, what it leaves of an amount: `(d − n) / d`,
/// and the whole where its numerator is zero.
fn left_of(fees: &Fees) -> (u128, u128) {
    match fees.trade_numerator {
        0 => (1, 1),
        n => (
            u128::from(fees.trade_denominator - n),
            u128::from(fees.trade_denominator),
        ),
    }
}

/// `⌈amount · left · numerator / (whole · denominator)⌉`, the most a u64
/// holds past one: a product past 256 bits is, as `whole · denominator`
/// is under 2¹⁶⁰.
fn worth(amount: u128, (left, whole): (u128, u128), (n, d): &(U256, U256)) -> Option<u64> {
    let Some(worth) = n.scale(amount * left) else {
        return Some(u64::MAX);
    };
    rounded(&worth, &d.scale(whole)?, true)
}

/// **What `amount` is worth at a pool's price before a swap moves it**,
/// at one rate: the rate with no fee in it and the trade fee's
/// fraction, `(d − n) / d`, taken whole and rounded once.
///
/// - `exact_in`: what `amount` of the input is worth in the output,
///   `⌈amount · (d − n) / d · rate⌉`;
/// - otherwise: what `amount` of the output costs, `⌊amount · d / (d −
///   n) / rate⌋`.
///
/// The program's fee is `⌊amount · n / d⌋`, an atom at least: rounded
/// down, it leaves a swap under an atom of the input more than the
/// fraction does, which the pool declares ([`small_trade_bound`]); a fee
/// of an atom where the fraction is less takes more, and is impact.
/// [`u64::MAX`] past a u64.
pub fn at_spot(
    amount: u64,
    fees: &Fees,
    curve: &Curve,
    a_to_b: bool,
    input: &Share,
    output: &Share,
    exact_in: bool,
) -> Result<u64, NoSpot> {
    let rate = rate(fees, curve, a_to_b, input, output)?;
    let (left, whole) = left_of(fees);
    let amount = u128::from(amount);
    if exact_in {
        worth(amount, (left, whole), &rate).ok_or(NoSpot::NoRate)
    } else {
        let (numerator, denominator) = rate;
        match denominator.scale(amount * whole) {
            Some(cost) => rounded(&cost, &numerator.scale(left).ok_or(NoSpot::NoRate)?, false),
            None => Some(u64::MAX),
        }
        .ok_or(NoSpot::NoRate)
    }
}

/// **The small-trade bound** ([`dad_venue::Pool::small_trade_bound`]):
/// the most a swap of `amount` of the input is paid over its answer
/// ([`at_spot`]). The program's fee, rounded down, leaves a swap `(amount
/// · n) mod d` parts of `d` of an atom of the input over what the fee's
/// fraction leaves; the bound is what that is worth at the rate, as the
/// answer with the fee as the program charges it at the amount, `⌈(amount
/// − fee) · rate⌉`, over the answer: no swap is paid more than that
/// answer, as the vaults' rounding and the curve's own slope take from
/// it. On a constant product, nothing where the curve's slope covers it:
/// where `(net · d − amount · (d − n)) · R_in ≤ amount · (d − n) · net`,
/// `net` what the fee leaves and `R_in` the reserve of the input. Nothing
/// where the fee is none.
pub fn small_trade_bound(
    amount: u64,
    fees: &Fees,
    curve: &Curve,
    a_to_b: bool,
    input: &Share,
    output: &Share,
) -> Result<u64, NoSpot> {
    let rate = rate(fees, curve, a_to_b, input, output)?;
    let (left, whole) = left_of(fees);
    let fee = fee_of(amount, fees.trade_numerator, fees.trade_denominator).ok_or(NoSpot::NoRate)?;
    let net = u128::from(amount.saturating_sub(fee));
    let amount = u128::from(amount);
    // What the floor leaves over the fraction, in parts of `whole`; none
    // where the fee of an atom takes more than the fraction.
    let Some(over) = (net * whole)
        .checked_sub(amount * left)
        .filter(|over| *over != 0)
    else {
        return Ok(0);
    };
    if let Curve::ConstantProduct = curve {
        let reserve_in = input.reserve().ok_or(NoSpot::NoRate)?;
        if U256::mul(over, u128::from(reserve_in)) <= U256::mul(amount * left, net) {
            return Ok(0);
        }
    }
    let charged = worth(net, (1, 1), &rate).ok_or(NoSpot::NoRate)?;
    let fraction = worth(amount, (left, whole), &rate).ok_or(NoSpot::NoRate)?;
    Ok(charged.saturating_sub(fraction))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::Depeg;

    const FEES: Fees = Fees {
        trade_numerator: 250,
        trade_denominator: 100_000,
        protocol_numerator: 20_000,
        protocol_denominator: 100_000,
    };

    fn stable(amp: u64, kind: DepegKind, base_virtual_price: u64) -> Stable {
        Stable {
            amp,
            multiplier_a: 1,
            multiplier_b: 1,
            precision_factor: 6,
            depeg: Depeg {
                base_virtual_price,
                base_cache_updated: 0,
                kind,
            },
            last_amp_updated_timestamp: 0,
        }
    }

    /// **The invariant remembered is the invariant worked out**: for
    /// balances that come back, that change in one side or the other, an
    /// amplification that changes, and ones whose loop does not settle,
    /// in every order, what [`invariant`] gives is [`stable_d`]'s.
    #[test]
    fn the_invariant_remembered_is_the_one_worked_out() {
        let cases = [
            (200u128, 1_000_000u128, 1_000_000u128),
            (200, 1_000_000, 1_000_001),
            (200, 1_000_001, 1_000_000),
            (2, 1_000_000, 1_000_000),
            (200, 0, 0),
            (200, u128::MAX / 4, 1),
            (20_000, 10u128.pow(24), 3 * 10u128.pow(20)),
            (1, 1, u128::MAX / 2),
        ];
        for round in 0..3 {
            for (at, &(ann, x, y)) in cases.iter().enumerate() {
                for _ in 0..=(at + round) % 2 {
                    assert_eq!(invariant(ann, x, y), stable_d(ann, x, y), "{ann} {x} {y}");
                }
            }
            for &(ann, x, y) in cases.iter().rev() {
                assert_eq!(invariant(ann, x, y), stable_d(ann, x, y), "{ann} {x} {y}");
            }
        }
    }

    /// The fee is the floor of its fraction, and one atom where that is
    /// nothing; a denominator of zero is the program's failure.
    #[test]
    fn a_fee_is_its_fraction_and_at_least_an_atom() {
        assert_eq!(fee_of(10_000, 250, 100_000), Some(25));
        assert_eq!(fee_of(10_399, 250, 100_000), Some(25));
        assert_eq!(fee_of(1, 250, 100_000), Some(1));
        assert_eq!(fee_of(0, 250, 100_000), Some(0));
        assert_eq!(fee_of(1_000, 0, 100_000), Some(0));
        assert_eq!(fee_of(1_000, 1, 0), None);
        // More than the whole is what the fraction says.
        assert_eq!(fee_of(1_000, 3, 2), Some(1_500));
        assert_eq!(fee_of(u64::MAX, 3, 2), None);
    }

    /// The locked profit unlocks linearly from the last report, and none
    /// is left once the rate has run through it; before the report the
    /// program's subtraction fails.
    #[test]
    fn a_vaults_profit_unlocks_with_the_clock() {
        let locked = LockedProfit {
            last_updated_locked_profit: 1_000_000,
            last_report: 1_000,
            // All of it in 6 hours.
            locked_profit_degradation: 46_296_296,
        };
        assert_eq!(locked.at(1_000), Some(1_000_000));
        assert_eq!(locked.at(1_001), Some(999_953));
        assert_eq!(locked.at(1_000 + 10_800), Some(500_000));
        assert_eq!(locked.at(1_000 + 21_600), Some(0));
        assert_eq!(locked.at(u64::MAX), Some(0));
        assert_eq!(locked.at(999), None);
        let vault = Vault {
            enabled: 1,
            total_amount: 5_000_000,
            token_vault: Default::default(),
            token_mint: Default::default(),
            lp_mint: Default::default(),
            lp_supply: Some(1),
            locked_profit: locked,
        };
        assert_eq!(vault.unlocked(1_000 + 10_800), Some(4_500_000));
        let short = Vault {
            total_amount: 999_999,
            ..vault
        };
        assert_eq!(short.unlocked(1_000), None);
        assert_eq!(short.unlocked(1_001), Some(46));
    }

    /// A deposit grows the pool's reserve by at most what went in, and a
    /// withdrawal pays at most what the curve gave, by an atom or two.
    #[test]
    fn the_shares_never_pay_more_than_went_in() {
        let side = Share {
            pool_lp: 4_000_000_000,
            unlocked: 9_000_000_000_000,
            supply: 8_700_000_000_000,
        };
        assert_eq!(side.reserve(), Some(4_137_931_034));
        for amount in [1u64, 7, 1_000, 123_456_789, 10_000_000_000] {
            let (after, minted) = side.deposit(amount).unwrap();
            assert_eq!(minted, side.shares(amount).unwrap());
            let grew = after.reserve().unwrap() - side.reserve().unwrap();
            assert!(grew <= amount, "{amount}");
            let paid = side.worth(side.shares(amount).unwrap()).unwrap();
            assert!(paid <= amount && amount - paid <= 2, "{amount}");
        }
        let empty = Share {
            pool_lp: 0,
            unlocked: 0,
            supply: 0,
        };
        assert_eq!(empty.deposit(5).unwrap().1, 5);
        assert_eq!(empty.reserve(), None);
    }

    /// The program's constant product is the floor of the swap's share of
    /// the reserve, and has no answer where it gives nothing.
    #[test]
    fn the_constant_product_is_the_programs() {
        for (net, r_in, r_out) in [
            (1_000u64, 1_000_000u64, 2_000_000u64),
            (7, 13, 1_000_000_007),
            (u64::MAX, u64::MAX, u64::MAX),
            (1, u64::MAX, u64::MAX),
        ] {
            let floor =
                (u128::from(net) * u128::from(r_out) / (u128::from(r_in) + u128::from(net))) as u64;
            assert_eq!(
                constant_product(net, r_in, r_out),
                (floor > 0).then_some(floor),
                "{net} {r_in} {r_out}"
            );
        }
        assert_eq!(constant_product(1, 1_000_000, 1_000), None);
        assert_eq!(constant_product(0, 0, 1_000), None);
        assert_eq!(constant_product(0, 0, 0), None);
        assert_eq!(constant_product(5, 0, 1_000), None);
        assert_eq!(constant_product(5, 1_000, 0), None);
        assert_eq!(constant_product(0, 1_000, 1_000), None);
    }

    /// A balanced stable pool's invariant is its sum, `y` of an
    /// unchanged balance is the other balance, and a stable pool pays
    /// near one for one.
    #[test]
    fn the_stable_curve_holds_its_invariant() {
        let (d, _, _) = stable_d(200, 1_000_000_000_000, 1_000_000_000_000).unwrap();
        assert!(d.abs_diff(2_000_000_000_000) <= 1, "{d}");
        let (x, y) = (12_969_522_039u128, 12_087_047_877u128);
        let (d, _, _) = stable_d(200, x, y).unwrap();
        let (back, _, _) = stable_y(200, x, d).unwrap();
        assert!(back.abs_diff(y) <= 2, "{back} {y}");
        assert_eq!(stable_d(200, 0, 5), None);
        assert_eq!(stable_y(200, 0, 1_000), None);
        assert_eq!(stable_d(0, 5, 5), None);
        let curve = stable(100, DepegKind::None, 0);
        let (out, _, invariant, settled) =
            stable_swap(&curve, 100_000_000, false, 12_969_522_039, 12_087_047_877).unwrap();
        assert!(invariant && settled);
        assert!((100_000_000..100_200_000).contains(&out), "{out}");
    }

    /// On a depeg pool token B stands at its cached price: a share worth
    /// 1.3 of token A buys about 1.3 of it, and token A buys about one
    /// over 1.3 of it.
    #[test]
    fn a_depeg_pool_prices_token_b_at_its_cached_price() {
        let curve = stable(1_000, DepegKind::SplStake, 1_300_000);
        let (a, b) = (1_300_000_000_000u64, 1_000_000_000_000u64);
        let (out_a, ..) = stable_swap(&curve, 1_000_000_000, false, a, b).unwrap();
        assert!(out_a.abs_diff(1_300_000_000) < 1_000_000, "{out_a}");
        let (out_b, ..) = stable_swap(&curve, 1_300_000_000, true, a, b).unwrap();
        assert!(out_b.abs_diff(1_000_000_000) < 1_000_000, "{out_b}");
        // A price of zero, and a multiplier of zero, have no curve.
        assert_eq!(
            stable_swap(&stable(1_000, DepegKind::SplStake, 0), 1_000, true, a, b),
            None
        );
        let none = Stable {
            multiplier_a: 0,
            ..stable(1_000, DepegKind::None, 0)
        };
        assert_eq!(stable_swap(&none, 1_000, true, a, b), None);
    }

    /// **No state and no amount makes the arithmetic panic**: shares,
    /// worths and counts of zero, of one and of the most a u64 holds, on
    /// both curves, each way, and the spot answer both ways.
    #[test]
    fn no_state_makes_the_arithmetic_panic() {
        let numbers = [0u64, 1, 2, 999, 1_000_000_007, u64::MAX / 2, u64::MAX];
        let curves = [
            Curve::ConstantProduct,
            Curve::Stable(stable(100, DepegKind::None, 0)),
            Curve::Stable(stable(0, DepegKind::None, 0)),
            Curve::Stable(stable(1, DepegKind::SplStake, u64::MAX)),
        ];
        let fees = [
            FEES,
            Fees {
                trade_numerator: 0,
                trade_denominator: 0,
                protocol_numerator: 1,
                protocol_denominator: 0,
            },
        ];
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            numbers[(state % numbers.len() as u64) as usize]
        };
        for _ in 0..20_000 {
            let share = |next: &mut dyn FnMut() -> u64| Share {
                pool_lp: next(),
                unlocked: next(),
                supply: next(),
            };
            let (i, o) = (share(&mut next), share(&mut next));
            let amount = next();
            for curve in &curves {
                for fees in &fees {
                    for a_to_b in [true, false] {
                        let _ = exact_in(amount, fees, curve, a_to_b, &i, &o);
                        let _ = at_spot(amount, fees, curve, a_to_b, &i, &o, true);
                        let _ = at_spot(amount, fees, curve, a_to_b, &i, &o, false);
                    }
                }
            }
        }
    }

    /// What an amount is worth at the price and the bound declared for it
    /// together are never under what a swap of it pays, and the input a
    /// swap takes and what the fee's floor leaves of an atom of it are
    /// never under what its output costs at the price: `(amount · n) mod
    /// d` parts of `d − n`, an atom or nothing for a fee under half.
    #[test]
    fn a_swap_pays_no_more_than_the_price() {
        let sides = [
            (
                Share {
                    pool_lp: 4_000_000_000,
                    unlocked: 9_000_000_000_000,
                    supply: 8_700_000_000_000,
                },
                Share {
                    pool_lp: 343_697_609_407,
                    unlocked: 245_040_314_849_346,
                    supply: 217_343_045_721_547,
                },
            ),
            (
                Share {
                    pool_lp: 1_000_000_000_000,
                    unlocked: 1_000_000_000_000,
                    supply: 1_000_000_000_000,
                },
                Share {
                    pool_lp: 1_000_000_000,
                    unlocked: 1_000_000_000_000,
                    supply: 1_000_000_000_000,
                },
            ),
        ];
        let curves = [
            Curve::ConstantProduct,
            Curve::Stable(stable(100, DepegKind::None, 0)),
            Curve::Stable(stable(1_000, DepegKind::SplStake, 1_326_244)),
        ];
        let mut bounded = 0;
        for (input, output) in sides {
            for curve in &curves {
                for a_to_b in [true, false] {
                    let (i, o) = if a_to_b {
                        (input, output)
                    } else {
                        (output, input)
                    };
                    for amount in [1_000u64, 100_000, 10_000_000, 1_000_000_000] {
                        let Some(swap) = exact_in(amount, &FEES, curve, a_to_b, &i, &o) else {
                            continue;
                        };
                        let worth = at_spot(amount, &FEES, curve, a_to_b, &i, &o, true).unwrap();
                        let bound =
                            small_trade_bound(amount, &FEES, curve, a_to_b, &i, &o).unwrap();
                        assert!(
                            worth + bound >= swap.output,
                            "{curve:?} {amount}: {worth} and {bound}"
                        );
                        bounded += u32::from(bound != 0);
                        let cost =
                            at_spot(swap.output, &FEES, curve, a_to_b, &i, &o, false).unwrap();
                        let floor = FEES.trade_numerator * amount % FEES.trade_denominator
                            / (FEES.trade_denominator - FEES.trade_numerator);
                        assert!(cost <= amount + floor, "{curve:?} {amount}: {cost}");
                    }
                }
            }
        }
        assert_eq!(bounded, 6, "amounts with a bound");
    }

    /// **A trade fee of 0/0 is no fee**: the program charges nothing, and
    /// a swap on it is priced; the spot answer is the one of a fee of
    /// none over any denominator, each way and in both modes, and a swap
    /// pays no more than it.
    #[test]
    fn a_fee_of_nothing_over_nothing_is_no_fee() {
        let input = Share {
            pool_lp: 4_000_000_000,
            unlocked: 9_000_000_000_000,
            supply: 8_700_000_000_000,
        };
        let output = Share {
            pool_lp: 343_697_609_407,
            unlocked: 245_040_314_849_346,
            supply: 217_343_045_721_547,
        };
        let none = |trade_denominator: u64| Fees {
            trade_numerator: 0,
            trade_denominator,
            protocol_numerator: 0,
            protocol_denominator: 0,
        };
        let mut priced = 0;
        for curve in [
            Curve::ConstantProduct,
            Curve::Stable(stable(100, DepegKind::None, 0)),
        ] {
            for a_to_b in [true, false] {
                let (i, o) = if a_to_b {
                    (input, output)
                } else {
                    (output, input)
                };
                for amount in [1u64, 1_000, 1_000_000, 1_000_000_000] {
                    for exact_in in [true, false] {
                        let at =
                            |fees: &Fees| at_spot(amount, fees, &curve, a_to_b, &i, &o, exact_in);
                        assert_eq!(at(&none(0)), at(&none(100_000)), "{curve:?} {amount}");
                        assert!(at(&none(0)).is_ok(), "{curve:?} {amount}");
                    }
                    let Some(swap) = exact_in(amount, &none(0), &curve, a_to_b, &i, &o) else {
                        continue;
                    };
                    assert_eq!(swap.trade_fee, 0);
                    let worth = at_spot(amount, &none(0), &curve, a_to_b, &i, &o, true).unwrap();
                    assert!(worth >= swap.output, "{curve:?} {amount}: {worth}");
                    priced += 1;
                }
            }
        }
        assert_eq!(priced, 12, "swaps priced");
    }
}
