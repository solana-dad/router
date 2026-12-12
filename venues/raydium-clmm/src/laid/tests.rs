//! **A walk laid answers as the loop**, to the atom and to the refusal: the
//! recorded pools (a dense one, one of a dynamic fee and orders, one that
//! takes its fee from token 0), the dense one with that fee and priced
//! elsewhere, arrays drawn with orders and without, and both ends of the
//! scale, asked twice on one state: on accounts of the moment it was
//! worked out at, where a quote reads what was laid, and on the same
//! accounts of no moment, where the loop walks. Every amount a laid turn
//! ends at, one under and one over it, both ways and both modes, at a clock
//! of each thing the clock does to the references.

use dad_num::cl::{MAX_TICK, MIN_SQRT_PRICE, MIN_TICK};
use dad_num::laid::{Then, FAR, MOST, STRIDE};
use dad_venue::{Accounts, Address, Clock, Held, Mode, Pool, Query, Refusal, Walk as Arrays};

use super::Ways;
use crate::accounts::{DynamicFee, PoolState, TICKS_PER_ARRAY};
use crate::pool::Clmm;
use crate::prepared::tests::{
    chain_of, drawn_array, followed, price_in, priced, recorded_arrays, spaced, Chain, Draws,
    ARRAYS, CONFIG, DYNAMIC_FEE, EXTENSION, FEE_ON_TOKEN_0, MINTS, POOL,
};
use crate::price::REGIMES;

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

/// The clocks a pool is asked at: each side of what its references move at.
fn clocks(state: &PoolState) -> Vec<i64> {
    let open = state.open_time as i64;
    let mut clocks = vec![open + 1, open.max(1_794_922_886) + 100_000];
    if let Some(fee) = &state.dynamic_fee {
        let at = fee.last_update_timestamp as i64;
        let (filter, decay) = (i64::from(fee.filter_period), i64::from(fee.decay_period));
        clocks.extend([-1, 0, filter - 1, filter, decay - 1, decay].map(|since| at + since));
    }
    clocks
}

/// Holds `pool`, worked out on `chain` at a moment, to the loop.
fn holds(pool: &Clmm, chain: &Chain, draws: &mut Draws, seen: &mut Seen) {
    let at = At(chain, 7);
    let state = pool.state().clone();
    let laid = pool.laid_out();
    for unix in clocks(&state) {
        let clock = Clock {
            slot: 1,
            unix_timestamp: unix,
            epoch: 1,
        };
        for (zero_for_one, input) in [(true, state.token_mint_0), (false, state.token_mint_1)] {
            let mut amounts = vec![1, 2, 1_000, 1_000_000, u64::MAX];
            amounts.extend((0..4).map(|_| (draws.next() >> draws.below(64)).max(1)));
            if let Some(walk) = laid.at(zero_for_one, unix.max(0) as u64) {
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
                for arrays in [Arrays::WIDEST, Arrays(12), Arrays(2), Arrays(1)] {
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
                        assert_eq!(
                            quoted, walked,
                            "{zero_for_one} {mode:?} {arrays:?} {amount} at {unix}"
                        );
                        seen.numbers += usize::from(quoted.is_ok());
                        seen.refusals += usize::from(quoted.is_err());
                    }
                }
            }
        }
    }
    for zero_for_one in [true, false] {
        for regime in REGIMES {
            if let Some(walk) = laid.walk(zero_for_one, regime) {
                seen.thens[walk.then() as usize] += 1;
                seen.turns += walk.turns().unwrap().marks;
            }
        }
    }
}

/// The pool at `key`, followed and worked out on `chain` at a moment.
fn worked(chain: &Chain, key: Address) -> Clmm {
    let mut pool = followed(chain, key);
    pool.work_out(&At(chain, 7));
    pool
}

/// The dense pool's account, with the dynamic fee of the recorded one, its
/// accumulator's most that many groups.
fn dynamic(pool: &[u8], index: i32, groups: u32) -> Vec<u8> {
    let mut d = pool.to_vec();
    let at = PoolState::DYNAMIC_FEE_AT;
    let fee = at..at + DynamicFee::LEN;
    d[fee.clone()].copy_from_slice(&DYNAMIC_FEE.pool[fee]);
    d[at + 10..at + 14].copy_from_slice(&(groups * 10_000).to_le_bytes());
    d[at + 14..at + 18].copy_from_slice(&index.to_le_bytes());
    assert!(PoolState::decode(&d).unwrap().dynamic_fee.is_some());
    d
}

