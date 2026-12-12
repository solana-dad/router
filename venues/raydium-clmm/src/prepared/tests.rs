//! **A walk of what was worked out answers as the walk of the bytes**, to
//! the atom: every quote and every spot answer of a pool, both ways, both
//! modes, at walks of one array to the widest, at drawn amounts and at
//! amounts that cross every tick, end at and past the last one and stop
//! at the end of the scale; on the recorded pools, on the recorded pool
//! priced elsewhere, on arrays drawn at random with ranges of no
//! liquidity, limit orders and orders that do not fit a u64, and at both
//! ends of the scale. The same pool answers each question twice: on the
//! accounts it was opened on, where its walks read what it worked out,
//! and on the same accounts copied, each to bytes of its own, where they
//! read the bytes.

use std::collections::HashMap;
use std::sync::Arc;

use dad_num::cl::{MAX_TICK, MIN_TICK};
use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{Account, Accounts, Address, Clock, Held, Mode, Pool, Query, Walk};

use crate::accounts::{pool_of, PoolState, TickArray, TICKS_PER_ARRAY};
use crate::count::places_read;
use crate::pool::Clmm;
use crate::program::{self, PROGRAM};
use crate::tick::sqrt_price_at_tick;

pub(crate) const POOL: &[u8] = include_bytes!("../../tests/data/pool.bin");
pub(crate) const CONFIG: &[u8] = include_bytes!("../../tests/data/amm-config.bin");
pub(crate) const EXTENSION: &[u8] = include_bytes!("../../tests/data/bitmap-extension.bin");
pub(crate) const MINTS: [&[u8]; 2] = [
    include_bytes!("../../tests/data/mint-0.bin"),
    include_bytes!("../../tests/data/mint-1.bin"),
];
pub(crate) const ARRAYS: [&[u8]; 5] = [
    include_bytes!("../../tests/data/tick-array_-25140.bin"),
    include_bytes!("../../tests/data/tick-array_-25200.bin"),
    include_bytes!("../../tests/data/tick-array_-25260.bin"),
    include_bytes!("../../tests/data/tick-array_-25320.bin"),
    include_bytes!("../../tests/data/tick-array_-25380.bin"),
];

/// A recorded pool with the one array around its price: its pool, fee
/// config, extension, mints and array.
pub(crate) struct Recorded {
    pub(crate) pool: &'static [u8],
    pub(crate) config: &'static [u8],
    pub(crate) extension: &'static [u8],
    pub(crate) mints: [&'static [u8]; 2],
    pub(crate) array: &'static [u8],
}

pub(crate) const DYNAMIC_FEE: Recorded = Recorded {
    pool: include_bytes!("../../tests/data/dynamic-fee/pool.bin"),
    config: include_bytes!("../../tests/data/dynamic-fee/amm-config.bin"),
    extension: include_bytes!("../../tests/data/dynamic-fee/bitmap-extension.bin"),
    mints: [
        include_bytes!("../../tests/data/dynamic-fee/mint-0.bin"),
        include_bytes!("../../tests/data/dynamic-fee/mint-1.bin"),
    ],
    array: include_bytes!("../../tests/data/dynamic-fee/tick-array_108000.bin"),
};

pub(crate) const FEE_ON_TOKEN_0: Recorded = Recorded {
    pool: include_bytes!("../../tests/data/fee-on-token-0/pool.bin"),
    config: include_bytes!("../../tests/data/fee-on-token-0/amm-config.bin"),
    extension: include_bytes!("../../tests/data/fee-on-token-0/bitmap-extension.bin"),
    mints: [
        include_bytes!("../../tests/data/fee-on-token-0/mint-0.bin"),
        include_bytes!("../../tests/data/fee-on-token-0/mint-1.bin"),
    ],
    array: include_bytes!("../../tests/data/fee-on-token-0/tick-array_28800.bin"),
};

/// What a caller holds.
#[derive(Clone, Default)]
pub(crate) struct Chain(HashMap<Address, Account>);

impl Accounts for Chain {
    fn get(&self, key: &Address) -> Held {
        self.0
            .get(key)
            .map_or(Held::NotHeld, |account| Held::Present(account.clone()))
    }
}

impl Chain {
    fn put(&mut self, key: Address, owner: Address, data: &[u8]) {
        self.0.insert(
            key,
            Account {
                data: Arc::from(data),
                owner,
                lamports: 1,
            },
        );
    }

