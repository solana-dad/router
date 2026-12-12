//! **What a swap pays, turn by turn**: the program's swap loop, on numbers.
//!
//! A swap walks from the pool's price toward the next initialized tick of
//! the arrays its instruction names, trades what the liquidity in range
//! allows, crosses the tick, and goes on until its amount is done. The
//! program never walks past the last initialized tick it is given: every
//! target is one, and with none left the swap fails. An amount not done
//! there has no depth.
//!
//! Three things make a turn more than a step of constant liquidity:
//!
//! - **Where the fee comes from.** From the input, or always from one of
//!   the two tokens ([`FeeOn`](crate::accounts::FeeOn)). From the output it
//!   is `⌈out · r / 10⁶⌉` on each turn's output, and a turn short of its
//!   target takes all the input that is left.
//! - **The dynamic fee.** A volatility accumulator over the groups of
//!   `tick_spacing` ticks the swap crosses adds
//!   `⌈control · (accumulator · spacing)² / 10¹³⌉` to the config's rate, up
//!   to ten percent in all. Each group is a turn at its own rate, and the
//!   clock moves the references when the swap starts.
//! - **Limit orders.** A tick can hold orders and no liquidity. A swap that
//!   reaches its price fills them at that price, at the rate of the turn
//!   that got there, before it crosses the tick's liquidity.
//!
//! An exact-out swap is the same loop on the output still owed, with the
//! fee on the input. With the fee on the output it is not priced here.
//!
//! What an amount is worth before a swap moves the pool is the price at
//! which the loop first trades anything, at that turn's rate: [`Spot`]
//! is the same loop walked with no amount, the one function for both,
//! and [`Next`] is where it stops.
//!
//! Nothing here reads an account: the pool's numbers, the rate and the
//! ticks come in as values.

use dad_num::cl::{
    amount_delta_a, amount_delta_b, next_sqrt_price, swap_step_exact_out, FEE_DEN, MAX_TICK,
    MIN_SQRT_PRICE, MIN_TICK, Q64,
};
use dad_num::laid::{Crossed, Place, Resumed};
use dad_num::{mul_div_floor, U256};
use dad_venue::Refusal;

use crate::accounts::{DynamicFee, Tick};
use crate::tick::{sqrt_price_at_tick, MAX_SQRT_PRICE};

mod spot;

pub use spot::{Next, Spot};

/// The ceiling of the config's rate and the dynamic one together: ten
/// percent, in millionths.
const MAX_FEE_RATE: u32 = 100_000;
/// The accumulator's unit: one group of `tick_spacing` ticks is 10,000.
const VOLATILITY_SCALE: u64 = 10_000;
const REDUCTION_DENOMINATOR: u64 = 10_000;
/// The denominator of the dynamic rate: the control's 10⁵ and the
/// accumulator's scale squared.
const DYNAMIC_FEE_DENOMINATOR: u128 = 100_000 * 10_000 * 10_000;

/// The turns of the loop a quote walks at most. With the dynamic fee a turn
/// is one group of `tick_spacing` ticks, which a spacing of 1 multiplies:
/// this is far past what a transaction's compute runs, and bounds the work
/// of one quote.
pub const MAX_TURNS: u32 = 4_096;

/// The group of `tick_spacing` ticks a tick is in, counted toward −∞.
fn spacing_index(tick: i32, spacing: u16) -> i32 {
    tick.div_euclid(i32::from(spacing))
}

/// The dynamic fee as a swap moves it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Volatility {
    fee: DynamicFee,
}

/// **What a swap's start does to a pool's references**: the one thing its
/// clock decides of the walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Regime {
    /// They are as they were left.
    Held,
    /// The reference is the accumulator reduced, the index the price's.
    Reduced,
    /// The reference is zero, the index the price's.
    Reset,
}

/// Every one of them, each at its place.
pub(crate) const REGIMES: [Regime; 3] = [Regime::Held, Regime::Reduced, Regime::Reset];

/// **When a pool's references move.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Moves {
    updated: u64,
    filter_period: u16,
    decay_period: u16,
}

impl Moves {
    pub(crate) fn of(fee: &DynamicFee) -> Moves {
        Moves {
            updated: fee.last_update_timestamp,
            filter_period: fee.filter_period,
            decay_period: fee.decay_period,
        }
    }

    /// Under the filter period since the last update nothing moves; up to
    /// the decay period the reference becomes the accumulator reduced;
    /// past it, zero. Both move the index reference to the current group.
    #[inline]
    pub(crate) fn at(&self, now: u64) -> Regime {
        let elapsed = now.saturating_sub(self.updated);
        if elapsed < u64::from(self.filter_period) {
            Regime::Held
        } else if elapsed < u64::from(self.decay_period) {
            Regime::Reduced
        } else {
            Regime::Reset
        }
    }
}

impl Volatility {
    /// At the start of a swap at `now`, in group `index`.
    fn update_reference(&mut self, index: i32, now: u64) {
        let regime = Moves::of(&self.fee).at(now);
        self.refer(index, regime);
        if regime != Regime::Held {
            self.fee.last_update_timestamp = now;
        }
    }

    /// The references moved as `regime` says.
    fn refer(&mut self, index: i32, regime: Regime) {
        let fee = &mut self.fee;
        let reference = match regime {
            Regime::Held => return,
            Regime::Reduced => {
                (u64::from(fee.volatility_accumulator) * u64::from(fee.reduction_factor)
                    / REDUCTION_DENOMINATOR) as u32
            }
            Regime::Reset => 0,
        };
        fee.tick_spacing_index_reference = index;
        fee.volatility_reference = reference;
    }

    /// The accumulator at a group: the reference plus the groups crossed
    /// since, up to its maximum.
    fn update_accumulator(&mut self, index: i32) {
        let fee = &mut self.fee;
        let crossed =
            (i64::from(fee.tick_spacing_index_reference) - i64::from(index)).unsigned_abs();
        let accumulator = u64::from(fee.volatility_reference)
            .saturating_add(crossed.saturating_mul(VOLATILITY_SCALE));
        fee.volatility_accumulator =
            accumulator.min(u64::from(fee.max_volatility_accumulator)) as u32;
    }

    /// The dynamic part of the rate, in millionths, at most ten percent.
    /// `None` where the program overflows.
    fn rate(&self, spacing: u16) -> Option<u32> {
        let crossed = u64::from(
            self.fee
                .volatility_accumulator
                .checked_mul(u32::from(spacing))?,
        );
        let squared = u128::from(crossed * crossed);
        let product = u128::from(self.fee.dynamic_fee_control) * squared;
        let rate = match u64::try_from(product) {
            Ok(product) => u128::from(product.div_ceil(DYNAMIC_FEE_DENOMINATOR as u64)),
            Err(_) => product.div_ceil(DYNAMIC_FEE_DENOMINATOR),
        };
        Some(rate.min(u128::from(MAX_FEE_RATE)) as u32)
    }

    fn at_maximum(&self) -> bool {
        self.fee.volatility_accumulator == self.fee.max_volatility_accumulator
    }
}

/// Between two prices: the input rounded up and the output down. `None`
/// past a u64.
fn deltas(sqrt_a: u128, sqrt_b: u128, l: u128, zero_for_one: bool) -> Option<(u64, u64)> {
    if zero_for_one {
        Some((
            amount_delta_a(sqrt_a, sqrt_b, l, true)?,
            amount_delta_b(sqrt_a, sqrt_b, l, false)?,
        ))
    } else {
        Some((
            amount_delta_b(sqrt_a, sqrt_b, l, true)?,
            amount_delta_a(sqrt_a, sqrt_b, l, false)?,
        ))
    }
}

/// One exact-in turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Step {
    sqrt_next: u128,
    /// What the turn takes of the input, a fee on the input apart.
    amount_in: u64,
    /// What it pays, a fee on the output already taken.
    amount_out: u64,
    /// In the token of the side the fee is taken from.
    fee: u64,
}

/// **One exact-in turn toward `target`.** The target is reached when the
/// input available (net of the fee, when the fee comes from the input)
/// covers the input to it and both amounts fit a u64. Otherwise the price
/// stops where the input ends and the turn takes it all: with the fee on
/// the input the rest is fee, with the fee on the output the turn takes
/// `remaining` whole. `None` where the program fails.
fn compute_swap(
    sqrt_price: u128,
    target: u128,
    l: u128,
    remaining: u64,
    rate: u32,
    zero_for_one: bool,
    fee_on_input: bool,
) -> Option<Step> {
    let rate = u128::from(rate);
    if rate >= FEE_DEN {
        return None;
    }
    let available = if fee_on_input {
        u64::try_from(u128::from(remaining) * (FEE_DEN - rate) / FEE_DEN).ok()?
    } else {
        remaining
    };
    let (sqrt_next, amount_in, gross_out) = match deltas(target, sqrt_price, l, zero_for_one) {
        Some((needed, out)) if available >= needed => (target, needed, out),
        _ => {
            if l == 0 || !(MIN_SQRT_PRICE..MAX_SQRT_PRICE).contains(&sqrt_price) {
                return None;
            }
            let next = next_sqrt_price(sqrt_price, l, available, true, zero_for_one)?;
            let (taken, out) = deltas(next, sqrt_price, l, zero_for_one)?;
            (next, taken, out)
        }
    };
    if (zero_for_one && sqrt_next < target) || (!zero_for_one && sqrt_next > target) {
        return None;
    }
    let reached = sqrt_next == target;
    if fee_on_input {
        let fee = if reached {
            u64::try_from((u128::from(amount_in) * rate).div_ceil(FEE_DEN - rate)).ok()?
        } else {
            remaining.checked_sub(amount_in)?
        };
        Some(Step {
            sqrt_next,
            amount_in,
            amount_out: gross_out,
            fee,
        })
    } else {
        let fee = u64::try_from((u128::from(gross_out) * rate).div_ceil(FEE_DEN)).ok()?;
        Some(Step {
            sqrt_next,
            amount_in: if reached { amount_in } else { remaining },
            amount_out: gross_out.checked_sub(fee)?,
            fee,
        })
    }
}

