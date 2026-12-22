//! **What the index's calls cost, exactly**: a reader's load of a state,
//! a quote through a state's accounts, a mint's list and its neighbours
//! allocate nothing; a republish allocates its new state (the pool its
//! module opens again, the lists its module reads, the state's accounts
//! and the state), as many times for forty arrays as for two vaults; and
//! the state a reader held is whole after it.

#![forbid(unsafe_code)]

use std::sync::Mutex;

use dad_perf::ops::{Counts, Op};
use dad_perf::router::index::{self, ARRAYS};
use dad_search::market::{Edges, Market, Pinned};
use dad_testkit::accounts::{address, Chain};
use dad_testkit::vaults::VaultsSpec;

/// The tests of this file one at a time: the allocator's counts are
/// every thread's.
static ONE: Mutex<()> = Mutex::new(());

/// The operation, its allocations and their bytes; it reads and derives
/// nothing. A republish allocates: the pool opened again, the two lists
/// its module reads at the widest walk and the two near its price, the
/// keys merged, the state's accounts (gathered, then shared), the state.
/// The state holds what its status rests on beside its list and the
/// slot it began to miss an account at, the place of its ladders (8
/// bytes, none allocated where the index keeps none) and which of its
/// account's pairs it is; a pool with nothing
/// beside its list shares the process's one empty list and allocates none.
const HELD: [(&str, u64, u64); 8] = [
    ("index.state.load", 0, 0),
    ("index.state.moment.100", 0, 0),
    ("index.quote.vaults", 0, 0),
    ("index.edges", 0, 0),
    ("index.near", 0, 0),
    ("index.republish.vaults", 10, 1_864),
    ("index.republish.wide.20", 10, 8_768),
    ("index.republish.wide.40", 10, 16_768),
];

fn ops() -> Vec<Op> {
    let mut ops = Vec::new();
    index::ops(&mut ops).expect("the index's operations");
    ops
}

#[test]
fn each_call_allocates_what_it_held() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut ops = ops();
    let names: Vec<&str> = ops.iter().map(|op| op.name.as_str()).collect();
    let held: Vec<&str> = HELD.iter().map(|(name, ..)| *name).collect();
    assert_eq!(names, held);
    let mut wrong = Vec::new();
    for (op, (name, allocations, bytes)) in ops.iter_mut().zip(HELD) {
        let counts = op.counts();
        let want = Counts {
            allocations,
            bytes,
            reads: 0,
            derivations: 0,
        };
        if counts != want {
            wrong.push(format!("{name}: {counts:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert_eq!(ARRAYS, [20, 40]);
}

/// **A republish publishes a new state, and the one a reader held is
/// whole**: a vault written with another balance, the boundary told; the
/// state pinned before still reads the balance of its moment, the state
/// pinned after reads the new one, and they are two states.
#[test]
fn a_republish_publishes_a_new_state_and_the_held_one_is_whole() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let (a, b) = (address("whole mint a"), address("whole mint b"));
    let (index, mut w, mut f) = index::made();
    let mut chain = Chain::new();
    let spec = VaultsSpec::new(address("whole vaults"), a, b, [1_000, 2_000]);
    spec.put(&mut chain);
    let s = spec.state;
    index::feed(
        &mut w,
        &mut f,
        &chain,
        &[spec.key, s.base_vault, s.quote_vault, a, b],
        1,
    );
    let mut edges = Edges::new();
    index.edges(index.mint(&a).unwrap(), &mut edges);
    let pool = edges[0].pool;
    let before = index.pool(pool).unwrap();
    VaultsSpec {
        reserves: [5_000, 2_000],
        ..spec
    }
    .put(&mut chain);
    index::feed(&mut w, &mut f, &chain, &[s.base_vault], 2);
    let after = index.pool(pool).unwrap();
    let balance = |pin: &dad_index::IndexPin| {
        dad_token::account::balance(pin.held().accounts, &s.base_vault).unwrap()
    };
    assert_eq!((balance(&before), balance(&after)), (1_000, 5_000));
    assert_eq!(
        (before.held().state_slot, after.held().state_slot),
        (1, 1),
        "the oldest of its accounts that move: its own account, of slot 1"
    );
}
