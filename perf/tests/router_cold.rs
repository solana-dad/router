//! **The cold path, counted** (`directory-io`): what its parts allocate,
//! held exactly; what the directory on disk takes a pool, held to its
//! formula; and, on a machine with nothing else to do, a base of five
//! million pools: a note, a merge, a lookup (`--release -- --ignored
//! --nocapture`).

#![forbid(unsafe_code)]

use dad_cold::disk::{self, LOG_BYTES};
use dad_cold::{Directory, PoolNote};
use dad_perf::ops::{Counts, Op};
use dad_perf::router::cold;
use dad_venue::info::VenueId;
use dad_venue::Address;

/// The operation, its allocations and their bytes.
const HELD: [(&str, u64, u64); 5] = [
    // An ask moves its key in two maps, with no node made.
    ("cold.absent.asked", 0, 0),
    // The flight, and the list of its mints.
    ("cold.flight.led", 2, 168),
    // The read's buffer (its blocks), where the mint's entries are in
    // it, the two notes as read and in the map of pools found, the map.
    ("cold.directory.lookup", 6, 6_914),
    // The read's buffer, 16 blocks of a mint of 20,000 notes, counted past
    // 256 and none read whole (not 3.6 MB of them).
    ("cold.directory.busy", 1, 66_976),
    // The note said and the note kept, each boxed with its reads, its
    // reads merged once.
    ("cold.directory.note", 6, 520),
];