/// A chain and its pool, drawn: the dense pool, its own arrays or drawn
/// ones, at a tick spacing of one, or at an end of the scale at sixty; its
/// own fee, a dynamic one, or one out of token 0.
fn drawn(round: usize, draws: &mut Draws) -> (Chain, Address) {
    let low = -25_380;
    let span = 60 * TICKS_PER_ARRAY;
    let ends = [MIN_TICK.div_euclid(span), MAX_TICK.div_euclid(span) - 1];
    let sparse = [2, 6, 20, 60][round / 8 % 4];
    let (arrays, tick, end): (Vec<Vec<u8>>, i32, _) = match round % 8 {
        0 | 1 => (recorded_arrays(), low + draws.below(300) as i32, None),
        6 | 7 => {
            let first = ends[round % 2];
            let drawn = |n: i32| drawn_array(ARRAYS[0], (first + n) * span, 60, sparse, draws);
            let arrays = [0, 1].map(drawn).to_vec();
            let tick = first * span + draws.below(2 * span as u64) as i32;
            (arrays, tick.clamp(MIN_TICK, MAX_TICK - 1), Some(first))
        }
        _ => {
            let drawn = |n: i32| {
                let array = ARRAYS[4 - n as usize];
                drawn_array(array, low + 60 * n, 1, sparse, draws)
            };
            let arrays = [0, 1, 2, 3, 4].map(drawn).to_vec();
            (arrays, low - 3 + draws.below(306) as i32, None)
        }
    };
    let liquidity = match draws.below(4) {
        0 => 0,
        1 => u128::from(draws.next()) << draws.below(60),
        _ => PoolState::decode(POOL).unwrap().liquidity,
    };
    let mut pool = priced(POOL, tick, price_in(tick, draws), liquidity);
    let spacing = if let Some(first) = end {
        pool = spaced(&pool, 60, &[first, first + 1]);
        60
    } else {
        1
    };
    match round % 3 {
        1 => {
            let index = tick.div_euclid(spacing) + draws.below(9) as i32 - 4;
            pool = dynamic(&pool, index, 1 + draws.below(16) as u32);
        }
        2 if round.is_multiple_of(2) => pool[390] = FEE_ON_TOKEN_0.pool[390],
        _ => {}
    }
    chain_of(&pool, CONFIG, EXTENSION, MINTS, &arrays)
}

#[test]
fn a_walk_laid_answers_as_the_loop() {
    let mut draws = Draws(0x9e37_79b9_7f4a_7c15);
    let mut seen = Seen::default();
    let (chain, key) = chain_of(POOL, CONFIG, EXTENSION, MINTS, &recorded_arrays());
    holds(&worked(&chain, key), &chain, &mut draws, &mut seen);
    for case in [DYNAMIC_FEE, FEE_ON_TOKEN_0] {
        let arrays = [case.array.to_vec()];
        let (chain, key) = chain_of(case.pool, case.config, case.extension, case.mints, &arrays);
        holds(&worked(&chain, key), &chain, &mut draws, &mut seen);
    }
    for round in 0..96 {
        let (chain, key) = drawn(round, &mut draws);
        holds(&worked(&chain, key), &chain, &mut draws, &mut seen);
    }
    assert!(seen.numbers > 50_000 && seen.refusals > 20_000, "{seen:?}");
    assert!(seen.thens.iter().all(|n| *n > 5), "{seen:?}");
    assert!(seen.regimes.iter().all(|n| *n > 30), "{seen:?}");
    assert!(seen.turns > 800, "{seen:?}");
}