    /// The same accounts, the bytes of each copied to a place of their
    /// own: none is one a pool worked out an array from.
    fn copied(&self) -> Chain {
        Chain(
            self.0
                .iter()
                .map(|(key, account)| {
                    let data: Arc<[u8]> = Arc::from(account.data.to_vec());
                    (*key, Account { data, ..*account })
                })
                .collect(),
        )
    }
}

/// The pool whose arrays `arrays` are, its account `pool`, with its fee
/// config, its extension and its mints, each at its address.
pub(crate) fn chain_of(
    pool: &[u8],
    config: &[u8],
    extension: &[u8],
    mints: [&[u8]; 2],
    arrays: &[Vec<u8>],
) -> (Chain, Address) {
    let key = pool_of(&arrays[0]).unwrap();
    let state = PoolState::decode(pool).unwrap();
    let mut chain = Chain::default();
    chain.put(key, PROGRAM, pool);
    chain.put(state.amm_config, PROGRAM, config);
    chain.put(program::bitmap_extension(&key).unwrap(), PROGRAM, extension);
    chain.put(state.token_mint_0, TOKEN_PROGRAM, mints[0]);
    chain.put(state.token_mint_1, TOKEN_PROGRAM, mints[1]);
    for array in arrays {
        let start = TickArray::decode(array).unwrap().start_tick;
        chain.put(program::tick_array(&key, start).unwrap(), PROGRAM, array);
    }
    (chain, key)
}

/// **The pool at `key` as a follower holds it**: opened, its list read
/// (which keeps the addresses of its arrays), and opened again, which
/// works out the arrays its walks come to.
pub(crate) fn followed(chain: &Chain, key: Address) -> Clmm {
    let opened = Clmm::open(crate::MODULE, key, chain, None).unwrap();
    let state = opened.state().clone();
    for mint in [state.token_mint_0, state.token_mint_1] {
        opened.reads(&mint, Walk::WIDEST, chain);
    }
    opened.again(chain).unwrap()
}

/// A generator of numbers: the same ones every run.
pub(crate) struct Draws(pub(crate) u64);

impl Draws {
    pub(crate) fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// Up to `n` (excluded).
    pub(crate) fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }

    /// An amount of any size: its bits drawn, then the amount.
    fn amount(&mut self) -> u64 {
        let bits = self.below(64) as u32;
        (self.next() >> (63 - bits)).max(1)
    }
}

/// The amounts every pool is asked: the ends, the powers of ten, and
/// `draws` drawn.
fn amounts(draws: &mut Draws, drawn: usize) -> Vec<u64> {
    let mut amounts = vec![1, 2, 3, 7, u64::MAX / 2, u64::MAX];
    amounts.extend((0..=19).map(|k| 10u64.pow(k)));
    amounts.extend((0..drawn).map(|_| draws.amount()));
    amounts
}

/// What the questions of [`differences`] were answered with: how many
/// quotes had a number, and the most turns one walked.
#[derive(Debug, Default)]
struct Seen {
    numbers: usize,
    most_turns: u16,
    /// The places of arrays the walks read from bytes: on the accounts
    /// the pool was opened on, and on the copy.
    read: (u64, u64),
}

/// **The answers of `pool` that differ between the accounts `chain` and
/// the same copied**: every quote and spot answer, both ways, both modes,
/// at the widest walk and at walks of one to three arrays, at `amounts`
/// and at `clocks`.
fn differences(pool: &Clmm, chain: &Chain, amounts: &[u64], clocks: &[i64]) -> Vec<String> {
    seen(pool, chain, amounts, clocks).0
}

