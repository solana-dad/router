//! **A walk laid answers as the loop**, to the atom and to the refusal: the
//! recorded pools, the same priced elsewhere, arrays drawn at random and
//! both ends of the scale, asked twice on one state: on accounts of the
//! moment it was worked out at, where a quote reads what was laid, and on
//! the same accounts of no moment, where the loop walks. Every amount a
//! laid turn ends at, one under and one over it, both ways and both modes,
//! at a clock of each thing the clock does to an oracle.

use dad_venue::{Accounts, Address, Clock, Held, Mode, Pool, Query, Refusal, Walk as Arrays};

use dad_num::laid::{Then, LINES};

use super::Ways;
use crate::accounts::{pool_of, Oracle, PoolState, TickArray};
use crate::pool::Whirlpool;
use crate::prepared::tests::{
    chain_of, drawn_array, followed, price_in, priced, recorded, Chain, Draws, ABSENT_ARRAYS,
    ADAPTIVE, SPLASH, STABLE, TRANSFER_FEE,
};
use crate::price::{Regime, REGIMES};
use crate::program;
use crate::tick::{array_span, sqrt_price_at_tick, MAX_TICK, MIN_TICK};

/// `chain`, at a moment.
struct At<'a>(&'a Chain, u64);

impl Accounts for At<'_> {
    fn get(&self, key: &Address) -> Held {
        self.0.get(key)
    }

    fn moment(&self) -> u64 {
        self.1
    }
}

/// What the questions were answered with.
#[derive(Debug, Default)]
struct Seen {
    numbers: usize,
    refusals: usize,
    /// Walks laid that end in each way, and turns laid.
    thens: [usize; 3],
    turns: usize,
    regimes: [usize; 3],
}

/// The clocks a pool is asked at: its last update and later, and each side
/// of what its oracle's references move at.
fn clocks(pool: &Whirlpool, chain: &Chain) -> Vec<i64> {
    let base = pool
        .state()
        .reward_last_updated_timestamp
        .max(1_794_922_886) as i64;
    let mut clocks = vec![base, base + 100_000];
    let oracle = match chain.get(&pool.oracle()) {
        Held::Present(account) => Oracle::decode(&account.data),
        _ => None,
    };
    if let Some(oracle) = oracle {
        let fee = &oracle.fee;
        let newest = fee
            .last_reference_update_timestamp
            .max(fee.last_major_swap_timestamp) as i64;
        let (filter, decay) = (i64::from(fee.filter_period), i64::from(fee.decay_period));
        for since in [-1, 0, filter - 1, filter, decay - 1, decay, 3_600, 3_601] {
            clocks.push(newest + since);
        }
        clocks.push(oracle.trade_enable_timestamp as i64 - 1);
    }
    clocks
}

