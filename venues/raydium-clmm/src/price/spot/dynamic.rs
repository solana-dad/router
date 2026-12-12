//! **The walk of no size against the swap loop with the dynamic fee on,
//! turn for turn**: pools made at random, half of them with a dynamic fee
//! at every state it has, and how far a fee that falls along a walk takes
//! a swap over the answer.

use dad_num::U256;

use super::super::{spacing_index, sqrt_price_at_tick, Swap, Walked};
use super::*;
use crate::accounts::DynamicFee;

struct Xorshift(u64);

impl Xorshift {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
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

/// What the walk of no size made of a pool.
#[derive(Debug, Clone, PartialEq)]
enum Walk {
    /// Where, at which tick fed, on which turn of the loop, with which
    /// liquidity in range.
    Found(Next, usize, u32, u128),
    Nothing,
    Failed(usize),
}

fn walk(start: &Start, ticks: &[Tick]) -> Walk {
    let Some(mut spot) = Spot::new(start) else {
        return Walk::Nothing;
    };
    for (i, t) in ticks.iter().enumerate() {
        if spot.done() {
            break;
        }
        match spot.cross(t) {
            Ok(Some(found)) => return Walk::Found(found, i, spot.swap.turns, spot.swap.liquidity),
            Ok(None) => {}
            Err(_) => return Walk::Failed(i),
        }
    }
    Walk::Nothing
}

/// What the swap loop made of an amount.
#[derive(Debug, Clone)]
struct Ran {
    /// The tick fed at which the swap first spent anything.
    first: Option<usize>,
    /// The tick fed at which the loop failed.
    failed: Option<usize>,
    walked: Option<Walked>,
    /// The price the loop ended on, and its turns.
    sqrt_price: u128,
    new: bool,
}

fn run(start: &Start, amount: u64, exact_in: bool, ticks: &[Tick]) -> Ran {
    let Some(mut swap) = Swap::new(&Start {
        amount,
        exact_in,
        ..*start
    }) else {
        return Ran {
            first: None,
            failed: None,
            walked: None,
            sqrt_price: start.sqrt_price,
            new: false,
        };
    };
    let (mut first, mut failed) = (None, None);
    for (i, t) in ticks.iter().enumerate() {
        if swap.done() {
            break;
        }
        let before = swap.remaining;
        let crossed = swap.cross(t);
        if swap.remaining != before && first.is_none() {
            first = Some(i);
        }
        if crossed.is_err() {
            failed = Some(i);
            break;
        }
    }
    Ran {
        first,
        failed,
        walked: if failed.is_some() {
            None
        } else {
            swap.finish().ok()
        },
        sqrt_price: swap.sqrt_price,
        new: true,
    }
}

fn wide_ceil(n: U256, d: U256) -> u128 {
    n.div_round(&d, true)
        .and_then(|q| q.try_u128())
        .unwrap_or(u128::MAX)
}

/// What a range with `liquidity` holds of the input at `sqrt_price`, and
/// the atoms one turn can take of its output, as the bench's page states
/// them: an atom of the input's worth, a unit of `√P`'s worth, and two.
fn depth(liquidity: u128, sqrt_price: u128, zero_for_one: bool) -> (u128, u128) {
    let square = U256::mul(sqrt_price, sqrt_price);
    let one = U256::from_parts(1, 0);
    if zero_for_one {
        (
            wide_ceil(U256::mul(liquidity, Q64), U256::from(sqrt_price)),
            wide_ceil(square, one)
                .saturating_add(liquidity.div_ceil(Q64))
                .saturating_add(2),
        )
    } else {
        (
            U256::mul(liquidity, sqrt_price)
                .shr(64)
                .try_u128()
                .unwrap_or(u128::MAX),
            wide_ceil(one, square)
                .saturating_add(wide_ceil(U256::mul(liquidity, Q64), square))
                .saturating_add(2),
        )
    }
}

#[derive(Default, Debug)]
struct Stats {
    pools: u32,
    dynamic: u32,
    found: u32,
    nothing: u32,
    failed: u32,
    orders: u32,
    jumped: u32,
    swaps: u32,
    in_first_turn: u32,
    met: u32,
    met_orders: u32,
    over: u32,
    over_most_ppm: u64,
    past_bound: u32,
    past_bound_most: u128,
    pinned: u32,
    pinned_under: u32,
}

/// **The walk of no size stops where the swap loop first spends
/// anything, on the same turn, and a swap that ends in that turn is paid
/// the answer less its share of the range and the atoms of a turn**, on
/// pools made at random with the dynamic fee on half of them. The walk is
/// the same started with no amount, with the most a u64 holds, and as a
/// pinned output: it reads none of them.
#[test]
fn the_walk_stops_where_the_loop_first_trades_with_the_dynamic_fee() {
    let mut rng = Xorshift(0xB0B0_0000_0000_0011);
    let mut stats = Stats::default();
    let rounds = 60_000u32;
    for _ in 0..rounds {
        let zero_for_one = rng.next().is_multiple_of(2);
        let spacing = [1u16, 10, 60, 120][rng.below(4) as usize];
        let current = rng.below(40_001) as i32 - 20_000;
        let base = sqrt_price_at_tick(current).unwrap();
        let above = sqrt_price_at_tick(current + 1).unwrap();
        let sqrt_price = match rng.below(3) {
            0 => base,
            _ => base + u128::from(rng.next()) % (above - base),
        };
        let depth_of = |rng: &mut Xorshift| match rng.below(8) {
            0 | 1 => 0u128,
            // Dust.
            2 => u128::from(1 + rng.below(1_000)),
            _ => 1_000_000_000_000u128 << rng.below(24),
        };
        let mut liquidity = depth_of(&mut rng);
        let dynamic = rng.next().is_multiple_of(2).then(|| {
            let max = 10_000 * (1 + rng.below(35) as u32);
            let group = current.div_euclid(i32::from(spacing));
            DynamicFee {
                filter_period: 60,
                decay_period: 600,
                reduction_factor: rng.below(10_001) as u16,
                dynamic_fee_control: 1_000 + rng.below(200_000) as u32,
                max_volatility_accumulator: max,
                tick_spacing_index_reference: group + rng.below(25) as i32 - 12,
                volatility_reference: rng.below(u64::from(max) + 1) as u32,
                volatility_accumulator: rng.below(u64::from(max) + 1) as u32,
                last_update_timestamp: 1_790_000_000
                    - [0u64, 10, 59, 60, 61, 300, 599, 600, 100_000][rng.below(9) as usize],
            }
        });
        let pool = Start {
            tick_spacing: spacing,
            liquidity,
            sqrt_price,
            tick_current: current,
            dynamic_fee: dynamic,
            trade_fee_rate: (rng.next() % 30_001) as u32,
            zero_for_one,
            fee_on_input: rng.next().is_multiple_of(2),
            exact_in: true,
            amount: 1,
            now: 1_790_000_000,
        };
        let mut ticks = Vec::new();
        let mut at = if zero_for_one {
            current + (rng.below(2)) as i32
        } else {
            current
        };
        for _ in 0..rng.below(7) {
            at += if zero_for_one { -1 } else { 1 } * (1 + rng.below(700) as i32);
            let after = depth_of(&mut rng);
            let net = if zero_for_one {
                liquidity as i128 - after as i128
            } else {
                after as i128 - liquidity as i128
            };
            let unfilled = match rng.below(4) {
                0 => 1_000u64 << rng.below(50),
                _ => 0,
            };
            if net == 0 && unfilled == 0 {
                continue;
            }
            ticks.push(tick(at, net, u128::from(net != 0), unfilled));
            liquidity = after;
        }
        stats.pools += 1;
        stats.dynamic += u32::from(dynamic.is_some());
        let what = || format!("{pool:?} {ticks:?}");
        let walked = walk(&pool, &ticks);
        // The walk is the swap's loop, and reads neither the amount nor
        // the mode a swap starts with.
        for (amount, exact_in) in [(0, true), (u64::MAX, false)] {
            let other = Start {
                amount,
                exact_in,
                ..pool
            };
            assert_eq!(walk(&other, &ticks), walked, "{}", what());
        }
        // The same pool at the config's rate alone.
        let plain = Start {
            dynamic_fee: None,
            ..pool
        };
        let at_config = match walk(&plain, &ticks) {
            Walk::Found(next, ..) => Some(next),
            _ => None,
        };
        let mut ladder = vec![
            1u64,
            9,
            1_000,
            123_456,
            10_000_000,
            3_000_000_000,
            1 << 44,
            1_000_000_000_000_000,
            1_000_000_000_000_000_000,
        ];
        match &walked {
            Walk::Found(next, _, _, in_range) => {
                stats.found += 1;
                match next {
                    Next::Orders { .. } => stats.orders += 1,
                    Next::Range { sqrt_price, .. } => {
                        stats.jumped += u32::from(*sqrt_price != pool.sqrt_price);
                        // Small against the range, large in atoms.
                        let (held, _) = depth(*in_range, *sqrt_price, zero_for_one);
                        for part in [1_000_000u128, 30_000, 1_000] {
                            if let Ok(amount) = u64::try_from(held / part) {
                                if amount >= 1_000 {
                                    ladder.push(amount);
                                }
                            }
                        }
                    }
                }
            }
            Walk::Nothing => stats.nothing += 1,
            Walk::Failed(_) => stats.failed += 1,
        }
        for amount in ladder {
            let ran = run(&pool, amount, true, &ticks);
            stats.swaps += 1;
            match &walked {
                Walk::Nothing => {
                    assert!(
                        ran.first.is_none() && ran.walked.is_none(),
                        "nothing trades and {amount} did: {ran:?}: {}",
                        what()
                    );
                }
                Walk::Failed(i) => {
                    assert!(
                        ran.first.is_none() && ran.walked.is_none(),
                        "the walk fails at {i} and {amount}: {ran:?}: {}",
                        what()
                    );
                    assert!(!ran.new || ran.failed == Some(*i), "{ran:?}: {}", what());
                }
                Walk::Found(next, i, turn, in_range) => {
                    // The loop first spends at the tick the walk stopped
                    // at, or fails there for the amount.
                    assert!(
                        ran.first == Some(*i) || (ran.first.is_none() && ran.failed == Some(*i)),
                        "the walk stops at tick {i}, turn {turn}, and {amount}: {ran:?}: {}",
                        what()
                    );
                    let Some(paid) = ran.walked else {
                        continue;
                    };
                    assert!(paid.turns >= *turn, "{paid:?} {turn}: {}", what());
                    let worth = next.at(amount, zero_for_one, true).unwrap();
                    if paid.amount > worth {
                        // Only a fee that falls along the walk, and never
                        // past the config's rate alone.
                        let fee = dynamic.unwrap_or_else(|| {
                            panic!("{amount} paid {} over {worth}: {}", paid.amount, what())
                        });
                        let most = at_config.unwrap().at(amount, zero_for_one, true).unwrap();
                        assert!(
                            paid.amount <= most,
                            "{amount} paid {} over the config's rate {most}: {}",
                            paid.amount,
                            what()
                        );
                        assert!(paid.turns > *turn, "{paid:?} {turn}: {}", what());
                        // Toward the reference: inside the filter period,
                        // the reference on the side the swap walks to.
                        let elapsed = pool.now - fee.last_update_timestamp;
                        let group = spacing_index(current, spacing);
                        let toward = if zero_for_one {
                            fee.tick_spacing_index_reference < group
                        } else {
                            fee.tick_spacing_index_reference > group
                        };
                        assert!(
                            elapsed < u64::from(fee.filter_period) && toward,
                            "{amount} paid {} over {worth}, and not toward the reference: {}",
                            paid.amount,
                            what()
                        );
                        stats.over += 1;
                        let ppm = (u128::from(paid.amount - worth) * 1_000_000 / u128::from(worth))
                            as u64;
                        if ppm > stats.over_most_ppm {
                            stats.over_most_ppm = ppm;
                        }
                    }
                    // A swap that ends in the turn the walk stopped at.
                    if paid.turns != *turn || worth == u64::MAX {
                        continue;
                    }
                    stats.in_first_turn += 1;
                    assert!(
                        paid.amount <= worth,
                        "{amount}: {paid:?} {worth}: {}",
                        what()
                    );
                    let short = u128::from(worth - paid.amount);
                    match next {
                        Next::Range { sqrt_price, .. } => {
                            // Short of the tick, or the orders there may
                            // have filled the rest.
                            if Some(ran.sqrt_price) == sqrt_price_at_tick(ticks[*i].tick) {
                                continue;
                            }
                            let (held, atoms) = depth(*in_range, *sqrt_price, zero_for_one);
                            if held == 0 {
                                continue;
                            }
                            let share = U256::mul(u128::from(worth), u128::from(amount))
                                .div_round(&U256::from(held), true)
                                .and_then(|q| q.try_u128())
                                .unwrap_or(u128::MAX);
                            let bound = share.saturating_add(atoms);
                            if short > bound {
                                stats.past_bound += 1;
                                if short - bound > stats.past_bound_most {
                                    stats.past_bound_most = short - bound;
                                }
                            }
                            stats.met += 1;
                        }
                        Next::Orders { price, .. } => {
                            let atom = if zero_for_one {
                                price.div_ceil(Q64)
                            } else {
                                Q64.div_ceil(*price)
                            };
                            let bound = atom.saturating_add(3);
                            assert!(
                                short <= bound,
                                "{amount} into the orders paid {} worth {worth}: short {short} past {bound}: {}",
                                paid.amount,
                                what()
                            );
                            stats.met_orders += 1;
                        }
                    }
                }
            }
            // The output pinned, the fee on the input.
            if let (Walk::Found(next, ..), true) = (&walked, pool.fee_on_input) {
                let ran = run(&pool, amount, false, &ticks);
                if let Some(taken) = ran.walked {
                    let cost = next.at(amount, zero_for_one, false).unwrap();
                    stats.pinned += 1;
                    if taken.amount < cost {
                        assert!(
                            dynamic.is_some(),
                            "{amount} out: {taken:?} {cost}: {}",
                            what()
                        );
                        stats.pinned_under += 1;
                    }
                }
            }
        }
    }
    assert!(
        stats.met > rounds / 20 && stats.met_orders > rounds / 200,
        "{stats:?}"
    );
    assert_eq!(
        stats.past_bound, 0,
        "swaps that end in the first turn that trades and fall short of the answer past the bound"
    );
    assert_eq!(
        (
            stats.pools,
            stats.dynamic,
            stats.jumped,
            stats.swaps,
            stats.met,
            stats.met_orders,
            stats.over,
            stats.over_most_ppm
        ),
        (60_000, 30_105, 6_991, 653_418, 321_176, 17_931, 515, 71_544),
        "pools, those with a dynamic fee, walks that jumped an empty range, swaps, swaps that \
         ended in the first turn that trades and met the answer, in a range and on orders, \
         swaps paid over the answer, and the furthest over in parts per million"
    );
}

/// **How far a swap can be paid over the answer**: the fee at its cap on
/// the first turn, a reference many groups away, dust on the way and all
/// the depth beside the reference.
#[test]
fn a_falling_fee_takes_a_swap_over_the_answer_by_the_two_rates_at_most() {
    let mut most = (0u64, String::new());
    for spacing in [1u16, 10, 60, 120] {
        for groups in [1i32, 2, 4, 8, 16, 35] {
            for control in [15_000u32, 100_000, 1_000_000, 10_000_000] {
                for base_rate in [100u32, 2_500, 10_000] {
                    for dust in [true, false] {
                        let s = i32::from(spacing);
                        // The price in the middle of group 100, the
                        // reference `groups` under it.
                        let current = 100 * s + s / 2;
                        let deep = 1_000_000_000_000_000_000u128;
                        let thin = if dust { 1_000u128 } else { deep };
                        let edge = (100 - groups + 1) * s;
                        let ticks = [
                            tick(edge, -((deep - thin) as i128), 1, 0),
                            tick((100 - groups - 40) * s, deep as i128, 1, 0),
                        ];
                        let pool = Start {
                            tick_spacing: spacing,
                            liquidity: thin,
                            sqrt_price: sqrt_price_at_tick(current).unwrap(),
                            tick_current: current,
                            dynamic_fee: Some(DynamicFee {
                                filter_period: 60,
                                decay_period: 600,
                                reduction_factor: 5_000,
                                dynamic_fee_control: control,
                                max_volatility_accumulator: 350_000,
                                tick_spacing_index_reference: 100 - groups,
                                volatility_reference: 0,
                                volatility_accumulator: 0,
                                last_update_timestamp: 1_790_000_000 - 5,
                            }),
                            trade_fee_rate: base_rate,
                            zero_for_one: true,
                            fee_on_input: true,
                            exact_in: true,
                            amount: 1,
                            now: 1_790_000_000,
                        };
                        let Walk::Found(next, ..) = walk(&pool, &ticks) else {
                            panic!("nothing");
                        };
                        let Next::Range { rate, .. } = next else {
                            panic!("orders");
                        };
                        for amount in [1_000_000_000u64, 1_000_000_000_000, 100_000_000_000_000] {
                            let ran = run(&pool, amount, true, &ticks);
                            let Some(paid) = ran.walked else {
                                continue;
                            };
                            let worth = next.at(amount, true, true).unwrap();
                            let config = Next::Range {
                                sqrt_price: pool.sqrt_price,
                                rate: base_rate,
                            }
                            .at(amount, true, true)
                            .unwrap();
                            assert!(paid.amount <= config);
                            // Which is the answer and the two rates'
                            // distance at most, rounded up.
                            let (kept, first) = (
                                u128::from(1_000_000 - base_rate),
                                u128::from(1_000_000 - rate),
                            );
                            let bound = (u128::from(worth) * kept).div_ceil(first);
                            assert!(
                                u128::from(paid.amount) <= bound,
                                "{} {worth} {bound}",
                                paid.amount
                            );
                            if paid.amount > worth {
                                let ppm = (u128::from(paid.amount - worth) * 1_000_000
                                    / u128::from(worth))
                                    as u64;
                                if ppm > most.0 {
                                    most = (
                                        ppm,
                                        format!(
                                            "spacing {spacing}, {groups} groups to the reference, control {control}, config {base_rate}, first turn's rate {rate}, dust {dust}: {amount} paid {} worth {worth} (config alone {config}) in {} turns",
                                            paid.amount, paid.turns
                                        ),
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    // The furthest is next to the bound of its two rates, 100 and
    // 100,000 millionths: (10⁶ − 100) / (10⁶ − 10⁵) − 1 is 111,000 parts
    // per million, the most there is with the program's cap of a tenth.
    assert_eq!(most.0, 107_672, "{}", most.1);
}
