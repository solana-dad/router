//! **What a swap pays, turn by turn**: the program's swap loop, on numbers.
//!
//! A swap walks from the pool's price toward the next initialized tick of
//! the tick arrays its instruction names, trades what the liquidity in
//! range allows, crosses the tick, and goes on until its amount is done.
//! Where the arrays have no initialized tick left it walks to their end:
//! the end of the scale in the pool's last array, the far edge of the last
//! array named elsewhere. An amount not done there has no number: past the
//! last array the program fails, and at the end of the scale it trades
//! less than it was asked, which is not the swap that was quoted.
//!
//! The fee comes out of the input on every turn, at the pool's rate. On a
//! pool with an adaptive fee the rate moves along the walk: a volatility
//! accumulator counts the groups of `tick_group_size` ticks between the
//! price and a reference, on top of what is left of earlier movement, and
//! adds `⌈control · (accumulator · group size)² / 10¹³⌉` to the pool's
//! rate, up to ten percent in all. Each group is a turn at its own rate,
//! and the clock moves the references when the swap starts.
//!
//! What a mint withholds on a transfer is not part of the walk: the pool
//! prices what reaches its vault and the trader receives what the mint
//! leaves of what the vault sent ([`arrives`], [`sent_for`]).
//!
//! Nothing here reads an account: the pool's numbers, the fee and the
//! ticks come in as values.

use dad_num::cl::{swap_step_exact_in, swap_step_exact_out, FEE_DEN};
use dad_num::laid::{Crossed, Place, Resumed};
use dad_num::U256;
use dad_token::TransferFee;
use dad_venue::Refusal;

use crate::accounts::AdaptiveFee;
use crate::tick::{sqrt_price_at_tick, MAX_SQRT_PRICE, MAX_TICK, MIN_SQRT_PRICE, MIN_TICK};

/// The ceiling of the pool's rate and the adaptive one together: ten
/// percent, in millionths.
pub const MAX_FEE_RATE: u32 = 100_000;
/// The accumulator's unit: one group of ticks is 10,000.
const VOLATILITY_SCALE: u32 = 10_000;
const REDUCTION_DENOMINATOR: u64 = 10_000;
/// The denominator of the adaptive rate: the control factor's 10⁵ and the
/// accumulator's scale squared.
const ADAPTIVE_DENOMINATOR: u128 = 100_000 * 10_000 * 10_000;
/// Past this many seconds since the references moved, they are set again
/// whatever the swaps since did.
const MAX_REFERENCE_AGE: u64 = 3_600;

/// The turns of the loop a quote walks at most. With an adaptive fee a
/// turn is one group of ticks, which a small group multiplies: this is far
/// past what a transaction's compute runs, and bounds the work of one
/// quote.
pub const MAX_TURNS: u32 = 4_096;

/// **The lowest tick a pool's account has**: one under the scale's own.
/// A swap that walks down to the end of the scale leaves the pool priced
/// there, and its tick one under the tick it reached, as after any tick
/// it crosses downward.
pub const LOWEST_TICK: i32 = MIN_TICK - 1;

/// The program fails here: there is no number.
const FAILS: Refusal = Refusal::NoDepth;
/// A state no swap of the program leaves.
const NOT_A_STATE: Refusal =
    Refusal::Degenerate("the pool's numbers are not a state of the program");
const ORACLE_NOT_A_STATE: Refusal =
    Refusal::Degenerate("the pool's oracle does not hold a state of the program");

/// The group of `size` ticks a tick is in, counted toward −∞.
fn group_of(tick: i32, size: i32) -> i32 {
    tick.div_euclid(size)
}

/// An adaptive fee as a swap moves it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Adaptive {
    fee: AdaptiveFee,
    a_to_b: bool,
    /// The group of ticks the walk is in.
    group: i32,
    /// The groups within which the accumulator moves with the walk, as
    /// `(group, √P of its outer edge)`: past either, it is at its maximum
    /// whatever the walk does, and the groups are not walked one by one.
    /// `None` where the edge is past the scale.
    core_low: Option<(i32, u128)>,
    core_high: Option<(i32, u128)>,
}

/// **What a swap's start does to an oracle's references**: the one thing
/// its clock decides of the walk.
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

/// **When an oracle's references move.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Moves {
    /// The last update of the references, and the later of it and the
    /// last major swap.
    updated: u64,
    newest: u64,
    filter_period: u16,
    decay_period: u16,
}

impl Moves {
    pub(crate) fn of(fee: &AdaptiveFee) -> Moves {
        Moves {
            updated: fee.last_reference_update_timestamp,
            newest: fee
                .last_reference_update_timestamp
                .max(fee.last_major_swap_timestamp),
            filter_period: fee.filter_period,
            decay_period: fee.decay_period,
        }
    }

    /// The later of the last update and the last major swap.
    pub(crate) fn newest(&self) -> u64 {
        self.newest
    }

    /// Under the filter period since the last update or major swap
    /// nothing moves; up to the decay period the reference becomes the
    /// accumulator reduced; past it, zero. Both move the index reference
    /// to the current group, and so does a reference too old. `None` for
    /// a clock behind either.
    #[inline]
    pub(crate) fn at(&self, now: u64) -> Option<Regime> {
        let elapsed = now.checked_sub(self.newest)?;
        // `now` is at or past both: this does not wrap.
        let age = now - self.updated;
        Some(
            if age > MAX_REFERENCE_AGE || elapsed >= u64::from(self.decay_period) {
                Regime::Reset
            } else if elapsed >= u64::from(self.filter_period) {
                Regime::Reduced
            } else {
                Regime::Held
            },
        )
    }
}

impl Adaptive {
    /// The fee at the start of a swap at `tick_current`: the references
    /// moved by the clock, and the groups around them the walk counts one
    /// by one. An error where the program refuses the swap, or where the
    /// oracle holds what no swap leaves.
    fn new(fee: &AdaptiveFee, a_to_b: bool, tick_current: i32, now: u64) -> Result<Self, Refusal> {
        if fee.tick_group_size == 0 {
            return Err(ORACLE_NOT_A_STATE);
        }
        let regime = Moves::of(fee)
            .at(now)
            .ok_or(Refusal::Degenerate("the clock is behind the pool's oracle"))?;
        let mut adaptive = Adaptive::moved(fee, a_to_b, tick_current, regime)?;
        if regime != Regime::Held {
            adaptive.fee.last_reference_update_timestamp = now;
        }
        Ok(adaptive)
    }

    /// The same, where the clock moves the references as `regime` says.
    fn moved(
        fee: &AdaptiveFee,
        a_to_b: bool,
        tick_current: i32,
        regime: Regime,
    ) -> Result<Self, Refusal> {
        let size = i32::from(fee.tick_group_size);
        if size == 0 {
            return Err(ORACLE_NOT_A_STATE);
        }
        let mut fee = *fee;
        let group = group_of(tick_current, size);
        match regime {
            Regime::Held => {}
            Regime::Reduced => {
                fee.tick_group_index_reference = group;
                fee.volatility_reference = (u64::from(fee.volatility_accumulator)
                    * u64::from(fee.reduction_factor)
                    / REDUCTION_DENOMINATOR) as u32;
            }
            Regime::Reset => {
                fee.tick_group_index_reference = group;
                fee.volatility_reference = 0;
            }
        }

        // This many groups from the reference the accumulator is at its
        // maximum, and stays there.
        let reach = fee
            .max_volatility_accumulator
            .checked_sub(fee.volatility_reference)
            .ok_or(ORACLE_NOT_A_STATE)?
            .div_ceil(VOLATILITY_SCALE);
        let reach = i32::try_from(reach).map_err(|_| ORACLE_NOT_A_STATE)?;
        let low = fee.tick_group_index_reference.checked_sub(reach);
        let high = fee.tick_group_index_reference.checked_add(reach);
        let low_tick = low.and_then(|low| low.checked_mul(size));
        let high_tick = high
            .and_then(|high| high.checked_mul(size))
            .and_then(|tick| tick.checked_add(size));
        let (Some(low), Some(high), Some(low_tick), Some(high_tick)) =
            (low, high, low_tick, high_tick)
        else {
            return Err(ORACLE_NOT_A_STATE);
        };
        let edge = |tick: i32| sqrt_price_at_tick(tick).ok_or(ORACLE_NOT_A_STATE);
        Ok(Adaptive {
            fee,
            a_to_b,
            group,
            core_low: if low_tick > MIN_TICK {
                Some((low, edge(low_tick)?))
            } else {
                None
            },
            core_high: if high_tick < MAX_TICK {
                Some((high, edge(high_tick)?))
            } else {
                None
            },
        })
    }

    /// The accumulator at the group the walk is in: the reference plus
    /// the groups from the reference's, up to its maximum.
    fn accumulate(&mut self) {
        let fee = &mut self.fee;
        let groups =
            (i64::from(fee.tick_group_index_reference) - i64::from(self.group)).unsigned_abs();
        let accumulator = u64::from(fee.volatility_reference)
            .saturating_add(groups.saturating_mul(u64::from(VOLATILITY_SCALE)));
        fee.volatility_accumulator =
            accumulator.min(u64::from(fee.max_volatility_accumulator)) as u32;
    }

    /// The rate of a turn, in millionths: the pool's and the adaptive
    /// part, ten percent at most. `None` where the program overflows.
    fn rate(&self, pool_rate: u16) -> Option<u32> {
        let crossed = u64::from(
            self.fee
                .volatility_accumulator
                .checked_mul(u32::from(self.fee.tick_group_size))?,
        );
        let squared = u128::from(crossed * crossed);
        let product = u128::from(self.fee.adaptive_fee_control_factor) * squared;
        let adaptive = match u64::try_from(product) {
            Ok(product) => u128::from(product.div_ceil(ADAPTIVE_DENOMINATOR as u64)),
            Err(_) => product.div_ceil(ADAPTIVE_DENOMINATOR),
        }
        .min(u128::from(MAX_FEE_RATE)) as u32;
        Some((u32::from(pool_rate) + adaptive).min(MAX_FEE_RATE))
    }

