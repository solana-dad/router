//! **The limit, counted**: what the store's ledger says it holds is what
//! the allocator holds for it, to the byte, at every point of a mix of
//! admissions, replacements, units, a shared mint and sweeps; a step of
//! forgetting and a quote's stamp allocate what is held, and a write with
//! room made first its data's copy alone.

#![forbid(unsafe_code)]

use dad_perf::ops::{Counts, Op};
use dad_perf::router::limit;

/// **The ledger is the allocator, to the byte**, at fifty points of
/// 40,000 calls on a store of 64 shards over its bound most of the way:
/// what the allocator holds more than when the store was made is what the
/// store's two parts of the ledger say they hold more.
#[test]
fn what_the_ledger_says_the_store_holds_is_the_allocators_at_every_point() {
    let seen = limit::accounted(40_000, 64, 50);
    assert!(seen.len() >= 50);
    let wrong: Vec<_> = seen
        .iter()
        .filter(|(live, counted)| live != counted)
        .collect();
    assert!(wrong.is_empty(), "{wrong:?} of {seen:?}");
    // Held at its bound of 8 MiB, its first structures beside: it forgot
    // most of the 40,000 writes of up to 16 KiB it was given.
    assert!(
        seen.iter().any(|(live, _)| *live > 7 << 20),
        "the store reached its bound"
    );
}

/// The operation, its allocations and their bytes.
const HELD: [(&str, u64, u64); 4] = [
    ("store.sweep.4096", 0, 0),
    ("store.used", 0, 0),
    ("store.put_room.165", 1, 184),
    ("store.put_room.full", 1, 184),
];

/// **A step of forgetting and a stamp allocate nothing; a write with room
/// made first allocates its data's copy alone**, where it fits and where
/// it forgets an account for it.
#[test]
fn a_step_of_forgetting_a_stamp_and_a_write_with_room_allocate_what_is_held() {
    let mut ops: Vec<Op> = Vec::new();
    limit::ops(&mut ops).expect("the limit's operations");
    let names: Vec<&str> = ops.iter().map(|op| op.name.as_str()).collect();
    assert_eq!(names, HELD.map(|(name, ..)| name));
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
}
