//! **Where the next atom of a swap trades, and at what price**: the swap
//! loop, walked by a swap of no size.
//!
//! A pool's account stores a price, and no liquidity need sit there: a
//! range can be empty, the price can rest on a tick. The price a swap is
//! measured against is the one its first atom is paid at, which is where
//! the program's loop first trades anything:
//!
//! - **in a range with liquidity**, at the pool's `√P` there: token 0 is
//!   worth `√P² / 2¹²⁸` of token 1;
//! - **on a tick's limit orders**, which the loop fills before it crosses
//!   the tick's liquidity, at the tick's price as the program rounds it
//!   for a fill;
//! - after the turns that trade nothing: an empty range to its end, a
//!   price already on the tick it is headed for, the edge of a group of
//!   ticks under the dynamic fee.
//!
//! The fee is that turn's: the config's rate, and with the dynamic fee the
//! rate the program charges the turn, the references moved by the clock
//! as a swap moves them. A turn that trades in a range is charged the
//! rate of the group of ticks it is in, the accumulator moved by the
//! groups walked to get there. Orders reached by a jump across an empty
//! range are charged the rate of the group the jump starts in: the
//! program moves the accumulator to the landing group after it has
//! filled them. Of the amount, `(10⁶ − rate) / 10⁶` is priced, whichever
//! side the pool takes its fee from.
//!
//! [`Spot`] is the loop of [`Swap`] with every amount left out, and the
//! same function: [`Swap::cross`] and [`Spot::cross`] are the two ways one
//! loop is compiled, so that what moves the price, the liquidity, the
//! tick and the dynamic fee on a turn that trades nothing is written
//! once. The walk stops at the first turn that would trade.

use dad_num::rate::{a_for_b_at_sqrt_price, at_ratio, b_for_a_at_sqrt_price};

use super::{sqrt_of, Refusal, Start, Swap, Tick, FAILS, FEE_DEN, Q64};

/// Where the next atom of a swap trades, and the fee rate of that turn, in
/// millionths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// In a range with liquidity, at this `√P` in Q64.64.
    Range { sqrt_price: u128, rate: u32 },
    /// On the limit orders of a tick, at the tick's price of token 0 in
    /// token 1, in Q64.64, as the program rounds it for that direction.
    Orders { price: u128, rate: u32 },
}

impl Next {
    /// **`amount` at this price, the turn's fee taken**: with `exact_in`
    /// what `amount` of the input is worth, rounded up; otherwise what
    /// `amount` of the output costs, rounded down. One division of the
    /// whole products, [`u64::MAX`] past a u64. `None` for a price of
    /// nothing or a rate of the whole.
    pub fn at(&self, amount: u64, zero_for_one: bool, exact_in: bool) -> Option<u64> {
        let rate = match self {
            Next::Range { rate, .. } | Next::Orders { rate, .. } => u128::from(*rate),
        };
        // Under 2²⁰ each: a u64, and with an amount a u128.
        let whole = FEE_DEN as u64;
        let kept = u64::try_from(FEE_DEN.checked_sub(rate).filter(|kept| *kept > 0)?).ok()?;
        // What multiplies the amount, over what divides it.
        let (n, d) = if exact_in {
            (kept, whole)
        } else {
            (whole, kept)
        };
        // The input is token 0 and the amount is of the input, or the
        // input is token 1 and the amount is of the output: token 0 is
        // what is asked the worth of.
        let of_token_0 = zero_for_one == exact_in;
        match *self {
            Next::Range { sqrt_price, .. } if of_token_0 => {
                b_for_a_at_sqrt_price(amount, sqrt_price, n, d, exact_in)
            }
            Next::Range { sqrt_price, .. } => {
                a_for_b_at_sqrt_price(amount, sqrt_price, n, d, exact_in)
            }
            Next::Orders { price, .. } => {
                let amount = u128::from(amount) * u128::from(n);
                if of_token_0 {
                    at_ratio(amount, price, Q64, u128::from(d), exact_in)
                } else {
                    at_ratio(amount, Q64, price, u128::from(d), exact_in)
                }
            }
        }
    }
}

/// **The swap loop walked by a swap of no size**, fed one initialized tick
/// at a time in the swap's order, as [`Swap`] is.
#[derive(Debug, Clone)]
pub struct Spot {
    /// The loop's own state, of which the amounts are never read.
    swap: Swap,
}

impl Spot {
    /// The walk of a swap that gives token 0 (`start.zero_for_one`) or
    /// token 1 from the pool's numbers in `start`; its amount and its mode
    /// are not read. `None` where [`Swap::new`] is: the price is at the
    /// limit already, or the start is one no pool of the program has.
    pub fn new(start: &Start) -> Option<Spot> {
        Swap::new(start).map(|swap| Spot { swap })
    }

    /// The loop's end with nothing found: the price is at the limit.
    pub fn done(&self) -> bool {
        self.swap.sqrt_price == self.swap.limit
    }

