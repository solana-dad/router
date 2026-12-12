//! **The cold path**: what the directory on disk costs
//! ([`directory_io`]: a note written, a lookup, a merge, the bytes a pool
//! takes, the fences held in memory), and what its parts allocate: an
//! absence asked, a mint's flight led and given back, a lookup of a
//! coin's pools, a note.
//!
//! Every pool is made up: a coin of two pools, each against one of five
//! hubs, its two vaults the accounts its note names. Its folder is the
//! perf workspace's own (`target/cold-perf`), made empty first.

use std::cell::Cell;
use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dad_budget::{Bound, Ledger, PartSpec, GIB};
use dad_cold::absent::{Absences, PART as ABSENT};
use dad_cold::disk::{self, DiskDirectory, RECENT};
use dad_cold::flight::{Flights, PART as FLIGHTS};
use dad_cold::{Directory, PoolNote};
use dad_venue::info::VenueId;
use dad_venue::Address;

use crate::ops::Op;

/// An address of `n` in a space of `kind`, spread over its bytes as a
/// real key is.
fn key(kind: u8, n: u64) -> Address {
    let mut bytes = [0u8; 32];
    let mut x = n.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (u64::from(kind) << 56);
    for chunk in bytes.chunks_mut(8) {
        x ^= x >> 31;
        x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x ^= x >> 29;
        chunk.copy_from_slice(&x.to_le_bytes());
    }
    Address::new_from_array(bytes)
}

/// The coin of pool `n`: two pools a coin.
pub fn coin(n: u64) -> Address {
    key(2, n / 2)
}

/// **Pool `n`**: its coin against one of five hubs, its two vaults.
pub fn note(n: u64, slot: u64) -> PoolNote {
    PoolNote::new(
        key(1, n),
        VenueId(7),
        [coin(n), key(3, n % 5)],
        [
            key(4, n.wrapping_mul(2)),
            key(4, n.wrapping_mul(2).wrapping_add(1)),
        ],
        slot,
    )
}

/// A folder of this workspace's own, made empty.
pub fn folder(name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/cold-perf")
        .join(name);
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("a folder for the directory");
    path
}

/// A directory on disk in `path`, its parts in a ledger of their own (the
/// logs' notes held in memory with no bound), its base bound at
/// `max_bytes`; and the ledger.
pub fn directory_in(path: &Path, max_bytes: u64) -> (DiskDirectory, Arc<Ledger>) {
    let recent = PartSpec {
        bound: Bound::Share {
            bps: 50,
            max: Some(u64::MAX),
        },
        ..RECENT
    };
    let (ledger, ids) = Ledger::new(None, &[recent, disk::fences(max_bytes), disk::merge_part()])
        .expect("the parts");
    let ledger = Arc::new(ledger);
    let parts = disk::Parts {
        recent: ids[0],
        fences: Some(ids[1]),
        merge: Some(ids[2]),
    };
    let dir =
        DiskDirectory::open(path, ledger.clone(), parts, max_bytes).expect("the directory opens");
    (dir, ledger)
}

/// [`directory_in`], the directory alone.
pub fn directory(path: &Path, max_bytes: u64) -> DiskDirectory {
    directory_in(path, max_bytes).0
}

/// **What `cold.recent` is charged against what the allocator holds for
/// it**: `notes` notes of two reads written on this thread, the heap they
/// left held, and what the part says it holds.
pub fn recent_held(notes: u64) -> (i64, u64) {
    let path = folder("recent-held");
    let (dir, ledger) = directory_in(&path, GIB);
    // The log's buffers made first.
    dir.note(&note(1 << 50, 0)).expect("a note");
    let charged_before = ledger.report().part("cold.recent").map_or(0, |p| p.bytes);
    let ((), held) = crate::count::held(|| {
        for p in 0..notes {
            dir.note(&note(p, p)).expect("a note");
        }
    });
    let charged = ledger.report().part("cold.recent").map_or(0, |p| p.bytes) - charged_before;
    (held, charged)
}

