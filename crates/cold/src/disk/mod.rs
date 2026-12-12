//! **The directory on disk** (`state.dir`): the notes of a router's pools
//! kept across its restarts, in a folder, `directory/`, of three kinds of
//! files, each sorted or append-only:
//!
//! - append-only **logs**: each note and each forget, a record each with
//!   its checksum, to the newest log, read back at the open. What a log
//!   says is also held in memory, its part of `cold.recent` ([`RECENT`]),
//!   until its run is made. A log closes past [`LOG_BYTES`], past
//!   [`FORGETS_A_LOG`] forgets, or when `cold.recent` let one of its notes
//!   go for room; notes go to the next;
//! - **runs**: each closed log, folded alone and sorted as the base is,
//!   in a file of the base's format beside the pools it forgot,
//!   made in the background ([`DiskDirectory::compact`]);
//! - a sorted **base** file: every note under each of its two mints, in
//!   the order of the mint, the other mint and the pool, a fence of 24
//!   bytes every 4 KiB of it held in memory.
//!
//! A **lookup** is a binary search among the fences of the base and of
//! each run, and one positioned read of each, with what the logs not made
//! runs say folded over them; no file is mapped. A **merge** streams the
//! base and the oldest runs, [`RUNS_A_MERGE`] at most, at once, in key
//! order, into a new base (the module `merge`): past [`RUNS_BYTES`] of
//! runs or [`RUNS_MOST`] runs, and at once where asked
//! ([`DiskDirectory::merge`]). What it holds is a reader a file and a
//! count of freshness of [`BUCKETS_MOST`] buckets at most, whatever the
//! sizes of the base and the runs, the slots its notes span, or the runs
//! that piled up. A merge that would write more than the bound
//! (`directory.max_gb`) leaves out the notes seen least lately, by whole
//! buckets of [`BUCKET_SLOTS`] slots or a power of two of them, and
//! counts what it left out. A router stops with no merge: its newest log
//! synced, read back at the next start.
//!
//! **What a kill costs.** A record is written with one call: a process
//! killed mid-write leaves at most that record torn, which the open cuts
//! off. A write that fails part-way (a full disk) is cut back at once to
//! the last whole record, or, where that fails too, the next note goes to
//! a new log; each such note is counted ([`DiskStats::failed`]). A run is
//! written under another name and renamed into place after the pools it
//! forgot, its log let go after; a kill between leaves the log, read
//! again. A kill mid-merge leaves the old base, whose header names the
//! last log it holds, and every run after it; one after the rename leaves
//! runs the new base holds, which the open lets go by the same header.
//! Either way at most the record being written is lost.
//!
//! **What does not read**: a record of the base or a run whose length fits
//! and whose checksum does not is stepped over; bytes that do not read as
//! a record's head are left for the next fence. Each is counted
//! ([`DiskStats::unread`]); a merge keeps every other entry.
//!
//! **Whether a lookup is whole** ([`Directory::pools_of_whole`]): it holds
//! every note given since the open, unless one was let go: by
//! `cold.recent`, until its log's run is made; or for good, by a write
//! that failed, a merge that left notes out for the bound or stepped over
//! a record that did not read (whose mint no one can say). A lookup that
//! itself met a record that did not read is not whole either. A router
//! lists a coin again only on a whole lookup.
//!
//! **What it costs in memory**: the fences of the base and the runs and
//! the pools the runs forgot (a part of their own, [`FENCES`], fixed at
//! what they take at most), `cold.recent` (what each operation holds, its
//! entry and its note, [`recent_bytes`]), and the work of making a run or
//! merging (a fixed part, [`MERGE`], at what folding one log or streaming
//! the most files takes, [`merge_bytes`]). A compaction merges before it
//! makes a run past what the fences' part is fixed for.
//!
//! One lock over what is in memory, held for the length of a call and
//! never across a read of a file, the making of a run or a merge's
//! writing; a run or a merge is swapped in under it with no walk.

pub(crate) mod base;
pub(crate) mod log;
mod merge;
pub(crate) mod recent;
pub(crate) mod record;
pub(crate) mod run;

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use dad_budget::{Bound, Ledger, PartId, PartSpec, Tier};
use dad_source::PoolNote;
use dad_venue::Address;

