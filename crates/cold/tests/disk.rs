//! **The directory on disk**, held on made-up notes in a folder of the
//! build's own:
//!
//! - it answers as the directory in memory does, note for note, through
//!   merges and restarts (the model: [`MemoryDirectory`] with no bound);
//! - the same pools after a stop and a start;
//! - a process killed mid-write loses at most that write, and one killed
//!   mid-merge, before or after its rename, loses nothing;
//! - a merge holds the bound and says what it left out, the least fresh;
//! - what `cold.recent` lets go for room is still found after the next
//!   merge.

#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use dad_budget::{Bound, Ledger, PartSpec};
use dad_cold::disk::{self, DiskDirectory, BUCKET_SLOTS, FOLDER, RECENT};
use dad_cold::memory::{MemoryDirectory, PART as NOTES};
use dad_cold::{Directory, DirectoryError, PoolNote, BY_MINT};
use dad_venue::info::VenueId;
use dad_venue::Address;

/// A folder of this test's own, made empty.
fn folder(name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("cold-disk")
        .join(name);
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    path.join(FOLDER)
}

/// A directory in `path` whose `cold.recent` may take `recent` bytes and
/// whose base may take `max` bytes.
fn open(path: &Path, recent: Option<u64>, max: u64) -> (DiskDirectory, Arc<Ledger>) {
    let spec = PartSpec {
        bound: Bound::Share {
            bps: 50,
            max: recent,
        },
        ..RECENT
    };
    let (ledger, ids) = Ledger::new(None, &[spec, disk::fences(max), disk::merge_part()]).unwrap();
    let ledger = Arc::new(ledger);
    let parts = disk::Parts {
        recent: ids[0],
        fences: Some(ids[1]),
        merge: Some(ids[2]),
    };
    let dir = DiskDirectory::open(path, ledger.clone(), parts, max).unwrap();
    (dir, ledger)
}

/// The model: a directory in memory with no bound.
fn model() -> MemoryDirectory {
    let (ledger, ids) = Ledger::new(None, &[NOTES]).unwrap();
    MemoryDirectory::new(Arc::new(ledger), ids[0])
}

