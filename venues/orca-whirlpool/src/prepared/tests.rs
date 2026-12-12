//! **A walk of what was worked out answers as the walk of the bytes**, to
//! the atom: every quote and every spot answer of a pool, both ways, both
//! modes, at walks of one array to the widest, at drawn amounts and at
//! amounts that cross every tick and end at and past the last one; on the
//! recorded pools, on the recorded pools priced elsewhere, on arrays drawn
//! at random in both layouts, with ranges of no liquidity and places that
//! do not read, and at both ends of the scale. The same pool answers each
//! question twice: on the accounts it was opened on, where its walks read
//! what it worked out, and on the same accounts copied, each to bytes of
//! its own, where they read the bytes.

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_venue::{Account, Accounts, Address, Clock, Held, Mode, Pool, Query, Walk};

use crate::accounts::{pool_of, PoolState, TickArray};
use crate::count::places_read;
use crate::pool::Whirlpool;
use crate::program::{self, account, PROGRAM};
use crate::tick::{array_span, sqrt_price_at_tick, MAX_TICK, MIN_TICK, TICKS_PER_ARRAY};

/// A recorded pool: its account, its oracle where it has one, its
/// arrays, its two mints.
pub(crate) struct Recorded {
    pub(crate) pool: &'static [u8],
    pub(crate) oracle: Option<&'static [u8]>,
    pub(crate) arrays: &'static [&'static [u8]],
    pub(crate) mints: [&'static [u8]; 2],
}

pub(crate) const STABLE: Recorded = Recorded {
    pool: include_bytes!("../../tests/data/stable/pool.bin"),
    oracle: None,
    arrays: &[
        include_bytes!("../../tests/data/stable/tick-array_-176.bin"),
        include_bytes!("../../tests/data/stable/tick-array_-88.bin"),
        include_bytes!("../../tests/data/stable/tick-array_0.bin"),
        include_bytes!("../../tests/data/stable/tick-array_88.bin"),
        include_bytes!("../../tests/data/stable/tick-array_176.bin"),
    ],
    mints: [
        include_bytes!("../../tests/data/stable/mint-a.bin"),
        include_bytes!("../../tests/data/stable/mint-b.bin"),
    ],
};

pub(crate) const ADAPTIVE: Recorded = Recorded {
    pool: include_bytes!("../../tests/data/adaptive/pool.bin"),
    oracle: Some(include_bytes!("../../tests/data/adaptive/oracle.bin")),
    arrays: &[
        include_bytes!("../../tests/data/adaptive/tick-array_-50688.bin"),
        include_bytes!("../../tests/data/adaptive/tick-array_-42240.bin"),
        include_bytes!("../../tests/data/adaptive/tick-array_-33792.bin"),
        include_bytes!("../../tests/data/adaptive/tick-array_-25344.bin"),
        include_bytes!("../../tests/data/adaptive/tick-array_-16896.bin"),
    ],
    mints: [
        include_bytes!("../../tests/data/adaptive/mint-a.bin"),
        include_bytes!("../../tests/data/adaptive/mint-b.bin"),
    ],
};

pub(crate) const TRANSFER_FEE: Recorded = Recorded {
    pool: include_bytes!("../../tests/data/transfer-fee/pool.bin"),
    oracle: Some(include_bytes!("../../tests/data/transfer-fee/oracle.bin")),
    arrays: &[
        include_bytes!("../../tests/data/transfer-fee/tick-array_22528.bin"),
        include_bytes!("../../tests/data/transfer-fee/tick-array_45056.bin"),
        include_bytes!("../../tests/data/transfer-fee/tick-array_67584.bin"),
        include_bytes!("../../tests/data/transfer-fee/tick-array_90112.bin"),
        include_bytes!("../../tests/data/transfer-fee/tick-array_112640.bin"),
    ],
    mints: [
        include_bytes!("../../tests/data/transfer-fee/mint-a.bin"),
        include_bytes!("../../tests/data/transfer-fee/mint-b.bin"),
    ],
};

pub(crate) const SPLASH: Recorded = Recorded {
    pool: include_bytes!("../../tests/data/splash/pool.bin"),
    oracle: None,
    arrays: &[
        include_bytes!("../../tests/data/splash/tick-array_-2894848.bin"),
        include_bytes!("../../tests/data/splash/tick-array_0.bin"),
    ],
    mints: [
        include_bytes!("../../tests/data/splash/mint-a.bin"),
        include_bytes!("../../tests/data/splash/mint-b.bin"),
    ],
};