    /// **How far a turn toward `target` may go**, whether the groups are
    /// skipped on it, and, where it is cut at an edge of the groups walked
    /// one by one, that edge's tick.
    ///
    /// A turn does not leave the group of ticks it is in, so that the next
    /// one is charged the next group's rate. Where the rate cannot change
    /// (no control factor, no liquidity in range, the accumulator pinned
    /// at its maximum on this side of the groups it moves in) the turn
    /// goes to its target, or to the edge of those groups.
    fn bounded(
        &self,
        target: u128,
        liquidity: u128,
        price: &mut impl FnMut(i32) -> Option<u128>,
    ) -> Result<(u128, bool, Option<i32>), Refusal> {
        if self.fee.adaptive_fee_control_factor == 0 || liquidity == 0 {
            return Ok((target, true, None));
        }
        let size = i32::from(self.fee.tick_group_size);
        if let Some((low, edge)) = self.core_low {
            if self.group < low {
                return Ok(if self.a_to_b {
                    (target, true, None)
                } else {
                    (target.min(edge), true, Some(low.saturating_mul(size)))
                });
            }
        }
        if let Some((high, edge)) = self.core_high {
            if self.group > high {
                return Ok(if self.a_to_b {
                    (
                        target.max(edge),
                        true,
                        Some(high.saturating_mul(size).saturating_add(size)),
                    )
                } else {
                    (target, true, None)
                });
            }
        }
        let low_edge = self.group.saturating_mul(size);
        let tick = if self.a_to_b {
            low_edge
        } else {
            low_edge.saturating_add(size)
        };
        let edge = price(tick.clamp(MIN_TICK, MAX_TICK)).ok_or(FAILS)?;
        Ok(if self.a_to_b {
            (target.max(edge), false, None)
        } else {
            (target.min(edge), false, None)
        })
    }

    /// The next group, after a turn that walked this one.
    fn advance(&mut self) {
        self.group = self.group.saturating_add(if self.a_to_b { -1 } else { 1 });
    }

    /// The next group, after a turn that skipped: the group is first set
    /// to the one the price landed in, where `landed` is the tick it
    /// landed on (the turn's target, or the edge it was cut at) and that
    /// is further than the walk had counted. `None`: the turn ended inside
    /// a range, where the amount ends and the loop with it.
    fn advance_after_skip(&mut self, landed: Option<i32>) {
        if let Some(tick) = landed {
            let size = i32::from(self.fee.tick_group_size);
            // A price on the edge of two groups, going up, has walked the
            // lower one.
            let last = if tick % size == 0 && !self.a_to_b {
                tick / size - 1
            } else {
                group_of(tick, size)
            };
            if (self.a_to_b && last < self.group) || (!self.a_to_b && last > self.group) {
                self.group = last;
                self.accumulate();
            }
        }
        self.advance();
    }
}

/// **The ticks whose prices the program computes once when a swap starts
/// under an adaptive fee**: the outer edges of the groups of ticks the
/// accumulator moves in, below and above, each where the scale has it.
/// What a leg's compute is declared on. An error where the program
/// refuses the swap, or where the oracle holds what no swap leaves.
pub fn adaptive_edges(
    fee: &AdaptiveFee,
    tick_current: i32,
    now: u64,
) -> Result<[Option<i32>; 2], Refusal> {
    // The direction decides nothing of the edges.
    let adaptive = Adaptive::new(fee, true, tick_current, now)?;
    let size = i32::from(adaptive.fee.tick_group_size);
    Ok([
        adaptive.core_low.map(|(low, _)| low.saturating_mul(size)),
        adaptive
            .core_high
            .map(|(high, _)| high.saturating_mul(size).saturating_add(size)),
    ])
}

/// A swap to walk: the pool's numbers when it starts, and what is asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Start {
    pub liquidity: u128,
    pub sqrt_price: u128,
    pub tick_current: i32,
    /// The pool's rate, in millionths.
    pub fee_rate: u16,
    /// The pool's oracle, on a pool with an adaptive fee.
    pub adaptive: Option<AdaptiveFee>,
    /// The swap gives token A: the price and the tick fall.
    pub a_to_b: bool,
    /// The input is pinned; otherwise the output is.
    pub exact_in: bool,
    /// The input the pool is given, or the output it sends.
    pub amount: u64,
    /// The chain's clock, in seconds.
    pub now: u64,
}

/// What a walk adds up to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Walked {
    /// Exact-in: what the pool sends. Exact-out: what it takes, fees
    /// included.
    pub amount: u64,
    /// The fees charged, in the token that goes in.
    pub fee: u64,
    /// The turns of the loop.
    pub turns: u32,
}

/// **Where the next atom of a swap trades, and at what rate**: the pool's
/// `√P` in the first range with liquidity the walk comes to, and the fee
/// rate of that turn, in millionths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Next {
    pub sqrt_price: u128,
    pub rate: u32,
}

/// A turn before it trades: its rate, how far it may go, whether the
/// groups are skipped on it, and the tick of the edge it is cut at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Headed {
    rate: u32,
    bounded: u128,
    skips: bool,
    edge: Option<i32>,
}

/// **The swap loop**, fed one target at a time in the swap's order: each
/// initialized tick of the arrays the swap names, and the tick they end
/// on. The price limit is the one a leg sends: none, which the program
/// reads as the end of the scale.
#[derive(Debug, Clone)]
pub struct Swap {
    a_to_b: bool,
    exact_in: bool,
    pool_rate: u16,
    limit: u128,
    /// Exact-in: the input left. Exact-out: the output still owed.
    remaining: u64,
    sqrt_price: u128,
    liquidity: u128,
    calculated: u64,
    fee: u64,
    turns: u32,
    adaptive: Option<Adaptive>,
    /// A walk of no size, which stops at the first turn that would trade:
    /// where that is, once found.
    spot: Option<Option<Next>>,
}

impl Swap {
    /// The walk of the swap `start` asks for. An error where the program
    /// refuses at once or the numbers are no pool's: a price outside the
    /// scale or already at its end that way, a tick outside it, a clock
    /// behind the oracle.
    pub fn new(start: &Start) -> Result<Swap, Refusal> {
        Swap::begun(start, |fee| {
            Adaptive::new(fee, start.a_to_b, start.tick_current, start.now)
        })
    }

    /// The same, where the clock moves the oracle's references as `regime`
    /// says: the clock of `start` is not read.
    pub(crate) fn within(start: &Start, regime: Regime) -> Result<Swap, Refusal> {
        Swap::begun(start, |fee| {
            Adaptive::moved(fee, start.a_to_b, start.tick_current, regime)
        })
    }

    fn begun(
        start: &Start,
        adaptive: impl FnOnce(&AdaptiveFee) -> Result<Adaptive, Refusal>,
    ) -> Result<Swap, Refusal> {
        if !(LOWEST_TICK..=MAX_TICK).contains(&start.tick_current)
            || !(MIN_SQRT_PRICE..=MAX_SQRT_PRICE).contains(&start.sqrt_price)
        {
            return Err(NOT_A_STATE);
        }
        let limit = if start.a_to_b {
            MIN_SQRT_PRICE
        } else {
            MAX_SQRT_PRICE
        };
        if start.sqrt_price == limit {
            return Err(FAILS);
        }
        let adaptive = start.adaptive.as_ref().map(adaptive).transpose()?;
        Ok(Swap {
            a_to_b: start.a_to_b,
            exact_in: start.exact_in,
            pool_rate: start.fee_rate,
            limit,
            remaining: start.amount,
            sqrt_price: start.sqrt_price,
            liquidity: start.liquidity,
            calculated: 0,
            fee: 0,
            turns: 0,
            adaptive,
            spot: None,
        })
    }

    /// **The same walk by a swap of no size**: it trades nothing, and
    /// stops at the first turn that would ([`Swap::found`]). The amount
    /// and the mode of `start` are not read.
    pub fn spot(start: &Start) -> Result<Swap, Refusal> {
        let mut swap = Swap::new(&Start {
            exact_in: true,
            amount: 1,
            ..*start
        })?;
        swap.spot = Some(None);
        Ok(swap)
    }

    /// Where a walk of no size found the next atom to trade.
    pub fn found(&self) -> Option<Next> {
        self.spot.flatten()
    }

    /// The loop's own end: the amount is done, the price is at the end of
    /// the scale, or a walk of no size found where the next atom trades.
    pub fn done(&self) -> bool {
        self.remaining == 0 || self.sqrt_price == self.limit || self.found().is_some()
    }

    /// The turn toward `target`: the accumulator moved to the group the
    /// walk is in, the rate there, and how far the turn may go. `price` is
    /// [`sqrt_price_at_tick`].
    fn headed(
        &mut self,
        target: u128,
        price: &mut impl FnMut(i32) -> Option<u128>,
    ) -> Result<Headed, Refusal> {
        Ok(match &mut self.adaptive {
            Some(adaptive) => {
                adaptive.accumulate();
                let rate = adaptive.rate(self.pool_rate).ok_or(FAILS)?;
                let (bounded, skips, edge) = adaptive.bounded(target, self.liquidity, price)?;
                Headed {
                    rate,
                    bounded,
                    skips,
                    edge,
                }
            }
            None => Headed {
                rate: u32::from(self.pool_rate),
                bounded: target,
                skips: false,
                edge: None,
            },
        })
    }

    /// The turn `headed` ended at the price `next`, headed for `tick`: on
    /// it, the tick's liquidity comes or goes.
    fn landed(
        &mut self,
        headed: &Headed,
        next: u128,
        (tick, net, sqrt_tick): (i32, Option<i128>, u128),
    ) -> Result<(), Refusal> {
        let on_tick = next == sqrt_tick;
        if let (true, Some(net)) = (on_tick, net) {
            // Down, the liquidity a tick adds going up leaves.
            let net = if self.a_to_b {
                net.checked_neg().ok_or(NOT_A_STATE)?
            } else {
                net
            };
            self.liquidity = if net < 0 {
                self.liquidity.checked_sub(net.unsigned_abs())
            } else {
                self.liquidity.checked_add(net.unsigned_abs())
            }
            .ok_or(NOT_A_STATE)?;
        }
        self.sqrt_price = next;
        if let Some(adaptive) = &mut self.adaptive {
            if headed.skips {
                let landed = if on_tick {
                    Some(tick)
                } else if next == headed.bounded {
                    headed.edge
                } else {
                    None
                };
                adaptive.advance_after_skip(landed);
            } else {
                adaptive.advance();
            }
        }
        Ok(())
    }