use crate::api::{Directory, DirectoryError, DirectoryStats, BY_MINT};
use crate::memory::merged;
use base::Base;
use log::{Log, Unwritten};
use merge::Charged;
use recent::Recent;
use record::Said;
use run::Run;

pub use merge::{merge_bytes, MergeReport, BUCKETS_MOST};

/// **The part the logs' notes held in memory are**: a memo of half a
/// percent of the budget.
pub const RECENT: PartSpec = PartSpec {
    name: "cold.recent",
    tier: Tier::Memo,
    bound: Bound::Share { bps: 50, max: None },
};

/// **The part the fences are**, of the base and of the runs, and the
/// pools the runs forgot: fixed at what they take at most beside a base of
/// `max_bytes`.
pub fn fences(max_bytes: u64) -> PartSpec {
    let runs = RUNS_BYTES + 2 * LOG_BYTES;
    let blocks = max_bytes.saturating_add(runs) / base::BLOCK + RUNS_A_MERGE as u64 + 1;
    PartSpec {
        name: FENCES,
        tier: Tier::Fixed,
        bound: Bound::Bytes(
            blocks
                .saturating_mul(base::FENCE)
                .saturating_add(RUNS_A_MERGE as u64 * FORGETS_A_LOG as u64 * 32),
        ),
    }
}

/// The name of the fences' part.
pub const FENCES: &str = "cold.fences";

/// **The part a merge's work is**, fixed at what making a run or merging
/// takes at most ([`merge_bytes`]).
pub fn merge_part() -> PartSpec {
    PartSpec {
        name: MERGE,
        tier: Tier::Fixed,
        bound: Bound::Bytes(merge_bytes()),
    }
}

/// The name of a merge's part.
pub const MERGE: &str = "cold.merge";

/// **A log closes past this many bytes**: what making one run folds at
/// most.
pub const LOG_BYTES: u64 = 4 << 20;

/// **A log closes past this many forgets**: what one run's pools
/// forgotten hold in memory at most.
pub const FORGETS_A_LOG: usize = 4_096;

/// **A merge is due past this many bytes of runs** (each note is two
/// entries of a run: design 6.1's 64 MiB of logs), **or this many runs**:
/// what a lookup reads at most beside the base. A start that notes five
/// million pools wrote 29.9 GB in all at half this, 16.8 GB at this (14
/// merges; logs 0.91 GB of it).
pub const RUNS_BYTES: u64 = 128 << 20;
pub const RUNS_MOST: usize = 16;

/// **The most runs one merge streams**, the oldest, and the most a
/// compaction holds: it merges before it makes another past them, or past
/// [`RUNS_BYTES`]. Runs a folder holds past them (merges that failed) are
/// merged that many at a time.
pub const RUNS_A_MERGE: usize = RUNS_MOST + 1;

/// **What `cold.recent` holds a note at**, the first time a log says it:
/// its entry in three maps, twice, its box and its reads.
pub fn recent_bytes(n: &PoolNote) -> u64 {
    recent::bytes_of(&recent::Op::noted(None, n))
}

/// The slots of one bucket of freshness a merge drops whole, made twice
/// as wide as often as the notes it writes span more than
/// [`BUCKETS_MOST`] of them.
pub const BUCKET_SLOTS: u64 = 64;

/// The folder of the directory within the state's.
pub const FOLDER: &str = "directory";

const BASE: &str = "base";
const MERGING: &str = "base.merging";
const SET_ASIDE: &str = "base.unread";

/// **The parts of the ledger a directory on disk is counted in**: the
/// logs' notes held in memory ([`RECENT`]), and where given the fences
/// ([`fences`]) and a merge's work ([`merge_part`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parts {
    pub recent: PartId,
    pub fences: Option<PartId>,
    pub merge: Option<PartId>,
}