    /// **Up to the next initialized tick, and across it, unless an atom
    /// trades on the way**: `Some` is where, and the walk ends there.
    /// `None` is a tick crossed with nothing traded: the price, the
    /// liquidity, the tick and the dynamic fee are where [`Swap::cross`]
    /// leaves them, and the walk goes on to the next tick. An error is
    /// where the program fails.
    pub fn cross(&mut self, t: &Tick) -> Result<Option<Next>, Refusal> {
        let sqrt_next = sqrt_of(t).ok_or(FAILS)?;
        self.swap.cross_with::<true>(t, sqrt_next)
    }

    /// [`Spot::cross`] with the tick's price already worked out:
    /// `sqrt_next` is [`sqrt_of`] the tick.
    pub(crate) fn cross_at(&mut self, t: &Tick, sqrt_next: u128) -> Result<Option<Next>, Refusal> {
        self.swap.cross_with::<true>(t, sqrt_next)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        price_from_sqrt, sqrt_price_at_tick, Walked, FAILS, MAX_SQRT_PRICE, MAX_TICK,
        MIN_SQRT_PRICE, MIN_TICK,
    };
    use super::*;
    use crate::accounts::DynamicFee;

    const L: i128 = 1_000_000_000_000;

    /// A pool at `tick`, at the price of that tick, with `liquidity` in
    /// range, a spacing of 10 and a config rate of 2,500 millionths.
    fn start(tick: i32, liquidity: u128, zero_for_one: bool) -> Start {
        Start {
            tick_spacing: 10,
            liquidity,
            sqrt_price: sqrt_price_at_tick(tick).unwrap(),
            tick_current: tick,
            dynamic_fee: None,
            trade_fee_rate: 2_500,
            zero_for_one,
            fee_on_input: true,
            exact_in: true,
            amount: 1,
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

    /// Where the next atom trades on `ticks`, fed in the swap's order.
    fn next(start: &Start, ticks: &[Tick]) -> Result<Option<Next>, Refusal> {
        let Some(mut spot) = Spot::new(start) else {
            return Ok(None);
        };
        for t in ticks {
            if spot.done() {
                break;
            }
            if let Some(found) = spot.cross(t)? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    /// What the program's loop makes of `amount` on the same pool.
    fn swapped(
        start: &Start,
        amount: u64,
        exact_in: bool,
        ticks: &[Tick],
    ) -> Result<Walked, Refusal> {
        let mut swap = Swap::new(&Start {
            amount,
            exact_in,
            ..*start
        })
        .ok_or(Refusal::NoDepth)?;
        for t in ticks {
            if swap.done() {
                break;
            }
            swap.cross(t)?;
        }
        swap.finish()
    }

    /// **With liquidity at the pool's price, the next atom trades there**:
    /// at tick 0 token 0 and token 1 are worth each other, less the
    /// config's 0.25 %, each way and both ways round.
    #[test]
    fn with_liquidity_at_the_price_the_next_atom_trades_there() {
        let below = [tick(-300, L, L as u128, 0)];
        let above = [tick(300, -L, L as u128, 0)];
        for (zero_for_one, ticks) in [(true, &below), (false, &above)] {
            let pool = start(0, 3 * L as u128, zero_for_one);
            let found = next(&pool, ticks).unwrap().unwrap();
            assert_eq!(
                found,
                Next::Range {
                    sqrt_price: Q64,
                    rate: 2_500
                }
            );
            assert_eq!(found.at(1_000_000, zero_for_one, true), Some(997_500));
            assert_eq!(found.at(997_500, zero_for_one, false), Some(1_000_000));
            assert_eq!(found.at(1_000_001, zero_for_one, true), Some(997_501));
            assert_eq!(found.at(997_499, zero_for_one, false), Some(999_998));
            // The swap of the same million pays less: it moved the price.
            let paid = swapped(&pool, 1_000_000, true, ticks).unwrap().amount;
            assert!(paid < 997_500 && paid > 997_490, "{paid}");
        }
        // Away from tick 0 the price is the square of the pool's root:
        // 1.0001¹⁰⁰⁰ of token 1 for token 0 at tick 1,000.
        let pool = start(1_000, 3 * L as u128, true);
        let found = next(&pool, &below).unwrap().unwrap();
        let worth = found.at(1_000_000_000, true, true).unwrap();
        assert_eq!(worth, 1_102_402_480);
        let back = Next::Range {
            sqrt_price: pool.sqrt_price,
            rate: 2_500,
        }
        .at(1_000_000_000, false, true)
        .unwrap();
        assert_eq!(back, 902_579_838);
        // The two ways differ by the fee twice over, and by nothing else.
        assert!(
            (u128::from(worth) * u128::from(back)).abs_diff(995_006_250 * 1_000_000_000)
                < 2_000_000_000
        );
    }

    /// **With no liquidity at the pool's price, the next atom trades in
    /// the next range that has some**, at that range's edge: not at the
    /// price the account stores, 305 ticks away. The swap of a small
    /// amount is paid there by the program's loop.
    #[test]
    fn with_no_liquidity_at_the_price_it_is_the_next_range_that_has_some() {
        // A position from 300 to 700, and nothing around it. The price is
        // at 1,005, above it.
        let down = [tick(700, -L, L as u128, 0), tick(300, L, L as u128, 0)];
        let pool = start(1_005, 0, true);
        let found = next(&pool, &down).unwrap().unwrap();
        let edge = sqrt_price_at_tick(700).unwrap();
        assert_eq!(
            found,
            Next::Range {
                sqrt_price: edge,
                rate: 2_500
            }
        );
        let stored = Next::Range {
            sqrt_price: pool.sqrt_price,
            rate: 2_500,
        };
        let worth = found.at(1_000_000, true, true).unwrap();
        assert_eq!(worth, 1_069_824);
        assert_eq!(stored.at(1_000_000, true, true), Some(1_102_954));
        let paid = swapped(&pool, 1_000_000, true, &down).unwrap().amount;
        assert!(paid <= worth && worth - paid < 5, "{paid} {worth}");
        // The same from below: the price at −5, the position's lower edge
        // at 300.
        let up = [tick(300, L, L as u128, 0), tick(700, -L, L as u128, 0)];
        let pool = start(-5, 0, false);
        let found = next(&pool, &up).unwrap().unwrap();
        assert_eq!(
            found,
            Next::Range {
                sqrt_price: sqrt_price_at_tick(300).unwrap(),
                rate: 2_500
            }
        );
        let worth = found.at(1_000_000, false, true).unwrap();
        let paid = swapped(&pool, 1_000_000, true, &up).unwrap().amount;
        assert!(paid <= worth && worth - paid < 5, "{paid} {worth}");
        // Two empty ranges in a row: the walk goes on to the third.
        let far = [
            tick(900, 0, 0, 0),
            tick(700, -L, L as u128, 0),
            tick(300, L, L as u128, 0),
        ];
        assert_eq!(
            next(&start(1_005, 0, true), &far[1..]),
            next(&start(1_005, 0, true), &down)
        );
        // No range with liquidity and no orders in the ticks given: no
        // atom trades, and no swap is priced.
        for ticks in [&[][..], &[tick(700, 0, 0, 0)][..]] {
            assert_eq!(next(&start(1_005, 0, true), ticks), Ok(None));
        }
        assert_eq!(next(&start(1_005, 0, true), &down[..0]), Ok(None));
        assert!(swapped(&start(1_005, 0, true), 1_000_000, true, &[]).is_err());
        // A position that ends where the walk meets it leaves nothing.
        let ends = [tick(700, L, L as u128, 0)];
        assert_eq!(next(&start(700, L as u128, true), &ends), Ok(None));
        let _ = far;
    }

    /// **A price that rests on a tick trades after the tick is crossed**:
    /// going down from exactly tick 700 the liquidity there is crossed
    /// first, and the next atom trades in what is left, at the same
    /// price, or further down where nothing is left.
    #[test]
    fn a_price_on_a_tick_trades_after_the_tick_is_crossed() {
        let on_it = sqrt_price_at_tick(700).unwrap();
        // Two positions end at 700 going down, of three in range: one is
        // left, at the tick's own price.
        let ticks = [
            tick(700, 2 * L, 2 * L as u128, 0),
            tick(300, L, L as u128, 0),
        ];
        let pool = start(700, 3 * L as u128, true);
        assert_eq!(
            next(&pool, &ticks),
            Ok(Some(Next::Range {
                sqrt_price: on_it,
                rate: 2_500
            }))
        );
        // All three end there, and a position from 100 to 300 is the next
        // one down: the next atom trades at 300.
        let ticks = [
            tick(700, 3 * L, 3 * L as u128, 0),
            tick(300, -L, L as u128, 0),
            tick(100, L, L as u128, 0),
        ];
        let found = next(&pool, &ticks).unwrap().unwrap();
        assert_eq!(
            found,
            Next::Range {
                sqrt_price: sqrt_price_at_tick(300).unwrap(),
                rate: 2_500
            }
        );
        let worth = found.at(1_000_000, true, true).unwrap();
        let paid = swapped(&pool, 1_000_000, true, &ticks).unwrap().amount;
        assert!(paid <= worth && worth - paid < 5, "{paid} {worth}");
        // Going up, a price on tick 700 is in the range above it already:
        // the tick is not ahead.
        let up = [tick(900, -L, L as u128, 0)];
        assert_eq!(
            next(&start(700, L as u128, false), &up),
            Ok(Some(Next::Range {
                sqrt_price: on_it,
                rate: 2_500
            }))
        );
    }

    /// **A tick's limit orders are where the next atom trades when the
    /// walk reaches them first**: at the tick's price as the program
    /// rounds it for a fill, down for a swap that gives token 0 and up for
    /// one that gives token 1, before the tick's liquidity is crossed.
    /// With liquidity on the way, the range trades first.
    #[test]
    fn a_ticks_orders_are_the_next_atom_where_the_walk_reaches_them_first() {
        let at_700 = sqrt_price_at_tick(700).unwrap();
        let (down_price, up_price) = (
            price_from_sqrt(at_700, false).unwrap(),
            price_from_sqrt(at_700, true).unwrap(),
        );
        assert_eq!(up_price, down_price + 1);
        // Orders alone at 700, nothing in range above them.
        let orders = [tick(700, 0, 0, 50_000_000)];
        let pool = start(1_005, 0, true);
        let found = next(&pool, &orders).unwrap().unwrap();
        assert_eq!(
            found,
            Next::Orders {
                price: down_price,
                rate: 2_500
            }
        );
        let worth = found.at(1_000_000, true, true).unwrap();
        assert_eq!(worth, 1_069_824);
        let paid = swapped(&pool, 1_000_000, true, &orders).unwrap().amount;
        assert!(paid <= worth && worth - paid <= 3, "{paid} {worth}");
        assert_eq!(found.at(worth, true, false), Some(1_000_000));
        // From below, at the price rounded up.
        let pool = start(-5, 0, false);
        let found = next(&pool, &orders).unwrap().unwrap();
        assert_eq!(
            found,
            Next::Orders {
                price: up_price,
                rate: 2_500
            }
        );
        let worth = found.at(1_000_000, false, true).unwrap();
        assert_eq!(worth, 930_067);
        let paid = swapped(&pool, 1_000_000, true, &orders).unwrap().amount;
        assert!(paid <= worth && worth - paid <= 3, "{paid} {worth}");
        // Orders on a tick that also ends a position: the orders first,
        // whatever the liquidity.
        let both = [tick(700, -L, L as u128, 50_000_000)];
        assert_eq!(
            next(&start(1_005, 0, true), &both),
            Ok(Some(Next::Orders {
                price: down_price,
                rate: 2_500
            }))
        );
        // The price resting on that tick, going down: its orders.
        assert_eq!(
            next(&start(700, 3 * L as u128, true), &both),
            Ok(Some(Next::Orders {
                price: down_price,
                rate: 2_500
            }))
        );
        // Liquidity in range above the tick: the range trades first.
        assert_eq!(
            next(&start(1_005, L as u128, true), &both),
            Ok(Some(Next::Range {
                sqrt_price: sqrt_price_at_tick(1_005).unwrap(),
                rate: 2_500
            }))
        );
        // Orders that do not fit a u64 are where the program fails.
        let unreadable = Tick {
            unfilled_orders: None,
            ..both[0]
        };
        assert_eq!(next(&start(1_005, 0, true), &[unreadable]), Err(FAILS));
    }

    const fn dynamic(index_reference: i32, reference: u32, accumulator: u32) -> DynamicFee {
        DynamicFee {
            filter_period: 60,
            decay_period: 600,
            reduction_factor: 5_000,
            dynamic_fee_control: 15_000,
            max_volatility_accumulator: 150_000,
            tick_spacing_index_reference: index_reference,
            volatility_reference: reference,
            volatility_accumulator: accumulator,
            last_update_timestamp: 1_000,
        }
    }

    /// The dynamic part of the rate at an accumulator, on a spacing of 60:
    /// `⌈15,000 · (accumulator · 60)² / 10¹³⌉`.
    fn dynamic_rate(accumulator: u64) -> u32 {
        let crossed = u128::from(accumulator * 60);
        (15_000 * crossed * crossed).div_ceil(10_000_000_000_000) as u32
    }

    /// **The fee in the rate is the first turn's**: the config's rate and
    /// the dynamic one of the group the price is in, with the references
    /// moved by the clock as a swap moves them when it starts. The fee the
    /// program's loop charges a small swap is that rate of it.
    #[test]
    fn the_dynamic_fee_in_the_rate_is_the_first_turns() {
        // The price in group 105 (ticks 6,300 to 6,359), the reference
        // five groups under it.
        let far = [tick(0, L, L as u128, 0)];
        for (elapsed, accumulator) in [
            // Within the filter period the references stay: 20,000 and
            // five groups.
            (0u64, 20_000 + 50_000),
            (59, 20_000 + 50_000),
            // From it the index reference is the group the swap starts
            // in, and the volatility reference half the accumulator.
            (60, 20_000),
            (599, 20_000),
            // Past the decay period nothing is left.
            (600, 0),
            (1_000_000, 0),
        ] {
            let pool = Start {
                tick_spacing: 60,
                dynamic_fee: Some(dynamic(100, 20_000, 40_000)),
                now: 1_000 + elapsed,
                ..start(6_330, 3 * L as u128, true)
            };
            let rate = 2_500 + dynamic_rate(accumulator);
            assert_eq!(
                next(&pool, &far),
                Ok(Some(Next::Range {
                    sqrt_price: pool.sqrt_price,
                    rate
                })),
                "+{elapsed}"
            );
            // The loop charges a swap that ends in its first turn that
            // rate of its input, rounded on the atoms.
            let amount = 1_000_000_000u64;
            let walked = swapped(&pool, amount, true, &far).unwrap();
            assert_eq!(walked.turns, 1, "+{elapsed}");
            let fee = u64::try_from(u128::from(amount) * u128::from(rate) / 1_000_000).unwrap();
            assert!(
                walked.fee.abs_diff(fee) <= 1,
                "+{elapsed}: {} {fee}",
                walked.fee
            );
        }
        // Both rates together stop at ten percent.
        let hot = Start {
            tick_spacing: 60,
            dynamic_fee: Some(dynamic(100, 140_000, 150_000)),
            now: 1_000,
            ..start(6_330, 3 * L as u128, true)
        };
        assert_eq!(
            next(&hot, &far),
            Ok(Some(Next::Range {
                sqrt_price: hot.sqrt_price,
                rate: 100_000
            }))
        );
        // A price that rests on the edge of its group trades in the next
        // one, at that group's rate: going down from tick 6,300 exactly,
        // the first turn has nowhere to go and the second is in group 104.
        let on_edge = Start {
            tick_spacing: 60,
            dynamic_fee: Some(dynamic(100, 20_000, 40_000)),
            now: 1_000,
            ..start(6_300, 3 * L as u128, true)
        };
        let found = next(&on_edge, &far).unwrap().unwrap();
        assert_eq!(
            found,
            Next::Range {
                sqrt_price: on_edge.sqrt_price,
                rate: 2_500 + dynamic_rate(20_000 + 40_000)
            }
        );
        let amount = 1_000_000_000u64;
        let walked = swapped(&on_edge, amount, true, &far).unwrap();
        assert_eq!(walked.turns, 2);
        let fee = u128::from(amount) * u128::from(2_500 + dynamic_rate(60_000)) / 1_000_000;
        assert!(u128::from(walked.fee).abs_diff(fee) <= 1);
    }

    /// **An empty range is jumped whole under the dynamic fee, and the
    /// rate is the one the jump leaves**: the accumulator counts the
    /// groups jumped, as the program's loop does, and the first atom
    /// trades at the rate of the group it lands in.
    #[test]
    fn an_empty_range_under_the_dynamic_fee_is_jumped_to_the_rate_it_leaves() {
        // The price in group 105 with nothing in range, a position whose
        // upper edge is tick 6,000, the start of group 100, deep enough
        // that a billion atoms do not move it.
        const DEEP: i128 = 1_000_000_000_000_000_000;
        let down = [
            tick(6_000, -DEEP, DEEP as u128, 0),
            tick(0, DEEP, DEEP as u128, 0),
        ];
        let pool = Start {
            tick_spacing: 60,
            dynamic_fee: Some(dynamic(105, 0, 0)),
            now: 1_000,
            ..start(6_330, 0, true)
        };
        let found = next(&pool, &down).unwrap().unwrap();
        let Next::Range { sqrt_price, rate } = found else {
            panic!("{found:?}");
        };
        assert_eq!(sqrt_price, sqrt_price_at_tick(6_000).unwrap());
        // The loop's own fee on a swap that ends in the turn after the
        // jump says which rate it charged.
        let amount = 1_000_000_000u64;
        let walked = swapped(&pool, amount, true, &down).unwrap();
        assert_eq!(walked.turns, 2);
        let fee = u128::from(amount) * u128::from(rate) / 1_000_000;
        assert!(
            u128::from(walked.fee).abs_diff(fee) <= 1,
            "{} {fee}",
            walked.fee
        );
        // Six groups from the reference: the jump to group 100, and the
        // step into group 99, where the atom trades.
        assert_eq!(rate, 2_500 + dynamic_rate(60_000));
        let paid = walked.amount;
        let worth = found.at(amount, true, true).unwrap();
        assert!(
            paid <= worth && worth - paid < worth / 100_000,
            "{paid} {worth}"
        );
    }

    /// **A fee that falls along the walk lets a larger swap beat the
    /// rate.** The dynamic fee counts the groups between the price and its
    /// reference: a swap that walks toward the reference is charged less
    /// at every group, and where the fee falls faster than the price, it
    /// pays more for its amount than the first turn's rate says. Here the
    /// price is ten groups of 60 ticks above the reference at a high
    /// accumulator: the first turn is charged 8.0 %, the next 6.8 %, and
    /// the price falls 0.6 % a group. A swap that ends in its first turn
    /// stays under the rate; one that walks five groups is over it.
    #[test]
    fn a_fee_that_falls_along_the_walk_lets_a_larger_swap_beat_the_rate() {
        let far = [tick(0, L, L as u128, 0)];
        let pool = Start {
            tick_spacing: 60,
            liquidity: 3_000_000_000_000_000,
            dynamic_fee: Some(dynamic(100, 20_000, 120_000)),
            now: 1_000,
            ..start(6_630, 0, true)
        };
        let found = next(&pool, &far).unwrap().unwrap();
        assert_eq!(
            found,
            Next::Range {
                sqrt_price: pool.sqrt_price,
                rate: 2_500 + dynamic_rate(120_000)
            }
        );
        assert_eq!(dynamic_rate(120_000), 77_760);
        assert_eq!(dynamic_rate(110_000), 65_340);
        let small = 1_000_000_000u64;
        let walked = swapped(&pool, small, true, &far).unwrap();
        assert_eq!(walked.turns, 1);
        assert!(walked.amount <= found.at(small, true, true).unwrap());
        let large = 30_000_000_000_000u64;
        let walked = swapped(&pool, large, true, &far).unwrap();
        let worth = found.at(large, true, true).unwrap();
        assert!(walked.turns >= 5, "{}", walked.turns);
        assert!(walked.amount > worth, "{} {worth}", walked.amount);
        assert_eq!(
            (walked.turns, walked.amount, worth),
            (5, 54_253_678_272_180, 53_543_798_166_132)
        );
        // Walking away from the reference the fee rises with the walk: no
        // swap beats the rate that way.
        let up = [tick(20_000, -L, L as u128, 0)];
        let pool = Start {
            zero_for_one: false,
            ..pool
        };
        let found = next(&pool, &up).unwrap().unwrap();
        for amount in [small, large, 100 * large] {
            let walked = swapped(&pool, amount, true, &up).unwrap();
            assert!(walked.amount <= found.at(amount, false, true).unwrap());
        }
    }

    /// **A tick fed twice is out of order, for the walk and for a swap**:
    /// a crossing leaves the loop past the tick, down as up, and the same
    /// tick again is not ahead of it. Its liquidity is crossed once.
    #[test]
    fn a_tick_fed_twice_is_out_of_order() {
        // An empty range to a tick that opens a position, each way.
        for (zero_for_one, t) in [
            (true, tick(700, -L, L as u128, 0)),
            (false, tick(1_300, L, L as u128, 0)),
        ] {
            let pool = start(1_005, 0, zero_for_one);
            let mut spot = Spot::new(&pool).unwrap();
            assert_eq!(spot.cross(&t), Ok(None));
            assert_eq!(spot.cross(&t), Err(FAILS));
            let mut swap = Swap::new(&Start {
                amount: 1_000_000,
                ..pool
            })
            .unwrap();
            assert_eq!(swap.cross(&t), Ok(()));
            assert_eq!(swap.cross(&t), Err(FAILS));
        }
    }

    /// Whether the program's loop fails at the first tick of `ticks` for
    /// a swap of `amount` in.
    fn fails_at_once(start: &Start, amount: u64, ticks: &[Tick]) -> bool {
        let mut swap = Swap::new(&Start {
            amount,
            exact_in: true,
            ..*start
        })
        .unwrap();
        swap.cross(&ticks[0]) == Err(FAILS)
    }

    /// **A turn at a rate of the whole fails the walk as it fails every
    /// swap**: in a range, and on the orders of the tick the price rests
    /// on, at the whole and past it. A millionth under the whole the next
    /// atom trades, at that rate.
    #[test]
    fn a_rate_of_the_whole_fails_the_walk_as_it_fails_a_swap() {
        let below = [tick(-300, L, L as u128, 0)];
        let orders = [tick(700, 0, 0, 50_000_000)];
        let charged = |rate: u32| {
            let at = |pool: Start| Start {
                trade_fee_rate: rate,
                ..pool
            };
            (at(start(0, 3 * L as u128, true)), at(start(700, 0, true)))
        };
        for rate in [1_000_000, 1_000_001, u32::MAX] {
            let (in_range, on_orders) = charged(rate);
            assert_eq!(next(&in_range, &below), Err(FAILS));
            assert_eq!(next(&on_orders, &orders), Err(FAILS));
            for amount in [1, 1_000, 1_000_000_000, u64::MAX] {
                assert!(fails_at_once(&in_range, amount, &below), "{rate} {amount}");
                assert!(
                    fails_at_once(&on_orders, amount, &orders),
                    "{rate} {amount}"
                );
            }
        }
        let (in_range, on_orders) = charged(999_999);
        assert_eq!(
            next(&in_range, &below),
            Ok(Some(Next::Range {
                sqrt_price: Q64,
                rate: 999_999
            }))
        );
        assert_eq!(
            next(&on_orders, &orders),
            Ok(Some(Next::Orders {
                price: price_from_sqrt(sqrt_price_at_tick(700).unwrap(), false).unwrap(),
                rate: 999_999
            }))
        );
    }

    /// **A price off the scale fails the walk as it fails a swap short of
    /// its target**: an account can say a price at the end of the scale
    /// or past it, where the program leaves no pool, and the program moves
    /// no price from there. An atom inside the scale the next atom trades
    /// at the price the account says.
    #[test]
    fn a_price_off_the_scale_fails_the_walk_as_it_fails_a_small_swap() {
        let deep = 3_000_000 * L;
        let below = [tick(MAX_TICK - 300, deep, deep as u128, 0)];
        let above = [tick(MIN_TICK + 300, -deep, deep as u128, 0)];
        let at = |sqrt_price: u128, tick_current: i32, zero_for_one: bool| Start {
            sqrt_price,
            tick_current,
            ..start(0, 3 * deep as u128, zero_for_one)
        };
        for (pool, ticks) in [
            (at(MAX_SQRT_PRICE, MAX_TICK, true), &below),
            (at(MAX_SQRT_PRICE + 1, MAX_TICK, true), &below),
            (at(u128::MAX, MAX_TICK, true), &below),
            (at(MIN_SQRT_PRICE - 1, MIN_TICK, false), &above),
            (at(1, MIN_TICK, false), &above),
        ] {
            assert_eq!(next(&pool, ticks), Err(FAILS), "{pool:?}");
            for amount in [1, 1_000] {
                assert!(fails_at_once(&pool, amount, ticks), "{amount} {pool:?}");
            }
        }
        assert_eq!(
            next(&at(MAX_SQRT_PRICE - 1, MAX_TICK - 1, true), &below),
            Ok(Some(Next::Range {
                sqrt_price: MAX_SQRT_PRICE - 1,
                rate: 2_500
            }))
        );
        assert_eq!(
            next(&at(MIN_SQRT_PRICE, MIN_TICK, false), &above),
            Ok(Some(Next::Range {
                sqrt_price: MIN_SQRT_PRICE,
                rate: 2_500
            }))
        );
    }

    /// The arithmetic at its edges: no fee and the highest one, the
    /// largest amounts, the lowest and the highest price a pool has, and
    /// the same on a tick's orders.
    #[test]
    fn an_amount_at_the_price_at_the_edges_of_the_arithmetic() {
        let at = |sqrt_price: u128, rate: u32| Next::Range { sqrt_price, rate };
        // No fee: the price alone, to the atom both ways.
        assert_eq!(at(Q64, 0).at(u64::MAX, true, true), Some(u64::MAX));
        assert_eq!(at(Q64, 0).at(u64::MAX, false, false), Some(u64::MAX));
        assert_eq!(at(2 * Q64, 0).at(7, true, true), Some(28));
        assert_eq!(at(2 * Q64, 0).at(7, false, true), Some(2));
        assert_eq!(at(2 * Q64, 0).at(7, true, false), Some(1));
        assert_eq!(at(2 * Q64, 0).at(7, false, false), Some(28));
        // The highest rate the loop runs a turn at, one millionth short of
        // the whole: a millionth of the amount is priced, and an output
        // costs a million times itself.
        assert_eq!(at(Q64, 999_999).at(1_000_000, true, true), Some(1));
        assert_eq!(at(Q64, 999_999).at(1_000_001, true, true), Some(2));
        assert_eq!(at(Q64, 999_999).at(3, true, false), Some(3_000_000));
        assert_eq!(at(Q64, 999_999).at(u64::MAX, true, false), Some(u64::MAX));
        // The dynamic fee's own ceiling, ten percent.
        assert_eq!(at(Q64, 100_000).at(1_000, true, true), Some(900));
        assert_eq!(at(Q64, 100_000).at(900, true, false), Some(1_000));
        // The whole, and past it: no rate.
        for rate in [1_000_000, 1_000_001, u32::MAX] {
            assert_eq!(at(Q64, rate).at(1_000, true, true), None);
            assert_eq!(
                Next::Orders { price: Q64, rate }.at(1_000, true, false),
                None
            );
        }
        // The lowest price a pool has is a hair over 2⁻⁶⁴ of token 1 for
        // an atom of token 0, and under it once a fee is taken: the most a
        // balance holds of token 0 is worth an atom of token 1, and an
        // atom of token 1 costs more token 0 than a balance holds.
        let lowest = at(MIN_SQRT_PRICE, 2_500);
        assert_eq!(lowest.at(u64::MAX, true, true), Some(1));
        assert_eq!(lowest.at(1, true, true), Some(1));
        assert_eq!(lowest.at(1, true, false), Some(u64::MAX));
        assert_eq!(lowest.at(1, false, true), Some(18_399_935_586_951_610_883));
        assert_eq!(lowest.at(2, false, true), Some(u64::MAX));
        assert_eq!(lowest.at(u64::MAX, false, false), Some(1));
        assert_eq!(lowest.at(u64::MAX / 2, false, false), Some(0));
        // The highest is a hair under 2⁶⁴: the mirror.
        let highest = at(MAX_SQRT_PRICE - 1, 2_500);
        assert_eq!(highest.at(1, true, true), Some(18_399_935_586_951_610_883));
        assert_eq!(highest.at(2, true, true), Some(u64::MAX));
        assert_eq!(highest.at(u64::MAX, true, false), Some(1));
        assert_eq!(highest.at(u64::MAX / 2, true, false), Some(0));
        assert_eq!(highest.at(u64::MAX, false, true), Some(1));
        assert_eq!(highest.at(1, false, false), Some(u64::MAX));
        // A tick's orders, at a price in Q64.64: 2.5 of token 1 for token
        // 0.
        let orders = Next::Orders {
            price: 5 * Q64 / 2,
            rate: 0,
        };
        assert_eq!(orders.at(1_000, true, true), Some(2_500));
        assert_eq!(orders.at(1_001, false, true), Some(401));
        assert_eq!(orders.at(1_001, true, false), Some(400));
        assert_eq!(orders.at(1_000, false, false), Some(2_500));
        assert_eq!(orders.at(u64::MAX, true, true), Some(u64::MAX));
        let charged = Next::Orders {
            price: 5 * Q64 / 2,
            rate: 100_000,
        };
        assert_eq!(charged.at(1_000, true, true), Some(2_250));
        assert_eq!(charged.at(2_250, true, false), Some(1_000));
    }

    /// A deterministic generator: xorshift64, no dependency.
    struct Xorshift(u64);

    impl Xorshift {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    /// **The walk of no size and the program's loop are one loop**: on
    /// pools made at random (ranges with and without liquidity, positions
    /// that begin and end, orders on ticks, the price on a tick or inside
    /// one, the fee from either side), with the config's rate alone,
    ///
    /// - where the walk finds where the next atom trades, no swap of any
    ///   size is paid more than its amount is worth there, and no pinned
    ///   swap takes less than its output costs;
    /// - a swap that ends in the turn the walk stopped at, large in atoms,
    ///   is paid the answer to a part in ten thousand;
    /// - where the walk finds nothing, no swap of any size is priced.
    #[test]
    fn the_walk_of_no_size_and_the_swap_loop_are_one_loop() {
        let mut rng = Xorshift(0x5907_0000_0000_0004);
        let (mut priced, mut met, mut pinned, mut nothing, mut orders, mut jumped) =
            (0u32, 0u32, 0u32, 0u32, 0u32, 0u32);
        for _ in 0..40_000 {
            let zero_for_one = rng.next().is_multiple_of(2);
            let spacing = [1u16, 10, 60][(rng.next() % 3) as usize];
            let current = (rng.next() % 40_001) as i32 - 20_000;
            let base = sqrt_price_at_tick(current).unwrap();
            let above = sqrt_price_at_tick(current + 1).unwrap();
            // On the tick, or somewhere inside it.
            let sqrt_price = match rng.next() % 3 {
                0 => base,
                _ => base + u128::from(rng.next()) % (above - base),
            };
            let depth = |rng: &mut Xorshift| match rng.next() % 4 {
                0 => 0u128,
                _ => u128::from(rng.next() >> (rng.next() % 40)),
            };
            let mut liquidity = depth(&mut rng);
            let pool = Start {
                tick_spacing: spacing,
                liquidity,
                sqrt_price,
                tick_current: current,
                dynamic_fee: None,
                trade_fee_rate: (rng.next() % 30_001) as u32,
                zero_for_one,
                fee_on_input: rng.next().is_multiple_of(2),
                exact_in: true,
                amount: 1,
                now: 1_790_000_000,
            };
            // Up to four initialized ticks ahead, each leaving a depth of
            // its own, some with orders. Going down the first may be the
            // pool's own tick.
            let mut ticks = Vec::new();
            let mut at = if zero_for_one {
                current + (rng.next() % 2) as i32
            } else {
                current
            };
            for _ in 0..rng.next() % 5 {
                at += if zero_for_one { -1 } else { 1 } * (1 + (rng.next() % 400) as i32);
                let after = depth(&mut rng);
                let net = if zero_for_one {
                    liquidity as i128 - after as i128
                } else {
                    after as i128 - liquidity as i128
                };
                let unfilled = match rng.next() % 4 {
                    0 => rng.next() >> (rng.next() % 50),
                    _ => 0,
                };
                // Crossed only once its orders are gone: with orders the
                // depth after is not what the next tick starts from, and
                // the walk stops there anyway.
                ticks.push(tick(at, net, u128::from(net != 0), unfilled));
                if net == 0 && unfilled == 0 {
                    ticks.pop();
                    continue;
                }
                liquidity = after;
            }
            let found = next(&pool, &ticks);
            let ladder = [1u64, 9, 1_000, 123_456, 10_000_000, 3_000_000_000, 1 << 44];
            let Ok(Some(found)) = found else {
                // Nothing trades: no swap is priced.
                assert_eq!(found, Ok(None), "{pool:?} {ticks:?}");
                for amount in ladder {
                    assert!(
                        swapped(&pool, amount, true, &ticks).is_err(),
                        "{amount} on {pool:?} {ticks:?}"
                    );
                }
                nothing += 1;
                continue;
            };
            orders += u32::from(matches!(found, Next::Orders { .. }));
            jumped += u32::from(
                matches!(found, Next::Range { sqrt_price, .. } if sqrt_price != pool.sqrt_price),
            );
            for amount in ladder {
                let worth = found.at(amount, zero_for_one, true).unwrap();
                if let Ok(walked) = swapped(&pool, amount, true, &ticks) {
                    assert!(
                        walked.amount <= worth,
                        "{amount} on {pool:?} {ticks:?}: {} over {worth} at {found:?}",
                        walked.amount
                    );
                    priced += 1;
                    // The turn the walk stopped at is the swap's last:
                    // one turn more for every tick crossed on the way.
                    if amount >= 10_000_000 && worth > 1_000_000_000 && worth != u64::MAX {
                        let short = worth - walked.amount;
                        let again = found.at(amount / 2, zero_for_one, true).unwrap();
                        let half = swapped(&pool, amount / 2, true, &ticks);
                        // Half the swap ended in the same turn: the whole
                        // of it moved the price by twice as much at most.
                        if half.is_ok_and(|half| {
                            half.turns == walked.turns
                                && (again - half.amount) * 10_000 <= again
                                && short * 10_000 <= worth
                        }) {
                            met += 1;
                        }
                    }
                }
                if pool.fee_on_input {
                    let cost = found.at(amount, zero_for_one, false).unwrap();
                    if let Ok(walked) = swapped(&pool, amount, false, &ticks) {
                        assert!(
                            walked.amount >= cost,
                            "{amount} out of {pool:?} {ticks:?}: {} under {cost} at {found:?}",
                            walked.amount
                        );
                        pinned += 1;
                    }
                }
            }
        }
        assert!(
            priced > 20_000
                && met > 2_000
                && pinned > 5_000
                && nothing > 2_000
                && orders > 1_000
                && jumped > 2_000,
            "priced {priced}, met {met}, pinned {pinned}, nothing {nothing}, orders {orders}, \
             jumped {jumped}"
        );
    }
}

#[cfg(test)]
mod dynamic;
