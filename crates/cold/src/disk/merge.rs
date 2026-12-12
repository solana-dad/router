//! **A merge**: the base and the oldest runs
//! ([`RUNS_A_MERGE`](super::RUNS_A_MERGE) at most) streamed at once, in
//! the order of their key (the mint an entry is under, the other mint, the
//! pool), into a new base, held to the bound.
//!
//! Each file is read through a reader of its own ([`READER`] bytes); at
//! each key the entries of it are folded oldest first, the base's then
//! each run's: a run that forgot the pool first lets what came before go,
//! a run's note is merged over what came before (its reads added, as
//! first noted otherwise), and an entry only one file holds, that no
//! later run forgot, is copied as it was read and checked. What a merge
//! holds is its readers, one key's entries and its count of freshness,
//! whatever the sizes of the base and the runs (its part,
//! [`MERGE`](super::MERGE), [`merge_bytes`]).
//!
//! The new base is written under another name, the bytes of its entries
//! counted by the slot they were seen at, in buckets of [`BUCKET_SLOTS`]
//! slots, made twice as wide as often as they are past [`BUCKETS_MOST`].
//! Where it is past the bound (`directory.max_gb`), a second pass over it
//! leaves out the least fresh notes by whole buckets, each counted. It is
//! synced and renamed over the old one, the folder synced; the runs it
//! holds are swapped out under the lock and their files removed.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};

use dad_budget::{Ledger, PartId};
use dad_source::PoolNote;

use super::base::{Base, BaseWriter, Entries, Raw};
use super::record::{self, UNDER_FIRST};
use super::run::{self, Run};
use super::{failed, DiskDirectory, BASE, BUCKET_SLOTS, MERGING, RUNS_A_MERGE};
use crate::api::DirectoryError;
use crate::memory::merged;

/// **What one merge did.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MergeReport {
    /// The runs it merged, and the last log they held.
    pub runs: u64,
    pub logs_to: u64,
    /// The notes of the new base, and its entries' bytes.
    pub notes: u64,
    pub bytes: u64,
    /// The notes left out to hold the bound, and their bytes (both
    /// entries of each).
    pub dropped: u64,
    pub dropped_bytes: u64,
    /// The oldest slot kept where some were left out: the first of the
    /// oldest bucket kept (`u64::MAX`: none kept).
    pub kept_from: Option<u64>,
    /// Records of the files merged that did not read, stepped over.
    pub unread: u64,
    /// What its work was charged at: its readers and its count of
    /// freshness, or, merged at once ([`DiskDirectory::merge`]), the most
    /// making a run before it was.
    pub charged: u64,
}

impl MergeReport {
    /// This merge and a `later` one said as one: the runs both merged,
    /// what both left out and stepped over, the later's base, the more
    /// either was charged.
    pub(crate) fn and(self, later: MergeReport) -> MergeReport {
        MergeReport {
            runs: self.runs + later.runs,
            logs_to: later.logs_to,
            notes: later.notes,
            bytes: later.bytes,
            dropped: self.dropped + later.dropped,
            dropped_bytes: self.dropped_bytes + later.dropped_bytes,
            kept_from: match (self.kept_from, later.kept_from) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => b.or(a),
            },
            unread: self.unread + later.unread,
            charged: self.charged.max(later.charged),
        }
    }
}

/// What each file a merge streams is read through.
pub(crate) const READER: usize = 256 << 10;

/// **The most buckets a merge's count of freshness holds**: past them,
/// each is made twice as wide.
pub const BUCKETS_MOST: usize = 4_096;

/// What the count of freshness takes at most: its entries, one past
/// [`BUCKETS_MOST`], in nodes half full, twice while it is made wider.
const FRESHNESS: u64 = 2 * (BUCKETS_MOST as u64 + 1) * 2 * std::mem::size_of::<(u64, u64)>() as u64;

/// **The most a merge's work is charged at**: folding one log into a run
/// (a log of `LOG_BYTES` at most), or streaming the base and
/// [`RUNS_A_MERGE`] runs at once with its count of freshness, whichever is
/// more.
pub const fn merge_bytes() -> u64 {
    let streams = (RUNS_A_MERGE as u64 + 1) * READER as u64 + FRESHNESS;
    let fold = run::most_held();
    if fold > streams {
        fold
    } else {
        streams
    }
}

#[cfg(unix)]
pub(crate) fn sync_folder(folder: &Path) -> io::Result<()> {
    fs::File::open(folder)?.sync_all()
}

#[cfg(not(unix))]
pub(crate) fn sync_folder(_folder: &Path) -> io::Result<()> {
    Ok(())
}

/// **What a merge's work holds**, charged to its part as it grows and
/// given back whole when dropped.
pub(crate) struct Charged<'a> {
    ledger: &'a Ledger,
    part: Option<PartId>,
    pub bytes: u64,
}