    /// **The turns up to `tick` and across it, each crossed whole**, as
    /// [`Swap::cross_at`] makes them where the amount is past them:
    /// `whole` is handed each turn, as [`Crossed`], and answers whether it
    /// takes it; `price` is [`sqrt_price_at_tick`]. `false` where a turn is
    /// not taken, or where the loop may not cross it: the walk is as it was
    /// before that turn.
    pub(crate) fn lay(
        &mut self,
        tick: i32,
        net: Option<i128>,
        sqrt_tick: Option<u128>,
        price: &mut impl FnMut(i32) -> Option<u128>,
        whole: &mut impl FnMut(&Crossed) -> bool,
    ) -> bool {
        let Some(sqrt_tick) = sqrt_tick else {
            return false;
        };
        let a_to_b = self.a_to_b;
        if (a_to_b && sqrt_tick > self.sqrt_price) || (!a_to_b && sqrt_tick < self.sqrt_price) {
            return false;
        }
        let target = if a_to_b {
            sqrt_tick.max(self.limit)
        } else {
            sqrt_tick.min(self.limit)
        };
        loop {
            let at = self.laying();
            let crossed = self.headed(target, price).and_then(|headed| {
                // The edge of a group the price is past already, its tick
                // another's: an amount short of it goes the other way, and
                // may land on the tick.
                let to = headed.bounded;
                if (a_to_b && to > self.sqrt_price) || (!a_to_b && to < self.sqrt_price) {
                    return Err(FAILS);
                }
                self.landed(&headed, headed.bounded, (tick, net, sqrt_tick))?;
                Ok(Crossed {
                    rate: headed.rate,
                    to: headed.bounded,
                    next: self.laying(),
                })
            });
            if !crossed.is_ok_and(|crossed| whole(&crossed)) {
                self.put(&at);
                return false;
            }
            if self.sqrt_price == target {
                return true;
            }
        }
    }

    /// Where the walk is: its price, its liquidity, and the group of
    /// ticks it is in.
    pub(crate) fn laying(&self) -> Place {
        Place {
            sqrt_price: self.sqrt_price,
            liquidity: self.liquidity,
            tick: 0,
            mark: self.adaptive.as_ref().map_or(0, |adaptive| adaptive.group),
        }
    }

    /// The walk gone on to where `from` says, by turns crossed whole.
    pub(crate) fn resume(&mut self, from: &Resumed) -> Result<(), Refusal> {
        self.remaining = self.remaining.checked_sub(from.gone).ok_or(FAILS)?;
        self.calculated = from.calculated;
        self.fee = from.fee;
        self.turns = from.turns;
        self.put(&from.place);
        Ok(())
    }

    /// The walk put where `at` says.
    fn put(&mut self, at: &Place) {
        self.sqrt_price = at.sqrt_price;
        self.liquidity = at.liquidity;
        if let Some(adaptive) = &mut self.adaptive {
            adaptive.group = at.mark;
        }
    }

    /// Whether the price is at the end of the scale that way.
    pub(crate) fn at_limit(&self) -> bool {
        self.sqrt_price == self.limit
    }

    /// **Up to `tick`, and across it.** `net` is the tick's net liquidity
    /// where it is initialized, and `None` for the tick the arrays end on,
    /// which the walk reaches and does not cross.
    pub fn cross(&mut self, tick: i32, net: Option<i128>) -> Result<(), Refusal> {
        self.cross_at(tick, net, sqrt_price_at_tick(tick))
    }

    /// [`Swap::cross`] with the price of `tick` already worked out:
    /// `sqrt_tick` is [`sqrt_price_at_tick`] of it. The same turns, the
    /// same numbers.
    pub(crate) fn cross_at(
        &mut self,
        tick: i32,
        net: Option<i128>,
        sqrt_tick: Option<u128>,
    ) -> Result<(), Refusal> {
        let a_to_b = self.a_to_b;
        let sqrt_tick = sqrt_tick.ok_or(NOT_A_STATE)?;
        // A tick the walk has passed already is no state of the program:
        // the pool's tick and its price say two things.
        if (a_to_b && sqrt_tick > self.sqrt_price) || (!a_to_b && sqrt_tick < self.sqrt_price) {
            return Err(NOT_A_STATE);
        }
        let target = if a_to_b {
            sqrt_tick.max(self.limit)
        } else {
            sqrt_tick.min(self.limit)
        };
        loop {
            self.turns += 1;
            if self.turns > MAX_TURNS {
                return Err(FAILS);
            }
            let headed = self.headed(target, &mut sqrt_price_at_tick)?;
            let Headed { rate, bounded, .. } = headed;
            if self.spot.is_some() && self.liquidity != 0 && self.sqrt_price != bounded {
                self.spot = Some(Some(Next {
                    sqrt_price: self.sqrt_price,
                    rate,
                }));
                return Ok(());
            }
            let step = if self.exact_in {
                swap_step_exact_in(
                    self.remaining,
                    rate,
                    self.liquidity,
                    self.sqrt_price,
                    bounded,
                    a_to_b,
                )
            } else {
                // The program stops where the output to the target, in
                // token A, is past what it multiplies in 256 bits; the
                // shared step reads that as a target not reached.
                if !a_to_b && output_a_overflows(self.liquidity, self.sqrt_price, bounded) {
                    return Err(FAILS);
                }
                swap_step_exact_out(
                    self.remaining,
                    rate,
                    self.liquidity,
                    self.sqrt_price,
                    bounded,
                    a_to_b,
                )
            }
            .ok_or(FAILS)?;
            let (spent, received) = if self.exact_in {
                (
                    step.amount_in.checked_add(step.fee).ok_or(FAILS)?,
                    step.amount_out,
                )
            } else {
                (
                    step.amount_out,
                    step.amount_in.checked_add(step.fee).ok_or(FAILS)?,
                )
            };
            self.remaining = self.remaining.checked_sub(spent).ok_or(FAILS)?;
            self.calculated = self.calculated.checked_add(received).ok_or(FAILS)?;
            self.fee = self.fee.checked_add(step.fee).ok_or(FAILS)?;
            let next = step.next_sqrt_price;
            if next != sqrt_tick && next != bounded && self.remaining != 0 {
                // A turn short of where it was headed takes all that is
                // left: going on would be outside the program.
                return Err(FAILS);
            }
            self.landed(&headed, next, (tick, net, sqrt_tick))?;
            if self.remaining == 0 || self.sqrt_price == target {
                return Ok(());
            }
        }
    }

    /// The walk's end: what it added up to, or why it is not a number.
    pub fn finish(&self) -> Result<Walked, Refusal> {
        if self.remaining != 0 {
            // The arrays end before the amount does, or the scale does.
            return Err(Refusal::NoDepth);
        }
        Ok(Walked {
            amount: self.calculated,
            fee: self.fee,
            turns: self.turns,
        })
    }
}

/// Whether `L · (√b − √a) · 2⁶⁴` is past 256 bits: where the program's
/// token-A delta between two prices stops with an overflow.
fn output_a_overflows(liquidity: u128, sqrt_0: u128, sqrt_1: u128) -> bool {
    U256::mul(liquidity, sqrt_0.abs_diff(sqrt_1)).bits() > 192
}

/// **What arrives of `amount` sent of a mint**: all of it, or what the
/// mint's transfer fee in force leaves. `None` where the token program has
/// no answer.
pub fn arrives(fee: Option<&TransferFee>, amount: u64) -> Option<u64> {
    match fee {
        Some(fee) => amount.checked_sub(fee.fee(amount)?),
        None => Some(amount),
    }
}

/// **What the program sends for `amount` to arrive**: `amount` and the fee
/// the token program would withhold of the least amount that leaves it,
/// which at a fee of the whole is the fee's maximum. `None` where the
/// program refuses: a sum past a u64, or an amount whose own fee is not
/// that fee.
pub fn sent_for(fee: Option<&TransferFee>, amount: u64) -> Option<u64> {
    let Some(fee) = fee else {
        return Some(amount);
    };
    if amount == 0 {
        return Some(0);
    }
    let withheld = if fee.transfer_fee_basis_points == 10_000 {
        fee.maximum_fee
    } else {
        fee.fee(fee.pre_fee_amount(amount)?)?
    };
    let sent = amount.checked_add(withheld)?;
    (fee.fee(sent)? == withheld).then_some(sent)
}

/// The quotient as a u64, [`u64::MAX`] past one, and one more where it
/// rounds up and left a remainder.
fn rounded(q: &U256, remainder: bool, round_up: bool) -> u64 {
    let floor = q
        .try_u128()
        .and_then(|q| u64::try_from(q).ok())
        .unwrap_or(u64::MAX);
    if round_up && remainder {
        floor.saturating_add(1)
    } else {
        floor
    }
}

/// Token B for `amount` of token A at `√P`, times `n / d`:
/// `amount · n · √P² / (2¹²⁸ · d)`, rounded up where `round_up`,
/// [`u64::MAX`] past a u64. `None` where `d` is zero.
fn b_for_a(amount: u64, sqrt_price: u128, n: u64, d: u64, round_up: bool) -> Option<u64> {
    // Under 2¹²⁸: two u64.
    let m = u128::from(amount) * u128::from(n);
    let (square_hi, square_lo) = U256::mul(sqrt_price, sqrt_price).parts();
    // `m · √P² / 2¹²⁸ = m · hi + (m · lo) / 2¹²⁸`: what the division by
    // 2¹²⁸ leaves is the low half of the low product, a remainder.
    let (low_hi, low_lo) = U256::mul(m, square_lo).parts();
    let whole = U256::mul(m, square_hi).checked_add(&U256::from(low_hi))?;
    let (q, r) = whole.div_rem(&U256::from(u128::from(d)))?;
    Some(rounded(&q, !r.is_zero() || low_lo != 0, round_up))
}

/// Token A for `amount` of token B at `√P`, times `n / d`:
/// `amount · n · 2¹²⁸ / (√P² · d)`, rounded up where `round_up`,
/// [`u64::MAX`] past a u64. `None` where `√P` or `d` is zero.
fn a_for_b(amount: u64, sqrt_price: u128, n: u64, d: u64, round_up: bool) -> Option<u64> {
    if d == 0 || sqrt_price == 0 {
        return None;
    }
    let m = u128::from(amount) * u128::from(n);
    let Some(denominator) = U256::mul(sqrt_price, sqrt_price).scale(u128::from(d)) else {
        // A divisor past 256 bits is past the numerator: nothing, and all
        // of it a remainder.
        return Some(rounded(&U256::ZERO, m != 0, round_up));
    };
    let (q, r) = U256::from_parts(m, 0).div_rem(&denominator)?;
    Some(rounded(&q, !r.is_zero(), round_up))
}

