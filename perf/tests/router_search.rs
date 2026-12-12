//! **What a search spends, exactly**: once its buffers have grown, a
//! search allocates nothing, derives nothing and reads no account it is
//! handed; and each ask spends the pool quotes and spot answers held
//! here, which are the work an ask is counted by.
//!
//! One step between two hubs prices each of the pair's thirty pools once
//! and reads each one's spot answer once for the outlier check: sixty,
//! twice the pools. The forward answers also serve the guard. A pair of
//! `n` pools costs `n` units of work, and `2 n` between two hubs. A split
//! also builds its legs to check for overlapping writes, counted separately.
//!
//! With the route memo, a hit and a search that keeps into a full memo
//! allocate nothing either, and spend the quotes held here; a memo
//! allocates its bound once, `ENTRY_BYTES` an entry, the bytes it counts.

#![forbid(unsafe_code)]

use dad_perf::count::{counted, Counted};
use dad_perf::ops::{Counts, Op};
use dad_perf::router::search::{self, BUSY_NEIGHBOURS};
use dad_search::cache::{RouteCache, ENTRY_BYTES};

/// The ask, and the quotes and spot answers it spends: one step between
/// two hubs 30 quotes and 30 spot answers; two steps from
/// A to B 4 through the hubs, 24 through the twelve middles and the
/// guard's; three steps the same and the routes through two hubs, a
/// neighbour and a hub, and the quote assets; the legs from the first two
/// hubs to the third, which trades with neither coin, are on no route and
/// are not priced. Exact out, B for A: each leg
/// one exact-out quote, a route of two steps or more walked forwards from
/// its quoted input and from its pin (what its first pool takes for it,
/// and the steps after it fed it), and the spot answers of the outlier
/// checks between two hubs and of the guard; W for S on the walking pool:
/// its spot answer, the exact-in quotes of the search and of the cap the
/// route is fed, and the guard's.
const SPENT: [(&str, u32); 6] = [
    ("search.quote.one-step.hub-pair", 60),
    ("search.quote.two-steps", 32),
    ("search.quote.three-steps", 156),
    ("search.quote.exact-out.two-steps", 88),
    ("search.quote.exact-out.three-steps", 144),
    ("search.quote.exact-out.one-leg-searched", 6),
];

#[test]
fn each_ask_spends_the_work_it_held() {
    let (market, _) = search::market();
    let asks = search::asks();
    let names: Vec<&str> = asks.iter().map(|(name, _)| *name).collect();
    let held: Vec<&str> = SPENT.iter().map(|(name, _)| *name).collect();
    assert_eq!(names, held);
    let mut wrong = Vec::new();
    for ((name, ask), (_, quotes)) in asks.iter().zip(SPENT) {
        let answer = search::answer(&market, ask).unwrap();
        if answer.spent.quotes != quotes || answer.spent.cut.is_some() {
            wrong.push(format!("{name}: {:?}", answer.spent));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// **What a hit spends**, each ask answered from a memo that holds its
/// question: the pair's own pools and the routes kept priced again, and
/// the guard's answers. One step between two hubs is the pair's pools: as
/// much as a search. A to B, the eight routes kept: 20, against a
/// search's 32 in two steps and 68 in three; exact out 52, against 88 and
/// 144. S for W, its one leg on the walking pool: 6.
const SPENT_HIT: [(&str, u32); 6] = [
    ("search.quote.one-step.hub-pair", 60),
    ("search.quote.two-steps", 20),
    ("search.quote.three-steps", 20),
    ("search.quote.exact-out.two-steps", 52),
    ("search.quote.exact-out.three-steps", 52),
    ("search.quote.exact-out.one-leg-searched", 6),
];

/// **A hit spends the quotes held, and a search that keeps into a full
/// memo those of a search**: each ask searched and kept, then answered
/// from the memo; and asked in turn with another question of it into a
/// memo of one entry, each a search that forgets the other's entry.
#[test]
fn a_hit_and_an_evicting_keep_spend_the_quotes_held() {
    let (market, _) = search::market();
    let mut wrong = Vec::new();
    for (((name, ask), (_, searched)), (_, hit)) in search::asks().iter().zip(SPENT).zip(SPENT_HIT)
    {
        let memo = RouteCache::new(4);
        let first = search::answer_with(&market, ask, &memo).unwrap();
        let again = search::answer_with(&market, ask, &memo).unwrap();
        if (first.spent.memo, first.spent.quotes) != (false, searched)
            || (again.spent.memo, again.spent.quotes) != (true, hit)
        {
            wrong.push(format!("{name}: {:?} then {:?}", first.spent, again.spent));
        }
        let full = RouteCache::new(1);
        for (turn, asked) in [*ask, search::other(ask), *ask].iter().enumerate() {
            let answer = search::answer_with(&market, asked, &full).unwrap();
            let evicted = full.report(0).evicted;
            if answer.spent.memo || evicted != turn as u64 {
                wrong.push(format!(
                    "{name} turn {turn}: {:?}, {evicted} evicted",
                    answer.spent
                ));
            }
        }
        let answer = search::answer_with(&market, ask, &full).unwrap();
        if (answer.spent.memo, answer.spent.quotes) != (true, hit) {
            wrong.push(format!("{name} kept again: {:?}", answer.spent));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// **A memo allocates its bound once, and as many bytes as it counts**:
/// its places, how fresh each is and the table, `ENTRY_BYTES` an entry.
#[test]
fn a_memo_allocates_its_bound_once_as_many_bytes_as_it_counts() {
    let (memo, made) = counted(|| RouteCache::new(1_000));
    assert_eq!(
        made,
        Counted {
            allocations: 3,
            bytes: 1_000 * ENTRY_BYTES,
        }
    );
    assert_eq!(memo.capacity(), 1_000);
}

fn ops() -> Vec<Op> {
    let mut ops = Vec::new();
    search::ops(&mut ops).expect("the search's operations");
    ops
}

/// **Nothing allocated once the buffers have grown**, nothing derived,
/// no account of the call's own read: a search reads its market.
#[test]
fn a_search_holds_its_cost_once_its_buffers_have_grown() {
    let nothing = Counts {
        allocations: 0,
        bytes: 0,
        reads: 0,
        derivations: 0,
    };
    let mut wrong = Vec::new();
    for mut op in ops() {
        let counts = op.counts();
        let held = if op.name == "search.quote.split" {
            // Its two legs are built to check for overlapping writes, the
            // division of the amount keeps its prices in a map, and whether
            // the routes are smooth is read from those prices sorted once.
            Counts {
                allocations: 28,
                bytes: 9848,
                reads: 0,
                derivations: 4,
            }
        } else {
            nothing
        };
        if counts != held {
            wrong.push(format!("{}: {counts:?}", op.name));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert_eq!(BUSY_NEIGHBOURS, 4_096);
}
