//! **The self-check on the writer's thread, counted**: what it adds to a
//! transaction and to a write, held exactly. A transaction with no swap
//! of a venue, and a write, allocate nothing.

#![forbid(unsafe_code)]

use dad_perf::ops::{Counts, Op};
use dad_perf::router::selfcheck;

/// The operation, its allocations and their bytes; it reads and derives
/// nothing.
const HELD: [(&str, u64, u64); 4] = [
    // The list of the trades, the trade's accounts, the transaction's
    // mints and the trade's copy of them; its place in the queue is the
    // queue's buffer, kept. The list's first room is four trades, each with
    // a pointer to the pool of a swap that does not write it and the list of
    // the accounts the transaction emptied (none here).
    ("selfcheck.intake.swap", 4, 800),
    ("selfcheck.intake.claim", 0, 0),
    ("selfcheck.intake.none", 0, 0),
    ("selfcheck.intake.write", 0, 0),
];

#[test]
fn what_the_self_check_adds_to_the_writer_is_held() {
    let mut ops: Vec<Op> = Vec::new();
    selfcheck::ops(&mut ops).expect("the self-check's operations");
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