/// What filling a tick's limit orders trades.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Fill {
    amount_in: u64,
    /// A fee on the output already taken.
    amount_out: u64,
    fee: u64,
    /// What of the orders is used up: the output before a fee on it.
    consumed: u64,
}

/// The price of token 0 in token 1 at a square-root price: `√P² / 2⁶⁴`,
/// rounded up when asked.
fn price_from_sqrt(sqrt_price: u128, round_up: bool) -> Option<u128> {
    let (hi, lo) = U256::mul(sqrt_price, sqrt_price).parts();
    let (lo, carry) = if round_up {
        lo.overflowing_add(Q64 - 1)
    } else {
        (lo, false)
    };
    let hi = hi.checked_add(u128::from(carry))?;
    if hi >> 64 != 0 {
        return None;
    }
    Some((hi << 64) | (lo >> 64))
}

/// `⌈x / d⌉` as a u64.
fn ceil_u64(x: u128, d: u128) -> Option<u64> {
    u64::try_from(x.div_ceil(d)).ok()
}

/// **An exact-in fill of a tick's orders**, at the tick's price rounded
/// against the trader, at the rate of the turn that reached the tick.
fn fill_orders(
    remaining: u64,
    unfilled: u64,
    zero_for_one: bool,
    rate: u32,
    fee_on_input: bool,
    sqrt_price: u128,
) -> Option<Fill> {
    let rate = u128::from(rate);
    if rate >= FEE_DEN {
        return None;
    }
    let price = price_from_sqrt(sqrt_price, !zero_for_one).filter(|price| *price != 0)?;
    let (mut amount_in, mut fee) = if fee_on_input {
        let fee = ceil_u64(u128::from(remaining) * rate, FEE_DEN)?;
        (remaining - fee, fee)
    } else {
        (remaining, 0)
    };
    // What the whole input buys at the tick's price.
    let matched = if zero_for_one {
        mul_div_floor(u128::from(amount_in), price, Q64)?
    } else {
        mul_div_floor(u128::from(amount_in), Q64, price)?
    };
    let consumed = if matched > u128::from(unfilled) {
        // The orders run out: all of them are filled, and the input is what
        // they cost, rounded up.
        let (numerator, denominator) = if zero_for_one {
            (U256::mul(u128::from(unfilled), Q64), price)
        } else {
            (U256::mul(u128::from(unfilled), price), Q64)
        };
        let cost = numerator
            .div_round(&U256::from(denominator), true)?
            .try_u128()?;
        amount_in = u64::try_from(cost).ok()?;
        if fee_on_input {
            fee = ceil_u64(u128::from(amount_in) * rate, FEE_DEN - rate)?;
        }
        unfilled
    } else {
        matched as u64
    };
    let amount_out = if fee_on_input {
        consumed
    } else {
        fee = ceil_u64(u128::from(consumed) * rate, FEE_DEN)?;
        consumed - fee
    };
    Some(Fill {
        amount_in,
        amount_out,
        fee,
        consumed,
    })
}

/// **An exact-out fill of a tick's orders**, the fee on the input: of what
/// is still owed, as much as the orders have, at the input that output
/// costs at the tick's price rounded up, plus `⌈in · r / (10⁶ − r)⌉`.
fn fill_orders_exact_out(
    owed: u64,
    unfilled: u64,
    zero_for_one: bool,
    rate: u32,
    sqrt_price: u128,
) -> Option<Fill> {
    let rate = u128::from(rate);
    if rate >= FEE_DEN {
        return None;
    }
    let price = price_from_sqrt(sqrt_price, !zero_for_one).filter(|price| *price != 0)?;
    let consumed = owed.min(unfilled);
    let (numerator, denominator) = if zero_for_one {
        (U256::mul(u128::from(consumed), Q64), price)
    } else {
        (U256::mul(u128::from(consumed), price), Q64)
    };
    let cost = numerator
        .div_round(&U256::from(denominator), true)?
        .try_u128()?;
    let amount_in = u64::try_from(cost).ok()?;
    let fee = ceil_u64(u128::from(amount_in) * rate, FEE_DEN - rate)?;
    Some(Fill {
        amount_in,
        amount_out: consumed,
        fee,
        consumed,
    })
}

/// A swap to walk: the pool's numbers when it starts, and what is asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Start {
    pub tick_spacing: u16,
    pub liquidity: u128,
    pub sqrt_price: u128,
    pub tick_current: i32,
    pub dynamic_fee: Option<DynamicFee>,
    /// The config's rate, in millionths.
    pub trade_fee_rate: u32,
    /// The swap gives token 0: the price and the tick fall.
    pub zero_for_one: bool,
    /// The fee is taken from the swap's input.
    pub fee_on_input: bool,
    /// The input is pinned; otherwise the output is.
    pub exact_in: bool,
    /// The input to spend, or the output to deliver.
    pub amount: u64,
    /// The chain's clock, in seconds.
    pub now: u64,
}

/// What a walk adds up to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Walked {
    /// Exact-in: what the swap pays. Exact-out: what it takes, fees
    /// included.
    pub amount: u64,
    /// The fees charged, in the token of the side they are taken from.
    pub fee: u64,
    /// The turns of the loop.
    pub turns: u32,
}

/// A turn before it trades: its rate, whether the groups are skipped on
/// it, how far it may go, and the tick of the edge it is cut at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Headed {
    rate: u32,
    skips: bool,
    bounded: u128,
    bounded_tick: Option<i32>,
}

/// **The swap loop**, fed one initialized tick at a time in the swap's
/// order. The price limit is the one a leg sends: none, which the program
/// reads as one atom inside the end of the scale.
#[derive(Debug, Clone)]
pub struct Swap {
    spacing: u16,
    zero_for_one: bool,
    fee_on_input: bool,
    exact_in: bool,
    base_rate: u32,
    limit: u128,
    /// Exact-in: the input left. Exact-out: the output still owed.
    remaining: u64,
    sqrt_price: u128,
    liquidity: u128,
    tick: i32,
    calculated: u64,
    fee: u128,
    turns: u32,
    /// The dynamic fee with its references moved, and the group the swap
    /// is in.
    dynamic: Option<(Volatility, i32)>,
}

/// The program fails here: there is no number.
const FAILS: Refusal = Refusal::NoDepth;

/// **The price a turn headed for `t` walks to**: the square root of the
/// price of its tick, the tick taken to the end of the scale where it is
/// past it, as the program clamps it. A function of the tick alone:
/// worked out once for each tick of an array when a pool is opened, it
/// is the same number at every walk. `None` nowhere on the scale.
pub fn sqrt_of(t: &Tick) -> Option<u128> {
    sqrt_price_at_tick(t.tick.clamp(MIN_TICK, MAX_TICK))
}

impl Swap {
    /// `None` where the program refuses at once: the price is already at
    /// the limit. `None` too for a start no pool of the program has: no
    /// tick spacing, or a tick outside the scale.
    pub fn new(start: &Start) -> Option<Swap> {
        Swap::begun(start, |volatility, index| {
            volatility.update_reference(index, start.now)
        })
    }

    /// The same, where the clock moves the references as `regime` says: the
    /// clock of `start` is not read.
    pub(crate) fn within(start: &Start, regime: Regime) -> Option<Swap> {
        Swap::begun(start, |volatility, index| volatility.refer(index, regime))
    }

    fn begun(start: &Start, moved: impl FnOnce(&mut Volatility, i32)) -> Option<Swap> {
        if start.tick_spacing == 0 || !(MIN_TICK..=MAX_TICK).contains(&start.tick_current) {
            return None;
        }
        let limit = if start.zero_for_one {
            MIN_SQRT_PRICE + 1
        } else {
            MAX_SQRT_PRICE - 1
        };
        if (start.zero_for_one && limit >= start.sqrt_price)
            || (!start.zero_for_one && limit <= start.sqrt_price)
        {
            return None;
        }
        Some(Swap {
            spacing: start.tick_spacing,
            zero_for_one: start.zero_for_one,
            fee_on_input: start.fee_on_input,
            exact_in: start.exact_in,
            base_rate: start.trade_fee_rate,
            limit,
            remaining: start.amount,
            sqrt_price: start.sqrt_price,
            liquidity: start.liquidity,
            tick: start.tick_current,
            calculated: 0,
            fee: 0,
            turns: 0,
            dynamic: start.dynamic_fee.map(|fee| {
                let mut volatility = Volatility { fee };
                let index = spacing_index(start.tick_current, start.tick_spacing);
                moved(&mut volatility, index);
                (volatility, index)
            }),
        })
    }