/// **A walk is laid as far as its arrays go**, and no further than a leg of
/// fewer may: the dense pool's, whose last turn laid is in its second array,
/// is a walk of two; a pool whose second tick is two arrays away, of three.
#[test]
fn a_walk_says_the_arrays_it_comes_to() {
    let mut draws = Draws(7);
    let (chain, key) = chain_of(POOL, CONFIG, EXTENSION, MINTS, &recorded_arrays());
    let dense = worked(&chain, key);
    let mut seen = Seen::default();
    let down = dense.laid_out().walk(true, REGIMES[0]).unwrap();
    assert_eq!((down.arrays(), down.then()), (2, Then::Loop));
    assert_eq!(down.turns().unwrap().marks, MOST + (FAR - MOST) / STRIDE);
    let bare = |n: usize| drawn_array(ARRAYS[n], -25_140 - 60 * n as i32, 1, 1 << 40, &mut draws);
    let mut arrays = [0, 1, 2, 3, 4].map(bare).to_vec();
    for (n, tick) in [(1i32, -25_160i32), (3, -25_280)] {
        // One tick that takes nothing and one, of a spare place.
        let place = (tick - (-25_140 - 60 * n)) as usize;
        let at = 44 + place * 168;
        arrays[n as usize][at..at + 4].copy_from_slice(&tick.to_le_bytes());
        arrays[n as usize][at + 20] = 1;
    }
    let pool = priced(POOL, -25_150, price_in(-25_150, &mut draws), 1 << 60);
    let (chain, key) = chain_of(&pool, CONFIG, EXTENSION, MINTS, &arrays);
    let pool = worked(&chain, key);
    let down = pool.laid_out().walk(true, REGIMES[0]).unwrap();
    // The price's, and the two under it.
    assert_eq!(down.arrays(), 3);
    assert_eq!(down.turns().unwrap().marks, 2);
    holds(&pool, &chain, &mut draws, &mut seen);
    assert!(seen.numbers > 0 && seen.refusals > 0);
}

/// **What no pool of the program has is the loop's to refuse**: an array
/// that has one tick twice, next to the price, as the last turn laid and
/// past it, each way; a price under the scale, which a turn up from it may
/// cross whole and not end in; and a tick that is not the price's, some
/// groups from it.
#[test]
fn what_no_pool_has_is_refused_as_the_loop_refuses_it() {
    let mut draws = Draws(11);
    let mut seen = Seen::default();
    for twice in [1i32, 11, 12, 13, 14] {
        for down in [true, false] {
            let mut array = drawn_array(ARRAYS[0], -25_140, 1, 1 << 40, &mut draws);
            for n in 0..30i32 {
                let place = if down { 59 - n } else { n } as usize;
                let n = if n >= twice { n - 1 } else { n };
                let tick = if down { -25_081 - n } else { -25_140 + n };
                let at = 44 + place * 168;
                array[at..at + 4].copy_from_slice(&tick.to_le_bytes());
                array[at + 4..at + 20].copy_from_slice(&(n as i128).to_le_bytes());
                array[at + 20..at + 36].copy_from_slice(&1_000u128.to_le_bytes());
            }
            let mut arrays = recorded_arrays();
            arrays[0] = array;
            let tick = if down { -25_081 } else { -25_141 };
            let pool = priced(POOL, tick, price_in(tick, &mut draws), 1 << 50);
            let (chain, key) = chain_of(&pool, CONFIG, EXTENSION, MINTS, &arrays);
            holds(&worked(&chain, key), &chain, &mut draws, &mut seen);
        }
    }
    let span = 60 * TICKS_PER_ARRAY;
    let first = MIN_TICK.div_euclid(span);
    let bare = |n: i32| drawn_array(ARRAYS[0], (first + n) * span, 60, 1 << 40, &mut draws);
    let mut arrays = [0, 1].map(bare);
    // One tick over the price and no orders.
    for (place, tick) in [(47, -443_580i32), (55, -443_100)] {
        let at = 44 + place * 168;
        arrays[0][at..at + 4].copy_from_slice(&tick.to_le_bytes());
        arrays[0][at + 20] = 1;
    }
    for (under, liquidity) in [0, 1, 1_000]
        .into_iter()
        .flat_map(|under| [24, 40, 60, 80].map(|bits| (under, 1 << bits)))
    {
        let pool = priced(POOL, MIN_TICK, MIN_SQRT_PRICE - under, liquidity);
        let pool = spaced(&pool, 60, &[first, first + 1]);
        let (chain, key) = chain_of(&pool, CONFIG, EXTENSION, MINTS, &arrays);
        holds(&worked(&chain, key), &chain, &mut draws, &mut seen);
    }
    // A tick some groups from the price, under a dynamic fee: the edge a
    // turn is headed for is behind the price, or ahead of it.
    let bare = |n: usize| drawn_array(ARRAYS[n], -25_140 - 60 * n as i32, 1, 1 << 40, &mut draws);
    let mut arrays = [0, 1, 2, 3, 4].map(bare).to_vec();
    for (array, place, tick) in [(0, 59, -25_081i32), (4, 0, -25_380)] {
        let at = 44 + place * 168;
        arrays[array][at..at + 4].copy_from_slice(&tick.to_le_bytes());
        arrays[array][at + 20] = 1;
    }
    for off in [-100, -5, -1, 1, 5, 100] {
        let tick = -25_200;
        let price = price_in(tick, &mut draws);
        let pool = dynamic(&priced(POOL, tick + off, price, 1 << 50), tick, 8);
        let (chain, key) = chain_of(&pool, CONFIG, EXTENSION, MINTS, &arrays);
        holds(&worked(&chain, key), &chain, &mut draws, &mut seen);
    }
    assert!(seen.numbers > 1_000 && seen.refusals > 1_000, "{seen:?}");
}

