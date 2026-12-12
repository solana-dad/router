//! **Readers under a burst**: a pin of a pool every reader shares, a warm
//! search through the hub and a read of a pair's ranks allocate what is
//! held; and, run by hand on
//! a machine with nothing else to do (`--release -- --ignored
//! --nocapture`), a search's 99.9th percentile while the writer publishes
//! at ten times the feed's rate is at most twice what it is with the
//! writer idle, and a write is seen within 100 ms at the 99th percentile.

#![forbid(unsafe_code)]

use std::sync::Mutex;
use std::time::Duration;

use dad_perf::ops::{Counts, Op};
use dad_perf::router::burst::{self, Burst, Figures};

/// The tests of this file one at a time: the allocator's counts are every
/// thread's, and a burst takes every core.
static ONE: Mutex<()> = Mutex::new(());

/// The operation, its allocations and their bytes; it reads and derives
/// nothing.
const HELD: [(&str, u64, u64); 3] = [
    ("burst.top.ranked", 0, 0),
    ("burst.pin.shared", 0, 0),
    ("burst.route.two-steps", 0, 0),
];

#[test]
fn a_shared_pin_a_warm_search_and_a_read_of_ranks_allocate_nothing() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut ops: Vec<Op> = Vec::new();
    burst::ops(&mut ops).expect("the burst's operations");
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

/// A short burst, as the gate can run it: every reader searched, and none
/// waited a second between two searches.
#[test]
fn a_short_burst_stops_no_reader() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let figures = burst::run(&Burst {
        readers: 4,
        writes_per_second: 4_000,
        length: Duration::from_millis(300),
        shared: true,
    });
    assert!(figures.writes > 0 && figures.searches > 0, "{figures:?}");
    assert!(
        figures.longest_ms.iter().all(|ms| *ms < 1_000.0),
        "{figures:?}"
    );
}

/// The readers of a router: as many as the cores, less two.
fn readers() -> usize {
    std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .saturating_sub(2)
        .max(1)
}

fn print(what: &str, f: &Figures) {
    let longest = f.longest_ms.iter().copied().fold(0.0, f64::max);
    println!(
        "{what}: {} searches, p50 {:.1} us, p99 {:.1} us, p99.9 {:.1} us, longest wait {:.2} ms; \
         {} writes, visible p50 {:.0} us, p99 {:.0} us",
        f.searches,
        f.search_us[0],
        f.search_us[1],
        f.search_us[2],
        longest,
        f.writes,
        f.visible_us[0],
        f.visible_us[1],
    );
}

/// **At ten times the feed** (30,000 writes a second, the design's
/// highest feed of 3,000 ten times over), as many readers as a router has:
/// a search's 99.9th percentile at most twice the idle one, a write seen
/// within 100 ms at the 99th percentile; every reader on the pools of one
/// pair (the hub's reference counts shared) and each on its own.
#[test]
#[ignore]
fn at_ten_times_the_feed_no_reader_is_slowed_twice_and_a_write_is_seen_in_100_ms() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    for shared in [true, false] {
        let run = |writes_per_second| {
            burst::run(&Burst {
                readers: readers(),
                writes_per_second,
                length: Duration::from_secs(3),
                shared,
            })
        };
        let idle = run(0);
        let busy = run(30_000);
        print(&format!("idle, shared {shared}"), &idle);
        print(&format!("10x, shared {shared}"), &busy);
        assert!(
            busy.search_us[2] <= 2.0 * idle.search_us[2],
            "p99.9 {} against {} idle",
            busy.search_us[2],
            idle.search_us[2]
        );
        assert!(busy.visible_us[1] < 100_000.0, "{busy:?}");
        assert!(busy.writes >= 85_000, "the writer kept the rate: {busy:?}");
    }
}