    /// The loop's own end: the amount is done, or the price is at the
    /// limit.
    pub fn done(&self) -> bool {
        self.remaining == 0 || self.sqrt_price == self.limit
    }

    /// Up to the next initialized tick, and across it.
    pub fn cross(&mut self, t: &Tick) -> Result<(), Refusal> {
        let sqrt_next = sqrt_of(t).ok_or(FAILS)?;
        self.cross_with::<false>(t, sqrt_next).map(|_| ())
    }

    /// [`Swap::cross`] with the tick's price already worked out: `sqrt_next`
    /// is [`sqrt_of`] the tick. The same turns, the same numbers.
    pub(crate) fn cross_at(&mut self, t: &Tick, sqrt_next: u128) -> Result<(), Refusal> {
        self.cross_with::<false>(t, sqrt_next).map(|_| ())
    }

    /// **The loop, up to the next initialized tick and across it**: for a
    /// swap, which trades its amount on the way and always ends `None`;
    /// and with `PROBE` for a swap of no size ([`Spot`]), which reads no
    /// amount, trades nothing, and ends `Some` at the first turn a swap
    /// would trade in, or fill orders at. The two are one loop compiled
    /// twice, each without the other's branches: what moves the price,
    /// the liquidity, the tick and the dynamic fee is written once.
    ///
    /// `sqrt_next` is the price of the tick the turn is headed for
    /// ([`sqrt_of`]): the caller works it out, once for every walk that
    /// comes to the tick where it can.
    fn cross_with<const PROBE: bool>(
        &mut self,
        t: &Tick,
        sqrt_next: u128,
    ) -> Result<Option<Next>, Refusal> {
        let (zero_for_one, fee_on_input) = (self.zero_for_one, self.fee_on_input);
        let tick_next = t.tick.clamp(MIN_TICK, MAX_TICK);
        let target = self.target(tick_next, sqrt_next).ok_or(FAILS)?;
        let mut liquidity_next = self.liquidity;
        let mut unfilled = t.unfilled_orders.ok_or(FAILS)?;
        loop {
            self.turns += 1;
            if self.turns > MAX_TURNS {
                return Err(FAILS);
            }
            let headed = self.headed(target, &mut sqrt_price_at_tick)?;
            let Headed {
                rate,
                bounded,
                bounded_tick,
                ..
            } = headed;
            // A turn that trades or fills is one the program fails at a
            // rate of the whole: the swap's steps refuse it, and so does
            // the walk of no size, which takes none.
            let charged = || {
                if u128::from(rate) < FEE_DEN {
                    Ok(rate)
                } else {
                    Err(FAILS)
                }
            };
            let next = if self.sqrt_price != bounded {
                if PROBE {
                    let rate = charged()?;
                    if self.liquidity != 0 {
                        // The turn trades: short of its target, as any
                        // amount small enough is, the program moves the
                        // price from where it is, which must be on the
                        // scale.
                        if !(MIN_SQRT_PRICE..MAX_SQRT_PRICE).contains(&self.sqrt_price) {
                            return Err(FAILS);
                        }
                        return Ok(Some(Next::Range {
                            sqrt_price: self.sqrt_price,
                            rate,
                        }));
                    }
                    // No liquidity in range: the turn reaches its bound
                    // and trades nothing.
                    bounded
                } else if self.exact_in {
                    let step = compute_swap(
                        self.sqrt_price,
                        bounded,
                        self.liquidity,
                        self.remaining,
                        rate,
                        zero_for_one,
                        fee_on_input,
                    )
                    .ok_or(FAILS)?;
                    let spent = if fee_on_input {
                        step.amount_in.checked_add(step.fee).ok_or(FAILS)?
                    } else {
                        step.amount_in
                    };
                    self.remaining = self.remaining.checked_sub(spent).ok_or(FAILS)?;
                    self.calculated = self.calculated.checked_add(step.amount_out).ok_or(FAILS)?;
                    self.fee += u128::from(step.fee);
                    step.sqrt_next
                } else {
                    let step = swap_step_exact_out(
                        self.remaining,
                        rate,
                        self.liquidity,
                        self.sqrt_price,
                        bounded,
                        zero_for_one,
                    )
                    .ok_or(FAILS)?;
                    self.remaining = self.remaining.checked_sub(step.amount_out).ok_or(FAILS)?;
                    self.calculated = self
                        .calculated
                        .checked_add(step.amount_in)
                        .and_then(|total| total.checked_add(step.fee))
                        .ok_or(FAILS)?;
                    self.fee += u128::from(step.fee);
                    step.next_sqrt_price
                }
            } else {
                bounded
            };
            if next == sqrt_next {
                // On the tick: the orders first, at this turn's rate.
                if PROBE {
                    if unfilled != 0 {
                        let rate = charged()?;
                        let price = price_from_sqrt(sqrt_next, !zero_for_one)
                            .filter(|price| *price != 0)
                            .ok_or(FAILS)?;
                        return Ok(Some(Next::Orders { price, rate }));
                    }
                } else if self.remaining != 0 && unfilled != 0 {
                    let fill = if self.exact_in {
                        fill_orders(
                            self.remaining,
                            unfilled,
                            zero_for_one,
                            rate,
                            fee_on_input,
                            sqrt_next,
                        )
                    } else {
                        fill_orders_exact_out(
                            self.remaining,
                            unfilled,
                            zero_for_one,
                            rate,
                            sqrt_next,
                        )
                    }
                    .ok_or(FAILS)?;
                    if self.exact_in {
                        let spent = if fee_on_input {
                            fill.amount_in.checked_add(fill.fee).ok_or(FAILS)?
                        } else {
                            fill.amount_in
                        };
                        self.remaining = self.remaining.checked_sub(spent).ok_or(FAILS)?;
                        self.calculated =
                            self.calculated.checked_add(fill.amount_out).ok_or(FAILS)?;
                    } else {
                        self.remaining =
                            self.remaining.checked_sub(fill.amount_out).ok_or(FAILS)?;
                        self.calculated = self
                            .calculated
                            .checked_add(fill.amount_in)
                            .and_then(|total| total.checked_add(fill.fee))
                            .ok_or(FAILS)?;
                    }
                    self.fee += u128::from(fill.fee);
                    unfilled = unfilled.checked_sub(fill.consumed).ok_or(FAILS)?;
                }
                // The liquidity is crossed only once the orders are gone.
                if unfilled == 0 {
                    liquidity_next = self.liquidity_past(t)?;
                }
                self.tick = if (zero_for_one && unfilled == 0) || (!zero_for_one && unfilled != 0) {
                    tick_next - 1
                } else {
                    tick_next
                };
            } else if next != self.sqrt_price {
                match bounded_tick {
                    Some(edge) if next == bounded => self.tick = edge,
                    // A turn short of its target takes all that is left:
                    // the loop ends here. Going on would be outside the
                    // program. A swap of no size reads no amount, and is
                    // never short of a target: with liquidity in range it
                    // has stopped, and with none its turn reaches it.
                    _ if !PROBE && self.remaining != 0 && next != target => return Err(FAILS),
                    _ => {}
                }
            }
            self.sqrt_price = next;
            self.grouped(&headed, sqrt_next, tick_next);
            if (!PROBE && self.remaining == 0) || self.sqrt_price == target {
                break;
            }
        }
        self.liquidity = liquidity_next;
        Ok(None)
    }

    /// Where a turn headed for a tick walks to: its price, or the limit.
    /// `None` for a tick the walk has passed.
    fn target(&self, tick_next: i32, sqrt_next: u128) -> Option<u128> {
        let zero_for_one = self.zero_for_one;
        let target = if (zero_for_one && sqrt_next < self.limit)
            || (!zero_for_one && sqrt_next > self.limit)
        {
            self.limit
        } else {
            sqrt_next
        };
        let ordered = if zero_for_one {
            self.tick >= tick_next && self.sqrt_price >= sqrt_next && self.sqrt_price >= target
        } else {
            tick_next > self.tick && sqrt_next >= self.sqrt_price && target >= self.sqrt_price
        };
        ordered.then_some(target)
    }

