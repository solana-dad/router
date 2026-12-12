//! **What the store's calls cost, exactly**, and what a row holds: a
//! write is its data's one copy and nothing else; a balance one copy of
//! the account it changes; a read, a want again and a first want with
//! the ring of balances full nothing. A row's
//! bytes, as the store counts them, are the allocator's to the byte.

#![forbid(unsafe_code)]

use std::sync::Barrier;

use dad_perf::ops::{Counts, Op};
use dad_perf::router::store::{self, ACCOUNT_SIZES};

/// The operation, its allocations and their bytes; it reads and derives
/// nothing.
const HELD: [(&str, u64, u64); 6] = [
    ("store.put.165", 1, 184),
    ("store.put.1544", 1, 1_560),
    ("store.put_balance", 1, 184),
    ("store.get", 0, 0),
    ("store.want", 0, 0),
    ("store.want.first", 0, 0),
];

fn ops() -> Vec<Op> {
    let mut ops = Vec::new();
    store::ops(&mut ops).expect("the store's operations");
    ops
}

#[test]
fn each_call_allocates_what_it_held() {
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

/// **A write is one allocation**: its data's copy, with an `Arc`'s two
/// counters beside it; the put allocates nothing.
#[test]
fn a_write_is_its_datas_copy_alone() {
    let mut ops = ops();
    for len in ACCOUNT_SIZES {
        let name = format!("store.put.{len}");
        let op = ops.iter_mut().find(|op| op.name == name).expect("measured");
        let counts = op.counts();
        let arc = (16 + len as u64).next_multiple_of(8);
        assert_eq!((counts.allocations, counts.bytes), (1, arc), "{name}");
    }
}

/// What `n` rows hold in a store of 1,024 shards, to the byte, and a row
/// on average, the shards' first structures, made with the store, among
/// what they hold.
fn rows(n: u64) -> f64 {
    let (allocator, counted, made) = store::row_bytes(n, 1_024, &mut || {});
    assert_eq!(
        allocator, counted,
        "{n} rows: the allocator's bytes and the store's"
    );
    let per_row = (counted + made) as f64 / n as f64;
    println!(
        "{n} rows in 1,024 shards: {counted} bytes and {made} made with the shards, {per_row:.1} a row"
    );
    per_row
}

/// **A row's bytes are the allocator's, to the byte**, at 200,000 rows:
/// 88 of the row, its table's slot, the chunks not yet full.
#[test]
fn a_rows_bytes_are_the_allocators() {
    let per_row = rows(200_000);
    assert!((88.0..160.0).contains(&per_row), "{per_row}");
}

/// **The measure is the measuring thread's own**: another thread
/// allocates a mebibyte halfway through and keeps it until the measure
/// is taken, as a test harness's threads do beside it. The rows' bytes
/// are still the allocator's to the byte.
#[test]
fn a_rows_bytes_hold_while_another_thread_allocates() {
    let (inside, taken) = (Barrier::new(2), Barrier::new(2));
    std::thread::scope(|s| {
        let beside = s.spawn(|| {
            inside.wait();
            let kept = vec![1u8; 1 << 20];
            inside.wait();
            taken.wait();
            kept.len()
        });
        let (allocator, counted, _) = store::row_bytes(50_000, 1_024, &mut || {
            inside.wait();
            inside.wait();
        });
        taken.wait();
        assert_eq!(beside.join().unwrap(), 1 << 20);
        assert_eq!(allocator, counted, "the allocator's bytes and the store's");
    });
}

/// The same at 2.5 and 10 million rows, the sizes the design is drawn
/// at: a gigabyte at most. Run with `--ignored --nocapture`.
#[test]
#[ignore]
fn a_rows_bytes_at_two_and_a_half_and_ten_million_rows() {
    for n in [2_500_000, 10_000_000] {
        let per_row = rows(n);
        assert!((88.0..160.0).contains(&per_row), "{per_row}");
    }
}