/// Holds `pool`, worked out on `chain` at a moment, to the loop.
fn holds(pool: &Whirlpool, chain: &Chain, draws: &mut Draws, seen: &mut Seen) {
    let at = At(chain, 7);
    let state = pool.state().clone();
    let laid = pool.laid_out();
    for unix in clocks(pool, chain) {
        let clock = Clock {
            slot: 1,
            unix_timestamp: unix,
            epoch: 1_089,
        };
        for (a_to_b, input) in [(true, state.token_mint_a), (false, state.token_mint_b)] {
            let mut amounts = vec![1, 2, 1_000, 1_000_000, u64::MAX];
            amounts.extend((0..4).map(|_| (draws.next() >> draws.below(64)).max(1)));
            if let Some(walk) = laid.at(a_to_b, unix) {
                seen.regimes[walk.lane()] += 1;
                let turns = walk.turns().unwrap();
                for turn in (0..=turns.marks).map(|at| turns.turn(at).unwrap()) {
                    for sum in [turn.taken, turn.paid] {
                        amounts.extend([sum.saturating_sub(1), sum, sum.saturating_add(1)]);
                        amounts.push(sum.saturating_add(draws.next() >> draws.below(64)));
                    }
                }
            }
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                for arrays in [Arrays::WIDEST, Arrays(3), Arrays(2)] {
                    for amount in &amounts {
                        let ask = |accounts: &dyn Accounts| {
                            let q = Query {
                                accounts,
                                clock: &clock,
                                input,
                                amount: *amount,
                                mode,
                                walk: arrays,
                            };
                            (pool.quote(&q), pool.at_spot(&q))
                        };
                        let (quoted, spot) = ask(&at);
                        let (walked, found) = ask(chain);
                        assert_eq!(spot, found, "{mode:?} {arrays:?} {amount} at {unix}");
                        assert_eq!(quoted, walked, "{a_to_b} {mode:?} {amount} at {unix}");
                        seen.numbers += usize::from(quoted.is_ok());
                        seen.refusals += usize::from(quoted.is_err());
                    }
                }
            }
        }
    }
    for a_to_b in [true, false] {
        for regime in REGIMES {
            if let Some(walk) = laid.walk(a_to_b, regime) {
                seen.thens[walk.then() as usize] += 1;
                seen.turns += walk.turns().unwrap().marks;
            }
        }
    }
}

/// The pool at `key`, followed and worked out on `chain` at a moment.
fn worked(chain: &Chain, key: Address) -> Whirlpool {
    let mut pool = followed(chain, key);
    pool.work_out(&At(chain, 7));
    pool
}

/// A chain and its pool, drawn: the stable pool or the one with an
/// adaptive fee, priced in its arrays or at an end of the scale, the
/// arrays the recorded ones or drawn.
fn drawn(round: usize, draws: &mut Draws) -> (Chain, Address) {
    let case = if round.is_multiple_of(2) {
        &STABLE
    } else {
        &ADAPTIVE
    };
    let key = pool_of(case.arrays[0]).unwrap();
    let state = PoolState::decode(case.pool).unwrap();
    let ends = round % 8 >= 6;
    let spacing = if ends { 64 } else { state.tick_spacing };
    let span = array_span(spacing);
    let first = match round % 16 {
        6 | 7 => MIN_TICK.div_euclid(span) * span,
        14 | 15 => (MAX_TICK.div_euclid(span) - 4) * span,
        _ => TickArray::decode(case.arrays[0]).unwrap().start_tick,
    };
    let arrays: Vec<Vec<u8>> = if matches!(round % 8, 0 | 1) {
        case.arrays.iter().map(|a| a.to_vec()).collect()
    } else {
        let sparse = [2, 6, 20, 88][round / 8 % 4];
        (0..5)
            .map(|n| drawn_array(key, first + n * span, sparse, draws.below(2) == 0, draws))
            .collect()
    };
    let tick = first - 3 + draws.below((5 * span + 6) as u64) as i32;
    let tick = tick.clamp(MIN_TICK, MAX_TICK - 1);
    let liquidity = match draws.below(4) {
        0 => 0,
        1 => u128::from(draws.next()) << draws.below(60),
        _ => state.liquidity,
    };
    let sqrt_price = price_in(tick, draws);
    let pool = priced(case.pool, spacing, tick, sqrt_price, liquidity);
    (chain_of(&pool, case.oracle, case.mints, &arrays).0, key)
}

#[test]
fn a_walk_laid_answers_as_the_loop() {
    let mut draws = Draws(0x9e37_79b9_7f4a_7c15);
    let mut seen = Seen::default();
    for case in [STABLE, ADAPTIVE, TRANSFER_FEE, SPLASH, ABSENT_ARRAYS] {
        let (chain, key) = recorded(&case);
        holds(&worked(&chain, key), &chain, &mut draws, &mut seen);
    }
    for round in 0..64 {
        let (chain, key) = drawn(round, &mut draws);
        holds(&worked(&chain, key), &chain, &mut draws, &mut seen);
    }
    assert!(seen.numbers > 50_000 && seen.refusals > 20_000, "{seen:?}");
    assert!(seen.thens.iter().all(|n| *n > 20), "{seen:?}");
    assert!(seen.regimes.iter().all(|n| *n > 50), "{seen:?}");
    assert!(seen.turns > 1_000, "{seen:?}");
}