/// An address of `n` in a space of `kind`, spread over its bytes as a
/// real key is.
fn key(kind: u8, n: u64) -> Address {
    let mut bytes = [0u8; 32];
    let mut x = (n + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ u64::from(kind) << 56;
    for chunk in bytes.chunks_mut(8) {
        x ^= x >> 31;
        x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        chunk.copy_from_slice(&x.to_le_bytes());
    }
    bytes[0] = kind;
    Address::new_from_array(bytes)
}

fn note(pool: u64, mints: [u64; 2], reads: &[u64], slot: u64) -> PoolNote {
    PoolNote::new(
        key(1, pool),
        VenueId(7),
        mints.map(|m| key(2, m)),
        reads.iter().map(|r| key(3, *r)),
        slot,
    )
}

fn of(dir: &dyn Directory, mint: u64, pair: Option<u64>) -> Result<Vec<PoolNote>, DirectoryError> {
    let mut out = vec![note(999_999, [1, 2], &[], 0)];
    dir.pools_of(&key(2, mint), pair.map(|p| key(2, p)).as_ref(), &mut out)
        .map(|()| out)
}

/// A generator of numbers, the same every run.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

/// **It answers as the directory in memory does**: two thousand notes,
/// seen again with fewer, other or more reads, and forgets, of pools whose
/// mints are as first noted, among forty mints, one of them a hub of more
/// than [`BY_MINT`] pools; merged now and then, and opened again now and
/// then. Every mint's pools, by mint and by pair, are the model's at
/// every check.
#[test]
fn it_answers_as_the_directory_in_memory_through_merges_and_restarts() {
    let path = folder("model");
    let model = model();
    let (mut dir, _) = open(&path, None, u64::MAX);
    let mut dice = Dice(0x5EED);
    let mints_of = |pool: u64| -> [u64; 2] {
        // Pool numbers below 300 are of the hub, mint 0.
        if pool < 300 {
            [0, 1 + pool % 39]
        } else {
            [1 + pool % 39, 1 + (pool / 39) % 39]
        }
    };
    let check = |dir: &DiskDirectory, model: &MemoryDirectory| {
        for mint in 0..40 {
            assert_eq!(of(dir, mint, None), of(model, mint, None), "mint {mint}");
            let pair = 1 + mint % 39;
            assert_eq!(of(dir, mint, Some(pair)), of(model, mint, Some(pair)));
        }
    };
    for step in 0..2_000u64 {
        let pool = dice.roll(700);
        let mints = mints_of(pool);
        if mints[0] == mints[1] {
            continue;
        }
        if dice.roll(10) == 0 {
            dir.forget(&key(1, pool)).unwrap();
            model.forget(&key(1, pool)).unwrap();
        } else {
            let reads: Vec<u64> = (0..dice.roll(4)).map(|_| dice.roll(50)).collect();
            let n = note(pool, mints, &reads, dice.roll(1_000));
            dir.note(&n).unwrap();
            model.note(&n).unwrap();
        }
        if step % 450 == 449 {
            dir.merge().unwrap();
        }
        if step % 700 == 699 {
            drop(dir);
            dir = open(&path, None, u64::MAX).0;
        }
        if step % 250 == 0 {
            check(&dir, &model);
        }
    }
    check(&dir, &model);
    assert!(matches!(
        of(&dir, 0, None),
        Err(DirectoryError::ByPair { notes }) if notes > BY_MINT as u64
    ));
    let stats = dir.disk_stats();
    assert!(stats.merges >= 1 && stats.base_notes > 0, "{stats:?}");
}

/// **The same pools after a stop and a start.** Notes written
/// and not merged are read back from the log; merged, from the base; a
/// stop that merges first (as a router's does) and one that does not are
/// read the same.
///
/// Red (a log that is not read at the open, the notes kept in memory
/// only): the pools are gone after the start.
#[test]
fn the_same_pools_after_a_stop_and_a_start() {
    let path = folder("restart");
    let (dir, _) = open(&path, None, u64::MAX);
    for pool in 0..50 {
        dir.note(&note(pool, [1000, pool % 5], &[pool, pool + 1], 10 + pool))
            .unwrap();
    }
    // Seen again with nothing: loses nothing.
    dir.note(&note(3, [1000, 3], &[], 99)).unwrap();
    dir.forget(&key(1, 4)).unwrap();
    let before: Vec<_> = (0..5).map(|m| of(&dir, m, None).unwrap()).collect();
    assert_eq!(before.iter().map(Vec::len).sum::<usize>(), 49);
    drop(dir);
    let (dir, _) = open(&path, None, u64::MAX);
    let after: Vec<_> = (0..5).map(|m| of(&dir, m, None).unwrap()).collect();
    assert_eq!(after, before, "from the log");
    let listed = of(&dir, 3, Some(1000)).unwrap();
    let three = listed.iter().find(|n| n.pool == key(1, 3)).unwrap();
    assert_eq!(three.reads, [key(3, 3), key(3, 4)]);
    assert_eq!(three.seen_slot, 99);
    let report = dir.merge().unwrap().expect("something to merge");
    assert_eq!((report.notes, report.dropped), (49, 0));
    drop(dir);
    let (dir, _) = open(&path, None, u64::MAX);
    let merged: Vec<_> = (0..5).map(|m| of(&dir, m, None).unwrap()).collect();
    assert_eq!(merged, before, "from the base");
    assert_eq!(dir.disk_stats().base_notes, 49);
    assert_eq!(dir.merge().unwrap(), None, "nothing new to merge");
}

/// The newest log of a directory in `path`.
fn newest_log(path: &Path) -> PathBuf {
    let mut logs: Vec<PathBuf> = fs::read_dir(path)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().unwrap().to_str().unwrap().starts_with("log."))
        .collect();
    logs.sort();
    logs.pop().expect("a log")
}