/// [`differences`], with what the answers were.
fn seen(pool: &Clmm, chain: &Chain, amounts: &[u64], clocks: &[i64]) -> (Vec<String>, Seen) {
    let copy = chain.copied();
    let state = pool.state();
    let mut differ = Vec::new();
    let mut seen = Seen::default();
    let mut asked = 0usize;
    for unix in clocks {
        let clock = Clock {
            slot: 1,
            unix_timestamp: *unix,
            epoch: 1,
        };
        for input in [state.token_mint_0, state.token_mint_1] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                for walk in [Walk::WIDEST, Walk(1), Walk(2), Walk(3)] {
                    for amount in amounts {
                        let ask = |accounts: &Chain| {
                            let q = Query {
                                accounts,
                                clock: &clock,
                                input,
                                amount: *amount,
                                mode,
                                walk,
                            };
                            (pool.quote(&q), pool.at_spot(&q))
                        };
                        let before = places_read();
                        let prepared = ask(chain);
                        let between = places_read();
                        let bytes = ask(&copy);
                        seen.read.0 += between - before;
                        seen.read.1 += places_read() - between;
                        asked += 1;
                        if let Ok(quoted) = &prepared.0 {
                            seen.numbers += 1;
                            seen.most_turns = seen.most_turns.max(quoted.walk_steps.unwrap_or(0));
                        }
                        if prepared != bytes {
                            differ.push(format!(
                                "{input} {mode:?} {walk:?} {amount} at {unix}: {prepared:?} against {bytes:?}"
                            ));
                        }
                    }
                }
            }
        }
    }
    assert!(asked > 0);
    (differ, seen)
}

/// How many of the arrays `pool` worked out its walks read on `chain`
/// from what was worked out: those whose account there is the one.
fn taken(pool: &Clmm, chain: &Chain) -> usize {
    let span = pool.state().array_span();
    chain
        .0
        .values()
        .filter_map(|account| {
            let array = TickArray::decode(&account.data)?;
            let index = array.start_tick.checked_div(span)?;
            pool.prepared().of(&PROGRAM, index, span, account)
        })
        .count()
}

/// The clocks a pool is asked at: just past its opening and its dynamic
/// fee's last update, and later by the fee's periods.
fn clocks_of(state: &PoolState) -> Vec<i64> {
    let base = state
        .dynamic_fee
        .map_or(1_794_600_000, |fee| fee.last_update_timestamp)
        .max(state.open_time + 1) as i64;
    vec![base, base + 30, base + 1_000, base + 100_000]
}

/// Holds `pool` on `chain`: its walks read what it worked out of
/// `worked` arrays there and of none on the copy, and every answer is the
/// one of the bytes.
fn holds(pool: &Clmm, chain: &Chain, worked: usize, draws: &mut Draws, drawn: usize) -> Seen {
    assert_eq!(pool.prepared().len(), worked);
    assert_eq!(taken(pool, chain), worked);
    assert_eq!(taken(pool, &chain.copied()), 0);
    let (differ, seen) = seen(
        pool,
        chain,
        &amounts(draws, drawn),
        &clocks_of(pool.state()),
    );
    assert!(differ.is_empty(), "{:#?}", &differ[..differ.len().min(8)]);
    // Every walk on the accounts the pool was opened on read what it
    // worked out, and the same walks on the copy read the bytes.
    assert_eq!(seen.read.0, 0, "{seen:?}");
    assert!(seen.read.1 > 0, "{seen:?}");
    seen
}

pub(crate) fn recorded_arrays() -> Vec<Vec<u8>> {
    ARRAYS.iter().map(|a| a.to_vec()).collect()
}

/// **The recorded pools**: the dense one with its five arrays, the one of
/// a dynamic fee and limit orders, and the one that takes its fee from
/// token 0, each with what was recorded of it.
#[test]
fn on_the_recorded_pools_what_was_worked_out_answers_as_the_bytes() {
    let mut draws = Draws(0x9e37_79b9_7f4a_7c15);
    let (chain, key) = chain_of(POOL, CONFIG, EXTENSION, MINTS, &recorded_arrays());
    let dense = holds(&followed(&chain, key), &chain, 5, &mut draws, 200);
    // Walks of a hundred turns and more across the five arrays.
    assert!(dense.numbers > 5_000 && dense.most_turns > 100, "{dense:?}");
    for case in [DYNAMIC_FEE, FEE_ON_TOKEN_0] {
        let (chain, key) = chain_of(
            case.pool,
            case.config,
            case.extension,
            case.mints,
            &[case.array.to_vec()],
        );
        let seen = holds(&followed(&chain, key), &chain, 1, &mut draws, 200);
        assert!(seen.numbers > 500, "{seen:?}");
    }
}

// --- states made from the recorded ones -----------------------------------------

