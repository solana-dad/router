//! **What a request spends on a market of real size, exactly**: the pool
//! quotes and spot answers of each ask of the market area
//! ([`dad_perf::router::market`]), searched and answered from the route
//! memo, held here; neither allocates once its buffers have grown.
//!
//! A coin with one pool costs that pool and the guard's forward answer, two
//! units, bought or sold, on a curve or on vaults: the first hub's 272
//! pools with the other hubs and 746 with its fifty deepest neighbours
//! are priced for none of it. A coin that trades with a second hub is
//! reached through every neighbour of the first that trades with that
//! hub too, each a route of three steps whose legs price the pools of
//! their pairs: 601 units; the coin reachable through every hub, 665
//! bought and 959 sold (493, 557 and 676 before the look at every
//! middle, whose routes beyond the tiers' lists are priced where they can
//! beat the best). The router's work, 1,024, cuts none of them.
//! Asked again, each is answered from the memo for the routes kept: 2
//! units, and 180 to 220 where a route kept crosses two hubs, whose leg is
//! priced whole with its outlier check.
//!
//! **What the search's buffers hold**, held too: 295,032 bytes after
//! every ask in one set of buffers, as a thread keeps them (170,600
//! before the look at every middle, whose lists and ceilings they hold).
//!
//! **The time, by hand** (`--release -- --ignored --nocapture`, a machine
//! with nothing else to do): each ask searched and answered from the memo
//! within the bars of [`BARS`] at the 99th percentile. The market's pools
//! are the kit's, whose quote is a few hundred nanoseconds where a
//! venue's is one to four microseconds: the bars hold the search's own
//! work, and the counts above are what a real market is held by.

#![forbid(unsafe_code)]

use std::time::Instant;

use dad_perf::ops::{Counts, Op};
use dad_perf::router::market::{self, BOUND, BOUND_ONE_POOL};
use dad_perf::router::search::Reads;
use dad_search::cache::RouteCache;
use dad_search::route::Scratch;

/// Each ask, what a search of it spends and what a hit of the memo does.
const SPENT: [(&str, u32, u32); 6] = [
    ("market.buy.one-pool", 2, 2),
    ("market.sell.one-pool", 2, 2),
    ("market.buy.curve", 2, 2),
    ("market.buy.two-hubs", 601, 220),
    ("market.buy.every-hub", 665, 180),
    ("market.sell.every-hub", 959, 216),
];