    /// The turn toward `target`: the accumulator moved to the group the
    /// walk is in, the rate there, and how far the turn may go. `price` is
    /// [`sqrt_price_at_tick`].
    ///
    /// With the dynamic fee a turn does not leave the group of
    /// `tick_spacing` ticks it is in, except with no liquidity in range or
    /// with the accumulator at its maximum: the rate would not change.
    fn headed(
        &mut self,
        target: u128,
        price: &mut impl FnMut(i32) -> Option<u128>,
    ) -> Result<Headed, Refusal> {
        let (spacing, zero_for_one) = (self.spacing, self.zero_for_one);
        let rate = match &mut self.dynamic {
            Some((volatility, index)) => {
                volatility.update_accumulator(*index);
                self.base_rate
                    .checked_add(volatility.rate(spacing).ok_or(FAILS)?)
                    .ok_or(FAILS)?
                    .min(MAX_FEE_RATE)
            }
            None => self.base_rate,
        };
        let (skips, bounded, bounded_tick) = match &self.dynamic {
            Some((volatility, index)) if self.liquidity != 0 && !volatility.at_maximum() => {
                let s = i32::from(spacing);
                let edge = if zero_for_one {
                    index.saturating_mul(s)
                } else {
                    index.saturating_add(1).saturating_mul(s)
                }
                .clamp(MIN_TICK, MAX_TICK);
                let edge_price = price(edge).ok_or(FAILS)?;
                if (zero_for_one && target > edge_price) || (!zero_for_one && target < edge_price) {
                    (false, target, None)
                } else {
                    (false, edge_price, Some(edge))
                }
            }
            _ => (true, target, None),
        };
        Ok(Headed {
            rate,
            skips,
            bounded,
            bounded_tick,
        })
    }

    /// The liquidity past the tick `t`, its orders gone.
    fn liquidity_past(&self, t: &Tick) -> Result<u128, Refusal> {
        if t.liquidity_gross == 0 {
            return Ok(self.liquidity);
        }
        let net = if self.zero_for_one {
            t.liquidity_net.checked_neg().ok_or(FAILS)?
        } else {
            t.liquidity_net
        };
        if net < 0 {
            self.liquidity.checked_sub(net.unsigned_abs())
        } else {
            self.liquidity.checked_add(net.unsigned_abs())
        }
        .ok_or(FAILS)
    }

    /// The group after a turn, which was headed for the tick `tick_next`
    /// at the price `sqrt_next`.
    fn grouped(&mut self, headed: &Headed, sqrt_next: u128, tick_next: i32) {
        let (spacing, zero_for_one) = (self.spacing, self.zero_for_one);
        if let Some((volatility, index)) = &mut self.dynamic {
            if headed.skips {
                let at = if self.sqrt_price == sqrt_next {
                    tick_next
                } else {
                    self.tick
                };
                let mut group = spacing_index(at, spacing);
                if !zero_for_one && at % i32::from(spacing) == 0 {
                    group -= 1;
                }
                *index = group;
                if !volatility.at_maximum() {
                    volatility.update_accumulator(*index);
                }
            }
            *index += if zero_for_one { -1 } else { 1 };
        }
    }

    /// **The turns up to the tick `t` and across it, each crossed whole**,
    /// as [`Swap::cross_at`] makes them where the amount is past them:
    /// `whole` is handed each, and answers whether it takes it; `price` is
    /// [`sqrt_price_at_tick`]. `false` where one is not taken, where the
    /// loop may not cross it, and before a tick with orders, which are the
    /// loop's: the walk is as it was before that turn.
    pub(crate) fn lay(
        &mut self,
        t: &Tick,
        sqrt_next: u128,
        price: &mut impl FnMut(i32) -> Option<u128>,
        whole: &mut impl FnMut(&Crossed) -> bool,
    ) -> bool {
        let tick_next = t.tick.clamp(MIN_TICK, MAX_TICK);
        let Some(target) = self.target(tick_next, sqrt_next) else {
            return false;
        };
        if t.unfilled_orders != Some(0) {
            return false;
        }
        loop {
            let at = self.place();
            let crossed = self.whole(t, (tick_next, sqrt_next, target), price);
            if !crossed.is_ok_and(|crossed| whole(&crossed)) {
                self.put(&at);
                return false;
            }
            if self.sqrt_price == target {
                return true;
            }
        }
    }

    /// One turn of [`Swap::lay`].
    fn whole(
        &mut self,
        t: &Tick,
        (tick_next, sqrt_next, target): (i32, u128, u128),
        price: &mut impl FnMut(i32) -> Option<u128>,
    ) -> Result<Crossed, Refusal> {
        let headed = self.headed(target, price)?;
        // A rate of the whole is one the program fails at where a turn
        // trades, and so is a price off the scale.
        let scale = MIN_SQRT_PRICE..MAX_SQRT_PRICE;
        if u128::from(headed.rate) >= FEE_DEN || !scale.contains(&self.sqrt_price) {
            return Err(FAILS);
        }
        let next = headed.bounded;
        // The edge of a group the price is past already, its tick another's:
        // an amount that reaches it crosses the turn and any other fails.
        if (self.zero_for_one && next > self.sqrt_price)
            || (!self.zero_for_one && next < self.sqrt_price)
        {
            return Err(FAILS);
        }
        if next == sqrt_next {
            self.liquidity = self.liquidity_past(t)?;
            self.tick = if self.zero_for_one {
                tick_next - 1
            } else {
                tick_next
            };
        } else if let (true, Some(edge)) = (next != self.sqrt_price, headed.bounded_tick) {
            self.tick = edge;
        }
        self.sqrt_price = next;
        self.grouped(&headed, sqrt_next, tick_next);
        Ok(Crossed {
            rate: headed.rate,
            to: next,
            next: self.place(),
        })
    }

    /// Where the walk is: its price, its liquidity, its tick, and the group
    /// of ticks it is in.
    pub(crate) fn place(&self) -> Place {
        Place {
            sqrt_price: self.sqrt_price,
            liquidity: self.liquidity,
            tick: self.tick,
            mark: self.dynamic.map_or(0, |(_, index)| index),
        }
    }

    /// The walk put at `place`.
    fn put(&mut self, place: &Place) {
        self.sqrt_price = place.sqrt_price;
        self.liquidity = place.liquidity;
        self.tick = place.tick;
        if let Some((_, index)) = &mut self.dynamic {
            *index = place.mark;
        }
    }

    /// The walk gone on to where `from` says, by turns crossed whole.
    pub(crate) fn resume(&mut self, from: &Resumed) -> Result<(), Refusal> {
        self.remaining = self.remaining.checked_sub(from.gone).ok_or(FAILS)?;
        self.calculated = from.calculated;
        self.fee = u128::from(from.fee);
        self.turns = from.turns;
        self.put(&from.place);
        Ok(())
    }

    /// Whether the price is at the limit.
    pub(crate) fn at_limit(&self) -> bool {
        self.sqrt_price == self.limit
    }