/// `pool` priced at `sqrt_price` in tick `tick`, with `liquidity` in
/// range.
pub(crate) fn priced(pool: &[u8], tick: i32, sqrt_price: u128, liquidity: u128) -> Vec<u8> {
    let mut d = pool.to_vec();
    d[237..253].copy_from_slice(&liquidity.to_le_bytes());
    d[253..269].copy_from_slice(&sqrt_price.to_le_bytes());
    d[269..273].copy_from_slice(&tick.to_le_bytes());
    d
}

/// A price in `tick`: on it, or drawn between it and the next.
pub(crate) fn price_in(tick: i32, draws: &mut Draws) -> u128 {
    let low = sqrt_price_at_tick(tick.clamp(MIN_TICK, MAX_TICK)).unwrap();
    let high = sqrt_price_at_tick((tick + 1).clamp(MIN_TICK, MAX_TICK)).unwrap();
    if draws.below(3) == 0 || high <= low {
        low
    } else {
        low + u128::from(draws.next()) % (high - low)
    }
}

/// Writes the tick at place `i` of `array`.
fn write_tick(array: &mut [u8], i: usize, tick: i32, net: i128, gross: u128, orders: (u64, u64)) {
    let at = 44 + i * 168;
    array[at..at + 4].copy_from_slice(&tick.to_le_bytes());
    array[at + 4..at + 20].copy_from_slice(&net.to_le_bytes());
    array[at + 20..at + 36].copy_from_slice(&gross.to_le_bytes());
    array[at + 124..at + 132].copy_from_slice(&orders.0.to_le_bytes());
    array[at + 132..at + 140].copy_from_slice(&orders.1.to_le_bytes());
}

/// `array` with its ticks drawn: of its sixty places about one in
/// `sparse` initialized, its liquidity's moves of any size, about one
/// tick in eight with limit orders, one in a hundred with orders past a
/// u64; the place's tick its own (`start` and `spacing`).
pub(crate) fn drawn_array(
    array: &[u8],
    start: i32,
    spacing: i32,
    sparse: u64,
    draws: &mut Draws,
) -> Vec<u8> {
    let mut d = array.to_vec();
    d[40..44].copy_from_slice(&start.to_le_bytes());
    for i in 0..TICKS_PER_ARRAY as usize {
        let tick = start + i as i32 * spacing;
        if draws.below(sparse) != 0 {
            write_tick(&mut d, i, tick, 0, 0, (0, 0));
            continue;
        }
        let size = 1i128 << draws.below(70);
        let net = (i128::from(draws.next()) % size) * if draws.below(2) == 0 { 1 } else { -1 };
        let gross = net.unsigned_abs() + u128::from(draws.below(3));
        let orders = match draws.below(100) {
            0 => (u64::MAX, 1 + draws.below(10)),
            1..=12 => (draws.amount() >> draws.below(40), draws.below(1_000)),
            _ => (0, 0),
        };
        write_tick(&mut d, i, tick, net, gross, orders);
    }
    d
}

/// **The recorded pool priced elsewhere and its arrays drawn**: its own
/// arrays and their ticks, and drawn ones of every density, the price on
/// a tick or between two, with liquidity in range or none.
#[test]
fn on_drawn_arrays_what_was_worked_out_answers_as_the_bytes() {
    let mut draws = Draws(0x2545_f491_4f6c_dd1d);
    let low = -25_380;
    let high = -25_081;
    let (mut numbers, mut most_turns) = (0, 0);
    for round in 0..48 {
        let arrays = if round < 12 {
            recorded_arrays()
        } else {
            let sparse = [1, 2, 6, 20, 60][round % 5];
            (0..5)
                .map(|n| {
                    let start = low + 60 * n;
                    drawn_array(ARRAYS[4 - n as usize], start, 1, sparse, &mut draws)
                })
                .collect()
        };
        let tick = low - 3 + draws.below((high - low + 7) as u64) as i32;
        let liquidity = match draws.below(4) {
            0 => 0,
            1 => u128::from(draws.next()),
            2 => u128::from(draws.next()) << draws.below(60),
            _ => PoolState::decode(POOL).unwrap().liquidity,
        };
        let pool = priced(POOL, tick, price_in(tick, &mut draws), liquidity);
        let (chain, key) = chain_of(&pool, CONFIG, EXTENSION, MINTS, &arrays);
        let seen = holds(&followed(&chain, key), &chain, 5, &mut draws, 24);
        numbers += seen.numbers;
        most_turns = most_turns.max(seen.most_turns);
    }
    assert!(
        numbers > 10_000 && most_turns > 100,
        "{numbers} {most_turns}"
    );
}