/// **What the directory on disk holds and did**, beside
/// [`DirectoryStats`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DiskStats {
    /// The notes in the base, and its entries' bytes.
    pub base_notes: u64,
    pub base_bytes: u64,
    /// The fences held in memory, of the base and the runs.
    pub fences: u64,
    /// The logs not made runs yet (the newest among them), and their
    /// bytes.
    pub logs: u64,
    pub log_bytes: u64,
    /// The runs not merged yet, and their entries' bytes; the most runs
    /// held at once since the open.
    pub runs: u64,
    pub run_bytes: u64,
    pub runs_most: u64,
    /// The operations the logs say, held in memory, and their bytes.
    pub recent: u64,
    pub recent_bytes: u64,
    /// What `cold.recent` let go, still in the logs.
    pub recent_evicted: u64,
    /// The runs made and the merges done since the open, the notes merges
    /// left out to hold the bound, with their bytes, and every byte the
    /// directory wrote to its runs and its bases.
    pub made: u64,
    pub merges: u64,
    pub dropped: u64,
    pub dropped_bytes: u64,
    pub written: u64,
    /// Notes and forgets whose record could not be written, since the
    /// open.
    pub failed: u64,
    /// Records that did not read: torn at a log's end, or stepped over in
    /// the base or a run at a lookup or a merge.
    pub torn: u64,
    pub unread: u64,
    /// A base file that did not read at the open, set aside
    /// (`base.unread`).
    pub set_aside: bool,
    /// A run is to be made or a merge is due.
    pub merge_due: bool,
}

/// What the lock guards.
struct Held {
    base: Option<Arc<Base>>,
    /// The runs not merged, oldest first.
    runs: Vec<Arc<Run>>,
    /// Moves with each run or base swapped in: a lookup that read the
    /// files it took folds what the logs say only over those.
    generation: u64,
    log: Log,
    /// The forgets the newest log holds.
    forgets: usize,
    /// Records a merge stepped over: their entries are in no file now,
    /// of what mint no one can say.
    lost: u64,
    /// The logs not made runs, and their bytes, the newest among them.
    logs: BTreeMap<u64, u64>,
    recent: Recent,
    payload: Vec<u8>,
    buf: Vec<u8>,
    stats: DiskStats,
}

impl Held {
    fn log_bytes(&self) -> u64 {
        self.logs.values().sum()
    }

    fn run_bytes(&self) -> u64 {
        self.runs.iter().map(|r| r.bytes()).sum()
    }

    /// A closed log to make a run of, the newest one where its part let a
    /// note go, or runs enough to merge.
    fn due(&self) -> bool {
        self.logs.keys().any(|n| *n < self.log.n)
            || (self.recent.evicted_in(self.log.n) && self.log.bytes > 0)
            || self.runs_due()
    }

    /// Runs enough to merge.
    fn runs_due(&self) -> bool {
        self.runs.len() >= RUNS_MOST || self.run_bytes() >= RUNS_BYTES
    }

    /// Runs the fences' part is fixed for: no other is made before a merge.
    fn runs_full(&self) -> bool {
        self.runs.len() >= RUNS_A_MERGE || self.run_bytes() >= RUNS_BYTES
    }
}

/// **A directory on disk.** See the [module](self).
pub struct DiskDirectory {
    folder: PathBuf,
    ledger: Arc<Ledger>,
    parts: Parts,
    max_bytes: u64,
    held: Mutex<Held>,
    /// One run or merge at a time.
    merging: Mutex<()>,
    due: AtomicBool,
}

fn failed(e: io::Error) -> DirectoryError {
    DirectoryError::Failed(e.to_string())
}

/// **What a lookup found** beside its notes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Found {
    /// More notes of the mint than asked for: it stopped.
    past: bool,
    /// It holds every note given since the open.
    whole: bool,
}

/// **What one compaction did** ([`DiskDirectory::compact`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Compacted {
    /// The runs it made, and the most making one was charged.
    pub made: u64,
    pub charged: u64,
    /// The merges it did, where one was due, said as one.
    pub merged: Option<MergeReport>,
}