/// **A kill mid-write loses at most the write.** The log's last record is
/// cut at every length short of whole: the open reads every note before
/// it, counts it torn and cuts the file there, so that a note written
/// after the start is read at the next one.
///
/// Red (the torn end left in the file): the note written after the start
/// follows the torn bytes and is lost at the next start.
#[test]
fn a_kill_mid_write_loses_at_most_the_write() {
    let path = folder("kill-write");
    let (dir, _) = open(&path, None, u64::MAX);
    for pool in 0..10 {
        dir.note(&note(pool, [1, 2], &[pool], 5)).unwrap();
    }
    drop(dir);
    let log = newest_log(&path);
    let whole = fs::read(&log).unwrap();
    // The last record: a note of one read.
    let last = 8 + 110 + 32;
    for cut in [1, 8, 50, last - 1] {
        fs::write(&log, &whole[..whole.len() - cut]).unwrap();
        let (dir, _) = open(&path, None, u64::MAX);
        let held = of(&dir, 1, None).unwrap();
        assert_eq!(held.len(), 9, "cut {cut}: every note but the torn one");
        assert!(held.iter().all(|n| n.pool != key(1, 9)));
        assert_eq!(dir.disk_stats().torn, 1);
        dir.note(&note(77, [1, 3], &[], 6)).unwrap();
        drop(dir);
        let (dir, _) = open(&path, None, u64::MAX);
        assert_eq!(
            of(&dir, 3, None).unwrap().len(),
            1,
            "cut {cut}: the note after"
        );
        assert_eq!(dir.disk_stats().torn, 0);
        drop(dir);
    }
}

/// **A kill mid-merge loses nothing.** Before the rename, a half-written
/// base is left beside the old one and the logs: the open lets it go and
/// reads the logs as before. After the rename and before the merged logs
/// are gone: the open lets them go by the new base's header, unread, so
/// that a pool they noted and a later log forgot stays forgotten.
///
/// Red (every log read whatever the base holds): the pool comes back.
#[test]
fn a_kill_mid_merge_loses_nothing() {
    let path = folder("kill-merge");
    let (dir, _) = open(&path, None, u64::MAX);
    for pool in 0..20 {
        dir.note(&note(pool, [1, 2], &[pool], 5)).unwrap();
    }
    drop(dir);
    // Killed before the rename: half a base under its other name.
    fs::write(path.join("base.merging"), b"DADCOLD1 half of a base").unwrap();
    let (dir, _) = open(&path, None, u64::MAX);
    assert_eq!(of(&dir, 1, None).unwrap().len(), 20);
    assert!(!path.join("base.merging").exists());

    // Killed after the rename, before the merged logs were removed: a log
    // that noted pool 3 is kept aside, the pool forgotten in the next
    // one, both merged.
    let first = newest_log(&path);
    let kept = fs::read(&first).unwrap();
    dir.merge().unwrap();
    dir.forget(&key(1, 3)).unwrap();
    dir.merge().unwrap();
    drop(dir);
    fs::write(&first, &kept).unwrap();
    let (dir, _) = open(&path, None, u64::MAX);
    let held = of(&dir, 1, None).unwrap();
    assert_eq!(held.len(), 19);
    assert!(
        held.iter().all(|n| n.pool != key(1, 3)),
        "forgotten stays so"
    );
    assert!(!first.exists(), "a merged log, let go at the open");
}

/// **A merge holds the bound and says what it left out**: notes seen over
/// ten buckets of slots, in room for about half. The base is within the
/// bound; what went is the least fresh buckets, whole, each note counted;
/// the freshest are all there.
///
/// Red (the freshest left out instead): the newest pool is gone.
#[test]
fn a_merge_holds_the_bound_and_says_what_it_dropped() {
    let path = folder("bound");
    // A note of two reads takes 2 x 182 bytes in the base.
    let pool_bytes = 2 * (8 + 110 + 64);
    let max = 50 * pool_bytes + pool_bytes / 2;
    let (dir, _) = open(&path, None, max);
    for pool in 0..100u64 {
        let bucket = pool % 10;
        dir.note(&note(
            pool,
            [1, 2 + pool % 3],
            &[pool, pool + 1000],
            bucket * BUCKET_SLOTS,
        ))
        .unwrap();
    }
    let report = dir.merge().unwrap().unwrap();
    assert!(report.bytes <= max, "{report:?}");
    assert_eq!((report.notes, report.dropped), (50, 50));
    assert_eq!(report.dropped_bytes, 50 * pool_bytes);
    assert_eq!(report.kept_from, Some(5 * BUCKET_SLOTS));
    let held = of(&dir, 1, None).unwrap();
    assert_eq!(held.len(), 50);
    assert!(held.iter().all(|n| n.seen_slot >= 5 * BUCKET_SLOTS));
    assert!(held.iter().any(|n| n.pool == key(1, 99)), "the freshest");
    let stats = dir.stats();
    assert_eq!((stats.notes, stats.evicted, stats.bound), (50, 50, max));
    assert!(stats.bytes <= max);
    // What it left out is lost: no lookup is whole again.
    let mut out = Vec::new();
    assert!(
        !dir.pools_of_whole(&key(2, 1), &mut out).unwrap(),
        "not whole"
    );
}