/// `pool` at a tick spacing of `spacing`, its own bitmap naming the
/// arrays of `indices` and no other.
pub(crate) fn spaced(pool: &[u8], spacing: u16, indices: &[i32]) -> Vec<u8> {
    let mut d = pool.to_vec();
    d[235..237].copy_from_slice(&spacing.to_le_bytes());
    let mut bitmap = [0u64; 16];
    for index in indices {
        let bit = (index + 512) as usize;
        bitmap[bit / 64] |= 1 << (bit % 64);
    }
    for (w, word) in bitmap.iter().enumerate() {
        d[904 + 8 * w..912 + 8 * w].copy_from_slice(&word.to_le_bytes());
    }
    d
}

/// **At both ends of the scale**: a pool of a spacing of 60 priced in its
/// lowest array and in its highest, ticks drawn up to and past the ends;
/// the walks reach the end of the scale, where the program stops a swap.
#[test]
fn at_the_ends_of_the_scale_what_was_worked_out_answers_as_the_bytes() {
    let mut draws = Draws(0x0123_4567_89ab_cdef);
    let span = 60 * TICKS_PER_ARRAY;
    let mut numbers = 0;
    for round in 0..16 {
        let (index, other, tick) = if round % 2 == 0 {
            let index = MIN_TICK.div_euclid(span);
            (index, index + 1, MIN_TICK + draws.below(4_000) as i32)
        } else {
            let index = MAX_TICK.div_euclid(span);
            (index, index - 1, MAX_TICK - 1 - draws.below(4_000) as i32)
        };
        let sparse = [1, 3, 10, 30][round % 4];
        let arrays: Vec<Vec<u8>> = [index, other]
            .iter()
            .map(|i| drawn_array(ARRAYS[0], i * span, 60, sparse, &mut draws))
            .collect();
        let liquidity = u128::from(draws.next()) << draws.below(64);
        let pool = spaced(
            &priced(POOL, tick, price_in(tick, &mut draws), liquidity),
            60,
            &[index, other],
        );
        let (chain, key) = chain_of(&pool, CONFIG, EXTENSION, MINTS, &arrays);
        // The price is in one of the two arrays: a walk comes to both,
        // one way or the other.
        let seen = holds(&followed(&chain, key), &chain, 2, &mut draws, 24);
        numbers += seen.numbers;
    }
    assert!(numbers > 1_000, "{numbers}");
}

// --- what the tests see ---------------------------------------------------------

/// **A tick worked out one off is seen**: the dense recorded pool, the
/// first tick ahead of its price downward moved by one in what was
/// worked out, and then, apart, given the price of the tick under it:
/// the answers differ from the bytes'. What the tests above hold would
/// fail on either.
#[test]
fn a_tick_worked_out_one_off_is_seen() {
    let (chain, key) = chain_of(POOL, CONFIG, EXTENSION, MINTS, &recorded_arrays());
    let state = PoolState::decode(POOL).unwrap();
    let span = state.array_span();
    let index = state.tick_current.div_euclid(span);
    let amounts = amounts(&mut Draws(7), 64);
    let clocks = clocks_of(&state);
    for spoil in [0, 1] {
        let mut pool = followed(&chain, key);
        assert!(differences(&pool, &chain, &amounts, &clocks).is_empty());
        let array = pool.prepared_mut().get_mut(index).unwrap();
        let ticks = array.ticks_mut();
        let ahead = ticks
            .iter()
            .rposition(|t| t.tick.tick <= state.tick_current)
            .unwrap();
        let t = &mut ticks[ahead];
        match spoil {
            0 => t.tick.tick -= 1,
            _ => t.sqrt = sqrt_price_at_tick(t.tick.tick - 1).unwrap(),
        }
        assert!(
            !differences(&pool, &chain, &amounts, &clocks).is_empty(),
            "spoil {spoil}"
        );
    }
}