/// **The most a note waited while a merge ran**, and the merge: `notes`
/// notes in the logs, then the oldest merged while another thread notes a
/// pool every 100 µs, as the writer does when pools leave. The longest
/// note, the median, and how long the merge took.
pub fn note_during_merge(notes: u64) -> (Duration, Duration, Duration) {
    let path = folder("stall");
    let dir = Arc::new(directory(&path, 1 << 40));
    for p in 0..notes {
        dir.note(&note(p, p)).expect("a note");
    }
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (d, stop) = (dir.clone(), done.clone());
    let writer = std::thread::spawn(move || {
        let mut times = Vec::new();
        let mut p = 1 << 40;
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            let started = Instant::now();
            d.note(&note(p, p)).expect("a note");
            times.push(started.elapsed());
            p += 1;
            std::thread::sleep(Duration::from_micros(100));
        }
        times.sort_unstable();
        (
            times.last().copied().unwrap_or_default(),
            times.get(times.len() / 2).copied().unwrap_or_default(),
        )
    });
    let started = Instant::now();
    dir.merge().expect("a merge");
    let merge = started.elapsed();
    done.store(true, std::sync::atomic::Ordering::Relaxed);
    let (longest, median) = writer.join().expect("the writer");
    (longest, median, merge)
}

/// **What the directory on disk cost** ([`directory_io`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DirectoryIo {
    pub pools: u64,
    /// A note written to the log and held in memory, on average.
    pub note: Duration,
    /// The last merge, and the notes its logs held.
    pub merge: Duration,
    pub merged_notes: u64,
    /// The base's entries, and what they take a pool.
    pub base_bytes: u64,
    pub bytes_a_pool: f64,
    /// The fences held in memory.
    pub fences: u64,
    /// An open of the folder: its base's fences read.
    pub open: Duration,
    /// A lookup of a coin's pools, the base in the page cache: the median
    /// and the 99th of `lookups`.
    pub lookup_median: Duration,
    pub lookup_p99: Duration,
    pub lookups: u64,
}

/// **Notes `pools` made-up pools** in a directory in `path`, merging
/// every `batch` notes as a router does past its logs' size, then opens
/// it again and looks up `lookups` coins.
pub fn directory_io(path: &Path, pools: u64, batch: u64, lookups: u64) -> DirectoryIo {
    let dir = directory(path, 1 << 40);
    let mut noting = Duration::ZERO;
    let mut merge = Duration::ZERO;
    let mut merged_notes = 0;
    let mut n = 0;
    while n < pools {
        let end = (n + batch).min(pools);
        let started = Instant::now();
        for p in n..end {
            dir.note(&note(p, p)).expect("a note");
        }
        noting += started.elapsed();
        let started = Instant::now();
        dir.merge().expect("a merge");
        merge = started.elapsed();
        merged_notes = end - n;
        n = end;
    }
    drop(dir);
    let started = Instant::now();
    let dir = directory(path, 1 << 40);
    let open = started.elapsed();
    let stats = dir.disk_stats();
    let mut times = Vec::with_capacity(lookups as usize);
    let mut out = Vec::new();
    for l in 0..lookups {
        let p = (l.wrapping_mul(0x9E37_79B9) ^ l) % pools;
        let started = Instant::now();
        dir.pools_of(&coin(p), None, &mut out).expect("a lookup");
        times.push(started.elapsed());
        assert_eq!(out.len(), 2.min(pools as usize), "a coin's pools");
    }
    times.sort_unstable();
    let at = |q: f64| {
        times
            .get(((times.len() as f64 - 1.0) * q) as usize)
            .copied()
            .unwrap_or_default()
    };
    DirectoryIo {
        pools,
        note: noting / pools.max(1) as u32,
        merge,
        merged_notes,
        base_bytes: stats.base_bytes,
        bytes_a_pool: stats.base_bytes as f64 / pools.max(1) as f64,
        fences: stats.fences,
        open,
        lookup_median: at(0.5),
        lookup_p99: at(0.99),
        lookups,
    }
}

/// **What a start that notes `pools` pools wrote** ([`start`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Start {
    pub pools: u64,
    /// The bytes of the logs' records, of the runs made and of the bases
    /// merges wrote.
    pub log_bytes: u64,
    pub runs_and_bases: u64,
    pub runs_made: u64,
    pub merges: u64,
    /// The last base's bytes.
    pub base_bytes: u64,
    /// How long the notes took, and the compactions beside them.
    pub noting: Duration,
    pub compacting: Duration,
}