#[test]
fn what_each_part_of_the_cold_path_allocates_is_held() {
    let mut ops: Vec<Op> = Vec::new();
    cold::ops(&mut ops).expect("the cold path's operations");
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

/// **A pool takes 364 bytes of the base**: each of its two entries a
/// record of 8 bytes of length and checksum, 110 of the note and 32 a read
/// (two vaults); 30,000 pools merged in three, every coin's two found by
/// one lookup, and a fence every 4 KiB or so.
#[test]
fn a_pool_takes_two_entries_of_the_base_and_a_fence_every_four_kib() {
    let io = cold::directory_io(&cold::folder("small"), 30_000, 10_000, 2_000);
    assert_eq!(io.base_bytes, 30_000 * 2 * (8 + 110 + 2 * 32));
    assert_eq!(io.bytes_a_pool, 364.0);
    let blocks = io.base_bytes / 4_096;
    assert!(
        io.fences >= blocks * 9 / 10 && io.fences <= blocks + 1,
        "{io:?}"
    );
    assert_eq!(io.merged_notes, 10_000);
}

/// **Five million pools**, merged a million at a time: what a note, the
/// last merge, an open and a lookup cost, and the bytes on disk.
#[test]
#[ignore]
fn five_million_pools() {
    let io = cold::directory_io(&cold::folder("five-million"), 5_000_000, 1_000_000, 100_000);
    println!("{io:#?}");
    println!(
        "bytes a million pools: {:.1} MiB; fences in memory: {:.1} MiB",
        io.bytes_a_pool * 1e6 / f64::from(1 << 20),
        io.fences as f64 * 24.0 / f64::from(1 << 20)
    );
}

/// **`cold.recent` is charged what the allocator holds for it**: 20,000
/// notes of two reads leave the heap holding no more than the part says,
/// and the part says no more than twice that (a tree's node is held as if
/// half full).
#[test]
fn what_the_notes_in_memory_are_charged_is_what_they_hold() {
    let (held, charged) = cold::recent_held(20_000);
    assert!(held > 0);
    assert!(
        charged as i64 >= held && charged as i64 <= 2 * held,
        "held {held}, charged {charged}"
    );
}

fn address(n: u64) -> Address {
    let mut bytes = [0x5Au8; 32];
    bytes[..8].copy_from_slice(&n.to_le_bytes());
    Address::new_from_array(bytes)
}

/// **A merge's work is charged within its part's bound**: logs of the
/// records that take most in memory for their bytes, notes of no read
/// then forgets, each a full log; each merge is charged no more than
/// [`disk::merge_bytes`], and gives it all back.
#[test]
fn a_merge_is_charged_within_its_part() {
    for forgets in [false, true] {
        let path = cold::folder(if forgets {
            "merge-forgets"
        } else {
            "merge-notes"
        });
        let (dir, ledger) = cold::directory_in(&path, 1 << 40);
        let mut n = 0u64;
        while dir.disk_stats().log_bytes < LOG_BYTES {
            if forgets {
                dir.forget(&address(n)).unwrap();
            } else {
                let note = PoolNote::new(
                    address(n),
                    VenueId(7),
                    [address(1 << 40), address(n + 1)],
                    [],
                    n,
                );
                dir.note(&note).unwrap();
            }
            n += 1;
        }
        let report = dir.merge().unwrap().unwrap();
        assert!(report.charged > 0);
        assert!(
            report.charged <= disk::merge_bytes(),
            "{report:?} over {}",
            disk::merge_bytes()
        );
        let part = *ledger.report().part("cold.merge").unwrap();
        assert_eq!((part.entries, part.bytes), (0, 0), "given back");
    }
}

/// **The longest a note waits while a merge runs** (the writer's thread
/// notes pools as they leave): 368,000 notes in the logs, the oldest
/// merged while another thread notes a pool every 100 us.
#[test]
#[ignore]
fn the_longest_note_during_a_merge() {
    let (longest, median, merge) = cold::note_during_merge(368_000);
    println!("a merge of {merge:?}: notes beside it, median {median:?}, longest {longest:?}");
}

/// The process's figure `field` of `/proc/self/status`, in bytes.
fn status(field: &str) -> u64 {
    let s = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = s.lines().find(|l| l.starts_with(field)).unwrap();
    line[field.len()..]
        .trim()
        .trim_end_matches("kB")
        .trim()
        .parse::<u64>()
        .unwrap()
        * 1024
}

/// **What one merge takes in memory beyond what was held**, against what
/// it is charged: a full log of notes of two reads (Linux: the peak of
/// the process's resident memory).
#[test]
#[ignore]
fn what_a_merge_takes_against_its_charge() {
    let path = cold::folder("merge-memory");
    let (dir, _) = cold::directory_in(&path, 1 << 40);
    let mut n = 0u64;
    while dir.disk_stats().log_bytes < LOG_BYTES {
        dir.note(&cold::note(n, n)).unwrap();
        n += 1;
    }
    std::fs::write("/proc/self/clear_refs", "5").unwrap();
    let before = status("VmRSS:");
    let report = dir.merge().unwrap().unwrap();
    let peak = status("VmHWM:");
    println!(
        "a merge of {n} notes: resident {} B more at its peak, charged {} B (bound {} B)",
        peak.saturating_sub(before),
        report.charged,
        disk::merge_bytes()
    );
}

/// **What a start that notes five million pools writes**: every pool's
/// first note, as an index writes one at each first publish after a
/// restart, the background compacting whenever due; the bytes of logs,
/// runs and bases written, the merges and runs, and how long compaction
/// took.
#[test]
#[ignore]
fn what_a_start_of_five_million_pools_writes() {
    let start = cold::start(&cold::folder("start"), 5_000_000);
    println!("{start:#?}");
    println!(
        "written: {:.2} GB in all ({:.1} times the notes' {:.2} GB of logs)",
        start.written() as f64 / 1e9,
        start.written() as f64 / start.log_bytes as f64,
        start.log_bytes as f64 / 1e9
    );
}

/// **What a merge takes over a base of long notes**, against its charge:
/// 36,000 pools of 64 reads in the base, then a full log of notes of the
/// same pools with no read (Linux: the peak of the resident memory).
#[test]
#[ignore]
fn what_a_merge_takes_over_a_base_of_long_notes() {
    let path = cold::folder("merge-long");
    let (dir, _) = cold::directory_in(&path, 1 << 40);
    let pools = 36_000u64;
    let long = |p: u64, reads: u64, slot: u64| {
        PoolNote::new(
            address(p),
            VenueId(7),
            [address((1 << 41) | (p / 2)), address((1 << 42) | (p % 5))],
            (0..reads).map(|r| address((1 << 43) | (p * 1_000 + r))),
            slot,
        )
    };
    for p in 0..pools {
        dir.note(&long(p, 64, 10 + p)).unwrap();
        if p % 2_000 == 1_999 {
            dir.merge().unwrap();
        }
    }
    dir.merge().unwrap();
    let mut p = 0;
    while dir.disk_stats().logs < 2 {
        dir.note(&long(p % pools, 0, 100_000 + p)).unwrap();
        p += 1;
    }
    std::fs::write("/proc/self/clear_refs", "5").unwrap();
    let before = status("VmRSS:");
    let report = dir.merge().unwrap().unwrap();
    let peak = status("VmHWM:");
    println!(
        "a merge of {p} short notes over a base of {} bytes: resident {} B more at its peak, charged {} B (bound {} B)",
        dir.disk_stats().base_bytes,
        peak.saturating_sub(before),
        report.charged,
        disk::merge_bytes()
    );
}