pub(crate) const ABSENT_ARRAYS: Recorded = Recorded {
    pool: include_bytes!("../../tests/data/absent-arrays/pool.bin"),
    oracle: None,
    arrays: &[
        include_bytes!("../../tests/data/absent-arrays/tick-array_49984.bin"),
        include_bytes!("../../tests/data/absent-arrays/tick-array_50688.bin"),
    ],
    mints: [
        include_bytes!("../../tests/data/absent-arrays/mint-a.bin"),
        include_bytes!("../../tests/data/absent-arrays/mint-b.bin"),
    ],
};

/// What a caller holds: the accounts given, and nothing else on chain.
#[derive(Clone, Default)]
pub(crate) struct Chain(pub(crate) HashMap<Address, Account>);

impl Accounts for Chain {
    fn get(&self, key: &Address) -> Held {
        self.0
            .get(key)
            .map_or(Held::Absent, |account| Held::Present(account.clone()))
    }
}

impl Chain {
    pub(crate) fn put(&mut self, key: Address, owner: Address, data: &[u8]) {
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

/// The pool whose arrays `arrays` are, its account `pool`, with its
/// oracle and its mints, each at its address: a mint longer than one
/// without extensions is Token-2022's.
pub(crate) fn chain_of(
    pool: &[u8],
    oracle: Option<&[u8]>,
    mints: [&[u8]; 2],
    arrays: &[Vec<u8>],
) -> (Chain, Address) {
    let key = pool_of(&arrays[0]).unwrap();
    let state = PoolState::decode(pool).unwrap();
    let mut chain = Chain::default();
    chain.put(key, PROGRAM, pool);
    if let Some(oracle) = oracle {
        chain.put(program::oracle(&key).unwrap().0, PROGRAM, oracle);
    }
    for (mint, bytes) in [state.token_mint_a, state.token_mint_b].iter().zip(mints) {
        let owner = if bytes.len() == 82 {
            TOKEN_PROGRAM
        } else {
            TOKEN_2022_PROGRAM
        };
        chain.put(*mint, owner, bytes);
    }
    for array in arrays {
        let start = TickArray::decode(array).unwrap().start_tick;
        chain.put(program::tick_array(&key, start).unwrap().0, PROGRAM, array);
    }
    (chain, key)
}

pub(crate) fn recorded(case: &Recorded) -> (Chain, Address) {
    let arrays: Vec<Vec<u8>> = case.arrays.iter().map(|a| a.to_vec()).collect();
    chain_of(case.pool, case.oracle, case.mints, &arrays)
}

/// **The pool at `key` as a follower holds it**: opened, its list read
/// (which keeps the addresses of its arrays), and opened again, which
/// works out the arrays its walks come to.
pub(crate) fn followed(chain: &Chain, key: Address) -> Whirlpool {
    let opened = Whirlpool::at(key, chain).unwrap();
    let state = opened.state().clone();
    for mint in [state.token_mint_a, state.token_mint_b] {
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
/// `drawn` drawn.
fn amounts(draws: &mut Draws, drawn: usize) -> Vec<u64> {
    let mut amounts = vec![1, 2, 3, 7, u64::MAX / 2, u64::MAX];
    amounts.extend((0..=19).map(|k| 10u64.pow(k)));
    amounts.extend((0..drawn).map(|_| draws.amount()));
    amounts
}

/// What the questions were answered with: how many quotes had a number,
/// and the most turns one walked.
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
/// and at `clocks`; with what the answers were.
fn seen(pool: &Whirlpool, chain: &Chain, amounts: &[u64], clocks: &[i64]) -> (Vec<String>, Seen) {
    let copy = chain.copied();
    let state = pool.state();
    let mut differ = Vec::new();
    let mut seen = Seen::default();
    for unix in clocks {
        let clock = Clock {
            slot: 1,
            unix_timestamp: *unix,
            epoch: 1_089,
        };
        for input in [state.token_mint_a, state.token_mint_b] {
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
    (differ, seen)
}

fn differences(pool: &Whirlpool, chain: &Chain, amounts: &[u64], clocks: &[i64]) -> Vec<String> {
    seen(pool, chain, amounts, clocks).0
}

/// How many of the arrays `pool` worked out its walks read on `chain`
/// from what was worked out: those whose account there is the one.
fn taken(pool: &Whirlpool, chain: &Chain) -> usize {
    let spacing = pool.state().tick_spacing;
    let span = array_span(spacing);
    chain
        .0
        .values()
        .filter_map(|account| {
            let array = TickArray::decode(&account.data)?;
            let index = array.start_tick.checked_div(span)?;
            pool.prepared().of(index, spacing, account)
        })
        .count()
}

/// The clocks a pool is asked at: its last update, and later.
fn clocks_of(state: &PoolState) -> Vec<i64> {
    let base = state.reward_last_updated_timestamp.max(1_794_922_886) as i64;
    vec![base, base + 30, base + 1_000, base + 100_000]
}

/// Holds `pool` on `chain`: its walks read what it worked out of
/// `worked` arrays there and of none on the copy, and every answer is the
/// one of the bytes.
fn holds(pool: &Whirlpool, chain: &Chain, worked: usize, draws: &mut Draws, drawn: usize) -> Seen {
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

/// **The recorded pools**: a stable pair on five arrays, a pool with an
/// adaptive fee, one whose second mint withholds on every transfer, one
/// that spans the whole scale, and one whose price is in an array the
/// chain does not have.
#[test]
fn on_the_recorded_pools_what_was_worked_out_answers_as_the_bytes() {
    let mut draws = Draws(0x9e37_79b9_7f4a_7c15);
    let mut numbers = 0;
    let mut most_turns = 0;
    for (case, worked) in [
        (STABLE, 5),
        (ADAPTIVE, 5),
        (TRANSFER_FEE, 5),
        (SPLASH, 2),
        (ABSENT_ARRAYS, 2),
    ] {
        let (chain, key) = recorded(&case);
        let seen = holds(&followed(&chain, key), &chain, worked, &mut draws, 200);
        numbers += seen.numbers;
        most_turns = most_turns.max(seen.most_turns);
    }
    assert!(
        numbers > 10_000 && most_turns > 20,
        "{numbers} {most_turns}"
    );
}

// --- states made from the recorded ones -----------------------------------------

/// `pool` priced at `sqrt_price` in tick `tick`, with `liquidity` in
/// range, at a tick spacing of `spacing`.
pub(crate) fn priced(
    pool: &[u8],
    spacing: u16,
    tick: i32,
    sqrt_price: u128,
    liquidity: u128,
) -> Vec<u8> {
    let mut d = pool.to_vec();
    d[41..43].copy_from_slice(&spacing.to_le_bytes());
    d[49..65].copy_from_slice(&liquidity.to_le_bytes());
    d[65..81].copy_from_slice(&sqrt_price.to_le_bytes());
    d[81..85].copy_from_slice(&tick.to_le_bytes());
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

/// An array of the pool at `pool` starting at `start`, its ticks drawn:
/// of its 88 places about one in `sparse` initialized, its liquidity's
/// moves of any size; one array in four with a place that does not read;
/// in the fixed layout, or the dynamic one.
pub(crate) fn drawn_array(
    pool: Address,
    start: i32,
    sparse: u64,
    dynamic: bool,
    draws: &mut Draws,
) -> Vec<u8> {
    const TICK_LEN: usize = 113;
    let places = TICKS_PER_ARRAY as usize;
    let unread = (draws.below(4) == 0).then(|| draws.below(places as u64) as usize);
    let ticks: Vec<Option<i128>> = (0..places)
        .map(|_| {
            (draws.below(sparse) == 0).then(|| {
                let size = 1i128 << draws.below(80);
                (i128::from(draws.next()) % size) * if draws.below(2) == 0 { 1 } else { -1 }
            })
        })
        .collect();
    let mut d = Vec::new();
    if dynamic {
        d.extend_from_slice(&account::DYNAMIC_TICK_ARRAY);
        d.extend_from_slice(&start.to_le_bytes());
        d.extend_from_slice(pool.as_ref());
        let bitmap = ticks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.is_some())
            .fold(0u128, |bits, (at, _)| bits | 1 << at);
        d.extend_from_slice(&bitmap.to_le_bytes());
        for (at, tick) in ticks.iter().enumerate() {
            let byte = |initialized: bool| {
                if unread == Some(at) {
                    2
                } else {
                    u8::from(initialized)
                }
            };
            match tick {
                Some(net) => {
                    d.push(byte(true));
                    d.extend_from_slice(&net.to_le_bytes());
                    d.extend_from_slice(&[0xEE; TICK_LEN - 17]);
                }
                None => d.push(byte(false)),
            }
        }
    } else {
        d.extend_from_slice(&account::TICK_ARRAY);
        d.extend_from_slice(&start.to_le_bytes());
        for (at, tick) in ticks.iter().enumerate() {
            let mut bytes = [0u8; TICK_LEN];
            if let Some(net) = tick {
                bytes[0] = 1;
                bytes[1..17].copy_from_slice(&net.to_le_bytes());
            }
            if unread == Some(at) {
                bytes[0] = 7;
            }
            d.extend_from_slice(&bytes);
        }
        d.extend_from_slice(pool.as_ref());
    }
    d
}

/// **The recorded pools priced elsewhere and their arrays drawn**: the
/// stable pool and the one with the adaptive fee, their own arrays and
/// drawn ones of every density in both layouts, the price on a tick or
/// between two, with liquidity in range or none.
#[test]
fn on_drawn_arrays_what_was_worked_out_answers_as_the_bytes() {
    let mut draws = Draws(0x2545_f491_4f6c_dd1d);
    let (mut numbers, mut most_turns) = (0, 0);
    for round in 0..48 {
        let case = if round % 2 == 0 { &STABLE } else { &ADAPTIVE };
        let key = pool_of(case.arrays[0]).unwrap();
        let state = PoolState::decode(case.pool).unwrap();
        let spacing = state.tick_spacing;
        let span = array_span(spacing);
        let first = TickArray::decode(case.arrays[0]).unwrap().start_tick;
        let arrays: Vec<Vec<u8>> = if round < 8 {
            case.arrays.iter().map(|a| a.to_vec()).collect()
        } else {
            let sparse = [1, 2, 6, 20, 88][round % 5];
            (0..5)
                .map(|n| {
                    drawn_array(
                        key,
                        first + n * span,
                        sparse,
                        draws.below(2) == 0,
                        &mut draws,
                    )
                })
                .collect()
        };
        let tick = first - 3 + draws.below((5 * span + 6) as u64) as i32;
        let liquidity = match draws.below(4) {
            0 => 0,
            1 => u128::from(draws.next()),
            2 => u128::from(draws.next()) << draws.below(60),
            _ => state.liquidity,
        };
        let pool = priced(
            case.pool,
            spacing,
            tick,
            price_in(tick, &mut draws),
            liquidity,
        );
        let (chain, _) = chain_of(&pool, case.oracle, case.mints, &arrays);
        let pool = followed(&chain, key);
        let worked = pool.prepared().len();
        assert!(worked > 0);
        let seen = holds(&pool, &chain, worked, &mut draws, 24);
        numbers += seen.numbers;
        most_turns = most_turns.max(seen.most_turns);
    }
    assert!(
        numbers > 10_000 && most_turns > 50,
        "{numbers} {most_turns}"
    );
}

/// **At both ends of the scale**: the stable pool at a tick spacing of
/// 64, priced in its lowest arrays and in its highest, ticks drawn; the
/// walks reach the end of the scale, and the arrays past it, which the
/// pool does not have.
#[test]
fn at_the_ends_of_the_scale_what_was_worked_out_answers_as_the_bytes() {
    let mut draws = Draws(0x0123_4567_89ab_cdef);
    let key = pool_of(STABLE.arrays[0]).unwrap();
    let spacing = 64;
    let span = array_span(spacing);
    let mut numbers = 0;
    for round in 0..16 {
        let (lowest, tick) = if round % 2 == 0 {
            (
                MIN_TICK.div_euclid(span),
                MIN_TICK + draws.below(3 * span as u64) as i32,
            )
        } else {
            (
                MAX_TICK.div_euclid(span) - 2,
                MAX_TICK - 1 - draws.below(3 * span as u64) as i32,
            )
        };
        let sparse = [1, 3, 10, 30][round % 4];
        let arrays: Vec<Vec<u8>> = (lowest..lowest + 3)
            .map(|index| drawn_array(key, index * span, sparse, draws.below(2) == 0, &mut draws))
            .collect();
        let liquidity = u128::from(draws.next()) << draws.below(64);
        let pool = priced(
            STABLE.pool,
            spacing,
            tick,
            price_in(tick, &mut draws),
            liquidity,
        );
        let (chain, _) = chain_of(&pool, None, STABLE.mints, &arrays);
        let pool = followed(&chain, key);
        let worked = pool.prepared().len();
        assert!(worked > 0);
        numbers += holds(&pool, &chain, worked, &mut draws, 24).numbers;
    }
    assert!(numbers > 1_000, "{numbers}");
}

// --- what the tests see ---------------------------------------------------------

/// **A tick worked out one off is seen**: the stable recorded pool
/// priced a place under an initialized tick of its array, that tick put
/// one place lower in what was worked out (the place of the price, which
/// a walk down crosses and a walk up passes), and then, apart, given the
/// price of the tick a place under it: the answers differ from the
/// bytes'. What the tests above hold would fail on either.
#[test]
fn a_tick_worked_out_one_off_is_seen() {
    let state = PoolState::decode(STABLE.pool).unwrap();
    let spacing = state.tick_spacing;
    let index = state.tick_current.div_euclid(array_span(spacing));
    let (chain, key) = recorded(&STABLE);
    let ahead = followed(&chain, key)
        .prepared()
        .arc(index)
        .unwrap()
        .places_of()
        .iter()
        .find(|p| p.place > 0)
        .unwrap()
        .tick;
    let tick = ahead - i32::from(spacing);
    let pool = priced(
        STABLE.pool,
        spacing,
        tick,
        sqrt_price_at_tick(tick).unwrap(),
        state.liquidity,
    );
    let arrays: Vec<Vec<u8>> = STABLE.arrays.iter().map(|a| a.to_vec()).collect();
    let (chain, key) = chain_of(&pool, None, STABLE.mints, &arrays);
    let amounts = amounts(&mut Draws(7), 64);
    let clocks = clocks_of(&state);
    for spoil in [0, 1] {
        let mut pool = followed(&chain, key);
        assert!(differences(&pool, &chain, &amounts, &clocks).is_empty());
        let array = pool.prepared_mut().get_mut(index).unwrap();
        let p = array
            .places_mut()
            .iter_mut()
            .find(|p| p.tick == ahead)
            .unwrap();
        match spoil {
            0 => p.place -= 1,
            _ => p.sqrt = sqrt_price_at_tick(p.tick - i32::from(spacing)).unwrap(),
        }
        assert!(
            !differences(&pool, &chain, &amounts, &clocks).is_empty(),
            "spoil {spoil}"
        );
    }
}

/// **An array written since is read from its bytes, and worked out again
/// when the pool is opened again**: the stable recorded pool followed,
/// then its arrays written one at a time with drawn ticks at the same
/// addresses. The pool of before answers on the new accounts as their
/// bytes say; opened again, it keeps what it worked out of the arrays not
/// written, the same allocations, and works the written one out anew.
#[test]
fn an_array_written_since_is_read_from_its_bytes() {
    let mut draws = Draws(0x51_7cc1_b727_220a);
    let (chain, key) = recorded(&STABLE);
    let before = followed(&chain, key);
    let worked = before.prepared().len();
    let span = array_span(before.state().tick_spacing);
    for written in STABLE.arrays {
        let start = TickArray::decode(written).unwrap().start_tick;
        if before.prepared().arc(start.div_euclid(span)).is_none() {
            continue;
        }
        let mut now = chain.clone();
        let array = drawn_array(key, start, 3, false, &mut draws);
        now.put(program::tick_array(&key, start).unwrap().0, PROGRAM, &array);
        assert_eq!(taken(&before, &now), worked - 1);
        let amounts = amounts(&mut draws, 32);
        let differ = differences(&before, &now, &amounts, &clocks_of(before.state()));
        assert!(differ.is_empty(), "{:#?}", &differ[..differ.len().min(8)]);
        let again = before.again(&now).unwrap();
        holds(&again, &now, worked, &mut draws, 32);
        let same = STABLE
            .arrays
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
        assert_eq!(same, worked - 1, "array at {start}");
    }
}

/// **What a pool worked out is counted at what it holds**: 48 bytes a
/// place, 56 an array with its reference counts, 48 for the list's
/// room; the stable recorded pool's five arrays and their places, as
/// its state is counted ([`Pool::prepared_bytes`]).
#[cfg(target_pointer_width = "64")]
#[test]
fn what_was_worked_out_is_counted_at_what_it_holds() {
    use crate::prepared::{Placed, Prepared};
    assert_eq!(std::mem::size_of::<Placed>(), 48);
    assert_eq!(std::mem::size_of::<Prepared>() + 16, 56);
    let (chain, key) = recorded(&STABLE);
    let pool = followed(&chain, key);
    let places: usize = STABLE
        .arrays
        .iter()
        .map(|a| {
            let array = TickArray::decode(a).unwrap();
            (0..TICKS_PER_ARRAY as usize)
                .filter(|p| !matches!(array.tick(*p), Some(None)))
                .count()
        })
        .sum();
    assert!(places > 10);
    assert_eq!(pool.prepared_bytes(), (48 + 5 * 56 + 48 * places) as u64);
}