impl<'a> Charged<'a> {
    pub fn new(ledger: &'a Ledger, part: Option<PartId>) -> Charged<'a> {
        if let Some(part) = part {
            ledger.charge(part, 1, 0);
        }
        Charged {
            ledger,
            part,
            bytes: 0,
        }
    }

    pub fn add(&mut self, bytes: u64) {
        if let Some(part) = self.part {
            self.ledger.charge(part, 0, bytes);
        }
        self.bytes += bytes;
    }
}

impl Drop for Charged<'_> {
    fn drop(&mut self) {
        if let Some(part) = self.part {
            self.ledger.credit(part, 1, self.bytes);
        }
    }
}

/// One file of a merge, read in order.
struct Cursor<'r> {
    entries: Entries,
    head: Option<Raw>,
    /// The run it is, where it is one.
    run: Option<&'r Run>,
}

impl Cursor<'_> {
    fn advance(&mut self) {
        self.head = self.entries.next_raw();
    }
}

/// What a key folds to.
enum Value {
    None,
    /// The entry of one file, as it was read.
    Copy(usize),
    /// A note made of several.
    Note(u8, PoolNote),
}

/// **Streams `base` and `runs` in key order**, each key folded oldest
/// first, handing each entry that stays to `emit`: the entry as read
/// (head and record) or a note made of several (side, note). What did not
/// read is counted in the result.
fn stream(
    base: Option<&Base>,
    runs: &[Arc<Run>],
    mut emit: impl FnMut(Result<(&Raw, &[u8]), (u8, &PoolNote)>) -> io::Result<()>,
) -> io::Result<u64> {
    let mut cursors: Vec<Cursor<'_>> = Vec::with_capacity(runs.len() + 1);
    if let Some(base) = base {
        cursors.push(Cursor {
            entries: base.entries(READER)?,
            head: None,
            run: None,
        });
    }
    for r in runs {
        cursors.push(Cursor {
            entries: r.file.entries(READER)?,
            head: None,
            run: Some(r),
        });
    }
    for c in &mut cursors {
        c.advance();
    }
    while let Some(key) = cursors.iter().filter_map(|c| c.head.map(|h| h.key)).min() {
        let mut value = Value::None;
        for (i, c) in cursors.iter().enumerate() {
            if c.run.is_some_and(|r| r.forgot(&key.2)) {
                value = Value::None;
            }
            let Some(head) = c.head.filter(|h| h.key == key) else {
                continue;
            };
            value = match value {
                Value::None => Value::Copy(i),
                Value::Copy(j) => {
                    let (old, new) = (cursors[j].entries.note(), c.entries.note());
                    match (old, new) {
                        (Some(old), Some(new)) => {
                            let side = cursors[j].head.map_or(head.side, |h| h.side);
                            Value::Note(side, merged(old, &new))
                        }
                        (_, Some(new)) => Value::Note(head.side, new),
                        (Some(old), None) => Value::Note(head.side, old),
                        (None, None) => Value::None,
                    }
                }
                Value::Note(side, old) => match c.entries.note() {
                    Some(new) => Value::Note(side, merged(old, &new)),
                    None => Value::Note(side, old),
                },
            };
        }
        match &value {
            Value::None => {}
            Value::Copy(i) => {
                let c = &cursors[*i];
                if let Some(head) = &c.head {
                    emit(Ok((head, c.entries.record())))?;
                }
            }
            Value::Note(side, n) => emit(Err((*side, n)))?,
        }
        for c in &mut cursors {
            if c.head.is_some_and(|h| h.key == key) {
                c.advance();
            }
        }
    }
    Ok(cursors.iter().map(|c| c.entries.unread).sum())
}

/// **The bytes a merge wrote, by the slot their notes were seen at**: in
/// buckets of [`BUCKET_SLOTS`] slots, made twice as wide as often as they
/// are more than [`BUCKETS_MOST`], so that it holds the same whatever the
/// slots span.
pub(crate) struct Freshness {
    buckets: BTreeMap<u64, u64>,
    /// The slots of a bucket: [`BUCKET_SLOTS`] times a power of two.
    pub width: u64,
}

impl Freshness {
    pub fn new() -> Freshness {
        Freshness {
            buckets: BTreeMap::new(),
            width: BUCKET_SLOTS,
        }
    }

    /// `bytes` more of notes seen at `slot`.
    pub fn add(&mut self, slot: u64, bytes: u64) {
        *self.buckets.entry(slot / self.width).or_default() += bytes;
        while self.buckets.len() > BUCKETS_MOST {
            let was = std::mem::take(&mut self.buckets);
            for (bucket, bytes) in was {
                *self.buckets.entry(bucket / 2).or_default() += bytes;
            }
            self.width = self.width.saturating_mul(2);
        }
    }