/// **Where the first turn pays more of token A than the program multiplies
/// in 256 bits**, up a pool that spans the scale, no output is sent by the
/// program, however small, and an input ends in that turn: the loop says
/// so, and so does what is laid. And a pool that does not trade yet is
/// refused, its oracle's own update long past.
#[test]
fn what_the_program_refuses_at_once_is_refused() {
    let mut draws = Draws(0x0123_4567_89ab_cdef);
    let mut seen = Seen::default();
    let (_, key) = recorded(&SPLASH);
    let arrays: Vec<Vec<u8>> = SPLASH.arrays.iter().map(|a| a.to_vec()).collect();
    let spacing = PoolState::decode(SPLASH.pool).unwrap().tick_spacing;
    for liquidity in [1u128 << 90, 1 << 110, 1 << 126] {
        let pool = priced(SPLASH.pool, spacing, 0, 1 << 64, liquidity);
        let (chain, _) = chain_of(&pool, SPLASH.oracle, SPLASH.mints, &arrays);
        let pool = worked(&chain, key);
        let up = pool.laid_out().walk(false, Regime::Held).unwrap();
        let up = (up.then(), up.turns().unwrap().marks);
        assert_eq!(up, (Then::Open, 0), "{liquidity}");
        holds(&pool, &chain, &mut draws, &mut seen);
    }
    let (_, key) = recorded(&ADAPTIVE);
    let mut oracle = ADAPTIVE.oracle.unwrap().to_vec();
    let fee = Oracle::decode(&oracle).unwrap().fee;
    let opens = fee.last_reference_update_timestamp + 1_000_000;
    oracle[40..48].copy_from_slice(&opens.to_le_bytes());
    let arrays: Vec<Vec<u8>> = ADAPTIVE.arrays.iter().map(|a| a.to_vec()).collect();
    let (chain, _) = chain_of(ADAPTIVE.pool, Some(&oracle), ADAPTIVE.mints, &arrays);
    let pool = worked(&chain, key);
    assert!(pool.laid_out().at(true, opens as i64).is_some());
    assert!(pool.laid_out().at(true, opens as i64 - 1).is_none());
    holds(&pool, &chain, &mut draws, &mut seen);
    assert!(seen.numbers > 100 && seen.refusals > 100, "{seen:?}");
}