/// **What a pool lays is counted at what it holds**: sixty-four bytes a
/// line, and a line for the reference counts of them.
#[cfg(target_pointer_width = "64")]
#[test]
fn what_is_laid_is_counted_at_what_it_holds() {
    let (chain, key) = chain_of(POOL, CONFIG, EXTENSION, MINTS, &recorded_arrays());
    let mut pool = followed(&chain, key);
    let without = pool.prepared_bytes();
    pool.work_out(&At(&chain, 7));
    let laid = pool.laid_out();
    // Thirty-six turns each way: its start, fifteen marks, and two lines of
    // their sums.
    assert_eq!(laid.lines().len(), 2 * (2 + 16));
    assert_eq!(laid.bytes(), 64 * 37);
    assert!(pool.prepared_bytes() >= without + laid.bytes() as u64);
    assert_eq!(Ways::none().bytes(), 0);
}

/// **A walk the pool's own bitmap ends is not over while the bitmap
/// extension is not held**: whole as it is laid, it may go on with an array
/// the extension names, and a swap past it is refused with the extension's
/// address, as the loop refuses it.
#[test]
fn a_walk_is_not_over_while_the_extension_is_not_held() {
    /// The chain but for one account, at a moment.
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

    let mut draws = Draws(9);
    let mut arrays: Vec<_> = (0..5)
        .map(|n| drawn_array(ARRAYS[n], -25_140 - 60 * n as i32, 1, 1 << 40, &mut draws))
        .collect();
    // One tick more at each end: no liquidity, and the walk has an end.
    for (array, place, tick) in [(0, 59, -25_081i32), (4, 0, -25_380)] {
        let at = 44 + place * 168;
        arrays[array][at..at + 4].copy_from_slice(&tick.to_le_bytes());
        arrays[array][at + 20] = 1;
    }
    let pool = priced(POOL, -25_200, price_in(-25_200, &mut Draws(3)), 1 << 50);
    let pool = spaced(&pool, 1, &[-423, -419]);
    let (chain, key) = chain_of(&pool, CONFIG, EXTENSION, MINTS, &arrays);
    let extension = crate::program::bitmap_extension(&key).unwrap();
    let mut pool = followed(&chain, key);
    pool.work_out(&But(&chain, extension, 7));
    let state = pool.state().clone();
    let clock = Clock {
        slot: 1,
        unix_timestamp: *clocks(&state).last().unwrap(),
        epoch: 1,
    };
    let mut not_held = 0;
    for input in [state.token_mint_0, state.token_mint_1] {
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            for amount in [1u64 << 30, u64::MAX] {
                let ask = |moment| {
                    pool.quote(&Query {
                        accounts: &But(&chain, extension, moment),
                        clock: &clock,
                        input,
                        amount,
                        mode,
                        walk: Arrays::WIDEST,
                    })
                };
                let loops = ask(0);
                not_held += usize::from(loops == Err(Refusal::NotHeld(extension)));
                assert_eq!(ask(7), loops, "{mode:?} {amount}");
            }
        }
    }
    assert!(not_held > 1, "{not_held} refused for the extension");
}