    /// The buckets held.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.buckets.len()
    }

    /// Every byte counted.
    pub fn total(&self) -> u64 {
        self.buckets.values().sum()
    }

    /// **The first slot kept** so that what is kept is at most `max`, the
    /// least fresh buckets left out whole: `u64::MAX` where none is kept.
    pub fn kept_from(&self, max: u64) -> u64 {
        let mut kept = self.total();
        for (&bucket, &bytes) in &self.buckets {
            if kept <= max {
                return bucket.saturating_mul(self.width);
            }
            kept -= bytes;
        }
        u64::MAX
    }
}

/// The side an entry of `n` under the mint of `key` is kept as.
fn side_of(side: u8, n: &PoolNote) -> u8 {
    if n.mints[0] == n.mints[1] {
        UNDER_FIRST
    } else {
        side
    }
}

impl DiskDirectory {
    /// **Merges the oldest runs into the base**, [`RUNS_A_MERGE`] at most,
    /// with the lock of compaction held by the caller: `None` where there
    /// is none.
    pub(crate) fn merge_runs(&self) -> Result<Option<MergeReport>, DirectoryError> {
        let (old, runs) = {
            let held = self.held();
            let runs: Vec<Arc<Run>> = held.runs.iter().take(RUNS_A_MERGE).cloned().collect();
            (held.base.clone(), runs)
        };
        let Some(upto) = runs.last().map(|r| r.n) else {
            return Ok(None);
        };
        let made = self.write(old.as_deref(), &runs, upto);
        let (new, report) = match made {
            Ok(made) => made,
            Err(e) => {
                let _ = fs::remove_file(self.folder.join(MERGING));
                self.due.store(true, Ordering::Release);
                return Err(failed(e));
            }
        };
        {
            let mut held = self.held();
            let was = held.base.replace(Arc::new(new));
            self.charge_fences(held.base.as_deref(), was.as_deref());
            let fences_runs: u64 = held
                .runs
                .iter()
                .filter(|r| r.n <= upto)
                .map(|r| r.held())
                .sum();
            if let Some(part) = self.parts.fences {
                self.ledger.credit(part, 0, fences_runs);
            }
            held.runs.retain(|r| r.n > upto);
            held.generation += 1;
            held.stats.merges += 1;
            held.stats.dropped += report.dropped;
            held.stats.dropped_bytes += report.dropped_bytes;
            held.stats.unread += report.unread;
            held.lost += report.unread;
        }
        for r in &runs {
            if let Err(e) = run::remove(&self.folder, r.n) {
                return Err(failed(e));
            }
        }
        Ok(Some(report))
    }

    /// The new base of `old` and `runs`, renamed over the old one, and
    /// what it holds.
    fn write(
        &self,
        old: Option<&Base>,
        runs: &[Arc<Run>],
        upto: u64,
    ) -> io::Result<(Base, MergeReport)> {
        let mut report = MergeReport {
            runs: runs.len() as u64,
            logs_to: upto,
            ..MergeReport::default()
        };
        let mut charged = Charged::new(&self.ledger, self.parts.merge);
        charged.add((runs.len() as u64 + u64::from(old.is_some())) * READER as u64 + FRESHNESS);
        let merging = self.folder.join(MERGING);
        let mut fresh = Freshness::new();
        {
            let mut out = BaseWriter::create(&merging)?;
            report.unread = stream(old, runs, |entry| match entry {
                Ok((raw, bytes)) => {
                    fresh.add(raw.seen, bytes.len() as u64);
                    out.push_raw(raw, bytes)
                }
                Err((side, n)) => {
                    fresh.add(n.seen_slot, record::note_len(n) as u64);
                    out.push(side_of(side, n), n)
                }
            })?;
            out.finish(upto)?;
        }
        report.charged = charged.bytes;
        let path = self.folder.join(BASE);
        if fresh.total() > self.max_bytes {
            // The least fresh buckets left out, in a pass over what was
            // written.
            let from = fresh.kept_from(self.max_bytes);
            report.kept_from = Some(from);
            let written = Base::open(&merging)?
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "the base just written"))?;
            let held = self.folder.join(format!("{MERGING}.held"));
            let mut out = BaseWriter::create(&held)?;
            let mut entries = written.entries(READER)?;
            while let Some(raw) = entries.next_raw() {
                if from != u64::MAX && raw.seen / fresh.width >= from / fresh.width {
                    out.push_raw(&raw, entries.record())?;
                } else {
                    report.dropped += u64::from(raw.side == UNDER_FIRST);
                    report.dropped_bytes += entries.record().len() as u64;
                }
            }
            out.finish(upto)?;
            drop(written);
            fs::rename(&held, &merging)?;
        }
        fs::rename(&merging, &path)?;
        sync_folder(&self.folder)?;
        let new = Base::open(&path)?
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "the base just written"))?;
        report.notes = new.header.notes;
        report.bytes = new.header.data_bytes();
        Ok((new, report))
    }
}

/// The lock of compaction, held for one compaction.
pub(crate) fn one(lock: &std::sync::Mutex<()>) -> std::sync::MutexGuard<'_, ()> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}