impl DiskDirectory {
    /// **Opens the directory in `folder`** (made where it is not): its
    /// base, every run the base does not hold, then every log made no run,
    /// in order, each to its first record that does not read and cut there.
    /// Its parts of `ledger` are `parts` ([`Parts`]); a merge keeps the base
    /// within `max_bytes`.
    ///
    /// A base that does not read is set aside and the directory opens
    /// without it, said in [`DiskStats::set_aside`]: what it held is found
    /// again as a pool never seen is. A run that does not read is let go,
    /// its log read again where it is still there.
    pub fn open(
        folder: &Path,
        ledger: Arc<Ledger>,
        parts: Parts,
        max_bytes: u64,
    ) -> Result<DiskDirectory, DirectoryError> {
        fs::create_dir_all(folder).map_err(failed)?;
        for stray in [MERGING.to_string(), format!("{MERGING}.held")] {
            match fs::remove_file(folder.join(stray)) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(failed(e)),
                _ => {}
            }
        }
        run::sweep(folder).map_err(failed)?;
        let mut stats = DiskStats::default();
        let base = match Base::open(&folder.join(BASE)) {
            Ok(base) => base,
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                fs::rename(folder.join(BASE), folder.join(SET_ASIDE)).map_err(failed)?;
                stats.set_aside = true;
                None
            }
            Err(e) => return Err(failed(e)),
        };
        let merged_to = base.as_ref().map_or(0, |b| b.header.merged_to);
        let mut runs = Vec::new();
        for n in run::numbers(folder).map_err(failed)? {
            if n <= merged_to {
                run::remove(folder, n).map_err(failed)?;
                continue;
            }
            match run::open(folder, n) {
                Ok(r) => runs.push(Arc::new(r)),
                Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                    run::remove(folder, n).map_err(failed)?;
                }
                Err(e) => return Err(failed(e)),
            }
        }
        stats.runs_most = runs.len() as u64;
        let mut recent = Recent::default();
        let mut logs = BTreeMap::new();
        for n in log::numbers(folder).map_err(failed)? {
            if n <= merged_to || runs.iter().any(|r| r.n == n) {
                fs::remove_file(log::path(folder, n)).map_err(failed)?;
                continue;
            }
            let replayed = log::replay(folder, n, true, |said| {
                recent.apply(&said, n);
            })
            .map_err(failed)?;
            stats.torn += u64::from(replayed.torn);
            logs.insert(n, replayed.whole);
        }
        let last_run = runs.last().map_or(merged_to, |r| r.n);
        let newest = logs
            .keys()
            .next_back()
            .copied()
            .filter(|n| *n > last_run)
            .unwrap_or(last_run.max(merged_to) + 1);
        let log = Log::open(folder, newest).map_err(failed)?;
        logs.insert(newest, log.bytes);
        ledger.charge(parts.recent, recent.len() as u32, recent.bytes);
        let directory = DiskDirectory {
            folder: folder.to_path_buf(),
            ledger,
            parts,
            max_bytes,
            held: Mutex::new(Held {
                base: base.map(Arc::new),
                runs,
                generation: 0,
                log,
                forgets: 0,
                lost: 0,
                logs,
                recent,
                payload: Vec::new(),
                buf: Vec::new(),
                stats,
            }),
            merging: Mutex::new(()),
            due: AtomicBool::new(false),
        };
        {
            let mut held = directory.held();
            directory.charge_fences(held.base.as_deref(), None);
            if let Some(part) = parts.fences {
                let runs: u64 = held.runs.iter().map(|r| r.held()).sum();
                directory.ledger.charge(part, 0, runs);
            }
            directory.bound(&mut held);
        }
        Ok(directory)
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The fences of `now` charged, those of `was` credited.
    fn charge_fences(&self, now: Option<&Base>, was: Option<&Base>) {
        let Some(part) = self.parts.fences else {
            return;
        };
        if let Some(was) = was {
            self.ledger
                .credit(part, was.fences() as u32, was.fences() as u64 * base::FENCE);
        }
        if let Some(now) = now {
            self.ledger
                .charge(part, now.fences() as u32, now.fences() as u64 * base::FENCE);
        }
    }

    /// `cold.recent` held to its bound; due where a run is to be made (of
    /// a closed log, or of the newest where its part let a note go, so that
    /// its run finds the note again) or a merge is.
    fn bound(&self, held: &mut Held) {
        let gone = held.recent.evict_to(self.ledger.bound(self.parts.recent));
        for bytes in &gone {
            self.ledger.evicted(self.parts.recent, 1, *bytes);
        }
        held.stats.recent_evicted += gone.len() as u64;
        if held.due() {
            self.due.store(true, Ordering::Release);
        }
    }

    /// The newest log closed, notes going to the next. `false` where the
    /// next could not be made: the newest is kept.
    fn rotate(&self, held: &mut Held) -> bool {
        let next = held.log.n + 1;
        match Log::open(&self.folder, next) {
            Ok(log) => {
                held.logs.insert(next, log.bytes);
                held.log = log;
                held.forgets = 0;
                true
            }
            Err(_) => false,
        }
    }

    /// Writes what `said` says to the newest log and folds it into
    /// `cold.recent`; a write that failed is counted, the log cut back or
    /// a new one started, and said after the fold.
    fn say(&self, said: Said) -> Result<(), DirectoryError> {
        let mut held = self.held();
        let held = &mut *held;
        held.payload.clear();
        let forget = matches!(said, Said::Forget(_));
        match &said {
            Said::Note(_, n) => record::put_note(record::NOTE, n, &mut held.payload),
            Said::Forget(pool) => record::put_forget(pool, &mut held.payload),
        }
        let n = held.log.n;
        let written = match held.log.append(&held.payload, &mut held.buf) {
            Ok(()) => {
                held.logs.insert(n, held.log.bytes);
                Ok(())
            }
            Err(unwritten) => {
                held.stats.failed += 1;
                if unwritten == Unwritten::Broken {
                    self.rotate(held);
                }
                Err(DirectoryError::Failed(
                    "a record of the directory's log was not written".to_string(),
                ))
            }
        };
        let moved = held.recent.apply(&said, n);
        self.ledger
            .credit(self.parts.recent, moved.freed.0, moved.freed.1);
        self.ledger
            .charge(self.parts.recent, moved.taken.0, moved.taken.1);
        held.forgets += usize::from(forget);
        if held.log.n == n && (held.log.bytes >= LOG_BYTES || held.forgets >= FORGETS_A_LOG) {
            self.rotate(held);
        }
        self.bound(held);
        written
    }

    /// **Whether a run is to be made or a merge is due**
    /// ([`DiskDirectory::compact`]).
    pub fn merge_due(&self) -> bool {
        self.due.load(Ordering::Acquire)
    }

    /// **What the background does when due**: a run of each closed log,
    /// oldest first, a merge first where the runs are [`RUNS_A_MERGE`] or
    /// past [`RUNS_BYTES`]; then merges while the runs are past
    /// [`RUNS_BYTES`] or [`RUNS_MOST`]. Blocks for its length: a caller runs
    /// it where blocking is allowed. What fails leaves the files as they
    /// were, and it due.
    pub fn compact(&self) -> Result<Compacted, DirectoryError> {
        let _one = merge::one(&self.merging);
        self.due.store(false, Ordering::Release);
        let done = self.compact_held(false);
        if self.held().due() || done.is_err() {
            self.due.store(true, Ordering::Release);
        }
        done
    }

    /// **Merges everything into the base now**: the newest log closed, a
    /// run of each, and every run merged, [`RUNS_A_MERGE`] at a time (what
    /// they did said as one); `None` where nothing was noted or forgotten
    /// since the base.
    pub fn merge(&self) -> Result<Option<MergeReport>, DirectoryError> {
        let _one = merge::one(&self.merging);
        self.due.store(false, Ordering::Release);
        {
            let mut held = self.held();
            if held.log.bytes > 0 && !self.rotate(&mut held) {
                return Err(DirectoryError::Failed(
                    "a new log could not be made for a merge".to_string(),
                ));
            }
        }
        let done = self.compact_held(true).map(|c| {
            c.merged.map(|mut report| {
                report.charged = report.charged.max(c.charged);
                report
            })
        });
        if self.held().due() || done.is_err() {
            self.due.store(true, Ordering::Release);
        }
        done
    }

    /// Runs of the closed logs, merged before another is made where they
    /// are full, then merges while due or, `all`, until none is left; the
    /// lock of compaction held.
    fn compact_held(&self, all: bool) -> Result<Compacted, DirectoryError> {
        let mut done = Compacted::default();
        {
            // The newest log closed where its part let a note go: its run
            // finds it again.
            let mut held = self.held();
            if held.recent.evicted_in(held.log.n) && held.log.bytes > 0 {
                self.rotate(&mut held);
            }
        }
        loop {
            let next = {
                let held = self.held();
                held.logs.keys().copied().find(|n| *n < held.log.n)
            };
            let Some(n) = next else {
                break;
            };
            if self.held().runs_full() {
                self.merge_into(&mut done)?;
            }
            done.charged = done.charged.max(self.make_run(n)?);
            done.made += 1;
        }
        loop {
            let more = {
                let held = self.held();
                held.runs_due() || (all && !held.runs.is_empty())
            };
            if !more {
                break;
            }
            self.merge_into(&mut done)?;
        }
        Ok(done)
    }

    /// One merge of the oldest runs, said in `done` with what it said
    /// before.
    fn merge_into(&self, done: &mut Compacted) -> Result<(), DirectoryError> {
        if let Some(report) = self.merge_runs()? {
            self.held().stats.written += report.bytes;
            done.merged = Some(done.merged.map_or(report, |was| was.and(report)));
        }
        Ok(())
    }

    /// **Makes the run of log `n`** and swaps it in for the log's part of
    /// `cold.recent`: what it was charged.
    fn make_run(&self, n: u64) -> Result<u64, DirectoryError> {
        let log_bytes = self.held().logs.get(&n).copied().unwrap_or(0);
        let mut charged = Charged::new(&self.ledger, self.parts.merge);
        charged.add(run::held_for(log_bytes));
        let (made, how) = run::make(&self.folder, n).map_err(failed)?;
        let charge = charged.bytes;
        drop(charged);
        let part = {
            let mut held = self.held();
            if let Some(fences) = self.parts.fences {
                self.ledger.charge(fences, 0, made.held());
            }
            held.stats.written += made.bytes();
            held.runs.push(Arc::new(made));
            held.stats.runs_most = held.stats.runs_most.max(held.runs.len() as u64);
            held.logs.remove(&n);
            held.generation += 1;
            held.stats.made += 1;
            held.stats.torn += u64::from(how.torn);
            held.recent.take(n)
        };
        if let Some(part) = part {
            let (entries, bytes) = part.held();
            drop(part);
            self.ledger.credit(self.parts.recent, entries, bytes);
        }
        match fs::remove_file(log::path(&self.folder, n)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(failed(e)),
            _ => Ok(charge),
        }
    }

    /// **Syncs the newest log to the disk**: what a stop does, so that a
    /// machine that stops then loses nothing written.
    pub fn sync(&self) -> Result<(), DirectoryError> {
        self.held().log.sync().map_err(failed)
    }

    /// **What it holds and did** ([`DiskStats`]).
    pub fn disk_stats(&self) -> DiskStats {
        let held = self.held();
        let mut stats = held.stats;
        if let Some(base) = &held.base {
            stats.base_notes = base.header.notes;
            stats.base_bytes = base.header.data_bytes();
            stats.fences = base.fences() as u64;
        }
        stats.fences += held
            .runs
            .iter()
            .map(|r| r.file.fences() as u64)
            .sum::<u64>();
        stats.logs = held.logs.len() as u64;
        stats.log_bytes = held.log_bytes();
        stats.runs = held.runs.len() as u64;
        stats.run_bytes = held.run_bytes();
        stats.recent = held.recent.len();
        stats.recent_bytes = held.recent.bytes;
        stats.merge_due = self.merge_due();
        stats
    }

    /// The folder it keeps its files in.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// The base, the runs and what the logs say, at one generation; by
    /// mint alone, it stops past `most` notes of a file.
    fn lookup(
        &self,
        mint: &Address,
        pair: Option<&Address>,
        most: usize,
        out: &mut Vec<PoolNote>,
    ) -> Result<Found, DirectoryError> {
        let mut buf = Vec::new();
        let mut notes = Vec::new();
        loop {
            let (base, runs, generation) = {
                let held = self.held();
                (held.base.clone(), held.runs.clone(), held.generation)
            };
            out.clear();
            let mut found: BTreeMap<Address, Option<PoolNote>> = BTreeMap::new();
            let (mut unread, mut past) = (0, false);
            if let Some(base) = &base {
                notes.clear();
                let of = base
                    .of(mint, pair, most, &mut buf, &mut notes)
                    .map_err(failed)?;
                unread += of.unread;
                past |= of.past;
                found.extend(notes.drain(..).map(|n| (n.pool, Some(n))));
            }
            for r in &runs {
                if past {
                    break;
                }
                for (pool, note) in found.iter_mut() {
                    if r.forgot(pool) {
                        *note = None;
                    }
                }
                notes.clear();
                let of = r
                    .file
                    .of(mint, pair, most, &mut buf, &mut notes)
                    .map_err(failed)?;
                unread += of.unread;
                past |= of.past;
                for n in notes.drain(..) {
                    let at = found.entry(n.pool).or_insert(None);
                    *at = Some(match at.take() {
                        Some(old) => merged(old, &n),
                        None => n,
                    });
                }
            }
            let mut held = self.held();
            if held.generation != generation {
                continue;
            }
            held.stats.unread += unread;
            if past {
                return Ok(Found {
                    past: true,
                    whole: false,
                });
            }
            let recent = &held.recent;
            for (pool, note) in found.iter_mut() {
                if recent.says(pool) {
                    *note = recent.over(pool, note.take());
                }
            }
            for pool in recent.pools_of(mint) {
                if found.contains_key(&pool) {
                    continue;
                }
                if let Some(n) = recent.over(&pool, None) {
                    if pair.is_none_or(|p| n.mints.contains(p)) {
                        found.insert(pool, Some(n));
                    }
                }
            }
            out.extend(found.into_values().flatten());
            let whole = recent.whole()
                && held.stats.failed == 0
                && held.stats.dropped == 0
                && held.lost == 0
                && unread == 0;
            return Ok(Found { past: false, whole });
        }
    }

    /// By mint, past [`BY_MINT`] notes: read by pair.
    fn by_mint(&self, mint: &Address, out: &mut Vec<PoolNote>) -> Result<bool, DirectoryError> {
        let found = self.lookup(mint, None, BY_MINT, out)?;
        if found.past || out.len() > BY_MINT {
            let notes = out.len().max(BY_MINT + 1) as u64;
            out.clear();
            return Err(DirectoryError::ByPair { notes });
        }
        Ok(found.whole)
    }
}