/// **An array written since is read from its bytes, and worked out again
/// when the pool is opened again**: the dense recorded pool followed, then
/// its arrays written one at a time with drawn ticks at the same
/// addresses. The pool of before answers on the new accounts as their
/// bytes say; opened again, it keeps what it worked out of the arrays
/// not written, the same allocations, and works the written one out
/// anew.
#[test]
fn an_array_written_since_is_read_from_its_bytes() {
    let mut draws = Draws(0x51_7cc1_b727_220a);
    let arrays = recorded_arrays();
    let (chain, key) = chain_of(POOL, CONFIG, EXTENSION, MINTS, &arrays);
    let before = followed(&chain, key);
    let span = before.state().array_span();
    for written in 0..arrays.len() {
        let start = TickArray::decode(&arrays[written]).unwrap().start_tick;
        let mut now = chain.clone();
        let array = drawn_array(&arrays[written], start, 1, 3, &mut draws);
        now.put(program::tick_array(&key, start).unwrap(), PROGRAM, &array);
        // The pool of before, on accounts it did not work out the written
        // array from: four arrays read from what it worked out.
        assert_eq!(taken(&before, &now), 4);
        let amounts = amounts(&mut draws, 32);
        let differ = differences(&before, &now, &amounts, &clocks_of(before.state()));
        assert!(differ.is_empty(), "{:#?}", &differ[..differ.len().min(8)]);
        // Opened again: the four kept as they were, the written one anew.
        let again = before.again(&now).unwrap();
        holds(&again, &now, 5, &mut draws, 32);
        let same = arrays
            .iter()
            .map(|a| TickArray::decode(a).unwrap().start_tick.div_euclid(span))
            .filter(|index| {
                let (Some(old), Some(new)) =
                    (before.prepared().arc(*index), again.prepared().arc(*index))
                else {
                    return false;
                };
                Arc::ptr_eq(&old, &new)
            })
            .count();
        assert_eq!(same, 4, "array {written}");
    }
}

/// **What a pool worked out is counted at what it holds**: 80 bytes a
/// tick, 56 an array with its reference counts, 320 for the list's room;
/// the dense recorded pool's five arrays and their ticks, as its state
/// is counted ([`Pool::prepared_bytes`]).
#[cfg(target_pointer_width = "64")]
#[test]
fn what_was_worked_out_is_counted_at_what_it_holds() {
    use crate::prepared::{Prepared, Ticked};
    assert_eq!(std::mem::size_of::<Ticked>(), 80);
    assert_eq!(std::mem::size_of::<Prepared>() + 16, 56);
    let (chain, key) = chain_of(POOL, CONFIG, EXTENSION, MINTS, &recorded_arrays());
    let pool = followed(&chain, key);
    let ticks: usize = ARRAYS
        .iter()
        .map(|a| {
            let array = TickArray::decode(a).unwrap();
            (0..TICKS_PER_ARRAY as usize)
                .filter(|i| array.tick(*i).unwrap().is_initialized())
                .count()
        })
        .sum();
    assert!(ticks > 100);
    assert_eq!(pool.prepared_bytes(), (320 + 5 * 56 + 80 * ticks) as u64);
}

/// **The same bytes under another owner are answered as the bytes are**:
/// every tick array of the recorded pool handed with its own allocation
/// but owned by another program; what the pool worked out is not used,
/// and every quote and spot answer is the one its copied bytes give.
#[test]
fn the_same_bytes_under_another_owner_are_answered_as_the_bytes_are() {
    let mut draws = Draws(7);
    let arrays = recorded_arrays();
    let (chain, key) = chain_of(POOL, CONFIG, EXTENSION, MINTS, &arrays);
    let pool = followed(&chain, key);
    let mut now = chain.clone();
    let other = Address::new_from_array([9; 32]);
    for array in &arrays {
        let start = TickArray::decode(array).unwrap().start_tick;
        let at = program::tick_array(&key, start).unwrap();
        now.0.get_mut(&at).unwrap().owner = other;
    }
    let amounts = amounts(&mut draws, 16);
    let differ = differences(&pool, &now, &amounts, &clocks_of(pool.state()));
    assert!(
        differ.is_empty(),
        "{} differ: {:#?}",
        differ.len(),
        &differ[..differ.len().min(2)]
    );
}
