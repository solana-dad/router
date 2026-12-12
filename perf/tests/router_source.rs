//! **What reading a frame of the feed costs, exactly**: an account's
//! data copied once, into one allocation of its size; a slot, a block's
//! meta and a ping read with no allocation; a transaction with a list
//! for each of its parts.

#![forbid(unsafe_code)]

use dad_perf::ops::{Counts, Op};
use dad_perf::router::source::{self, ACCOUNT_SIZES};

/// The operation, its allocations and their bytes; it reads and derives
/// nothing.
const HELD: [(&str, u64, u64); 6] = [
    ("source.frame.account.165", 1, 184),
    ("source.frame.account.1544", 1, 1_560),
    ("source.frame.slot", 0, 0),
    ("source.frame.block_meta", 0, 0),
    ("source.frame.ping", 0, 0),
    // A swap: 6 µs a read in release against the 3 µs asked, accepted
    // for now (the feed reads on a thread of its own; at a thousand
    // transactions a second that is 1 % of a core). Where it goes: the
    // two balances after, 1.4 µs, are the text of
    // their mint, wallet and program read as addresses (each text now
    // read once a frame); the 23 allocations, about 0.5 µs, a list for
    // each instruction's accounts and data among them; the rest the
    // decoder's passes over the message and its meta, two each.
    ("source.frame.transaction", 23, 1_740),
];

fn ops() -> Vec<Op> {
    let mut ops = Vec::new();
    source::ops(&mut ops).expect("the feed's operations");
    ops
}

#[test]
fn each_frame_allocates_what_it_held() {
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
}

/// **One copy an account**: one allocation, the data's own, with the two
/// counters of an `Arc` beside it.
#[test]
fn an_accounts_data_is_copied_once() {
    let mut ops = ops();
    for len in ACCOUNT_SIZES {
        let name = format!("source.frame.account.{len}");
        let op = ops.iter_mut().find(|op| op.name == name).expect("measured");
        let counts = op.counts();
        assert_eq!(counts.allocations, 1, "{name}");
        let arc = (16 + len as u64).next_multiple_of(8);
        assert_eq!(counts.bytes, arc, "{name}: the data and an Arc's counters");
    }
}