    /// The walk's end: what it added up to, or why it is not a number.
    pub fn finish(&self) -> Result<Walked, Refusal> {
        if self.remaining != 0 {
            // The initialized ticks end before the amount does.
            return Err(Refusal::NoDepth);
        }
        if self.exact_in && self.calculated == 0 {
            // The program refuses an output of zero.
            return Err(Refusal::NoDepth);
        }
        Ok(Walked {
            amount: self.calculated,
            fee: u64::try_from(self.fee).map_err(|_| Refusal::NoDepth)?,
            turns: self.turns,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn dynamic(reference: u32, accumulator: u32) -> DynamicFee {
        DynamicFee {
            filter_period: 60,
            decay_period: 600,
            reduction_factor: 5_000,
            dynamic_fee_control: 15_000,
            max_volatility_accumulator: 150_000,
            tick_spacing_index_reference: 100,
            volatility_reference: reference,
            volatility_accumulator: accumulator,
            last_update_timestamp: 1_000,
        }
    }

    /// The dynamic rate is quadratic in the groups crossed, and capped.
    #[test]
    fn the_dynamic_rate_is_quadratic_and_capped() {
        // ⌈15,000 · (40,000 · 60)² / 10¹³⌉ = 8,640.
        let v = Volatility {
            fee: dynamic(20_000, 40_000),
        };
        assert_eq!(v.rate(60), Some(8_640));
        // 15,000 · (18,614 · 60)² / 10¹³ = 1,870.9…, rounded up.
        let v = Volatility {
            fee: dynamic(18_614, 18_614),
        };
        assert_eq!(v.rate(60), Some(1_871));
        let at_maximum = Volatility {
            fee: dynamic(20_000, 150_000),
        };
        assert_eq!(at_maximum.rate(60), Some(MAX_FEE_RATE));
        assert!(at_maximum.at_maximum());
        assert!(!v.at_maximum());
        // An accumulator the spacing takes past a u32 is where the program
        // overflows.
        let wide = Volatility {
            fee: DynamicFee {
                volatility_accumulator: u32::MAX,
                ..dynamic(0, 0)
            },
        };
        assert_eq!(wide.rate(2), None);
        assert!(wide.rate(1).is_some());
    }

    /// The accumulator is the reference plus the groups crossed since, up
    /// to its maximum.
    #[test]
    fn the_accumulator_counts_the_groups_crossed() {
        let mut v = Volatility {
            fee: dynamic(20_000, 40_000),
        };
        v.update_accumulator(98);
        assert_eq!(v.fee.volatility_accumulator, 40_000);
        v.update_accumulator(90);
        assert_eq!(v.fee.volatility_accumulator, 120_000);
        v.update_accumulator(110);
        assert_eq!(v.fee.volatility_accumulator, 120_000);
        v.update_accumulator(-100);
        assert_eq!(v.fee.volatility_accumulator, 150_000);
        v.update_accumulator(100);
        assert_eq!(v.fee.volatility_accumulator, 20_000);
    }

    /// The clock's three windows at the start of a swap.
    #[test]
    fn the_references_follow_the_clock() {
        for (elapsed, index_reference, volatility_reference, updated) in [
            (0, 100, 20_000, 1_000),
            (59, 100, 20_000, 1_000),
            (60, 105, 20_000, 1_060),
            (599, 105, 20_000, 1_599),
            (600, 105, 0, 1_600),
            (1_000_000, 105, 0, 1_001_000),
        ] {
            let mut v = Volatility {
                fee: dynamic(20_000, 40_000),
            };
            v.update_reference(105, 1_000 + elapsed);
            assert_eq!(
                (
                    v.fee.tick_spacing_index_reference,
                    v.fee.volatility_reference,
                    v.fee.last_update_timestamp
                ),
                (index_reference, volatility_reference, updated),
                "+{elapsed}"
            );
        }
        // A clock behind the last update moves nothing.
        let mut v = Volatility {
            fee: dynamic(20_000, 40_000),
        };
        v.update_reference(105, 0);
        assert_eq!(v.fee, dynamic(20_000, 40_000));
    }

    #[test]
    fn a_group_is_counted_toward_minus_infinity() {
        assert_eq!(spacing_index(-1, 60), -1);
        assert_eq!(spacing_index(-60, 60), -1);
        assert_eq!(spacing_index(-61, 60), -2);
        assert_eq!(spacing_index(0, 60), 0);
        assert_eq!(spacing_index(59, 60), 0);
        assert_eq!(spacing_index(60, 60), 1);
    }

    /// **A turn with the fee on the output, as mainnet charged it**: a swap
    /// of 1 USDC whose event states an output of 7,907,020,121 and a trade
    /// fee of 46,696,269 in the output's token, at 4,000 millionths of the
    /// config plus 1,871 of dynamic fee: `⌈7,953,716,390 · 5,871 / 10⁶⌉`.
    #[test]
    fn a_turn_with_the_fee_on_the_output_is_the_programs() {
        let sqrt = 1_645_148_903_089_848_763_493u128;
        let edge = sqrt_price_at_tick(1_496 * 60).unwrap();
        let liquidity = 44_093_180_662_456;
        let step = compute_swap(sqrt, edge, liquidity, 1_000_000, 5_871, true, false).unwrap();
        assert_eq!(step.amount_out + step.fee, 7_953_716_390);
        assert_eq!((step.amount_out, step.fee), (7_907_020_121, 46_696_269));
        // Short of its target, the turn takes the whole input.
        assert_eq!(step.amount_in, 1_000_000);
        assert_ne!(step.sqrt_next, edge);
        // The same turn with the fee on the input pays more out and keeps
        // its fee in the input's token.
        let on_input = compute_swap(sqrt, edge, liquidity, 1_000_000, 5_871, true, true).unwrap();
        assert!(on_input.amount_out > step.amount_out);
        assert_eq!(on_input.amount_in + on_input.fee, 1_000_000);
        assert_eq!(on_input.fee, 5_871);
    }

    /// A turn that reaches its target takes the input to it and charges the
    /// fee on top; a rate of the whole, or past it, is where the program
    /// fails.
    #[test]
    fn a_turn_reaches_its_target_or_ends_the_input() {
        let l = 1_000_000_000_000u128;
        let from = sqrt_price_at_tick(100).unwrap();
        let to = sqrt_price_at_tick(90).unwrap();
        let (needed, out) = deltas(to, from, l, true).unwrap();
        let rate = 2_500;
        let plenty = compute_swap(from, to, l, needed * 2, rate, true, true).unwrap();
        assert_eq!(plenty.sqrt_next, to);
        assert_eq!((plenty.amount_in, plenty.amount_out), (needed, out));
        assert_eq!(
            u128::from(plenty.fee),
            (u128::from(needed) * 2_500).div_ceil(997_500)
        );
        // One atom short of the input and its fee: the target is not
        // reached, and the whole input is spent.
        let short = compute_swap(from, to, l, needed, rate, true, true).unwrap();
        assert!(short.sqrt_next > to);
        assert_eq!(short.amount_in + short.fee, needed);
        assert!(short.amount_out < out);
        // Upward, the same.
        let up = sqrt_price_at_tick(110).unwrap();
        let (needed_up, out_up) = deltas(up, from, l, false).unwrap();
        let plenty = compute_swap(from, up, l, needed_up * 2, rate, false, true).unwrap();
        assert_eq!(plenty.sqrt_next, up);
        assert_eq!((plenty.amount_in, plenty.amount_out), (needed_up, out_up));
        for rate in [1_000_000, 1_000_001, u32::MAX] {
            assert_eq!(compute_swap(from, to, l, needed, rate, true, true), None);
        }
        // No liquidity, and the input does not cover the way: no price to
        // stop at.
        assert_eq!(
            compute_swap(from, to, 0, 0, rate, true, true).map(|s| s.sqrt_next),
            Some(to)
        );
        let far = sqrt_price_at_tick(-100_000).unwrap();
        assert_eq!(
            compute_swap(from, far, l, 10, rate, true, true).map(|s| s.amount_in + s.fee),
            Some(10)
        );
    }

    /// A tick's limit orders at its price (tick 0: one for one), both ways
    /// a fill can end and both sides the fee can come from.
    #[test]
    fn a_limit_order_fills_at_the_ticks_price() {
        // The input ends first: 0.3 % of it is fee, the rest buys one for
        // one.
        assert_eq!(
            fill_orders(1_000_000, 2_000_000, true, 3_000, true, Q64),
            Some(Fill {
                amount_in: 997_000,
                amount_out: 997_000,
                fee: 3_000,
                consumed: 997_000,
            })
        );
        // The orders end first: the input is what they cost, the fee on top.
        assert_eq!(
            fill_orders(1_000_000, 500_000, true, 3_000, true, Q64),
            Some(Fill {
                amount_in: 500_000,
                amount_out: 500_000,
                fee: 1_505,
                consumed: 500_000,
            })
        );
        // The fee from the output: the whole input buys, and the output is
        // charged.
        assert_eq!(
            fill_orders(1_000_000, 2_000_000, false, 3_000, false, Q64),
            Some(Fill {
                amount_in: 1_000_000,
                amount_out: 997_000,
                fee: 3_000,
                consumed: 1_000_000,
            })
        );
        // Exact-out: what is owed, or all the orders have.
        assert_eq!(
            fill_orders_exact_out(400_000, 500_000, true, 3_000, Q64),
            Some(Fill {
                amount_in: 400_000,
                amount_out: 400_000,
                fee: 1_204,
                consumed: 400_000,
            })
        );
        assert_eq!(
            fill_orders_exact_out(900_000, 500_000, false, 3_000, Q64)
                .map(|fill| (fill.consumed, fill.amount_in)),
            Some((500_000, 500_000))
        );
        // Away from tick 0 the price is the tick's, rounded against the
        // trader: token 0 buys less of token 1 below it, and the other way.
        let below = sqrt_price_at_tick(-1_000).unwrap();
        let fill = fill_orders(1_000_000, u64::MAX, true, 0, true, below).unwrap();
        assert!(fill.amount_out < 1_000_000);
        assert_eq!(fill.amount_out, 904_841);
        let fill = fill_orders(1_000_000, u64::MAX, false, 0, true, below).unwrap();
        assert_eq!(fill.amount_out, 1_105_165);
        for rate in [1_000_000, u32::MAX] {
            assert_eq!(fill_orders(1, 1, true, rate, true, Q64), None);
            assert_eq!(fill_orders_exact_out(1, 1, true, rate, Q64), None);
        }
    }

    #[test]
    fn a_price_is_the_square_of_its_root() {
        assert_eq!(price_from_sqrt(Q64, false), Some(Q64));
        assert_eq!(price_from_sqrt(Q64, true), Some(Q64));
        assert_eq!(price_from_sqrt(2 * Q64, false), Some(4 * Q64));
        // One atom above a square: down stays, up goes one further.
        let odd = Q64 + 1;
        let down = price_from_sqrt(odd, false).unwrap();
        assert_eq!(price_from_sqrt(odd, true), Some(down + 1));
        // A price past 2⁶⁴ does not fit Q64.64.
        assert_eq!(price_from_sqrt(1 << 96, false), None);
        assert!(price_from_sqrt((1 << 96) - 1, false).is_some());
    }

    fn start(amount: u64, zero_for_one: bool, exact_in: bool) -> Start {
        Start {
            tick_spacing: 10,
            liquidity: 3_000_000_000_000,
            sqrt_price: sqrt_price_at_tick(1_005).unwrap(),
            tick_current: 1_005,
            dynamic_fee: None,
            trade_fee_rate: 2_500,
            zero_for_one,
            fee_on_input: true,
            exact_in,
            amount,
            now: 1_790_000_000,
        }
    }

    const fn tick(tick: i32, net: i128, gross: u128, orders: u64) -> Tick {
        Tick {
            tick,
            liquidity_net: net,
            liquidity_gross: gross,
            unfilled_orders: Some(orders),
        }
    }

    const L: i128 = 1_000_000_000_000;

    /// Three positions above the price: going down a swap crosses 700, 300
    /// and −300, and below −300 there is nothing.
    fn down() -> [Tick; 3] {
        [
            tick(700, L, L as u128, 0),
            tick(300, L, L as u128, 0),
            tick(-300, L, L as u128, 0),
        ]
    }

    fn walk(start: &Start, ticks: &[Tick]) -> Result<Walked, Refusal> {
        let mut swap = Swap::new(start).ok_or(Refusal::NoDepth)?;
        for t in ticks {
            if swap.done() {
                break;
            }
            swap.cross(t)?;
        }
        swap.finish()
    }

    /// The walk ends at the last initialized tick it is given: an amount
    /// the liquidity above it cannot take has no depth.
    #[test]
    fn a_walk_ends_at_the_last_initialized_tick() {
        let small = walk(&start(1_000_000_000, true, true), &down()).unwrap();
        assert_eq!(small.turns, 1);
        let large = walk(&start(100_000_000_000, true, true), &down()).unwrap();
        assert_eq!(large.turns, 3);
        assert!(large.amount > small.amount);
        assert_eq!(
            walk(&start(1_000_000_000_000, true, true), &down()),
            Err(Refusal::NoDepth)
        );
        // Fewer ticks given, less depth.
        assert_eq!(
            walk(&start(100_000_000_000, true, true), &down()[..1]),
            Err(Refusal::NoDepth)
        );
        // No tick at all, or an output of zero: no number.
        assert_eq!(walk(&start(1_000, true, true), &[]), Err(Refusal::NoDepth));
        assert_eq!(walk(&start(0, true, true), &down()), Err(Refusal::NoDepth));
        // A tick on the wrong side of the price is not one the swap can
        // reach.
        assert_eq!(
            walk(&start(1_000, true, true), &[tick(2_000, L, L as u128, 0)]),
            Err(Refusal::NoDepth)
        );
        assert_eq!(
            walk(&start(1_000, false, true), &[tick(700, L, L as u128, 0)]),
            Err(Refusal::NoDepth)
        );
    }

    /// The fee of a walk is what its turns charged, and the swap spends
    /// its whole input.
    #[test]
    fn a_walk_charges_each_turn_its_fee() {
        let one = walk(&start(1_000_000_000, true, true), &down()).unwrap();
        // One turn short of its target: the fee is the input less what the
        // price moved for, 0.25 % of it.
        assert_eq!(one.fee, 2_500_000);
        let three = walk(&start(100_000_000_000, true, true), &down()).unwrap();
        // Three turns, each with its own rounding: within three atoms of
        // 0.25 % of the input.
        assert!(
            (250_000_000..=250_000_003).contains(&three.fee),
            "{three:?}"
        );
    }

    /// The input an exact-out walk asks for buys that output exact-in,
    /// across ticks, and no smaller input does by more than the rounding of
    /// its turns.
    #[test]
    fn an_exact_out_input_buys_its_output() {
        for size in [1_000u64, 1_000_000, 1_000_000_000, 60_000_000_000] {
            let want = walk(&start(size, true, true), &down()).unwrap().amount;
            let asked = walk(&start(want, true, false), &down()).unwrap();
            assert!(asked.amount <= size, "@{size}: {asked:?}");
            let back = walk(&start(asked.amount, true, true), &down()).unwrap();
            assert!(back.amount >= want, "@{size}: {back:?} < {want}");
        }
        // More than the ticks given can pay.
        assert_eq!(
            walk(&start(u64::MAX, true, false), &down()),
            Err(Refusal::NoDepth)
        );
    }

    /// A tick with orders on the way: the swap fills them before it goes
    /// on, and an order of 5 atoms costs its 5 atoms at the tick's price
    /// and the fee on them.
    #[test]
    fn a_walk_fills_the_orders_on_its_way() {
        let mut with_orders = down();
        with_orders[0] = tick(700, L, L as u128, 5);
        let plain = walk(&start(60_000_000_000, true, true), &down()).unwrap();
        let filled = walk(&start(60_000_000_000, true, true), &with_orders).unwrap();
        assert!(filled.turns > 1);
        assert_ne!(filled, plain);
        // Five atoms come from the orders at the tick's price instead of
        // from the liquidity past the tick: the same swap within the
        // rounding of one more turn.
        assert!(
            filled.amount.abs_diff(plain.amount) <= 5,
            "{filled:?} {plain:?}"
        );
        // Exact-out through the same tick.
        let out = walk(&start(50_000_000_000, true, false), &with_orders).unwrap();
        let back = walk(&start(out.amount, true, true), &with_orders).unwrap();
        assert!(back.amount >= 50_000_000_000);
        // A tick of orders alone, with no liquidity to cross: the swap
        // stops there when the orders are not used up, and has no depth
        // past them.
        let orders_only = [tick(700, 0, 0, 1_000_000)];
        let small = walk(&start(100_000_000, true, true), &orders_only);
        assert!(small.is_err() || small.unwrap().amount > 0);
        // Orders past a u64 are not a number the walk goes through.
        let unreadable = [Tick {
            unfilled_orders: None,
            ..tick(700, L, L as u128, 0)
        }];
        assert_eq!(
            walk(&start(1_000, true, true), &unreadable),
            Err(Refusal::NoDepth)
        );
    }

    /// With a dynamic fee a turn is one group of `tick_spacing` ticks: the
    /// same swap takes more turns, and pays more fee as the groups add up.
    #[test]
    fn a_dynamic_fee_makes_a_turn_of_every_group() {
        let calm = start(60_000_000_000, true, true);
        let moving = Start {
            dynamic_fee: Some(DynamicFee {
                tick_spacing_index_reference: 100,
                last_update_timestamp: 1_790_000_000,
                ..dynamic(0, 0)
            }),
            ..calm
        };
        let without = walk(&calm, &down()).unwrap();
        let with = walk(&moving, &down()).unwrap();
        assert!(with.turns > without.turns, "{with:?} {without:?}");
        assert!(with.fee > without.fee);
        assert!(with.amount < without.amount);
        // Past the bound on a quote's work there is no number: a spacing
        // of one makes a turn of every tick, and the accumulator never
        // reaches a maximum that would let a turn run on.
        let endless = Start {
            tick_spacing: 1,
            dynamic_fee: Some(DynamicFee {
                tick_spacing_index_reference: 1_005,
                max_volatility_accumulator: u32::MAX,
                last_update_timestamp: 1_790_000_000,
                ..dynamic(0, 0)
            }),
            ..calm
        };
        let far = [tick(-400_000, L, L as u128, 0)];
        assert_eq!(
            walk(
                &Start {
                    amount: u64::MAX / 2,
                    ..endless
                },
                &far
            ),
            Err(Refusal::NoDepth)
        );
    }

    /// **Going up through a range with no liquidity, a dynamic fee counts
    /// the groups the price jumped.** A swap that starts with nothing in
    /// range moves to the first tick with liquidity in one turn that trades
    /// nothing. That tick is the lower edge of its group of `tick_spacing`
    /// ticks, and the program counts the swap as still in the group below
    /// it: nine groups crossed from the reference, not ten. The turns after
    /// it are one a group, each at the rate of the groups crossed so far.
    #[test]
    fn a_jump_up_to_a_tick_lands_in_the_group_below_it() {
        let fee = DynamicFee {
            tick_spacing_index_reference: 100,
            last_update_timestamp: 1_790_000_000,
            ..dynamic(0, 0)
        };
        let empty = Start {
            liquidity: 0,
            zero_for_one: false,
            dynamic_fee: Some(fee),
            ..start(2_000_000_000, false, true)
        };
        let up = [tick(1_100, L, L as u128, 0), tick(1_500, -L, L as u128, 0)];
        // After the jump the swap is in group 110 with nine groups counted.
        let mut swap = Swap::new(&empty).unwrap();
        swap.cross(&up[0]).unwrap();
        let (volatility, index) = swap.dynamic.unwrap();
        assert_eq!(volatility.fee.volatility_accumulator, 90_000);
        assert_eq!(index, 110);
        assert_eq!((swap.turns, swap.calculated, swap.fee), (1, 0, 0));
        // The first group it trades in is the tenth from the reference: the
        // config's 2,500 millionths and
        // ⌈15,000 · (100,000 · 10)² / 10¹³⌉ = 1,500 of dynamic fee.
        let small = walk(
            &Start {
                amount: 1_000,
                ..empty
            },
            &up,
        )
        .unwrap();
        assert_eq!((small.turns, small.fee), (2, 4));
        // Two billion atoms trade through four groups, each dearer than the
        // one before.
        let walked = walk(&empty, &up).unwrap();
        assert_eq!(
            walked,
            Walked {
                amount: 1_780_314_827,
                fee: 8_939_401,
                turns: 5
            }
        );
        assert!(walked.fee > 2_000_000_000 / 1_000_000 * 4_000);
    }

    /// **A turn with the fee on the output that stops short of its target
    /// takes the whole input**, also where the price it reaches would have
    /// cost less: at a low price one step of the price is worth many atoms
    /// of the input, and the program does not hand them back.
    #[test]
    fn a_short_turn_with_the_fee_on_the_output_takes_every_atom() {
        for (from, to, l, remaining, moved_for) in [
            (
                148_767_423_428_723_888u128,
                115_861_634_026_645_068u128,
                7_493_040_141_808_586u128,
                3_167_268_603u64,
                3_167_268_602u64,
            ),
            (
                445_047_360_141,
                346_607_564_562,
                5_475_513_726,
                77_060_462,
                77_003_255,
            ),
        ] {
            let step = compute_swap(from, to, l, remaining, 2_500, true, false).unwrap();
            assert!(step.sqrt_next > to && step.sqrt_next < from);
            // The price reached is worth less than the input...
            let (cost, gross) = deltas(step.sqrt_next, from, l, true).unwrap();
            assert_eq!(cost, moved_for);
            assert!(cost < remaining);
            // ...and the turn takes the input whole, and charges its fee on
            // what that price pays.
            assert_eq!(step.amount_in, remaining);
            assert_eq!(step.amount_out + step.fee, gross);
            assert_eq!(
                u128::from(step.fee),
                (u128::from(gross) * 2_500).div_ceil(FEE_DEN)
            );
        }
    }

    /// A pool whose price is at the end of the scale has nowhere to go.
    #[test]
    fn a_price_at_the_limit_does_not_start() {
        let at_floor = Start {
            sqrt_price: MIN_SQRT_PRICE + 1,
            tick_current: MIN_TICK,
            ..start(1_000, true, true)
        };
        assert!(Swap::new(&at_floor).is_none());
        // The other way it has the whole scale.
        assert!(Swap::new(&Start {
            zero_for_one: false,
            ..at_floor
        })
        .is_some());
        let at_ceiling = Start {
            sqrt_price: MAX_SQRT_PRICE - 1,
            tick_current: MAX_TICK - 1,
            ..start(1_000, false, true)
        };
        assert!(Swap::new(&at_ceiling).is_none());
    }

    /// The dynamic rate divides by 10¹³ and rounds up: one part over a
    /// whole number of millionths is the next one.
    #[test]
    fn the_dynamic_rate_rounds_up_on_ten_to_the_thirteenth() {
        // 8,864,691 · 104,303² = 9,644 · 10¹³ + 19.
        let v = Volatility {
            fee: DynamicFee {
                dynamic_fee_control: 8_864_691,
                volatility_accumulator: 104_303,
                ..dynamic(0, 0)
            },
        };
        assert_eq!(
            8_864_691u128 * 104_303 * 104_303,
            9_644 * 10_000_000_000_000 + 19
        );
        assert_eq!(v.rate(1), Some(9_645));
        // The whole rate of a turn is at most ten percent.
        assert_eq!(MAX_FEE_RATE, 100_000);
    }

    /// A price rounded up carries from its low half into its high one.
    #[test]
    fn a_price_rounded_up_carries() {
        // ⌊√(3 · 2¹²⁸ − 1)⌋: its square is just under 3 · 2¹²⁸.
        let root = 31_950_697_969_885_030_203u128;
        assert_eq!(price_from_sqrt(root, false), Some(3 * Q64 - 1));
        assert_eq!(price_from_sqrt(root, true), Some(3 * Q64));
    }

    /// **A swap starts by moving the dynamic fee's references to its own
    /// time and place**: past the filter period the index reference is the
    /// group the pool is in, and the volatility reference what the decay
    /// leaves of the accumulator; under it nothing moves.
    #[test]
    fn a_swap_starts_by_moving_the_references() {
        let fee = DynamicFee {
            tick_spacing_index_reference: 7,
            ..dynamic(20_000, 60_000)
        };
        let at = |now: u64| {
            let swap = Swap::new(&Start {
                dynamic_fee: Some(fee),
                now,
                ..start(1_000, true, true)
            })
            .unwrap();
            let (volatility, index) = swap.dynamic.unwrap();
            // The swap is in the group of the pool's tick: 1,005 / 10.
            assert_eq!(index, 100);
            (
                volatility.fee.tick_spacing_index_reference,
                volatility.fee.volatility_reference,
                volatility.fee.last_update_timestamp,
            )
        };
        // Under the filter period since the last update: as it was.
        assert_eq!(at(1_059), (7, 20_000, 1_000));
        // Within the decay period: half the accumulator, as the reduction
        // factor says.
        assert_eq!(at(1_060), (100, 30_000, 1_060));
        // Past it: nothing is left.
        assert_eq!(at(1_600), (100, 0, 1_600));
    }

    /// **A quote walks 4,096 turns and no more.** With a dynamic fee and a
    /// spacing of one every tick is a turn, and a swap that starts on a
    /// tick spends one more on it: the tick 4,095 below is reached on the
    /// last turn there is, the next one is not.
    #[test]
    fn a_walk_is_four_thousand_and_ninety_six_turns_at_most() {
        assert_eq!(MAX_TURNS, 4_096);
        let from_zero = Start {
            tick_spacing: 1,
            sqrt_price: Q64,
            tick_current: 0,
            dynamic_fee: Some(DynamicFee {
                dynamic_fee_control: 0,
                max_volatility_accumulator: u32::MAX,
                tick_spacing_index_reference: 0,
                last_update_timestamp: 1_790_000_000,
                ..dynamic(0, 0)
            }),
            ..start(u64::MAX / 2, true, true)
        };
        let mut swap = Swap::new(&from_zero).unwrap();
        assert_eq!(swap.cross(&tick(-4_095, L, L as u128, 0)), Ok(()));
        assert_eq!(swap.turns, 4_096);
        assert_eq!(swap.sqrt_price, sqrt_price_at_tick(-4_095).unwrap());
        let mut swap = Swap::new(&from_zero).unwrap();
        assert_eq!(
            swap.cross(&tick(-4_096, L, L as u128, 0)),
            Err(Refusal::NoDepth)
        );
    }

    /// **The walk stops one atom inside the end of the scale**, the limit a
    /// leg sends: a swap that would take the price to the lowest tick ends
    /// there with input left, and has no number. A tick written past the
    /// scale is the scale's last.
    #[test]
    fn a_walk_stops_at_the_limit() {
        let near_the_floor = Start {
            tick_spacing: 1,
            liquidity: 1_000,
            sqrt_price: sqrt_price_at_tick(MIN_TICK + 10).unwrap(),
            tick_current: MIN_TICK + 10,
            ..start(1_000_000_000_000, true, true)
        };
        let reach = |lowest: i32| {
            let mut swap = Swap::new(&near_the_floor).unwrap();
            assert_eq!(swap.cross(&tick(lowest, 1_000, 1_000, 0)), Ok(()));
            assert!(swap.done());
            assert!(swap.remaining != 0);
            assert_eq!(swap.finish(), Err(Refusal::NoDepth));
            (swap.sqrt_price, swap.remaining, swap.calculated, swap.turns)
        };
        let stopped = reach(MIN_TICK);
        assert_eq!(stopped.0, MIN_SQRT_PRICE + 1);
        assert_eq!(stopped.3, 1);
        assert_eq!(reach(MIN_TICK - 4), stopped);
        assert_eq!(reach(i32::MIN), stopped);
    }

    /// **A tick is crossed only ahead of the pool's own tick.** Going down
    /// it is at or below it, going up above it: a tick the pool's tick
    /// says is behind is where the program fails, whatever the price.
    #[test]
    fn a_tick_behind_the_pools_tick_is_not_crossed() {
        // The pool says tick 900 and its price is the one of tick 1,005:
        // going down, the tick 1,000 is behind the first and ahead of the
        // second.
        let mut swap = Swap::new(&Start {
            tick_current: 900,
            ..start(1_000, true, true)
        })
        .unwrap();
        assert_eq!(
            swap.cross(&tick(1_000, L, L as u128, 0)),
            Err(Refusal::NoDepth)
        );
        // Going up from a pool on the tick 1,000, at its price: the tick
        // 1,000 itself is not ahead.
        let on_the_tick = Start {
            sqrt_price: sqrt_price_at_tick(1_000).unwrap(),
            tick_current: 1_000,
            ..start(1_000, false, true)
        };
        let mut swap = Swap::new(&on_the_tick).unwrap();
        assert_eq!(
            swap.cross(&tick(1_000, L, L as u128, 0)),
            Err(Refusal::NoDepth)
        );
        let mut swap = Swap::new(&on_the_tick).unwrap();
        assert_eq!(swap.cross(&tick(1_010, L, L as u128, 0)), Ok(()));
    }

    /// **With the accumulator at its maximum a turn runs to the next tick**
    /// through every group on the way, at the one rate the maximum gives.
    /// The turn after is counted from the reference again, a group a turn.
    #[test]
    fn at_its_maximum_the_dynamic_fee_does_not_stop_a_turn_at_a_group() {
        // The pool is thirty groups from its reference: the accumulator is
        // at its maximum of 150,000.
        let at_maximum = Start {
            dynamic_fee: Some(DynamicFee {
                tick_spacing_index_reference: 70,
                ..dynamic(0, 150_000)
            }),
            now: 1_000,
            ..start(60_000_000_000, true, true)
        };
        let mut swap = Swap::new(&at_maximum).unwrap();
        swap.cross(&down()[0]).unwrap();
        let (volatility, index) = swap.dynamic.unwrap();
        // One turn from the tick 1,005 to the tick 700, thirty groups down.
        assert_eq!(swap.turns, 1);
        assert_eq!(volatility.fee.volatility_accumulator, 150_000);
        assert_eq!(index, 69);
        // At 2,500 millionths and ⌈15,000 · (150,000 · 10)² / 10¹³⌉ = 3,375
        // more, on what the turn took to reach the tick.
        let fee = swap.fee;
        let took = u128::from(60_000_000_000 - swap.remaining) - fee;
        assert_eq!(fee, (took * 5_875).div_ceil(1_000_000 - 5_875));
        // One group from the reference now: the next turns stop at every
        // group, and the walk is more than its two ticks.
        swap.cross(&down()[1]).unwrap();
        assert!(swap.turns > 2 && swap.remaining == 0, "{swap:?}");
    }

    /// **Going down through a range with no liquidity, a dynamic fee
    /// counts the groups to the tick it lands on**: the tick is the lower
    /// edge of its own group, and the swap goes on in the group below.
    #[test]
    fn a_jump_down_to_a_tick_lands_in_its_own_group() {
        let empty = Start {
            liquidity: 0,
            dynamic_fee: Some(DynamicFee {
                last_update_timestamp: 1_790_000_000,
                ..dynamic(0, 0)
            }),
            ..start(2_000_000_000, true, true)
        };
        let mut swap = Swap::new(&empty).unwrap();
        swap.cross(&tick(950, -L, L as u128, 0)).unwrap();
        let (volatility, index) = swap.dynamic.unwrap();
        // From the group 100 to the group 95: five crossed, and the next
        // turn is in the group 94.
        assert_eq!(volatility.fee.volatility_accumulator, 50_000);
        assert_eq!(index, 94);
        assert_eq!((swap.turns, swap.calculated, swap.fee), (1, 0, 0));
        assert_eq!(swap.liquidity, L as u128);
    }

    /// **A tick's orders fill at the tick's price, rounded against the
    /// trader**: down when token 0 is given, up when token 1 is. On amounts
    /// of 2⁶² atoms and more the two roundings are an atom apart.
    #[test]
    fn an_order_fills_at_the_price_rounded_against_the_trader() {
        let root = sqrt_price_at_tick(-1_000).unwrap();
        // The root is under 2⁶⁴: its square fits.
        let down = (root * root) >> 64;
        let up = (root * root + Q64 - 1) >> 64;
        assert_eq!(up, down + 1);
        // The first amount from 2⁶² on which a formula gives one atom more
        // or less at the other rounding of the price.
        let first = |formula: &dyn Fn(u128, u128) -> u128| {
            (0..1_000u64)
                .map(|k| (1u64 << 62) + k * 1_000_003)
                .find(|amount| {
                    formula(u128::from(*amount), down) != formula(u128::from(*amount), up)
                })
                .unwrap()
        };
        // Token 0 given: `amount · price / 2⁶⁴`, at the price rounded down.
        let paid = |amount: u128, price: u128| (amount * price) >> 64;
        let amount = first(&paid);
        let fill = fill_orders(amount, u64::MAX, true, 0, true, root).unwrap();
        assert_eq!(u128::from(fill.amount_out), paid(u128::from(amount), down));
        // Token 1 given: `amount · 2⁶⁴ / price`, at the price rounded up.
        let paid = |amount: u128, price: u128| (amount << 64) / price;
        let amount = first(&paid);
        let fill = fill_orders(amount, u64::MAX, false, 0, true, root).unwrap();
        assert_eq!(u128::from(fill.amount_out), paid(u128::from(amount), up));
        // An output owed costs the input rounded up, at the same prices.
        let cost = |amount: u128, price: u128| (amount << 64).div_ceil(price);
        let amount = first(&cost);
        let fill = fill_orders_exact_out(amount, u64::MAX, true, 0, root).unwrap();
        assert_eq!(u128::from(fill.amount_in), cost(u128::from(amount), down));
        let cost = |amount: u128, price: u128| (amount * price).div_ceil(Q64);
        let amount = first(&cost);
        let fill = fill_orders_exact_out(amount, u64::MAX, false, 0, root).unwrap();
        assert_eq!(u128::from(fill.amount_in), cost(u128::from(amount), up));
    }

    /// A pool on a tick, with nothing in range but the tick's orders: the
    /// swap is the fill, and the walk's fee is the fill's.
    #[test]
    fn a_walk_on_orders_alone_is_the_fill() {
        let root = sqrt_price_at_tick(-1_000).unwrap();
        let down = (root * root) >> 64;
        let on_the_tick = Start {
            liquidity: 0,
            sqrt_price: root,
            tick_current: -1_000,
            trade_fee_rate: 3_000,
            ..start(1_000_000, true, true)
        };
        let orders = [tick(-1_000, 0, 0, 5_000_000)];
        let walked = walk(&on_the_tick, &orders).unwrap();
        assert_eq!(
            walked,
            Walked {
                amount: ((997_000 * down) >> 64) as u64,
                fee: 3_000,
                turns: 1
            }
        );
        // The orders end before the input does: no depth past them.
        assert_eq!(
            walk(
                &Start {
                    amount: 100_000_000,
                    ..on_the_tick
                },
                &orders
            ),
            Err(Refusal::NoDepth)
        );
    }

    /// **A tick's liquidity is crossed once its orders are gone, and not
    /// before.** With the fee taken from the output what is gone is what
    /// the orders gave up, fee included: the swap goes on into the tick's
    /// liquidity. While orders are left the tick's liquidity is not
    /// touched, were it more than there is.
    #[test]
    fn a_ticks_liquidity_is_crossed_once_its_orders_are_gone() {
        let root = sqrt_price_at_tick(-1_000).unwrap();
        let down = (root * root) >> 64;
        let on_the_tick = Start {
            liquidity: 0,
            sqrt_price: root,
            tick_current: -1_000,
            fee_on_input: false,
            ..start(100_000_000, true, true)
        };
        // Orders of 500,000, then a range of liquidity down to −2,000.
        let ticks = [
            tick(-1_000, -L, L as u128, 500_000),
            tick(-2_000, L, L as u128, 0),
        ];
        let mut swap = Swap::new(&on_the_tick).unwrap();
        swap.cross(&ticks[0]).unwrap();
        // All 500,000 are gone, 1,250 of them as the fee.
        assert_eq!((swap.calculated, swap.fee), (498_750, 1_250));
        assert_eq!(swap.liquidity, L as u128);
        let walked = walk(&on_the_tick, &ticks).unwrap();
        assert_eq!(walked.turns, 2);
        assert!(walked.amount > 80_000_000, "{walked:?}");

        // Orders the input does not use up, on a tick whose liquidity is
        // more than the pool has: the fill is the swap.
        let partly = Start {
            liquidity: 1_000_000_000,
            fee_on_input: true,
            amount: 1_000_000,
            ..on_the_tick
        };
        let heavy = [tick(-1_000, 2_000_000_000, 2_000_000_000, 1_000_000_000)];
        assert_eq!(
            walk(&partly, &heavy).map(|walked| walked.amount),
            Ok(((997_500 * down) >> 64) as u64)
        );
        // With the orders gone the same tick takes more liquidity than
        // there is: the program fails.
        let gone = [tick(-1_000, 2_000_000_000, 2_000_000_000, 0)];
        let mut swap = Swap::new(&partly).unwrap();
        assert_eq!(swap.cross(&gone[0]), Err(Refusal::NoDepth));
    }

    /// No pool of the program has a tick outside the scale or no tick
    /// spacing: a walk does not start from either, with the dynamic fee or
    /// without. The ends of the scale are ticks.
    #[test]
    fn a_start_no_pool_has_does_not_start() {
        for dynamic_fee in [None, Some(dynamic(0, 0))] {
            for zero_for_one in [true, false] {
                let good = Start {
                    dynamic_fee,
                    ..start(1_000, zero_for_one, true)
                };
                assert!(Swap::new(&good).is_some());
                assert!(Swap::new(&Start {
                    tick_spacing: 0,
                    ..good
                })
                .is_none());
                for tick_current in [i32::MIN, MIN_TICK - 1, MAX_TICK + 1, i32::MAX] {
                    assert!(
                        Swap::new(&Start {
                            tick_current,
                            ..good
                        })
                        .is_none(),
                        "{tick_current}"
                    );
                }
                for tick_current in [MIN_TICK, MAX_TICK] {
                    assert!(
                        Swap::new(&Start {
                            tick_current,
                            ..good
                        })
                        .is_some(),
                        "{tick_current}"
                    );
                }
            }
        }
    }
}