/// **What `cold.recent` lets go is still in the logs**: in room for ten
/// notes, a hundred are noted. The part holds its bound and counts what
/// it let go, a merge is due, and after it every note is found.
#[test]
fn what_the_notes_in_memory_let_go_is_found_after_the_merge() {
    let path = folder("recent");
    let one = disk::recent_bytes(&note(0, [1, 2], &[0], 0));
    let (dir, ledger) = open(&path, Some(10 * one), u64::MAX);
    for pool in 0..100 {
        dir.note(&note(pool, [1, 2], &[pool], pool)).unwrap();
    }
    let part = *ledger.report().part("cold.recent").unwrap();
    assert!(part.bytes <= 10 * one, "{part:?}");
    assert_eq!(part.evicted, 90);
    assert!(dir.merge_due());
    assert_eq!(of(&dir, 1, None).unwrap().len(), 10, "the freshest ten");
    dir.merge().unwrap().unwrap();
    assert!(!dir.merge_due());
    assert_eq!(of(&dir, 1, None).unwrap().len(), 100);
    let part = *ledger.report().part("cold.recent").unwrap();
    assert_eq!(part.bytes, 0, "merged, let go");
    let fences = *ledger.report().part("cold.fences").unwrap();
    assert_eq!(fences.entries, dir.disk_stats().fences);
    assert!(dir.disk_stats().fences >= 2, "{:?}", dir.disk_stats());
}

/// **A lookup is whole until a note is let go, and again once it is
/// merged** (what a router lists a coin again on): in room for ten notes,
/// nine are noted and the lookup is whole; past ten `cold.recent` lets
/// the least fresh go, still in the log, and no lookup is whole, the one
/// of the mint missing it; after the merge every note is found and the
/// lookup is whole again. In memory, a directory that let a note go is
/// never whole again.
///
/// Red (whole whatever `cold.recent` let go): a lookup of nine of
/// eleven said whole.
#[test]
fn a_lookup_is_whole_until_a_note_is_let_go_and_again_once_merged() {
    let path = folder("whole");
    let one = disk::recent_bytes(&note(0, [1, 2], &[0], 0));
    let (dir, _) = open(&path, Some(10 * one), u64::MAX);
    let whole = |dir: &dyn Directory, mint: u64| {
        let mut out = Vec::new();
        let whole = dir.pools_of_whole(&key(2, mint), &mut out).unwrap();
        (out.len(), whole)
    };
    for pool in 0..9 {
        dir.note(&note(pool, [1, 2], &[pool], 10 + pool)).unwrap();
    }
    assert_eq!(whole(&dir, 1), (9, true));
    for pool in 9..11 {
        dir.note(&note(pool, [1, 2], &[pool], 10 + pool)).unwrap();
    }
    assert_eq!(whole(&dir, 1), (10, false), "one let go, in the log alone");
    assert_eq!(whole(&dir, 2), (10, false));
    dir.merge().unwrap().unwrap();
    assert_eq!(whole(&dir, 1), (11, true), "merged: every note, whole");

    let (ledger, ids) = Ledger::new(
        None,
        &[PartSpec {
            bound: Bound::Share {
                bps: 100,
                max: Some(2 * (72 + 32)),
            },
            ..NOTES
        }],
    )
    .unwrap();
    let memory = MemoryDirectory::new(Arc::new(ledger), ids[0]);
    memory.note(&note(1, [1, 2], &[1], 1)).unwrap();
    assert_eq!(whole(&memory, 1), (1, true));
    for pool in 2..5 {
        memory.note(&note(pool, [1, 2], &[pool], pool)).unwrap();
    }
    assert_eq!(whole(&memory, 1), (2, false), "a note let go is lost");
}

/// **A mint of more notes than a list holds is found so once that many
/// are counted**, the rest of its entries not read: of 2,000 notes in the
/// base, the answer says more than 256 (`ByPair` of 257), and a lookup by
/// pair finds its one.
///
/// Red (the mint's entries read whole first): `ByPair` of 2,000.
#[test]
fn a_busy_mint_is_found_so_with_the_rest_of_its_entries_unread() {
    let path = folder("busy");
    let (dir, _) = open(&path, None, u64::MAX);
    for pool in 0..2_000 {
        dir.note(&note(pool, [1, 10 + pool], &[pool], pool))
            .unwrap();
    }
    dir.merge().unwrap().unwrap();
    assert_eq!(
        of(&dir, 1, None),
        Err(DirectoryError::ByPair {
            notes: BY_MINT as u64 + 1
        })
    );
    let pair = of(&dir, 1, Some(10 + 777)).unwrap();
    assert_eq!(pair.len(), 1);
    assert_eq!(pair[0].pool, key(1, 777));
}

