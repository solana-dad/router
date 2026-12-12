//! What the directory on disk does with a write that fails part-way,
//! held with a fault only a test sets; runs a folder holds past what one
//! merge streams; and a count of freshness over slots far apart.

use super::*;

use dad_venue::info::VenueId;

fn key(kind: u8, n: u64) -> Address {
    let mut bytes = [kind; 32];
    bytes[..8].copy_from_slice(&n.to_le_bytes());
    Address::new_from_array(bytes)
}

fn note(pool: u64, slot: u64) -> PoolNote {
    PoolNote::new(
        key(1, pool),
        VenueId(7),
        [key(2, 1), key(2, 2)],
        [key(3, pool)],
        slot,
    )
}

fn folder(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/test-state/cold-unit")
        .join(name);
    let _ = fs::remove_dir_all(&path);
    path.join(FOLDER)
}

fn open(path: &Path) -> DiskDirectory {
    let (ledger, ids) = Ledger::new(None, &[RECENT, fences(1 << 30), merge_part()]).unwrap();
    let parts = Parts {
        recent: ids[0],
        fences: Some(ids[1]),
        merge: Some(ids[2]),
    };
    DiskDirectory::open(path, Arc::new(ledger), parts, 1 << 30).unwrap()
}

fn held(dir: &DiskDirectory) -> usize {
    let mut out = Vec::new();
    dir.pools_of(&key(2, 1), None, &mut out).unwrap();
    out.len()
}

/// **A write that fails part-way loses no later note**: five notes, then
/// one whose write puts its first eleven bytes and fails (a full disk),
/// then five that are written. The failed note is said and counted, the
/// log is cut back to its last whole record, and the five after it are
/// read back after a restart and after a merge. While the directory holds
/// a note no file has, no lookup is whole.
///
/// Red (the log not cut back): the five after it are lost at the restart.
#[test]
fn a_write_that_fails_part_way_loses_no_later_note() {
    let path = folder("failed-write");
    let dir = open(&path);
    for pool in 0..5 {
        dir.note(&note(pool, 5)).unwrap();
    }
    dir.held().log.fail_after = Some(11);
    assert!(dir.note(&note(5, 6)).is_err(), "said");
    for pool in 6..11 {
        dir.note(&note(pool, 6)).unwrap();
    }
    assert_eq!(dir.disk_stats().failed, 1);
    let mut out = Vec::new();
    assert!(
        !dir.pools_of_whole(&key(2, 1), &mut out).unwrap(),
        "not whole"
    );
    drop(dir);
    let dir = open(&path);
    assert_eq!(held(&dir), 10, "every note but the one not written");
    assert_eq!(dir.disk_stats().torn, 0, "nothing torn: it was cut back");
    let report = dir.merge().unwrap().unwrap();
    assert_eq!(report.notes, 10);
    assert_eq!(dir.disk_stats().torn, 0);
    assert_eq!(held(&dir), 10);
}

/// **A run counts a log whose end is torn**: bytes after the last whole
/// record (what an earlier failure the cut did not reach left) are counted
/// torn by the run made of the log, and every whole record before them is
/// merged.
#[test]
fn a_run_counts_a_torn_log() {
    let path = folder("torn-merge");
    let dir = open(&path);
    for pool in 0..5 {
        dir.note(&note(pool, 5)).unwrap();
    }
    let n = dir.held().log.n;
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(log::path(&path, n))
        .unwrap();
    std::io::Write::write_all(&mut file, &[150, 0, 0, 0, 1, 2, 3]).unwrap();
    let report = dir.merge().unwrap().unwrap();
    assert_eq!(report.notes, 5);
    assert_eq!(dir.disk_stats().torn, 1);
}

/// **Runs a folder holds past what one merge streams are merged that many
/// at a time**: forgets close three logs past [`RUNS_A_MERGE`], each made a
/// run with no merge between (as merges that failed leave them), notes of
/// the first mint among them; at the next open a compaction streams the
/// oldest [`RUNS_A_MERGE`] runs into the base and leaves the three newest,
/// under [`RUNS_MOST`]; every note is found and a merge then takes the
/// rest.
///
/// Red (a merge streams every run): one merge of all of them, no run left.
#[test]
fn runs_past_what_a_merge_streams_are_merged_that_many_at_a_time() {
    let path = folder("piled-runs");
    let dir = open(&path);
    let logs = RUNS_A_MERGE as u64 + 3;
    let mut p = 0u64;
    for l in 0..logs {
        dir.note(&note(l, 10 + l)).unwrap();
        for _ in 0..FORGETS_A_LOG {
            dir.forget(&key(4, p)).unwrap();
            p += 1;
        }
    }
    let closed: Vec<u64> = {
        let held = dir.held();
        held.logs
            .keys()
            .copied()
            .filter(|n| *n < held.log.n)
            .collect()
    };
    assert_eq!(closed.len() as u64, logs);
    drop(dir);
    for n in &closed {
        run::make(&path, *n).unwrap();
    }
    let dir = open(&path);
    assert_eq!(dir.disk_stats().runs, logs, "every run held at the open");
    assert!(dir.merge_due());
    let done = dir.compact().unwrap();
    let merged = done.merged.expect("merged");
    assert_eq!(merged.runs, RUNS_A_MERGE as u64, "the oldest, that many");
    assert!(merged.charged <= merge_bytes(), "{merged:?}");
    let stats = dir.disk_stats();
    assert_eq!((stats.merges, stats.runs), (1, 3));
    assert_eq!(held(&dir), logs as usize, "every note found");
    let rest = dir.merge().unwrap().unwrap();
    assert_eq!(rest.runs, 3);
    assert_eq!(held(&dir), logs as usize);
}

/// **A count of freshness holds the same however far apart its slots
/// are**: a million notes, each at a slot of its own bucket, are counted
/// in [`BUCKETS_MOST`] buckets at most, each wider; what is kept from the
/// first slot it gives holds no more than asked and no less than one
/// bucket under it, the least fresh left out.
///
/// Red (buckets never made wider): a million buckets.
#[test]
fn a_count_of_freshness_holds_the_same_however_far_apart_its_slots_are() {
    let mut fresh = merge::Freshness::new();
    let notes = 1_000_000u64;
    for i in 0..notes {
        // Out of order, as a merge meets them: by key, not by slot.
        let slot = (i * 7_919 % notes) * BUCKET_SLOTS;
        fresh.add(slot, 10);
    }
    assert!(fresh.len() <= BUCKETS_MOST, "{} buckets", fresh.len());
    assert_eq!(fresh.total(), notes * 10);
    let max = notes * 10 / 3;
    let from = fresh.kept_from(max);
    let kept = (0..notes).filter(|i| i * BUCKET_SLOTS >= from).count() as u64 * 10;
    assert!(kept <= max, "{kept} kept over {max}");
    let bucket = fresh.width / BUCKET_SLOTS * 10;
    assert!(
        kept + bucket >= max,
        "{kept} kept, a bucket {bucket} under {max}"
    );
}