/// **A turn headed behind the price is the loop's**: under an adaptive fee,
/// on a pool whose tick is some groups from its price, the edge of the
/// group is behind the price, and an amount of a few atoms lands on the
/// tick ahead, which takes out more liquidity than there is or adds some.
#[test]
fn a_turn_headed_behind_the_price_is_the_loops() {
    let key = pool_of(ADAPTIVE.arrays[0]).unwrap();
    let state = PoolState::decode(ADAPTIVE.pool).unwrap();
    let spacing = i32::from(state.tick_spacing);
    let span = array_span(state.tick_spacing);
    let mut draws = Draws(5);
    let mut seen = Seen::default();
    let mut refused = 0;
    for (place, net, off) in [(20, 100, 2), (20, 100, 8), (40, 3, 2), (40, 100, 20)] {
        for down in [true, false] {
            let mut bare = |n: i32| drawn_array(key, n * span, u64::MAX, false, &mut draws);
            let mut arrays = [-2, -1, 0, 1, 2].map(&mut bare).to_vec();
            // One tick, in an array of the fixed layout: whether it is
            // initialized, and its net liquidity.
            let at = 12 + place * 113;
            let net = (1i128 << net) * if down { 1 } else { -1 };
            arrays[2][at] = 1;
            arrays[2][at + 1..at + 17].copy_from_slice(&net.to_le_bytes());
            let tick = place as i32 * spacing;
            let on = sqrt_price_at_tick(tick).unwrap();
            let (price, of) = if down {
                (on + 3, tick + off * spacing)
            } else {
                (on - 3, tick - off * spacing - 1)
            };
            let pool = priced(ADAPTIVE.pool, state.tick_spacing, of, price, 1 << 66);
            let (chain, key) = chain_of(&pool, ADAPTIVE.oracle, ADAPTIVE.mints, &arrays);
            let pool = worked(&chain, key);
            holds(&pool, &chain, &mut draws, &mut seen);
            let state = pool.state().clone();
            let clock = Clock {
                slot: 1,
                unix_timestamp: 1_794_922_886,
                epoch: 1_089,
            };
            for input in [state.token_mint_a, state.token_mint_b] {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    for amount in 1..60 {
                        let ask = |accounts: &dyn Accounts| {
                            pool.quote(&Query {
                                accounts,
                                clock: &clock,
                                input,
                                amount,
                                mode,
                                walk: Arrays::WIDEST,
                            })
                        };
                        let loops = ask(&chain);
                        refused += usize::from(matches!(loops, Err(Refusal::Degenerate(_))));
                        assert_eq!(ask(&At(&chain, 7)), loops, "{mode:?} {amount}");
                    }
                }
            }
        }
    }
    assert!(refused > 100, "{refused} of no state of the program");
}

/// **A walk not held to its end is not over**: an array not held after the
/// first, the amount past it is refused for that array, by its address,
/// and not for the depth.
#[test]
fn a_walk_that_ends_at_an_array_not_held_names_it() {
    /// `At`, but one account is not held.
    struct But<'a>(&'a Chain, Address, u64);

    impl Accounts for But<'_> {
        fn get(&self, key: &Address) -> Held {
            if *key == self.1 {
                Held::NotHeld
            } else {
                self.0.get(key)
            }
        }

        fn moment(&self) -> u64 {
            self.2
        }
    }

    let (chain, key) = recorded(&STABLE);
    let state = PoolState::decode(STABLE.pool).unwrap();
    let span = array_span(state.tick_spacing);
    let start = (state.tick_current.div_euclid(span) - 1) * span;
    let lacks = program::tick_array(&key, start).unwrap().0;
    let mut pool = followed(&chain, key);
    pool.work_out(&But(&chain, lacks, 7));
    let clock = Clock {
        slot: 1,
        unix_timestamp: 1_794_922_886,
        epoch: 1_089,
    };
    for moment in [7, 0] {
        let refused = pool.quote(&Query {
            accounts: &But(&chain, lacks, moment),
            clock: &clock,
            input: state.token_mint_a,
            amount: u64::MAX,
            mode: Mode::ExactIn,
            walk: Arrays::WIDEST,
        });
        assert_eq!(refused, Err(dad_venue::Refusal::NotHeld(lacks)));
    }
    let down = pool.laid_out().walk(true, Regime::Held).unwrap();
    assert_eq!(down.then(), Then::Loop);
}

/// **What a pool lays is counted at what it holds**: sixty-four bytes a
/// line, and a line for the reference counts of them.
#[cfg(target_pointer_width = "64")]
#[test]
fn what_is_laid_is_counted_at_what_it_holds() {
    let (chain, key) = recorded(&ADAPTIVE);
    let pool = followed(&chain, key);
    let without = pool.prepared_bytes();
    let mut pool = pool;
    pool.work_out(&At(&chain, 7));
    let laid = pool.laid_out();
    assert!(laid.lines().len() > 20 && laid.lines().len() <= LINES);
    assert_eq!(laid.bytes(), 64 * (laid.lines().len() + 1));
    assert!(pool.prepared_bytes() >= without + laid.bytes() as u64);
    assert_eq!(Ways::none(0, None).bytes(), 0);
}