/// **Each ask spends the quotes held, under the bound, uncut**: a coin
/// with one pool its pool and the guard's answers, whatever the hub's
/// other pools; every ask less than the router's work.
#[test]
fn each_ask_spends_the_quotes_held_under_the_bound() {
    let market = market::market();
    let asks = market::asks();
    let names: Vec<&str> = asks.iter().map(|(name, _)| *name).collect();
    assert_eq!(names, SPENT.map(|(name, ..)| name));
    let mut wrong = Vec::new();
    for ((name, ask), (_, searched, _)) in asks.iter().zip(SPENT) {
        let answer = market::answer(&market, ask, None, &mut Scratch::new()).unwrap();
        let bound = if name.contains("one-pool") || name.contains("curve") {
            BOUND_ONE_POOL
        } else {
            BOUND
        };
        if answer.spent.quotes != searched
            || answer.spent.cut.is_some()
            || answer.spent.quotes > bound
        {
            wrong.push(format!("{name}: {:?}", answer.spent));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert_eq!((BOUND, BOUND_ONE_POOL), (1_024, 4));
}

/// **What each ask reads of the market**: the pools of its pairs and the
/// ranks of those of many, each once, the neighbours of a mint once, the
/// states it pins one by one, and those a leg holds together
/// ([`Market::hold`](dad_search::market::Market::hold)). A coin with one
/// pool is served on it first: its pair and the neighbours of its two
/// ends, no tier's lists (7 to 10 pairs and 4 neighbours' lists before
/// the one step was looked at first). An ask a longer route serves is
/// looked at on its pair's pools first, until the look at every middle
/// prices one route that pays more, then searched whole: a third more
/// states pinned for the coin reached through two hubs (887 before), a
/// fiftieth more for the others.
const READ: [(&str, Reads); 6] = [
    ("market.buy.one-pool", reads(1, 0, 2, 1, 1)),
    ("market.sell.one-pool", reads(1, 0, 2, 1, 1)),
    ("market.buy.curve", reads(1, 0, 2, 1, 1)),
    ("market.buy.two-hubs", reads(56, 22, 6, 1184, 430)),
    ("market.buy.every-hub", reads(88, 22, 9, 1295, 466)),
    ("market.sell.every-hub", reads(92, 22, 9, 2413, 533)),
];

const fn reads(pairs: u32, ranks: u32, nears: u32, pins: u32, held: u32) -> Reads {
    Reads {
        pairs,
        ranks,
        nears,
        pins,
        held,
    }
}

/// **Each ask reads of the market what is held**, however many legs cross
/// the same pair.
#[test]
fn each_ask_reads_each_list_once() {
    let market = market::market();
    let mut wrong = Vec::new();
    for ((name, ask), (held, want)) in market::asks().iter().zip(READ) {
        assert_eq!(*name, held);
        market.reads();
        market::answer(&market, ask, None, &mut Scratch::new()).unwrap();
        let read = market.reads();
        if read != want {
            wrong.push(format!("{name}: {read:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// **A question asked again is answered from the memo**, the same route
/// and the same amounts, for the quotes held: never more than its search.
#[test]
fn a_question_asked_again_is_answered_from_the_memo() {
    let market = market::market();
    let mut wrong = Vec::new();
    for ((name, ask), (_, searched, hit)) in market::asks().iter().zip(SPENT) {
        let memo = RouteCache::new(4);
        let mut scratch = Scratch::new();
        let first = market::answer(&market, ask, Some(&memo), &mut scratch).unwrap();
        let again = market::answer(&market, ask, Some(&memo), &mut scratch).unwrap();
        if (first.spent.memo, first.spent.quotes) != (false, searched)
            || (again.spent.memo, again.spent.quotes) != (true, hit)
            || hit > searched
            || again.routes != first.routes
            || (again.amount_in, again.amount_out) != (first.amount_in, first.amount_out)
        {
            wrong.push(format!("{name}: {:?} then {:?}", first.spent, again.spent));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// **What a thread that answered every ask keeps in its search
/// buffers.** One set of buffers searches every ask of the market, as a
/// thread's does: it holds 299,128 bytes at its capacities
/// ([`Scratch::held`]), and the allocator holds the same: every buffer
/// these asks grow is a list, the prices kept and the places that find
/// them among them, and the pairs the one step first looked at and did
/// not serve, 4,096. The largest ask alone grows 291,984 of them, a coin
/// with one pool, served on it first, 4,128. All of it is under a third of
/// what a thread of the router keeps between two requests
/// ([`dad_router::SEARCH_KEPT`]): no ask of this market has a thread
/// let its buffers go.
#[test]
fn the_buffers_a_thread_keeps_after_every_ask_hold_what_is_held() {
    let market = market::market();
    let asks = market::asks();
    let (scratch, allocated) = dad_perf::count::held(|| {
        let mut scratch = Scratch::new();
        for (_, ask) in &asks {
            market::answer(&market, ask, None, &mut scratch).unwrap();
        }
        scratch
    });
    assert_eq!((scratch.held(), allocated), (299_128, 299_128));
    let each: Vec<usize> = asks
        .iter()
        .map(|(_, ask)| {
            let mut alone = Scratch::new();
            market::answer(&market, ask, None, &mut alone).unwrap();
            alone.held()
        })
        .collect();
    assert_eq!(each, [4_128, 4_128, 4_128, 191_588, 218_060, 291_984]);
    assert_eq!(dad_router::SEARCH_KEPT, 1 << 20);
    assert!(3 * scratch.held() < dad_router::SEARCH_KEPT);
}

fn ops() -> Vec<Op> {
    let mut ops = Vec::new();
    market::ops(&mut ops).expect("the market's operations");
    ops
}

/// **Nothing allocated once the buffers have grown**, searched or
/// answered from the memo; nothing derived, no account of the call's own
/// read.
#[test]
fn a_request_allocates_nothing_once_its_buffers_have_grown() {
    let nothing = Counts {
        allocations: 0,
        bytes: 0,
        reads: 0,
        derivations: 0,
    };
    let mut wrong = Vec::new();
    let mut ops = ops();
    assert_eq!(ops.len(), 2 * SPENT.len());
    for op in ops.iter_mut() {
        let counts = op.counts();
        if counts != nothing {
            wrong.push(format!("{}: {counts:?}", op.name));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// **Run ahead of, an ask spends and answers the same, and allocates
/// nothing once the buffers have grown**, nor does who runs ahead of it:
/// the two on one thread, each ask run ahead of to the end as it begins.
#[test]
fn an_ask_run_ahead_of_spends_the_same_and_allocates_nothing() {
    let market = market::market();
    let mut ahead = market::market();
    ahead.run_ahead();
    let (mut own, mut kept) = (Scratch::new(), Scratch::new());
    for ((name, ask), (_, searched, _)) in market::asks().iter().zip(SPENT) {
        let alone = market::answer(&market, ask, None, &mut own);
        let before = ahead.ahead_counts();
        for _ in 0..2 {
            let answer = market::answer(&ahead, ask, None, &mut kept);
            assert_eq!(answer, alone, "{name}");
        }
        let (answer, counted) = dad_perf::count::counted(|| {
            let answer = market::answer(&ahead, ask, None, &mut kept);
            answer.map(|answer| answer.spent.quotes).ok()
        });
        assert_eq!(answer, Some(searched), "{name}");
        assert_eq!(counted.allocations, 0, "{name}");
        let counts = ahead.ahead_counts();
        if searched > 400 {
            let (told, taken) = (counts.told - before.told, counts.taken - before.taken);
            assert!(
                taken > u64::from(searched),
                "{name}: {told} told, {taken} taken"
            );
        }
    }
}

/// The most microseconds each operation takes at the 99th percentile, on
/// a machine with nothing else to do: a millisecond for the largest
/// search, a tenth for a coin with one pool, and for a hit of the memo a
/// third of its search's.
const BARS: [(&str, f64); 4] = [
    ("one-pool", 100.0),
    ("curve", 100.0),
    ("two-hubs", 1_000.0),
    ("every-hub", 1_000.0),
];

/// **Each ask within its bar at the 99th percentile**, searched and
/// answered from the memo: 2,000 calls each after 200 to warm, the
/// figures printed. By hand, optimized, on a quiet machine: a machine
/// busy with anything else fails it, and says nothing of the search.
#[test]
#[ignore]
fn each_ask_is_answered_within_its_bar() {
    let mut late = Vec::new();
    for mut op in ops() {
        for _ in 0..200 {
            op.call();
        }
        let mut micros: Vec<f64> = (0..2_000)
            .map(|_| {
                let begun = Instant::now();
                op.call();
                begun.elapsed().as_nanos() as f64 / 1_000.0
            })
            .collect();
        micros.sort_by(f64::total_cmp);
        let (p50, p99, max) = (micros[1_000], micros[1_980], micros[1_999]);
        let bar = BARS
            .iter()
            .find(|(part, _)| op.name.contains(part))
            .map(|(_, bar)| *bar)
            .expect("a bar for every operation");
        let bar = if op.name.ends_with(".memo-hit") {
            bar / 3.0
        } else {
            bar
        };
        println!(
            "{}: p50 {p50:.1} us, p99 {p99:.1} us, max {max:.1} us (bar {bar:.0})",
            op.name
        );
        if p99 > bar {
            late.push(format!("{}: p99 {p99:.1} us over {bar:.0}", op.name));
        }
    }
    assert!(late.is_empty(), "{late:#?}");
}