impl Start {
    /// Every byte written.
    pub fn written(&self) -> u64 {
        self.log_bytes + self.runs_and_bases
    }
}

/// **Notes `pools` made-up pools as a start does**, one note each, the
/// background's compaction run whenever due (looked at every 4,096
/// notes), and everything merged at the end.
pub fn start(path: &Path, pools: u64) -> Start {
    let dir = directory(path, 1 << 40);
    let mut out = Start {
        pools,
        ..Start::default()
    };
    for p in 0..pools {
        let n = note(p, p);
        let started = Instant::now();
        dir.note(&n).expect("a note");
        out.noting += started.elapsed();
        out.log_bytes += 8 + 110 + 32 * n.reads.len() as u64;
        if p % 4_096 == 4_095 && dir.merge_due() {
            let started = Instant::now();
            dir.compact().expect("a compaction");
            out.compacting += started.elapsed();
        }
    }
    let started = Instant::now();
    dir.merge().expect("a merge");
    out.compacting += started.elapsed();
    let stats = dir.disk_stats();
    out.runs_and_bases = stats.written;
    out.runs_made = stats.made;
    out.merges = stats.merges;
    out.base_bytes = stats.base_bytes;
    out
}

/// **The cold path's operations**, counted.
pub fn ops(ops: &mut Vec<Op>) -> Result<(), String> {
    let (ledger, ids) = Ledger::new(None, &[ABSENT, FLIGHTS]).map_err(|e| e.to_string())?;
    let ledger = Arc::new(ledger);
    let absent = Absences::new(ledger.clone(), ids[0]);
    for n in 0..1_000 {
        absent.put(key(5, n), n);
    }
    let asked = Cell::new(0u64);
    ops.push(Op::new(
        "cold.absent.asked",
        "an absence asked again, among a thousand",
        move |_| {
            asked.set((asked.get() + 1) % 1_000);
            black_box(absent.get(&key(5, asked.get())));
        },
    ));
    let flights = Flights::new(ledger, ids[1]);
    let (a, b) = (key(6, 1), key(6, 2));
    ops.push(Op::new(
        "cold.flight.led",
        "the flights of a request's two mints, led and given back",
        move |_| {
            black_box(flights.take(&[a, b]));
        },
    ));
    let path = folder("ops");
    let dir = Arc::new(directory(&path, GIB));
    for p in 0..10_000 {
        dir.note(&note(p, p)).map_err(|e| e.to_string())?;
    }
    dir.merge().map_err(|e| e.to_string())?;
    let looked = dir.clone();
    let mut out: Vec<PoolNote> = Vec::with_capacity(8);
    let mut at = 0u64;
    ops.push(Op::new(
        "cold.directory.lookup",
        "a coin's two pools, of 10,000 in the base: one positioned read",
        move |_| {
            at = (at + 7) % 10_000;
            looked
                .pools_of(&coin(at), None, &mut out)
                .expect("a lookup");
            black_box(&out);
        },
    ));
    let busy_path = folder("busy");
    let busy = directory(&busy_path, GIB);
    for p in 0..20_000u64 {
        let n = PoolNote::new(
            key(1, p),
            VenueId(7),
            [key(8, 0), key(9, p)],
            [key(4, 2 * p), key(4, 2 * p + 1)],
            p,
        );
        busy.note(&n).map_err(|e| e.to_string())?;
    }
    busy.merge().map_err(|e| e.to_string())?;
    let mut busy_out: Vec<PoolNote> = Vec::with_capacity(512);
    ops.push(Op::new(
        "cold.directory.busy",
        "a mint of 20,000 notes asked by mint: found so past 256, the rest unread",
        move |_| {
            black_box(busy.pools_of(&key(8, 0), None, &mut busy_out).is_err());
        },
    ));
    let mut n = 10_000u64;
    ops.push(Op::new(
        "cold.directory.note",
        "a note of a pool never seen: written to the log, held in memory",
        move |_| {
            n += 1;
            dir.note(&note(n, n)).expect("a note");
        },
    ));
    Ok(())
}