/// **A base file cut short is set aside**, whatever the build: its header
/// whole, 5,000 bytes of its end gone. The directory opens without it and
/// says so; nothing panics.
#[test]
fn a_base_cut_short_is_set_aside() {
    let path = folder("cut-base");
    let (dir, _) = open(&path, None, u64::MAX);
    for pool in 0..2_000 {
        dir.note(&note(pool, [1, 2], &[pool], pool)).unwrap();
    }
    dir.merge().unwrap().unwrap();
    drop(dir);
    let base = path.join("base");
    let whole = fs::read(&base).unwrap();
    fs::write(&base, &whole[..whole.len() - 5_000]).unwrap();
    let (dir, _) = open(&path, None, u64::MAX);
    let stats = dir.disk_stats();
    assert!(stats.set_aside, "{stats:?}");
    assert_eq!(stats.base_notes, 0);
    assert!(path.join("base.unread").exists());
}

/// **A lookup while a merge runs finds what it found before**: a mint's
/// 300 notes, half in the base and half in the logs, looked up again and
/// again on another thread while the logs are merged; every answer is the
/// same 300.
#[test]
fn a_lookup_during_a_merge_finds_what_it_found_before() {
    let path = folder("during-merge");
    let (dir, _) = open(&path, None, u64::MAX);
    for pool in 0..20_000 {
        dir.note(&note(pool, [3 + pool % 100, 1_000 + pool], &[pool], pool))
            .unwrap();
    }
    dir.merge().unwrap().unwrap();
    for pool in 20_000..40_000 {
        dir.note(&note(pool, [3 + pool % 100, 1_000 + pool], &[pool], pool))
            .unwrap();
    }
    let want = of(&dir, 7, Some(1_000 + 7)).unwrap();
    let busy = |dir: &DiskDirectory| {
        let mut out = Vec::new();
        dir.pools_of(&key(2, 7), Some(&key(2, 1_000 + 7)), &mut out)
            .unwrap();
        out
    };
    let before = {
        let mut all = Vec::new();
        for pool in (7..40_000).step_by(100) {
            all.extend(of(&dir, 1_000 + pool, None).unwrap());
        }
        all
    };
    assert_eq!(before.len(), 400);
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|s| {
        let looking = s.spawn(|| {
            let mut looks = 0;
            while !done.load(std::sync::atomic::Ordering::Acquire) || looks == 0 {
                assert_eq!(busy(&dir), want);
                let mut all = Vec::new();
                for pool in (7..40_000).step_by(100) {
                    all.extend(of(&dir, 1_000 + pool, None).unwrap());
                }
                assert_eq!(all, before);
                looks += 1;
            }
            looks
        });
        while dir.merge().unwrap().is_some() {}
        done.store(true, std::sync::atomic::Ordering::Release);
        assert!(looking.join().unwrap() >= 1);
    });
    assert_eq!(dir.disk_stats().log_bytes, 0, "every log merged");
}