impl Next {
    /// **`amount` at this price, the turn's fee taken**: with `exact_in`
    /// what `amount` of the input is worth, rounded up; otherwise what
    /// `amount` of the output costs, rounded down. It is the limit of what
    /// an exact-in swap pays for each atom as its amount goes to nothing:
    /// `(10⁶ − rate) / 10⁶` of the amount, at `√P²`. One division of the
    /// whole products, [`u64::MAX`] past a u64. `None` for a rate of the
    /// whole.
    pub fn at(&self, amount: u64, a_to_b: bool, exact_in: bool) -> Option<u64> {
        // Under 2²⁰ each.
        let whole = FEE_DEN as u64;
        let kept = whole
            .checked_sub(u64::from(self.rate))
            .filter(|kept| *kept > 0)?;
        // What multiplies the amount, over what divides it.
        let (n, d) = if exact_in {
            (kept, whole)
        } else {
            (whole, kept)
        };
        // The input is token A and the amount is of the input, or the
        // input is token B and the amount is of the output: token A is
        // what is asked the worth of.
        if a_to_b == exact_in {
            b_for_a(amount, self.sqrt_price, n, d, exact_in)
        } else {
            a_for_b(amount, self.sqrt_price, n, d, exact_in)
        }
    }

    /// **[`Next::at`] across mints that withhold on a transfer**, each
    /// taken exactly at the amount it moves. With `exact_in`: of `amount`
    /// sent, what arrives is priced, and of what the pool sends, what the
    /// output's mint leaves is the answer, the most a u64 holds where what
    /// it sends is past one; `None` where the token program has no answer.
    /// Otherwise: the least the pool sends that leaves
    /// `amount`, and the least sent in that leaves the pool its cost; past
    /// a u64 either is the most one holds, and the rate is asked all the
    /// same, so that the amount is not why there is no answer.
    pub fn at_net(
        &self,
        amount: u64,
        a_to_b: bool,
        exact_in: bool,
        input: Option<&TransferFee>,
        output: Option<&TransferFee>,
    ) -> Option<u64> {
        let least_sent = |fee: Option<&TransferFee>, amount: u64| match fee {
            Some(fee) => fee.pre_fee_amount(amount),
            None => Some(amount),
        };
        if exact_in {
            let priced = arrives(input, amount)?;
            let worth = self.at(priced, a_to_b, true)?;
            // Past a u64 the answer is the most one holds, whatever the
            // mint would withhold of it: less is a number, and is not.
            if worth == u64::MAX {
                return Some(worth);
            }
            arrives(output, worth)
        } else {
            let sent = least_sent(output, amount);
            let cost = self.at(sent.unwrap_or(amount), a_to_b, false)?;
            Some(
                sent.and_then(|_| least_sent(input, cost))
                    .unwrap_or(u64::MAX),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_num::cl::{swap_step_exact_in, swap_step_exact_out, SwapStep};

    const L: u128 = 1_000_000_000_000;
    const NOW: u64 = 1_790_000_000;

    /// A pool at `tick`, at the price of that tick, with `liquidity` in
    /// range and a rate of 3,000 millionths.
    fn start(tick: i32, liquidity: u128, a_to_b: bool, exact_in: bool, amount: u64) -> Start {
        Start {
            liquidity,
            sqrt_price: sqrt_price_at_tick(tick).unwrap(),
            tick_current: tick,
            fee_rate: 3_000,
            adaptive: None,
            a_to_b,
            exact_in,
            amount,
            now: NOW,
        }
    }

    /// The walk of `start` over `targets`, fed in the swap's order.
    fn walk(start: &Start, targets: &[(i32, Option<i128>)]) -> Result<Walked, Refusal> {
        let mut swap = Swap::new(start)?;
        for (tick, net) in targets {
            if swap.done() {
                break;
            }
            swap.cross(*tick, *net)?;
        }
        swap.finish()
    }

    fn price(tick: i32) -> u128 {
        sqrt_price_at_tick(tick).unwrap()
    }

    /// One step of the shared arithmetic, as a turn of the loop makes it.
    fn step(
        exact_in: bool,
        left: u64,
        rate: u32,
        l: u128,
        from: u128,
        to: u128,
        a_to_b: bool,
    ) -> SwapStep {
        if exact_in {
            swap_step_exact_in(left, rate, l, from, to, a_to_b)
        } else {
            swap_step_exact_out(left, rate, l, from, to, a_to_b)
        }
        .unwrap()
    }

    /// A swap that ends inside the range the price is in is one turn at
    /// the pool's rate, each way and in each mode: the fee is what is left
    /// of the input, or comes on top of it.
    #[test]
    fn a_swap_inside_its_range_is_one_turn_at_the_pools_rate() {
        for a_to_b in [true, false] {
            let target = if a_to_b { -600 } else { 600 };
            for (exact_in, amount) in [(true, 1_000_000u64), (false, 1_000_000)] {
                let s = start(0, L, a_to_b, exact_in, amount);
                let walked = walk(&s, &[(target, Some(1))]).unwrap();
                let one = step(exact_in, amount, 3_000, L, price(0), price(target), a_to_b);
                assert_ne!(one.next_sqrt_price, price(target));
                if exact_in {
                    assert_eq!(walked.amount, one.amount_out);
                    assert_eq!(one.amount_in + one.fee, amount);
                } else {
                    assert_eq!(walked.amount, one.amount_in + one.fee);
                    assert_eq!(one.amount_out, amount);
                }
                assert_eq!(
                    (walked.fee, walked.turns),
                    (one.fee, 1),
                    "{a_to_b} {exact_in}"
                );
            }
        }
        // By hand, at the price of one: a million atoms in, three thousand
        // of them the fee, and what the rest buys of a liquidity of 10¹².
        let walked = walk(&start(0, L, true, true, 1_000_000), &[(-600, Some(1))]).unwrap();
        assert_eq!(
            walked,
            Walked {
                amount: 996_999,
                fee: 3_000,
                turns: 1
            }
        );
        let walked = walk(&start(0, L, false, true, 1_000_000), &[(600, Some(1))]).unwrap();
        assert_eq!(
            walked,
            Walked {
                amount: 996_999,
                fee: 3_000,
                turns: 1
            }
        );
        // A million out costs a million and a hair, and the fee on top,
        // rounded up.
        let walked = walk(&start(0, L, true, false, 1_000_000), &[(-600, Some(1))]).unwrap();
        assert_eq!(
            walked,
            Walked {
                amount: 1_003_012,
                fee: 3_010,
                turns: 1
            }
        );
    }

    /// A walk crosses each tick it reaches with the tick's liquidity:
    /// taken going down, added going up. Each range is a turn on the
    /// liquidity the ticks before it left.
    #[test]
    fn a_walk_crosses_each_tick_with_its_liquidity() {
        let net = 400_000_000_000i128;
        for a_to_b in [true, false] {
            let sign = if a_to_b { -1 } else { 1 };
            let ticks = [
                (sign * 60, Some(net)),
                (sign * 120, Some(-net / 2)),
                (sign * 600, Some(1)),
            ];
            for exact_in in [true, false] {
                let amount = 9_000_000_000;
                let walked = walk(&start(0, L, a_to_b, exact_in, amount), &ticks).unwrap();
                // The same three ranges, one step each, by hand.
                let after = |l: u128, net: i128| {
                    let net = if a_to_b { -net } else { net };
                    if net < 0 {
                        l - net.unsigned_abs()
                    } else {
                        l + net.unsigned_abs()
                    }
                };
                let (mut left, mut total, mut fee, mut l, mut from) =
                    (amount, 0u64, 0u64, L, price(0));
                for (tick, crossed) in ticks {
                    let one = step(exact_in, left, 3_000, l, from, price(tick), a_to_b);
                    if exact_in {
                        left -= one.amount_in + one.fee;
                        total += one.amount_out;
                    } else {
                        left -= one.amount_out;
                        total += one.amount_in + one.fee;
                    }
                    fee += one.fee;
                    from = one.next_sqrt_price;
                    if from == price(tick) {
                        l = after(l, crossed.unwrap());
                    }
                }
                assert_eq!(left, 0);
                assert_eq!(
                    walked,
                    Walked {
                        amount: total,
                        fee,
                        turns: 3
                    },
                    "{a_to_b} {exact_in}"
                );
                // The liquidity matters: the same walk on the first range's
                // liquidity all the way is another number.
                let flat = [
                    (sign * 60, Some(0)),
                    (sign * 120, Some(0)),
                    (sign * 600, Some(1)),
                ];
                assert_ne!(
                    walk(&start(0, L, a_to_b, exact_in, amount), &flat)
                        .unwrap()
                        .amount,
                    total
                );
            }
        }
    }

    /// The walk ends on the tick its arrays end on, which it reaches and
    /// does not cross: an amount done there is a number, an atom more is
    /// not one, each way and in each mode.
    #[test]
    fn a_walk_ends_on_the_tick_its_arrays_end_on() {
        for a_to_b in [true, false] {
            let end = if a_to_b { -88 } else { 87 };
            for exact_in in [true, false] {
                // What takes the price to the end exactly.
                let to_end = step(
                    exact_in,
                    u64::MAX / 2,
                    3_000,
                    L,
                    price(0),
                    price(end),
                    a_to_b,
                );
                assert_eq!(to_end.next_sqrt_price, price(end));
                let whole = if exact_in {
                    to_end.amount_in + to_end.fee
                } else {
                    to_end.amount_out
                };
                let walked = walk(&start(0, L, a_to_b, exact_in, whole), &[(end, None)]).unwrap();
                assert_eq!(walked.turns, 1);
                assert_eq!(
                    walked.amount,
                    if exact_in {
                        to_end.amount_out
                    } else {
                        to_end.amount_in + to_end.fee
                    }
                );
                assert_eq!(
                    walk(&start(0, L, a_to_b, exact_in, whole + 1), &[(end, None)]),
                    Err(Refusal::NoDepth),
                    "{a_to_b} {exact_in}"
                );
            }
        }
        // No target at all: nothing was walked.
        assert_eq!(
            walk(&start(0, L, true, true, 1), &[]),
            Err(Refusal::NoDepth)
        );
    }

    /// At the end of the scale the program fills what it can and stops:
    /// that is not the swap asked, and has no number. A price already
    /// there does not start, and a price or a tick outside the scale is no
    /// pool's.
    #[test]
    fn the_end_of_the_scale_is_no_fill() {
        let near = MIN_TICK + 5;
        let whole = step(
            true,
            u64::MAX / 2,
            3_000,
            L,
            price(near),
            MIN_SQRT_PRICE,
            true,
        );
        assert_eq!(whole.next_sqrt_price, MIN_SQRT_PRICE);
        let all = whole.amount_in + whole.fee;
        assert!(walk(&start(near, L, true, true, all), &[(MIN_TICK, None)]).is_ok());
        assert_eq!(
            walk(&start(near, L, true, true, all + 1), &[(MIN_TICK, None)]),
            Err(Refusal::NoDepth)
        );
        let near = MAX_TICK - 5;
        let whole = step(
            true,
            u64::MAX / 2,
            3_000,
            L,
            price(near),
            MAX_SQRT_PRICE,
            false,
        );
        let all = whole.amount_in + whole.fee;
        assert!(walk(&start(near, L, false, true, all), &[(MAX_TICK, None)]).is_ok());
        assert_eq!(
            walk(&start(near, L, false, true, all + 1), &[(MAX_TICK, None)]),
            Err(Refusal::NoDepth)
        );
        // At the end already, that way: the program refuses at once. The
        // other way it trades.
        assert_eq!(
            Swap::new(&start(MIN_TICK, L, true, true, 1)).err(),
            Some(FAILS)
        );
        assert_eq!(
            Swap::new(&start(MAX_TICK, L, false, true, 1)).err(),
            Some(FAILS)
        );
        assert!(Swap::new(&start(MIN_TICK, L, false, true, 1)).is_ok());
        assert!(Swap::new(&start(MAX_TICK, L, true, true, 1)).is_ok());
        // A walk down to the end of the scale leaves the tick one under
        // it: from there the pool trades upward, and not down.
        let left = Start {
            tick_current: LOWEST_TICK,
            ..start(MIN_TICK, L, false, false, 1_000_000)
        };
        assert_eq!(LOWEST_TICK, -443_637);
        assert!(walk(&left, &[(MIN_TICK + 60, None)]).is_ok());
        assert_eq!(
            Swap::new(&Start {
                a_to_b: true,
                ..left
            })
            .err(),
            Some(FAILS)
        );
        for (tick, sqrt_price) in [
            (MIN_TICK - 2, MIN_SQRT_PRICE),
            (MAX_TICK + 1, MAX_SQRT_PRICE),
            (0, MIN_SQRT_PRICE - 1),
            (0, MAX_SQRT_PRICE + 1),
            (0, 0),
        ] {
            let s = Start {
                tick_current: tick,
                sqrt_price,
                ..start(0, L, true, true, 1)
            };
            assert_eq!(
                Swap::new(&s).err(),
                Some(NOT_A_STATE),
                "{tick} {sqrt_price}"
            );
        }
    }

    /// A tick behind the price is no tick of the walk: the pool's tick
    /// and its price would say two things. A tick at the price is crossed
    /// on a turn that trades nothing.
    #[test]
    fn a_tick_behind_the_price_is_not_walked() {
        let mut swap = Swap::new(&start(0, L, true, true, 1_000)).unwrap();
        assert_eq!(swap.cross(1, Some(5)), Err(NOT_A_STATE));
        let mut swap = Swap::new(&start(0, L, false, true, 1_000)).unwrap();
        assert_eq!(swap.cross(-1, Some(5)), Err(NOT_A_STATE));
        // Past the scale there is no tick.
        let mut swap = Swap::new(&start(0, L, false, true, 1_000)).unwrap();
        assert_eq!(swap.cross(MAX_TICK + 1, Some(5)), Err(NOT_A_STATE));
        // On the price: crossed, nothing traded, and the walk goes on with
        // the liquidity it left.
        for a_to_b in [true, false] {
            let end = if a_to_b { -600 } else { 600 };
            let crossed = walk(
                &start(0, L, a_to_b, true, 1_000_000),
                &[(0, Some(250)), (end, None)],
            )
            .unwrap();
            let l = if a_to_b { L - 250 } else { L + 250 };
            let alone = walk(&start(0, l, a_to_b, true, 1_000_000), &[(end, None)]).unwrap();
            assert_eq!((crossed.amount, crossed.fee), (alone.amount, alone.fee));
            assert_eq!((crossed.turns, alone.turns), (2, 1));
        }
    }

    /// A tick that takes more liquidity than the range has, or adds past
    /// what a pool counts, is no state of the program.
    #[test]
    fn a_tick_that_takes_more_than_the_range_has_is_no_state() {
        let all = u64::MAX / 2;
        assert_eq!(
            walk(
                &start(0, L, true, true, all),
                &[(-60, Some(L as i128 + 1)), (-600, None)]
            ),
            Err(NOT_A_STATE)
        );
        assert_eq!(
            walk(
                &start(0, L, false, true, all),
                &[(60, Some(-(L as i128) - 1)), (600, None)]
            ),
            Err(NOT_A_STATE)
        );
        assert_eq!(
            walk(
                &start(0, u128::MAX, false, true, 1_000),
                &[(0, Some(1)), (600, None)]
            ),
            Err(NOT_A_STATE)
        );
        assert_eq!(
            walk(
                &start(0, L, true, true, all),
                &[(-60, Some(i128::MIN)), (-600, None)]
            ),
            Err(NOT_A_STATE)
        );
        // Exactly all of it: the range after has none, and the walk goes
        // through it to the next tick for nothing.
        let dry = walk(
            &start(0, L, true, true, all),
            &[(-60, Some(L as i128)), (-600, None)],
        );
        assert_eq!(dry, Err(Refusal::NoDepth));
    }

    /// An output pinned is what the same walk pays for the input it asks:
    /// no less, and an atom less of input pays less than it.
    #[test]
    fn a_pinned_output_costs_the_least_input_that_pays_it() {
        for a_to_b in [true, false] {
            let sign = if a_to_b { -1 } else { 1 };
            let ticks = [(sign * 60, Some(7_000_000i128)), (sign * 1_200, None)];
            for out in [1u64, 999, 1_000_000, 2_500_000_000, 40_000_000_000] {
                let cost = walk(&start(0, L, a_to_b, false, out), &ticks)
                    .unwrap()
                    .amount;
                let paid = walk(&start(0, L, a_to_b, true, cost), &ticks)
                    .unwrap()
                    .amount;
                assert!(paid >= out, "{a_to_b} {out}: {cost} pays {paid}");
                let less = walk(&start(0, L, a_to_b, true, cost - 1), &ticks).map(|w| w.amount);
                assert!(less.is_ok_and(|paid| paid <= out), "{a_to_b} {out}");
            }
        }
    }

    /// The program stops where the output to its target, in token A, is
    /// past what it multiplies in 256 bits; the shared step would go on.
    #[test]
    fn an_output_in_token_a_past_256_bits_has_no_number() {
        assert!(!output_a_overflows(1 << 96, 1 << 64, (1 << 64) + (1 << 95)));
        assert!(output_a_overflows(1 << 97, 1 << 64, (1 << 64) + (1 << 95)));
        assert!(output_a_overflows(1 << 97, (1 << 64) + (1 << 95), 1 << 64));
        assert!(!output_a_overflows(u128::MAX, 5, 5));
        // A pool of that much liquidity, upward with the output pinned:
        // the shared step has a number, and the program stops before it.
        let huge = Start {
            liquidity: 1 << 97,
            ..start(0, 1, false, false, 1_000)
        };
        assert!(
            swap_step_exact_out(1_000, 3_000, 1 << 97, price(0), MAX_SQRT_PRICE, false).is_some()
        );
        assert_eq!(walk(&huge, &[(MAX_TICK, None)]), Err(FAILS));
        // To a target near enough the product fits, and there is a number.
        assert!(walk(&huge, &[(1, None)]).is_ok());
        // Downward the output is token B: the same pool has a number.
        let down = Start {
            a_to_b: true,
            ..huge
        };
        assert!(walk(&down, &[(MIN_TICK, None)]).is_ok());
    }

    /// A walk is four thousand and ninety-six turns at most.
    #[test]
    fn a_walk_is_four_thousand_and_ninety_six_turns_at_most() {
        let s = start(0, 0, true, true, 1);
        let mut swap = Swap::new(&s).unwrap();
        for turn in 1..=MAX_TURNS as i32 {
            swap.cross(-turn, Some(0)).unwrap();
        }
        assert_eq!(swap.turns, MAX_TURNS);
        assert_eq!(swap.cross(-(MAX_TURNS as i32) - 1, Some(0)), Err(FAILS));
    }

    const FEE: AdaptiveFee = AdaptiveFee {
        filter_period: 30,
        decay_period: 600,
        reduction_factor: 5_000,
        adaptive_fee_control_factor: 40_000,
        max_volatility_accumulator: 100_000,
        tick_group_size: 64,
        major_swap_threshold_ticks: 64,
        last_reference_update_timestamp: NOW - 10,
        last_major_swap_timestamp: NOW - 1_000,
        volatility_reference: 0,
        tick_group_index_reference: 0,
        volatility_accumulator: 0,
    };

    fn adaptive(fee: &AdaptiveFee, a_to_b: bool, tick: i32, now: u64) -> Adaptive {
        Adaptive::new(fee, a_to_b, tick, now).unwrap()
    }

    /// The adaptive rate: `⌈control · (accumulator · group size)² / 10¹³⌉`
    /// on top of the pool's, ten percent in all at most.
    #[test]
    fn the_adaptive_rate_is_quadratic_and_capped() {
        let mut a = adaptive(&FEE, true, 0, NOW);
        for (accumulator, rate) in [
            (0u32, 3_000u32),
            // 40,000 · (10,000 · 64)² / 10¹³ = 1,638.4.
            (10_000, 3_000 + 1_639),
            (20_000, 3_000 + 6_554),
            (30_000, 3_000 + 14_746),
            // Ten percent is the adaptive part's own ceiling, and the sum's.
            (78_125, 100_000),
            (78_000, 3_000 + 99_680),
            (100_000, 100_000),
            (1, 3_001),
        ] {
            a.fee.volatility_accumulator = accumulator;
            assert_eq!(a.rate(3_000), Some(rate.min(100_000)), "{accumulator}");
        }
        // Without a control factor the rate is the pool's.
        a.fee.adaptive_fee_control_factor = 0;
        assert_eq!(a.rate(3_000), Some(3_000));
        // A product past 32 bits is where the program overflows.
        a.fee.volatility_accumulator = u32::MAX / 64 + 1;
        assert_eq!(a.rate(3_000), None);
        a.fee.volatility_accumulator = u32::MAX / 64;
        assert_eq!(a.rate(3_000), Some(3_000));
        a.fee.adaptive_fee_control_factor = 1;
        assert_eq!(a.rate(u16::MAX), Some(100_000));
    }

    /// The accumulator is the reference and ten thousand a group from the
    /// reference's, either way, up to its maximum.
    #[test]
    fn the_accumulator_counts_the_groups_from_the_reference() {
        let fee = AdaptiveFee {
            volatility_reference: 2_500,
            tick_group_index_reference: 3,
            ..FEE
        };
        let mut a = adaptive(&fee, true, 3 * 64, NOW);
        for (group, accumulator) in [
            (3, 2_500u32),
            (2, 12_500),
            (4, 12_500),
            (-6, 92_500),
            (-7, 100_000),
            (13, 100_000),
            (i32::MIN, 100_000),
        ] {
            a.group = group;
            a.accumulate();
            assert_eq!(a.fee.volatility_accumulator, accumulator, "{group}");
        }
    }

    /// The clock moves the references when a swap starts: under the
    /// filter period since the last update or major swap nothing moves;
    /// from it, the reference is what the reduction leaves of the
    /// accumulator; from the decay period, and whenever the references
    /// are more than an hour old, nothing is left of it. A clock behind
    /// either timestamp is refused.
    #[test]
    fn the_references_follow_the_clock() {
        let fee = AdaptiveFee {
            volatility_reference: 7_000,
            tick_group_index_reference: -2,
            volatility_accumulator: 33_333,
            last_reference_update_timestamp: NOW,
            last_major_swap_timestamp: NOW - 50,
            ..FEE
        };
        // The pool's tick is in group 5.
        let at = |now: u64| {
            let a = Adaptive::new(&fee, true, 5 * 64 + 3, now)?;
            Ok::<_, Refusal>((
                a.fee.tick_group_index_reference,
                a.fee.volatility_reference,
                a.fee.last_reference_update_timestamp,
            ))
        };
        assert_eq!(at(NOW), Ok((-2, 7_000, NOW)));
        assert_eq!(at(NOW + 29), Ok((-2, 7_000, NOW)));
        // 33,333 · 5,000 / 10,000, rounded down.
        assert_eq!(at(NOW + 30), Ok((5, 16_666, NOW + 30)));
        assert_eq!(at(NOW + 599), Ok((5, 16_666, NOW + 599)));
        assert_eq!(at(NOW + 600), Ok((5, 0, NOW + 600)));
        assert_eq!(at(NOW + 1_000_000), Ok((5, 0, NOW + 1_000_000)));
        assert!(matches!(at(NOW - 1), Err(Refusal::Degenerate(_))));
        // The later of the two timestamps is the one the periods count
        // from: a major swap after the last update.
        let major = AdaptiveFee {
            last_reference_update_timestamp: NOW - 100,
            last_major_swap_timestamp: NOW,
            ..fee
        };
        let at = |now: u64| {
            let a = Adaptive::new(&major, true, 5 * 64, now)?;
            Ok::<_, Refusal>((a.fee.tick_group_index_reference, a.fee.volatility_reference))
        };
        assert_eq!(at(NOW + 29), Ok((-2, 7_000)));
        assert_eq!(at(NOW + 30), Ok((5, 16_666)));
        assert!(matches!(at(NOW - 1), Err(Refusal::Degenerate(_))));
        // References more than an hour old are set again, also inside the
        // filter period of a major swap: 3,600 seconds are not yet too old.
        let old = AdaptiveFee {
            last_reference_update_timestamp: NOW - 3_600,
            last_major_swap_timestamp: NOW,
            ..fee
        };
        let at = |now: u64| {
            let a = Adaptive::new(&old, true, 5 * 64, now).unwrap();
            (a.fee.tick_group_index_reference, a.fee.volatility_reference)
        };
        assert_eq!(at(NOW), (-2, 7_000));
        assert_eq!(at(NOW + 1), (5, 0));
        // A group is counted toward minus infinity.
        let low = Adaptive::new(&FEE, true, -1, NOW + 5_000).unwrap();
        assert_eq!((low.group, low.fee.tick_group_index_reference), (-1, -1));
        let low = Adaptive::new(&FEE, true, -64, NOW + 5_000).unwrap();
        assert_eq!(low.group, -1);
        let low = Adaptive::new(&FEE, true, -65, NOW + 5_000).unwrap();
        assert_eq!(low.group, -2);
        // Groups of no ticks, or an oracle whose reference is past its
        // maximum, are no state of the program.
        let none = AdaptiveFee {
            tick_group_size: 0,
            ..FEE
        };
        assert_eq!(
            Adaptive::new(&none, true, 0, NOW).err(),
            Some(ORACLE_NOT_A_STATE)
        );
        let past = AdaptiveFee {
            volatility_reference: 100_001,
            ..FEE
        };
        assert_eq!(
            Adaptive::new(&past, true, 0, NOW).err(),
            Some(ORACLE_NOT_A_STATE)
        );
    }

    /// The groups within which the accumulator moves with the walk: as
    /// many each side of the reference as take it to its maximum, rounded
    /// up, with the price of each outer edge where the scale has it.
    #[test]
    fn the_groups_walked_one_by_one_reach_the_accumulators_maximum() {
        // (100,000 − 0) / 10,000 = 10 groups each side of group 0.
        let a = adaptive(&FEE, true, 0, NOW);
        assert_eq!(a.core_low, Some((-10, price(-640))));
        assert_eq!(a.core_high, Some((10, price(704))));
        // A reference of 15,001 leaves 84,999: nine groups, rounded up.
        let fee = AdaptiveFee {
            volatility_reference: 15_001,
            tick_group_index_reference: 100,
            ..FEE
        };
        let a = adaptive(&fee, false, 6_400, NOW);
        assert_eq!(a.core_low, Some((91, price(91 * 64))));
        assert_eq!(a.core_high, Some((109, price(110 * 64))));
        let fee = AdaptiveFee {
            volatility_reference: 20_000,
            ..fee
        };
        let a = adaptive(&fee, false, 6_400, NOW);
        assert_eq!(a.core_low.unwrap().0, 92);
        assert_eq!(a.core_high.unwrap().0, 108);
        // At its maximum already: the reference's own group, and no other.
        let fee = AdaptiveFee {
            volatility_reference: 100_000,
            ..fee
        };
        let a = adaptive(&fee, false, 6_400, NOW);
        assert_eq!(a.core_low, Some((100, price(6_400))));
        assert_eq!(a.core_high, Some((100, price(6_464))));
        // An edge at the end of the scale or past it is no edge.
        let far = AdaptiveFee {
            max_volatility_accumulator: 70_000_000,
            ..FEE
        };
        let a = adaptive(&far, true, 0, NOW);
        assert_eq!((a.core_low, a.core_high), (None, None));
        let near = AdaptiveFee {
            tick_group_index_reference: 6_922,
            ..FEE
        };
        let a = adaptive(&near, true, 6_922 * 64, NOW);
        assert_eq!(a.core_low.unwrap().0, 6_912);
        assert_eq!(a.core_high, None);
    }

    /// Under an adaptive fee each group of ticks is a turn at its own
    /// rate: the first at the reference's, each one after it ten thousand
    /// further on the accumulator.
    #[test]
    fn a_group_of_ticks_is_a_turn_at_its_own_rate() {
        for a_to_b in [true, false] {
            let s = Start {
                adaptive: Some(FEE),
                ..start(32, L, a_to_b, true, 14_000_000_000)
            };
            // One range, ten groups wide either way.
            let end = if a_to_b { -576 } else { 640 };
            let walked = walk(&s, &[(end, None)]).unwrap();
            let (mut left, mut out, mut fee, mut from, mut turns) =
                (s.amount, 0u64, 0u64, price(32), 0u32);
            for group in 0.. {
                // The edge of the group the walk is in, in its direction.
                let edge = if a_to_b {
                    -64 * group
                } else {
                    64 * (group + 1)
                };
                let adaptive = (40_000u128 * (u128::from(10_000u32 * group as u32) * 64).pow(2))
                    .div_ceil(10_000_000_000_000) as u32;
                let rate = (3_000 + adaptive).min(100_000);
                let one = step(true, left, rate, L, from, price(edge), a_to_b);
                left -= one.amount_in + one.fee;
                out += one.amount_out;
                fee += one.fee;
                from = one.next_sqrt_price;
                turns += 1;
                if left == 0 {
                    break;
                }
                assert_eq!(from, price(edge));
            }
            assert!(turns >= 4, "{turns}");
            assert_eq!(
                walked,
                Walked {
                    amount: out,
                    fee,
                    turns
                },
                "{a_to_b}"
            );
            // More than the pool's rate alone would have charged.
            let flat = walk(
                &Start {
                    adaptive: None,
                    ..s
                },
                &[(end, None)],
            )
            .unwrap();
            assert!(walked.fee > flat.fee && walked.amount < flat.amount);
            assert_eq!(flat.turns, 1);
        }
    }

    /// Where the rate cannot change, the groups are not walked one by
    /// one: with no control factor, with no liquidity in range, and past
    /// the groups in which the accumulator moves, where the turn goes to
    /// its target at the highest rate.
    #[test]
    fn where_the_rate_cannot_change_the_groups_are_skipped() {
        // No control factor: one turn at the pool's rate, as without an
        // oracle.
        let none = AdaptiveFee {
            adaptive_fee_control_factor: 0,
            ..FEE
        };
        for a_to_b in [true, false] {
            let end = if a_to_b { -640 } else { 640 };
            let s = Start {
                adaptive: Some(none),
                ..start(32, L, a_to_b, true, 20_000_000_000)
            };
            let walked = walk(&s, &[(end, None)]).unwrap();
            let flat = walk(
                &Start {
                    adaptive: None,
                    ..s
                },
                &[(end, None)],
            )
            .unwrap();
            assert_eq!(walked, flat, "{a_to_b}");
            assert_eq!(walked.turns, 1);
        }
        // No liquidity in the first range: one turn to its tick, then the
        // groups of the next range one by one, the accumulator moved by
        // the groups the first turn skipped.
        for a_to_b in [true, false] {
            let sign = if a_to_b { -1 } else { 1 };
            let s = Start {
                adaptive: Some(FEE),
                ..start(32, 0, a_to_b, true, 5_000_000)
            };
            let tick = sign * 192;
            let walked = walk(
                &s,
                &[(tick, Some(sign as i128 * L as i128)), (sign * 6_400, None)],
            )
            .unwrap();
            // The tick is three groups from the reference's going down
            // (group −3 starts there) and two going up (group 2 ends
            // there): the next turn is in the group after.
            let groups = if a_to_b { 4 } else { 3 };
            let adaptive = (40_000u128 * (u128::from(10_000u32 * groups) * 64).pow(2))
                .div_ceil(10_000_000_000_000) as u32;
            let one = step(
                true,
                s.amount,
                3_000 + adaptive,
                L,
                price(tick),
                price(sign * 6_400),
                a_to_b,
            );
            assert_eq!(
                walked,
                Walked {
                    amount: one.amount_out,
                    fee: one.fee,
                    turns: 2
                },
                "{a_to_b}"
            );
        }
        // Past the groups the accumulator moves in: from group 20, ten
        // past the last, away from them, one turn at the highest rate.
        for a_to_b in [true, false] {
            let sign = if a_to_b { -1 } else { 1 };
            let from = sign * (20 * 64 + 32);
            let s = Start {
                adaptive: Some(FEE),
                ..start(from, L, a_to_b, true, 20_000_000_000)
            };
            let end = from + sign * 640;
            let walked = walk(&s, &[(end, None)]).unwrap();
            // 40,000 · (100,000 · 64)² / 10¹³ is past ten percent.
            let one = step(true, s.amount, 100_000, L, price(from), price(end), a_to_b);
            assert_eq!(
                walked,
                Walked {
                    amount: one.amount_out,
                    fee: one.fee,
                    turns: 1
                },
                "{a_to_b}"
            );
        }
    }

    /// A walk that comes back toward the groups the accumulator moves in
    /// goes to their edge in one turn at the highest rate, and from there
    /// one group at a time.
    #[test]
    fn a_walk_toward_the_reference_stops_at_the_edge_of_its_groups() {
        // The reference is group 0; the groups walked one by one are −10
        // to 10. The price is in group 20 (a_to_b comes down to 704) or
        // −21 (b_to_a comes up to −640).
        for a_to_b in [true, false] {
            let from = if a_to_b { 20 * 64 + 32 } else { -21 * 64 + 32 };
            let edge = if a_to_b { 704 } else { -640 };
            let end = if a_to_b { 640 } else { -576 };
            // Enough to reach the edge and to end inside the next group.
            let to_edge = step(
                true,
                u64::MAX / 2,
                100_000,
                L,
                price(from),
                price(edge),
                a_to_b,
            );
            let more = 10_000_000;
            let amount = to_edge.amount_in + to_edge.fee + more;
            let s = Start {
                adaptive: Some(FEE),
                ..start(from, L, a_to_b, true, amount)
            };
            let walked = walk(&s, &[(end, None)]).unwrap();
            // The group after the edge is the outermost of the eleven:
            // ten groups from the reference, the accumulator at 100,000.
            let last = step(true, more, 100_000, L, price(edge), price(end), a_to_b);
            assert_ne!(last.next_sqrt_price, price(end));
            assert_eq!(
                walked,
                Walked {
                    amount: to_edge.amount_out + last.amount_out,
                    fee: to_edge.fee + last.fee,
                    turns: 2
                },
                "{a_to_b}"
            );
            // One group further in, the rate is nine groups': a third turn.
            let through = step(
                true,
                u64::MAX / 2,
                100_000,
                L,
                price(edge),
                price(end),
                a_to_b,
            );
            let amount = to_edge.amount_in + to_edge.fee + through.amount_in + through.fee + more;
            let s = Start {
                adaptive: Some(FEE),
                ..start(from, L, a_to_b, true, amount)
            };
            let further = if a_to_b { 576 } else { -512 };
            let walked = walk(&s, &[(further, None)]).unwrap();
            // 40,000 · (90,000 · 64)² / 10¹³ = 132,710.4: still ten percent.
            let third = step(true, more, 100_000, L, price(end), price(further), a_to_b);
            assert_eq!(walked.turns, 3);
            assert_eq!(
                walked.amount,
                to_edge.amount_out + through.amount_out + third.amount_out
            );
        }
    }

    /// What arrives of an amount sent is the amount less the mint's fee,
    /// and what is sent for an amount to arrive is the amount and the fee
    /// of the least amount that leaves it, as the program takes them.
    #[test]
    fn a_mints_fee_is_taken_on_what_is_sent() {
        let fee = |bps: u16, maximum_fee: u64| TransferFee {
            epoch: 0,
            maximum_fee,
            transfer_fee_basis_points: bps,
        };
        assert_eq!(arrives(None, 1_000), Some(1_000));
        assert_eq!(sent_for(None, 1_000), Some(1_000));
        let three = fee(300, u64::MAX);
        // 3% of 1,000 is 30; of 1,001, 30.03, rounded up.
        assert_eq!(arrives(Some(&three), 1_000), Some(970));
        assert_eq!(arrives(Some(&three), 1_001), Some(970));
        assert_eq!(arrives(Some(&three), 1), Some(0));
        assert_eq!(arrives(Some(&three), 0), Some(0));
        // 970 / 0.97 = 1,000: the fee of 1,000 is 30.
        assert_eq!(sent_for(Some(&three), 970), Some(1_000));
        assert_eq!(sent_for(Some(&three), 971), Some(1_002));
        assert_eq!(sent_for(Some(&three), 1), Some(2));
        assert_eq!(sent_for(Some(&three), 0), Some(0));
        // Every amount sent for arrives whole.
        for amount in [
            1u64,
            2,
            32,
            33,
            34,
            969,
            970,
            971,
            123_456_789,
            u64::MAX / 2,
        ] {
            let sent = sent_for(Some(&three), amount).unwrap();
            assert_eq!(arrives(Some(&three), sent), Some(amount), "{amount}");
        }
        // Under its maximum the fee is the maximum.
        let capped = fee(300, 25);
        assert_eq!(arrives(Some(&capped), 1_000_000), Some(999_975));
        assert_eq!(sent_for(Some(&capped), 999_975), Some(1_000_000));
        assert_eq!(sent_for(Some(&capped), 100), Some(104));
        // A fee of the whole takes its maximum, and all of a smaller
        // amount; what is sent for an amount is the amount and the maximum.
        let whole = fee(10_000, 500);
        assert_eq!(arrives(Some(&whole), 499), Some(0));
        assert_eq!(arrives(Some(&whole), 2_000), Some(1_500));
        assert_eq!(sent_for(Some(&whole), 1_500), Some(2_000));
        // A schedule of no fee, and one whose maximum is nothing.
        assert_eq!(arrives(Some(&fee(0, 9)), 777), Some(777));
        assert_eq!(sent_for(Some(&fee(0, 9)), 777), Some(777));
        assert_eq!(sent_for(Some(&fee(300, 0)), 777), Some(777));
        // Past a u64 the program has no answer.
        assert_eq!(sent_for(Some(&three), u64::MAX), None);
        assert_eq!(sent_for(Some(&whole), u64::MAX - 499), None);
        assert_eq!(sent_for(Some(&whole), u64::MAX - 500), Some(u64::MAX));
    }

    /// The next atom to trade on `targets`, fed in the swap's order.
    fn next(start: &Start, targets: &[(i32, Option<i128>)]) -> Result<Option<Next>, Refusal> {
        let mut swap = Swap::spot(start)?;
        for (tick, net) in targets {
            if swap.done() {
                break;
            }
            swap.cross(*tick, *net)?;
        }
        Ok(swap.found())
    }

    /// **The next atom of a swap trades at the pool's price where the
    /// range it is in has liquidity, and in the next range that has some
    /// elsewhere**, at the pool's rate. Where no range of the walk has
    /// any, nowhere. The amount and the mode of the start are not read.
    #[test]
    fn the_next_atom_trades_where_the_walk_first_finds_liquidity() {
        for a_to_b in [true, false] {
            let sign = if a_to_b { -1 } else { 1 };
            let here = Next {
                sqrt_price: price(0),
                rate: 3_000,
            };
            for (amount, exact_in) in [(1u64, true), (u64::MAX, false), (0, true)] {
                let s = start(0, L, a_to_b, exact_in, amount);
                assert_eq!(
                    next(&s, &[(sign * 60, Some(5))]),
                    Ok(Some(here)),
                    "{a_to_b}"
                );
            }
            // No liquidity here: at the first tick that brings some, at
            // its price; two empty ranges are walked to get there.
            let dry = start(0, 0, a_to_b, true, 1);
            let brings = sign as i128 * L as i128;
            let ticks = [
                (sign * 60, Some(0)),
                (sign * 120, Some(brings)),
                (sign * 600, None),
            ];
            assert_eq!(
                next(&dry, &ticks),
                Ok(Some(Next {
                    sqrt_price: price(sign * 120),
                    rate: 3_000
                })),
                "{a_to_b}"
            );
            // The same swap, of an amount: its first atoms are paid there.
            let small = walk(
                &Start {
                    amount: 1_000_000,
                    ..dry
                },
                &ticks,
            )
            .unwrap();
            let there = start(sign * 120, L, a_to_b, true, 1_000_000);
            let alone = walk(&there, &[(sign * 600, None)]).unwrap();
            assert_eq!((small.amount, small.fee), (alone.amount, alone.fee));
            // No liquidity anywhere in the walk: nowhere.
            assert_eq!(
                next(&dry, &[(sign * 60, Some(0)), (sign * 600, None)]),
                Ok(None)
            );
            assert_eq!(next(&dry, &[]), Ok(None));
            // A price on the tick the walk is headed for: the range
            // after it, with the liquidity the tick leaves.
            let on = start(0, L, a_to_b, true, 1);
            let leaves = sign as i128 * (L as i128 - 7);
            assert_eq!(
                next(&on, &[(0, Some(-leaves)), (sign * 60, None)]),
                Ok(Some(here)),
                "{a_to_b}"
            );
            assert_eq!(
                next(
                    &on,
                    &[(0, Some(-(sign as i128 * L as i128))), (sign * 60, None)]
                ),
                Ok(None),
                "{a_to_b}: the tick takes all of it"
            );
        }
        // Where the program refuses at once there is no price.
        assert_eq!(next(&start(MIN_TICK, L, true, true, 1), &[]), Err(FAILS));
    }

    /// Under an adaptive fee the next atom is charged the rate of the
    /// turn that trades it: the group the pool is in, the references
    /// moved by the clock; and where the price is on the edge of a group
    /// going down, the group under it.
    #[test]
    fn the_next_atom_is_charged_the_rate_of_its_turn() {
        // Three groups from the reference, inside the filter period.
        let fee = AdaptiveFee {
            tick_group_index_reference: 3,
            ..FEE
        };
        for a_to_b in [true, false] {
            let end = if a_to_b { -640 } else { 640 };
            let s = Start {
                adaptive: Some(fee),
                ..start(32, L, a_to_b, true, 1)
            };
            // 40,000 · (30,000 · 64)² / 10¹³ = 14,745.6.
            assert_eq!(
                next(&s, &[(end, None)]),
                Ok(Some(Next {
                    sqrt_price: price(32),
                    rate: 3_000 + 14_746
                })),
                "{a_to_b}"
            );
            // Past the decay period the reference is the pool's group:
            // the pool's rate alone.
            let later = Start {
                now: NOW + 5_000,
                ..s
            };
            assert_eq!(
                next(&later, &[(end, None)]),
                Ok(Some(Next {
                    sqrt_price: price(32),
                    rate: 3_000
                })),
            );
            // The first atom of a swap is paid at that rate: a small one
            // pays the fee of its one turn.
            let small = walk(
                &Start {
                    amount: 1_000_000,
                    ..s
                },
                &[(end, None)],
            )
            .unwrap();
            assert_eq!(small.fee, 17_746, "{a_to_b}");
        }
        // On the edge of group 0 going down: the first turn trades
        // nothing, and the next is group −1's, four from the reference.
        let on_edge = Start {
            adaptive: Some(fee),
            ..start(0, L, true, true, 1)
        };
        assert_eq!(
            next(&on_edge, &[(-640, None)]),
            Ok(Some(Next {
                sqrt_price: price(0),
                rate: 3_000 + 26_215
            }))
        );
        // Going up from the same price the group is 0's own.
        let up = Start {
            a_to_b: false,
            ..on_edge
        };
        assert_eq!(
            next(&up, &[(640, None)]),
            Ok(Some(Next {
                sqrt_price: price(0),
                rate: 3_000 + 14_746
            }))
        );
    }

    /// **An amount at the price, the fee taken**: by hand at the prices
    /// one and four, each way and both ways round.
    #[test]
    fn an_amount_is_worth_the_price_less_the_fee() {
        let one = Next {
            sqrt_price: 1 << 64,
            rate: 3_000,
        };
        for a_to_b in [true, false] {
            // 997,000 of a million, exactly; and back.
            assert_eq!(one.at(1_000_000, a_to_b, true), Some(997_000));
            assert_eq!(one.at(997_000, a_to_b, false), Some(1_000_000));
            // Rounded up for an input: 1 · 0.997 is an atom.
            assert_eq!(one.at(1, a_to_b, true), Some(1));
            assert_eq!(one.at(3, a_to_b, true), Some(3));
            assert_eq!(one.at(1_001, a_to_b, true), Some(998));
            // Rounded down for an output: 1 / 0.997 is one atom and a hair.
            assert_eq!(one.at(1, a_to_b, false), Some(1));
            assert_eq!(one.at(996, a_to_b, false), Some(998));
            assert_eq!(one.at(0, a_to_b, true), Some(0));
        }
        // √P = 2: token A is worth four of token B.
        let four = Next {
            sqrt_price: 2 << 64,
            rate: 0,
        };
        assert_eq!(four.at(1_000, true, true), Some(4_000));
        assert_eq!(four.at(1_000, false, true), Some(250));
        assert_eq!(four.at(1_001, false, true), Some(251));
        assert_eq!(four.at(1_000, true, false), Some(250));
        assert_eq!(four.at(1_003, true, false), Some(250));
        assert_eq!(four.at(1_000, false, false), Some(4_000));
        let taxed = Next {
            rate: 100_000,
            ..four
        };
        assert_eq!(taxed.at(1_000, true, true), Some(3_600));
        assert_eq!(taxed.at(3_600, true, false), Some(1_000));
        // A rate of the whole, or past it, leaves no price.
        assert_eq!(
            Next {
                rate: 1_000_000,
                ..four
            }
            .at(1, true, true),
            None
        );
        assert_eq!(
            Next {
                rate: 1_000_001,
                ..four
            }
            .at(1, true, false),
            None
        );
        // Past a u64 the answer is the most one holds.
        let high = Next {
            sqrt_price: MAX_SQRT_PRICE,
            rate: 0,
        };
        assert_eq!(high.at(u64::MAX, true, true), Some(u64::MAX));
        assert_eq!(high.at(u64::MAX, false, false), Some(u64::MAX));
        assert_eq!(high.at(1, false, true), Some(1));
        assert_eq!(high.at(u64::MAX, true, false), Some(1));
        let low = Next {
            sqrt_price: MIN_SQRT_PRICE,
            rate: 0,
        };
        assert_eq!(low.at(u64::MAX, false, true), Some(u64::MAX));
        assert_eq!(low.at(1, true, true), Some(1));
        assert_eq!(low.at(u64::MAX, false, false), Some(1));
        assert_eq!(low.at(u64::MAX / 2, false, false), Some(0));
    }

    /// **The answer is the limit of a quote as its amount goes to
    /// nothing, and no quote beats it.** On a range of liquidity, each
    /// way: an exact-in quote never pays more than the answer for its
    /// amount, a pinned output never costs less than its answer, and as
    /// the amount shrinks what a quote loses to its own size shrinks with
    /// its square, down to the atoms a swap rounds.
    #[test]
    fn no_quote_beats_the_price_and_small_ones_reach_it() {
        for (tick, rate) in [
            (0, 3_000u16),
            (-26_000, 400),
            (80_000, 20_000),
            (300_000, 100),
        ] {
            for a_to_b in [true, false] {
                let end = if a_to_b { tick - 6_000 } else { tick + 6_000 };
                let s = Start {
                    fee_rate: rate,
                    ..start(tick, L, a_to_b, true, 1)
                };
                let found = next(&s, &[(end, None)]).unwrap().unwrap();
                let rounds = found.at(2, a_to_b, true).unwrap() + 3;
                let mut last_loss = u64::MAX;
                for amount in [
                    10_000_000_000u64,
                    1_000_000_000,
                    100_000_000,
                    10_000_000,
                    1_000_000,
                    1_000,
                    10,
                    1,
                ] {
                    let what = format!("tick {tick}, {a_to_b}, {amount}");
                    let at = found.at(amount, a_to_b, true).unwrap();
                    let Ok(quoted) = walk(&Start { amount, ..s }, &[(end, None)]) else {
                        continue;
                    };
                    assert!(quoted.amount <= at, "{what}: {} beats {at}", quoted.amount);
                    let loss = at - quoted.amount;
                    // Ten times smaller, a hundred times less lost: but
                    // for what a swap rounds, which is an atom of its
                    // input on the fee and one on the price, and three of
                    // its output.
                    assert!(
                        loss <= last_loss / 50 + rounds,
                        "{what}: lost {loss} after {last_loss}"
                    );
                    last_loss = loss;
                    // The output pinned at what the quote paid costs no
                    // less than the answer for it.
                    if quoted.amount > 0 {
                        let cost = walk(
                            &Start {
                                amount: quoted.amount,
                                exact_in: false,
                                ..s
                            },
                            &[(end, None)],
                        )
                        .unwrap()
                        .amount;
                        let at_out = found.at(quoted.amount, a_to_b, false).unwrap();
                        assert!(cost >= at_out, "{what}: {cost} under {at_out}");
                    }
                }
                assert!(last_loss <= rounds, "tick {tick}, {a_to_b}: {last_loss}");
                // One rate, rounded once: twice the amount is twice the
                // answer, an atom of rounding apart.
                for amount in [1u64, 7, 999, 1_000_000, 123_456_789_012] {
                    for exact_in in [true, false] {
                        let once = found.at(amount, a_to_b, exact_in).unwrap();
                        let twice = found.at(2 * amount, a_to_b, exact_in).unwrap();
                        // Until it is the most a u64 holds.
                        if twice != u64::MAX {
                            assert!(twice.abs_diff(2 * once) <= 1, "{amount} {exact_in}");
                        }
                    }
                }
            }
        }
    }

    /// **Across mints that withhold on a transfer the answer takes each
    /// fee exactly at the amount it moves**: what arrives of the input is
    /// priced, and what the output's mint leaves is the answer; for an
    /// output, the least the pool sends that leaves it, and the least
    /// sent in that leaves the pool its cost.
    #[test]
    fn the_price_across_mints_that_withhold_takes_each_fee_at_its_amount() {
        let fee = |bps: u16, maximum_fee: u64| TransferFee {
            epoch: 0,
            maximum_fee,
            transfer_fee_basis_points: bps,
        };
        let one = Next {
            sqrt_price: 1 << 64,
            rate: 0,
        };
        let (three, five) = (fee(300, u64::MAX), fee(500, u64::MAX));
        // No mint withholds: the price itself.
        assert_eq!(
            one.at_net(1_000, true, true, None, None),
            one.at(1_000, true, true)
        );
        // 3% of 1,000 in: 970 priced; 5% of 970 out: 48.5 up, 921 left.
        assert_eq!(one.at_net(1_000, true, true, Some(&three), None), Some(970));
        assert_eq!(one.at_net(1_000, true, true, None, Some(&five)), Some(950));
        assert_eq!(
            one.at_net(1_000, true, true, Some(&three), Some(&five)),
            Some(921)
        );
        // For 921 out: 970 sent by the pool, 1,000 sent in.
        assert_eq!(
            one.at_net(921, true, false, Some(&three), Some(&five)),
            Some(1_000)
        );
        assert_eq!(one.at_net(950, true, false, None, Some(&five)), Some(1_000));
        assert_eq!(
            one.at_net(970, true, false, Some(&three), None),
            Some(1_000)
        );
        // An amount of which nothing arrives is worth nothing.
        assert_eq!(one.at_net(1, true, true, Some(&three), None), Some(0));
        // A fee with a maximum falls with size: taken at the amount.
        let capped = fee(300, 25);
        assert_eq!(
            one.at_net(1_000_000, false, true, Some(&capped), None),
            Some(999_975)
        );
        assert_eq!(one.at_net(100, false, true, Some(&capped), None), Some(97));
        // Past what a u64 holds the worth is the most one holds, whatever
        // the output's mint would withhold of it.
        assert_eq!(
            one.at_net(u64::MAX, true, true, None, Some(&three)),
            Some(u64::MAX)
        );
        // Past what a u64 holds the cost is the most one holds, as an
        // answer is: the amount is not why there is none. The pool sends
        // more than a u64 for the whole of one left, and the cost of a sale
        // of more than one is past a u64 too.
        assert_eq!(three.pre_fee_amount(u64::MAX), None);
        assert_eq!(
            one.at_net(u64::MAX, true, false, None, Some(&three)),
            Some(u64::MAX)
        );
        assert_eq!(
            one.at_net(u64::MAX - 1, true, false, Some(&three), None),
            Some(u64::MAX)
        );
        // The rate is asked all the same: at a rate of the whole nothing
        // trades, whatever the amount.
        let whole = Next {
            rate: FEE_DEN as u32,
            ..one
        };
        assert_eq!(
            whole.at_net(u64::MAX, true, false, None, Some(&three)),
            None
        );
        assert_eq!(whole.at_net(1_000, true, false, None, None), None);
    }
}