impl Directory for DiskDirectory {
    /// See the trait; a mint of more than [`BY_MINT`] notes is found so
    /// once that many are counted in a file, the rest not read (`notes`
    /// then says "more than").
    fn pools_of(
        &self,
        mint: &Address,
        pair: Option<&Address>,
        out: &mut Vec<PoolNote>,
    ) -> Result<(), DirectoryError> {
        match pair {
            None => self.by_mint(mint, out).map(|_| ()),
            Some(_) => self.lookup(mint, pair, usize::MAX, out).map(|_| ()),
        }
    }

    fn pools_of_whole(
        &self,
        mint: &Address,
        out: &mut Vec<PoolNote>,
    ) -> Result<bool, DirectoryError> {
        self.by_mint(mint, out)
    }

    fn note(&self, n: &PoolNote) -> Result<(), DirectoryError> {
        self.say(Said::Note(record::NOTE, n.clone()))
    }

    fn forget(&self, pool: &Address) -> Result<(), DirectoryError> {
        self.say(Said::Forget(*pool))
    }

    /// The notes of the base, of the runs and of the logs (a pool in two
    /// of them counted twice until the next merge), the bytes on disk, the
    /// bound, the notes merges left out and those whose reads were cut.
    fn stats(&self) -> DirectoryStats {
        let held = self.held();
        let (notes, bytes, cut) = held.base.as_ref().map_or((0, 0, 0), |b| {
            (
                b.header.notes,
                b.header.data_bytes(),
                u64::from(b.header.cut),
            )
        });
        let runs: u64 = held.runs.iter().map(|r| r.file.header.notes).sum();
        DirectoryStats {
            notes: notes + runs + held.recent.notes,
            bytes: bytes + held.run_bytes() + held.log_bytes(),
            bound: self.max_bytes,
            evicted: held.stats.dropped,
            cut: cut + held.recent.cut,
        }
    }
}

#[cfg(test)]
mod tests;