/// **A record of the base that does not read is stepped over, and no
/// lookup is whole after it**: 200 coins of one pool each, merged; one
/// byte changed in a record in the middle of the base, its header and
/// fences whole. The lookups find every coin's pool but what the record
/// held, the next record found byte by byte, and none that missed it is
/// whole; a merge with one more note keeps every
/// other entry, and none is whole after it (what it stepped over is of no
/// mint anyone can say).
///
/// Red (a merge's stream ended at the record): every coin after it lost.
/// Red (a lookup whole whatever did not read): whole.
#[test]
fn a_record_that_does_not_read_is_stepped_over_and_no_lookup_is_whole() {
    let path = folder("bad-record");
    let (dir, _) = open(&path, None, u64::MAX);
    for c in 0..200 {
        dir.note(&note(c, [10 + c, 999_999], &[c], 10 + c)).unwrap();
    }
    dir.merge().unwrap().unwrap();
    drop(dir);
    let base = path.join("base");
    let mut bytes = fs::read(&base).unwrap();
    let data_end = u64::from_le_bytes(bytes[40..48].try_into().unwrap()) as usize;
    let at = 64 + (data_end - 64) / 2;
    bytes[at] ^= 0xFF;
    fs::write(&base, &bytes).unwrap();
    let (dir, _) = open(&path, None, u64::MAX);
    let count = |dir: &DiskDirectory| {
        let (mut found, mut whole) = (0, 0);
        for c in 0..200 {
            let mut out = Vec::new();
            whole += usize::from(dir.pools_of_whole(&key(2, 10 + c), &mut out).unwrap());
            found += out.len();
        }
        (found, whole)
    };
    // What the record held is lost, the next found byte by byte: each
    // lookup that met it is not whole.
    let mut out = Vec::new();
    let mut found = 0;
    for c in 0..200 {
        let whole = dir.pools_of_whole(&key(2, 10 + c), &mut out).unwrap();
        found += out.len();
        assert!(!out.is_empty() || !whole, "coin {c} missing, said whole");
    }
    assert!(found >= 199, "{found} of 200");
    dir.note(&note(5_000, [5_000, 999_999], &[], 9_999))
        .unwrap();
    let report = dir.merge().unwrap().unwrap();
    assert!(report.notes >= 200, "{report:?}");
    let (found, whole) = count(&dir);
    assert!(found >= 199, "{found} of 200 after the merge");
    assert_eq!(whole, 0);
    assert!(dir.disk_stats().unread > 0);
}

/// **What a merge holds does not grow with the base**: two directories,
/// one with a base of 100 pools and one of 10,000 pools of 64 reads each,
/// each then given notes of a hundred of the same pools with no read, and
/// forgets that close as many logs as make a merge due; each merge is
/// charged its readers alone, the same, within its part.
///
/// Red (a merge charged for the base's notes): the second charged more.
#[test]
fn what_a_merge_holds_does_not_grow_with_the_base() {
    let mut charged = Vec::new();
    for pools in [100u64, 10_000] {
        let path = folder(&format!("merge-held-{pools}"));
        let (dir, _) = open(&path, None, u64::MAX);
        for p in 0..pools {
            let reads: Vec<u64> = (0..64).map(|r| p * 1_000 + r).collect();
            dir.note(&note(p, [1 + p % 50, 2_000_000], &reads, 10 + p))
                .unwrap();
        }
        dir.merge().unwrap().unwrap();
        for p in 0..100 {
            dir.note(&note(p, [1 + p % 50, 2_000_000], &[], 100_000 + p))
                .unwrap();
        }
        let mut gone = 1 << 40;
        while dir.disk_stats().logs <= disk::RUNS_MOST as u64 {
            dir.forget(&key(1, gone)).unwrap();
            gone += 1;
        }
        let report = dir.compact().unwrap().merged.expect("a merge due");
        assert!(report.charged <= disk::merge_bytes(), "{report:?}");
        charged.push(report.charged);
    }
    assert_eq!(charged[0], charged[1], "{charged:?}");
}

/// **A closed log makes a run due, and runs past their bounds a merge**:
/// notes past two logs' bytes close two logs, and the directory is due; a
/// compaction makes a run of each and merges none (two runs are under
/// both bounds), every note found in them. Logs closed by their forgets,
/// to the most runs there may be, then make a merge.
///
/// Red (due on the newest log's bytes alone): not due. Red (a compaction
/// that merges whatever): two runs merged.
#[test]
fn a_closed_log_makes_a_run_due_and_runs_past_their_bounds_a_merge() {
    let path = folder("runs");
    let (dir, _) = open(&path, None, u64::MAX);
    let mut n = 0u64;
    while dir.disk_stats().logs < 3 {
        dir.note(&note(n, [1 + n % 7, 3], &[n, n + 1], n)).unwrap();
        n += 1;
    }
    assert!(dir.merge_due(), "a closed log, due");
    let done = dir.compact().unwrap();
    assert_eq!((done.made, done.merged), (2, None));
    let stats = dir.disk_stats();
    assert_eq!((stats.runs, stats.merges, stats.logs), (2, 0, 1));
    let mut all = 0;
    for mint in 1..8 {
        let mut out = Vec::new();
        assert!(dir.pools_of_whole(&key(2, mint), &mut out).is_err(), "busy");
        dir.pools_of(&key(2, mint), Some(&key(2, 3)), &mut out)
            .unwrap();
        all += out.len() as u64;
    }
    assert_eq!(all, n, "every note found in the runs and the log");
    // Logs closed by their forgets, to the most runs there may be.
    let mut p = 1 << 40;
    while dir.disk_stats().logs + dir.disk_stats().runs < disk::RUNS_MOST as u64 + 2 {
        for _ in 0..disk::FORGETS_A_LOG {
            dir.forget(&key(1, p)).unwrap();
            p += 1;
        }
    }
    let done = dir.compact().unwrap();
    assert!(done.merged.is_some(), "merged past the most runs: {done:?}");
    assert_eq!(dir.disk_stats().runs, 0);
    let mut out = Vec::new();
    dir.pools_of(&key(2, 1), Some(&key(2, 3)), &mut out)
        .unwrap();
    assert!(!out.is_empty(), "the notes merged");
}

/// **A kill while a run is made loses nothing**: a log closed by its
/// forgets is made a run and let go; brought back beside its run (a kill
/// after the run's rename, before the log went), the open lets it go and
/// finds every note once. A half-made run under its other name, and the
/// pools forgotten of a run never renamed, are let go at the open.
#[test]
fn a_kill_while_a_run_is_made_loses_nothing() {
    let path = folder("kill-run");
    let (dir, _) = open(&path, None, u64::MAX);
    for pool in 0..30 {
        dir.note(&note(pool, [1, 2], &[pool], pool)).unwrap();
    }
    for p in 0..disk::FORGETS_A_LOG as u64 {
        dir.forget(&key(1, 1_000_000 + p)).unwrap();
    }
    // The log the forgets closed: the one before the newest.
    let mut logs: Vec<PathBuf> = fs::read_dir(&path)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().unwrap().to_str().unwrap().starts_with("log."))
        .collect();
    logs.sort();
    let log = logs[logs.len() - 2].clone();
    let closed = fs::read(&log).unwrap();
    assert!(dir.merge_due());
    assert_eq!(dir.compact().unwrap().made, 1);
    assert!(!log.exists(), "its log let go");
    drop(dir);
    fs::write(&log, &closed).unwrap();
    fs::write(path.join(format!("run.{:020}.making", 999)), b"half a run").unwrap();
    fs::write(path.join(format!("gone.{:020}", 998)), b"of no run").unwrap();
    let (dir, _) = open(&path, None, u64::MAX);
    let held = of(&dir, 1, None).unwrap();
    assert_eq!(held.len(), 30);
    assert!(!log.exists(), "its run there: the log let go");
    assert!(!path.join(format!("run.{:020}.making", 999)).exists());
    assert!(!path.join(format!("gone.{:020}", 998)).exists());
    assert_eq!(dir.disk_stats().runs, 1);
}

/// **A compaction holds no more runs than one merge streams**: forgets
/// close three logs past [`disk::RUNS_A_MERGE`] before any compaction (as
/// a writer does while a long merge runs), a note of the first mint in
/// each; one compaction makes a run of each and merges the oldest before
/// it makes one past them: one merge of that many, the three newest
/// left, never more runs held at once, every note found.
///
/// Red (every run made before the merge): twenty runs held at once.
#[test]
fn a_compaction_holds_no_more_runs_than_one_merge_streams() {
    let path = folder("piled-logs");
    let (dir, _) = open(&path, None, u64::MAX);
    let logs = disk::RUNS_A_MERGE as u64 + 3;
    let mut p = 0u64;
    for l in 0..logs {
        dir.note(&note(l, [1, 2], &[l], 10 + l)).unwrap();
        for _ in 0..disk::FORGETS_A_LOG {
            dir.forget(&key(4, p)).unwrap();
            p += 1;
        }
    }
    assert_eq!(dir.disk_stats().logs, logs + 1, "closed, and the newest");
    let done = dir.compact().unwrap();
    assert_eq!(done.made, logs);
    let merged = done.merged.expect("a merge");
    assert_eq!(merged.runs, disk::RUNS_A_MERGE as u64);
    let stats = dir.disk_stats();
    assert_eq!((stats.merges, stats.runs), (1, 3));
    assert!(stats.runs_most <= disk::RUNS_A_MERGE as u64, "{stats:?}");
    assert_eq!(of(&dir, 1, None).unwrap().len() as u64, logs);
}
