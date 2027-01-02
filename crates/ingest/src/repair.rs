//! **Repairs**: what the loop asks to be read, planned by the writer,
//! read in the background, applied by the writer.
//!
//! Three kinds, read in this order:
//!
//! - the writes of a slot the chain left ([`Repair::Dead`]): the rows the
//!   journal holds of it that still hold it, or, where it no longer holds
//!   the slot, every account the store holds at it (a walk);
//! - lost writes ([`Repair::Lost`], [`crate::lost`]), one job out at a
//!   time, gathered for [`GATHER`](crate::lost::GATHER) slots, unless
//!   [`KEYS`] of them wait;
//! - a hole ([`Repair::Hole`]), cheapest first. A session that replays
//!   from before the hole has none (the journal). **By blocks**
//!   ([`How::Blocks`]) where the provider gives them and the hole, or the
//!   holes one after another before it is done, lack [`BLOCK_SLOTS`] slots
//!   at most, [`START_SLOTS`] where the first is a start's from a snapshot
//!   (what the feed gave between two is not counted), each once
//!   its slot is confirmed (or the hole's last [`SETTLED`] slots behind the
//!   head): the keys each slot's successful transactions wrote, those the store holds below
//!   the hole's end read again. A block the node fails to give [`BLOCK_TRIES`] times, or
//!   another hole that has more slots than that wait, and the repair reads
//!   again instead. **By reading again** ([`How::Reread`]) what the
//!   store holds below the hole's end, freshest first by [`BANDS`] of
//!   slots, each a walk of the store a shard at a time. **Another hole
//!   while it reads**, where its blocks may be read, adds to what is
//!   missing and undoes nothing: the walk goes on to the end it set out
//!   for, the later hole's blocks are read beside it, and the keys they
//!   name are read first. Once they are, only what the walk has left is
//!   unverified ([`dad_store::Writer::repaired_past`]). Any other hole has
//!   the walk begin again, to the new end.
//!
//! **Its blocks are read while the feed is away**: until
//! the last is, any account held may be one it wrote, and every pool is
//! behind the gate. Where the provider gives blocks, those of the slots
//! after the head a session ended at are asked for as the chain confirms
//! them, [`AHEAD_SLOTS`] at most, and the hole, once its end is known, lacks
//! only the others. What they name is read again once the hole is known,
//! as of any of its blocks.
//!
//! An account read below the hole's end does not close it: it is asked
//! again. Nor does one written in a hole and held since, read at a slot
//! below the hole's end by any other read (a fetch, a snapshot): it is
//! read again too. Once every block is read, every key it named and every
//! account walked is read at or past the end, the repair is done
//! ([`dad_store::Writer::repaired`]): every account the store holds is
//! verified, those no block named included.
//!
//! **The background** takes [`Job`]s ([`Repairs::next`]), [`IN_FLIGHT`]
//! out at a time, each a block or [`KEYS`] accounts at most, reads them
//! on [`Lane::Background`], and answers through the job itself
//! ([`Job::read`], [`Job::block`], [`Job::failed`]), which posts the
//! answer to the loop. A job is out until the loop applies its answer:
//! the accounts read wait in the inbox, counted nowhere, while a busy
//! feed holds the inbox to a slice a boundary, and no more than
//! [`IN_FLIGHT`] jobs' worth of them wait at once. A job that failed is asked again at once; one
//! dropped unanswered (its task cancelled) goes back as well. A repair
//! whose backlog made no progress for [`STALLED`] is stalled
//! ([`Report::stalled`]).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use dad_source::{Gap, GapCause, Lane, Read, ReadError, Stop};
use dad_store::{Address, Got, Store, Writer};

use crate::api::{Ask, How, Repaired, Report};
use crate::inbox::Poster;
use crate::journal::Fate;
use crate::lost::Lost;

/// **The jobs out at once**: ready, taken, or answered and waiting for
/// the loop to apply the answer.
pub const IN_FLIGHT: usize = 8;
/// **The accounts one job reads at most**: one call.
pub const KEYS: usize = 100;
/// **The most slots a repair reads the blocks of**: those its holes lack
/// and it has not read yet.
pub const BLOCK_SLOTS: u64 = 600;
/// **The same, where the repair is of a start from a snapshot**: the save,
/// its copy, the load and the index all go by before the feed's first slot,
/// minutes of slots no detach lacks, and nothing held is served until the
/// repair is done. 1,500 are over five minutes of them. Eight blocks are
/// out at once however many there are, and about four came a second from a
/// node that took eleven minutes to give the 8.4 million accounts held:
/// some six minutes here, for 1,500 reads and not 84,000. Under it the
/// blocks are still weighed against what is held ([`BLOCK_WEIGHT`]).
pub const START_SLOTS: u64 = 1_500;
/// **What one block weighs against one call of [`KEYS`] accounts** where a
/// start from a snapshot weighs its hole's blocks against reading
/// everything again: on solana.dad, where `getBlock` is a heavy read, 7-9
/// blocks came a second where 140 calls of accounts did.
pub const BLOCK_WEIGHT: u64 = 16;
/// **How many times a block is asked** before the repair reads again.
pub const BLOCK_TRIES: u32 = 3;
/// **How far behind the head a hole's last slot is settled** where the
/// provider says no slot confirmed.
pub const SETTLED: u64 = 64;
/// **The most slots whose blocks are read while the feed is away**: a
/// minute of them or two. What they wrote, some 2,000 keys each, is held
/// until the feed is back.
pub const AHEAD_SLOTS: u64 = 300;
/// **How long the chain takes over a slot**, at most and at least: what the
/// head's own pace is taken between ([`Pace`]).
const SLOT: [Duration; 2] = [Duration::from_millis(400), Duration::from_millis(100)];
/// **How many slots the chain takes to confirm one**, for when a block is
/// first asked for while no feed says: one asked for too early is asked
/// again.
const TO_CONFIRM: u64 = 3;
/// **The slots the head's pace is taken over.**
const PACED: u64 = 256;
/// **A repair stalled**: a backlog with no progress for this long.
pub const STALLED: Duration = Duration::from_secs(300);
/// **The bands a reread walks, freshest first**: what was written within
/// 1,024 slots of the hole's end, then within 16,384, then the rest.
pub const BANDS: [u64; 3] = [1_024, 16_384, u64::MAX];

/// **What a job is for.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Repair {
    /// The writes of a slot the chain left.
    Dead,
    /// A write that never reached the store.
    Lost,
    /// A hole.
    Hole,
}

/// **What a job asks to be read.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked<'a> {
    /// These accounts ([`dad_source::Reader::accounts`]).
    Accounts(&'a [Address]),
    /// The keys a slot's successful transactions wrote
    /// ([`dad_source::Reader::block_writes`]).
    Block(u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Wanted {
    Keys(Vec<Address>),
    Block(u64),
}

/// **The answer to a job**, posted to the loop ([`Ask::Answer`]).
pub struct Answer {
    job: u64,
    answered: Answered,
}

impl Answer {
    pub(crate) fn parts(self) -> (u64, Answered) {
        (self.job, self.answered)
    }
}

pub(crate) enum Answered {
    Reads(Vec<Read>),
    Block(Option<Vec<Address>>),
    Failed(ReadError),
}

impl fmt::Debug for Answer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match &self.answered {
            Answered::Reads(reads) => format!("{} reads", reads.len()),
            Answered::Block(keys) => format!("{:?} keys", keys.as_ref().map(Vec::len)),
            Answered::Failed(e) => format!("failed: {e}"),
        };
        write!(f, "job {}: {what}", self.job)
    }
}

/// The desk between the loop and the background.
#[derive(Debug, Default)]
pub(crate) struct Desk {
    state: Mutex<DeskState>,
    wake: Condvar,
}

#[derive(Debug, Default)]
struct DeskState {
    ready: VecDeque<(u64, Wanted, Repair)>,
    out: usize,
    returned: Vec<u64>,
    report: Report,
    progress_at: Option<Instant>,
    backlog_since: Option<Instant>,
}

impl Desk {
    fn state(&self) -> MutexGuard<'_, DeskState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn give(&self, id: u64, wanted: Wanted, repair: Repair) {
        self.state().ready.push_back((id, wanted, repair));
        self.wake.notify_one();
    }

    /// Jobs ready and out.
    fn load(&self) -> usize {
        let state = self.state();
        state.ready.len() + state.out
    }

    fn returned(&self) -> Vec<u64> {
        std::mem::take(&mut self.state().returned)
    }

    fn take(state: &mut DeskState) -> Option<(u64, Wanted, Repair)> {
        let job = state.ready.pop_front()?;
        state.out += 1;
        Some(job)
    }
}

/// **The background's side of the loop's repairs** ([`crate::Inbox::repairs`]):
/// the jobs to read, and what the loop counted.
#[derive(Clone)]
pub struct Repairs {
    desk: Arc<Desk>,
    poster: Poster,
}

impl Repairs {
    pub(crate) fn new(desk: Arc<Desk>, poster: Poster) -> Repairs {
        Repairs { desk, poster }
    }

    fn job(&self, (id, wanted, repair): (u64, Wanted, Repair)) -> Job {
        Job {
            id,
            wanted,
            repair,
            desk: self.desk.clone(),
            poster: self.poster.clone(),
            answered: false,
        }
    }

    /// The next job, where one is ready.
    pub fn try_next(&self) -> Option<Job> {
        let job = Desk::take(&mut self.desk.state())?;
        Some(self.job(job))
    }

    /// **The next job**, waiting for one `wait` at most; `None` at the end
    /// of it, or once `stop` says stop. **It blocks the calling thread**:
    /// call it from a thread that may wait (a blocking one), never from an
    /// async worker, which takes [`Repairs::try_next`] instead.
    pub fn next(&self, stop: &Stop, wait: Duration) -> Option<Job> {
        let until = Instant::now() + wait;
        let mut state = self.desk.state();
        loop {
            if stop.is_stopped() {
                return None;
            }
            if let Some(job) = Desk::take(&mut state) {
                drop(state);
                return Some(self.job(job));
            }
            let now = Instant::now();
            if now >= until {
                return None;
            }
            // Woken by a job given, or every 50 ms to look at the stop.
            let nap = (until - now).min(Duration::from_millis(50));
            state = self
                .desk
                .wake
                .wait_timeout(state, nap)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// **What the loop counted**, as of its last look, with how long a
    /// repair's backlog has made no progress now.
    pub fn report(&self) -> Report {
        let state = self.desk.state();
        let mut report = state.report.clone();
        report.stalled = match (report.backlog, state.backlog_since) {
            (0, _) | (_, None) => Duration::ZERO,
            (_, Some(since)) => {
                let from = state.progress_at.map_or(since, |p| p.max(since));
                from.elapsed()
            }
        };
        report
    }
}

/// **One read the loop asks for**: answered through itself. Dropped
/// unanswered, it goes back to the loop, to be asked again.
pub struct Job {
    id: u64,
    wanted: Wanted,
    repair: Repair,
    desk: Arc<Desk>,
    poster: Poster,
    answered: bool,
}

impl fmt::Debug for Job {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Job")
            .field("id", &self.id)
            .field("repair", &self.repair)
            .field("asked", &self.asked())
            .finish()
    }
}

impl Job {
    /// What to read.
    pub fn asked(&self) -> Asked<'_> {
        match &self.wanted {
            Wanted::Keys(keys) => Asked::Accounts(keys),
            Wanted::Block(slot) => Asked::Block(*slot),
        }
    }

    pub fn repair(&self) -> Repair {
        self.repair
    }

    /// The lane it is read on: work nobody waits on.
    pub fn lane(&self) -> Lane {
        Lane::Background
    }

    /// The accounts asked, read, each with the slot of its own read.
    pub fn read(mut self, reads: Vec<Read>) {
        self.answer(Answered::Reads(reads));
    }

    /// The keys the slot asked wrote; `None`: the slot was skipped.
    pub fn block(mut self, keys: Option<Vec<Address>>) {
        self.answer(Answered::Block(keys));
    }

    /// The read failed: it is asked again.
    pub fn failed(mut self, e: ReadError) {
        self.answer(Answered::Failed(e));
    }

    /// Posts the answer: the job stays out until the loop applies it
    /// ([`Plan::answered`]).
    fn answer(&mut self, answered: Answered) {
        self.answered = true;
        self.poster.post(Ask::Answer(Answer {
            job: self.id,
            answered,
        }));
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        if self.answered {
            return;
        }
        {
            let mut state = self.desk.state();
            state.out = state.out.saturating_sub(1);
            state.returned.push(self.id);
        }
        self.poster.0.bell().ring();
    }
}

/// A hole being repaired.
#[derive(Debug)]
struct Hole {
    begun: Instant,
    /// The hole's end: `covered_since` when last moved.
    end: u64,
    /// The lowest last whole slot of its holes.
    low: u64,
    /// The most slots whose blocks may wait: [`BLOCK_SLOTS`], or
    /// [`START_SLOTS`] where it began as a start's.
    most: u64,
    how: How,
    /// Blocks to read, and the times each failed.
    slots: BTreeSet<u64>,
    tries: BTreeMap<u64, u32>,
    /// The band and the shard to walk next; `None` once walked.
    walk: Option<(usize, u32)>,
    /// The end the walk set out for: what is held from it on is not walked.
    walk_to: u64,
    /// While the blocks of a hole later than the walk are read: the keys
    /// they named not read at or past the end yet.
    late: Option<BTreeSet<Address>>,
    keys: VecDeque<Address>,
    queued: BTreeSet<Address>,
}

impl Hole {
    fn queue(&mut self, key: Address) {
        if self.queued.insert(key) {
            self.keys.push_back(key);
        }
    }

    /// A key a hole's block named, or put below the end: read before what
    /// was walked.
    fn queue_first(&mut self, key: Address) {
        if let Some(late) = self.late.as_mut() {
            late.insert(key);
        }
        if self.queued.insert(key) {
            self.keys.push_front(key);
        }
    }

    /// The store holds `key` at or past the end, or no more.
    fn is_read(&mut self, key: &Address) {
        if let Some(late) = self.late.as_mut() {
            late.remove(key);
        }
    }

    /// Whether the block of `slot` is the repair's to read.
    fn reads_block(&self, slot: u64) -> bool {
        match self.how {
            How::Blocks => true,
            How::Reread => self.late.is_some() && slot >= self.walk_to,
        }
    }
}

/// **How long the chain takes over a slot**, as the store's head moved.
#[derive(Debug)]
struct Pace {
    slot: Duration,
    from: Option<(Instant, u64)>,
}

impl Pace {
    fn look(&mut self, head: u64, now: Instant) {
        match self.from {
            _ if head == 0 => {}
            Some((_, from)) if head < from.saturating_add(PACED) => {}
            Some((at, from)) => {
                let slots = u32::try_from(head - from).unwrap_or(u32::MAX);
                self.slot = (now.duration_since(at) / slots).clamp(SLOT[1], SLOT[0]);
                self.from = Some((now, head));
            }
            None => self.from = Some((now, head)),
        }
    }
}

/// What is read of a hole while the feed is away, its end not known.
#[derive(Debug)]
struct Ahead {
    /// The head as the session ended, and when it did.
    last: u64,
    since: Instant,
    /// The slot to ask for next, and those that failed.
    next: u64,
    failed: BTreeSet<u64>,
    /// The keys each slot read wrote.
    read: BTreeMap<u64, Vec<Address>>,
}

impl Ahead {
    /// The slot whose block is to be asked for at `now`.
    fn slot(&mut self, now: Instant, pace: Duration) -> Option<u64> {
        if let Some(slot) = self.failed.pop_first() {
            return Some(slot);
        }
        let past = self.next - self.last;
        let confirmed = pace * u32::try_from(past + TO_CONFIRM).unwrap_or(u32::MAX);
        if past > AHEAD_SLOTS || now.duration_since(self.since) < confirmed {
            return None;
        }
        self.next += 1;
        Some(self.next - 1)
    }
}

/// A slot the chain left, being read again.
#[derive(Debug, Default)]
struct Dead {
    keys: VecDeque<Address>,
    walk: Option<u32>,
}

/// A job given out: what it asks, what for, and the dead slot it reads.
#[derive(Debug, Clone)]
struct Sent {
    wanted: Wanted,
    repair: Repair,
    slot: u64,
}

/// **The writer's plan of what to read.**
pub(crate) struct Plan {
    desk: Arc<Desk>,
    next_id: u64,
    sent: BTreeMap<u64, Sent>,
    hole: Option<Hole>,
    ahead: Option<Ahead>,
    pace: Pace,
    dead: BTreeMap<u64, Dead>,
    pub lost: Lost,
    pub report: Report,
    blocks: bool,
    /// [`BLOCK_WEIGHT`]; a test of a small store sets its own.
    weight: u64,
    progress_at: Option<Instant>,
    backlog_since: Option<Instant>,
}

impl Plan {
    pub fn new(desk: Arc<Desk>, blocks: bool) -> Plan {
        Plan {
            desk,
            next_id: 0,
            sent: BTreeMap::new(),
            hole: None,
            ahead: None,
            pace: Pace {
                slot: SLOT[0],
                from: None,
            },
            dead: BTreeMap::new(),
            lost: Lost::default(),
            report: Report::default(),
            blocks,
            weight: BLOCK_WEIGHT,
            progress_at: None,
            backlog_since: None,
        }
    }

    /// **A session ended** with the store's head at `last`: a hole begins
    /// after it, and its blocks are read from now on.
    pub fn closed(&mut self, last: u64) {
        if self.blocks && self.ahead.as_ref().is_none_or(|ahead| ahead.last != last) {
            self.ahead = Some(Ahead {
                last,
                since: Instant::now(),
                next: last + 1,
                failed: BTreeSet::new(),
                read: BTreeMap::new(),
            });
        }
    }

    /// **A hole, noted in the store** (its end is `covered_since` now):
    /// planned, or added to the repair under way. `reread`: by reading
    /// again, whatever the provider gives.
    pub fn hole(&mut self, g: &Gap, store: &Store, reread: bool) {
        let end = store.coverage().covered_since.max(g.resume);
        // Blocks read while the feed was away, or out still: not asked again.
        let mut read = self.ahead.take().map_or_else(BTreeMap::new, |a| a.read);
        read.retain(|slot, _| g.slots().contains(slot));
        let asked: BTreeSet<u64> = (self.sent.values())
            .filter_map(|sent| match sent.wanted {
                Wanted::Block(slot) => Some(slot),
                Wanted::Keys(_) => None,
            })
            .chain(read.keys().copied())
            .collect();
        let missing = || g.slots().filter(|slot| !asked.contains(slot));
        let low = self.hole.as_ref().map_or(g.last, |h| h.low.min(g.last));
        // A hole from slot 0 is one with nothing known before it: read
        // again.
        let lacks = match &self.hole {
            None => end.saturating_sub(low),
            // The slots between two holes came: their blocks are not read.
            Some(hole) => {
                let out = |s: &&Sent| matches!(s.wanted, Wanted::Block(_));
                let wait = hole.slots.len() + self.sent.values().filter(out).count();
                (g.resume.saturating_sub(g.last)).saturating_add(wait as u64)
            }
        };
        // A hole later than a walk under way needs no more than its own
        // start known.
        let walks = self.hole.as_ref().is_some_and(|h| h.how == How::Reread);
        let known = if walks { g.last } else { low };
        let most = match &self.hole {
            // One later than a walk is a detach's, whatever began it.
            Some(hole) if hole.how == How::Blocks => hole.most,
            None if g.cause == GapCause::Started => START_SLOTS,
            _ => BLOCK_SLOTS,
        };
        let mut blocks = self.blocks && !reread && known != 0 && lacks <= most;
        // A start from a snapshot: what it holds above the slot it resumes
        // from may be of a fork the chain left since, which no block names,
        // and is read again beside the blocks; where everything costs less
        // to read again, it is.
        let mut above = Vec::new();
        if blocks && self.hole.is_none() && g.cause == GapCause::Started {
            let mut shard = Some(0);
            while let Some(s) = shard {
                shard = store.held_in(s, low.saturating_add(1)..end, &mut above);
            }
            let by_blocks =
                end.saturating_sub(low) * self.weight + above.len() as u64 / KEYS as u64;
            blocks = by_blocks < store.keys_held() / KEYS as u64;
            if !blocks {
                above.clear();
                self.report.start_reread += 1;
            }
        }
        match &mut self.hole {
            None => {
                let mut hole = Hole {
                    begun: Instant::now(),
                    end,
                    low,
                    most,
                    how: if blocks { How::Blocks } else { How::Reread },
                    slots: if blocks {
                        missing().collect()
                    } else {
                        BTreeSet::new()
                    },
                    tries: BTreeMap::new(),
                    walk: (!blocks).then_some((0, 0)),
                    walk_to: end,
                    late: None,
                    keys: VecDeque::new(),
                    queued: BTreeSet::new(),
                };
                for key in above {
                    hole.queue(key);
                }
                self.report.start_above += hole.keys.len() as u64;
                self.hole = Some(hole);
            }
            Some(hole) => {
                hole.end = hole.end.max(end);
                hole.low = low;
                match (hole.how, blocks) {
                    (How::Blocks, true) => hole.slots.extend(missing()),
                    (How::Blocks, false) => {
                        self.report.blocks_given_up += 1;
                        Plan::reread(hole);
                    }
                    // What was read stays read: the blocks name what the
                    // later hole wrote of it.
                    (How::Reread, true) => {
                        let from = hole.walk_to;
                        hole.slots.extend(missing().filter(|s| *s >= from));
                        hole.late.get_or_insert_default();
                    }
                    // What was walked is walked again, to the new end.
                    (How::Reread, false) => Plan::reread(hole),
                }
            }
        }
        if blocks {
            for keys in read.into_values() {
                self.named(keys, store);
            }
        }
    }

    /// The keys a block of the hole wrote: read again, those held below its
    /// end.
    fn named(&mut self, keys: Vec<Address>, store: &Store) {
        let Some(hole) = self.hole.as_mut() else {
            return;
        };
        for key in keys {
            if let Got::Present(_, held, _) | Got::Absent(held) = store.get(&key) {
                if held < hole.end {
                    hole.queue_first(key);
                }
            }
        }
    }

    /// The hole is repaired by reading again what is held below its end.
    fn reread(hole: &mut Hole) {
        hole.how = How::Reread;
        hole.slots.clear();
        hole.walk = Some((0, 0));
        hole.walk_to = hole.end;
        hole.late = None;
    }

    /// **A slot left at the tip is alive again**: its reads are dropped.
    pub fn revive(&mut self, slot: u64) {
        self.dead.remove(&slot);
    }

    /// **A slot the chain left**: the rows of it the store still holds at
    /// it, or a walk of the store where the journal held it no more.
    /// Whether something is to be read.
    pub fn dead(&mut self, slot: u64, fate: Fate, store: &Store) -> bool {
        let mut dead = Dead::default();
        match fate {
            Fate::Rows(rows) => {
                for at in rows {
                    if let Some((key, held)) = store.row_of(at) {
                        if held == slot && !dead.keys.contains(&key) {
                            dead.keys.push_back(key);
                        }
                    }
                }
            }
            Fate::Gone => {
                dead.walk = Some(0);
                self.report.dead_unjournaled += 1;
            }
            Fate::Nothing => {}
        }
        if dead.keys.is_empty() && dead.walk.is_none() {
            return false;
        }
        self.dead.insert(slot, dead);
        true
    }

    /// An account was put below the hole's end by a read the repair did
    /// not ask for: it is read again.
    pub fn put_below(&mut self, key: Address, slot: u64) {
        if let Some(hole) = self.hole.as_mut() {
            if slot < hole.end {
                hole.queue_first(key);
            }
        }
    }

    fn give(&mut self, wanted: Wanted, repair: Repair, slot: u64) {
        let id = self.next_id;
        self.next_id += 1;
        self.sent.insert(
            id,
            Sent {
                wanted: wanted.clone(),
                repair,
                slot,
            },
        );
        self.desk.give(id, wanted, repair);
    }

    fn out(&self, repair: Repair) -> bool {
        self.sent.values().any(|sent| sent.repair == repair)
    }

    /// **Gives the background what is next**, [`IN_FLIGHT`] jobs out at
    /// most, and ends what is done.
    pub fn refill(&mut self, w: &mut Writer<'_>, confirmed: u64) {
        for id in self.desk.returned() {
            self.report.returned += 1;
            self.again(id, false);
        }
        let store = w.store();
        let head = store.head();
        // The feed is back, and what it gave is no hole.
        if self.ahead.as_ref().is_some_and(|ahead| head > ahead.last) {
            self.ahead = None;
        }
        let now = Instant::now();
        self.pace.look(head, now);
        let pace = self.pace.slot;
        while self.desk.load() < IN_FLIGHT {
            if let Some((slot, keys)) = self.next_dead(store) {
                self.give(Wanted::Keys(keys), Repair::Dead, slot);
                continue;
            }
            // One job of lost writes out at a time, once one of them has
            // waited for others, or as many as are full: a call each would
            // spend a provider's rate on accounts that are mostly as held.
            if (!self.out(Repair::Lost) && self.lost.waited(head)) || self.lost.full(head, KEYS) {
                let lost = self.lost.next(head, store, KEYS, &mut self.report);
                if !lost.is_empty() {
                    self.give(Wanted::Keys(lost), Repair::Lost, 0);
                    continue;
                }
            }
            let ahead = |ahead: &mut Ahead| ahead.slot(now, pace).map(Wanted::Block);
            match (self.next_hole(store, head, confirmed))
                .or_else(|| self.ahead.as_mut().and_then(ahead))
            {
                Some(wanted) => self.give(wanted, Repair::Hole, 0),
                None => break,
            }
        }
        self.end(w);
    }

    fn next_dead(&mut self, store: &Store) -> Option<(u64, Vec<Address>)> {
        for (slot, dead) in self.dead.iter_mut() {
            let mut keys = Vec::new();
            loop {
                while keys.len() < KEYS {
                    let Some(key) = dead.keys.pop_front() else {
                        break;
                    };
                    // Written over (by a later slot, or by the fork the
                    // chain took, below it), or held no more: nothing to
                    // read.
                    if let Got::Present(_, held, _) | Got::Absent(held) = store.get(&key) {
                        if held == *slot {
                            keys.push(key);
                        }
                    }
                }
                match dead.walk {
                    Some(shard) if keys.len() < KEYS && dead.keys.is_empty() => {
                        let mut found = Vec::new();
                        dead.walk = store.held_in(shard, *slot..slot + 1, &mut found);
                        dead.keys.extend(found);
                    }
                    _ => break,
                }
            }
            if !keys.is_empty() {
                return Some((*slot, keys));
            }
        }
        None
    }

    fn next_hole(&mut self, store: &Store, head: u64, confirmed: u64) -> Option<Wanted> {
        let hole = self.hole.as_mut()?;
        let settled = head >= hole.end.saturating_add(SETTLED);
        if let Some(slot) = hole.slots.first().copied() {
            if settled || confirmed >= slot {
                hole.slots.pop_first();
                return Some(Wanted::Block(slot));
            }
        }
        let mut keys = Vec::new();
        loop {
            while keys.len() < KEYS {
                let Some(key) = hole.keys.pop_front() else {
                    break;
                };
                hole.queued.remove(&key);
                if let Got::Present(_, held, _) | Got::Absent(held) = store.get(&key) {
                    if held < hole.end {
                        keys.push(key);
                        continue;
                    }
                }
                hole.is_read(&key);
            }
            match hole.walk {
                Some((band, shard)) if keys.len() < KEYS && hole.keys.is_empty() => {
                    let high = match band {
                        0 => hole.walk_to,
                        _ => hole.walk_to.saturating_sub(BANDS[band - 1]),
                    };
                    let low = hole.walk_to.saturating_sub(BANDS[band]);
                    let mut found = Vec::new();
                    hole.walk = match store.held_in(shard, low..high, &mut found) {
                        Some(next) => Some((band, next)),
                        None if band + 1 < BANDS.len() => Some((band + 1, 0)),
                        None => None,
                    };
                    for key in found {
                        hole.queue(key);
                    }
                }
                _ => break,
            }
        }
        (!keys.is_empty()).then_some(Wanted::Keys(keys))
    }

    /// Ends the repairs with nothing left to read or waiting for an answer.
    fn end(&mut self, w: &mut Writer<'_>) {
        let done: Vec<u64> = self
            .dead
            .iter()
            .filter(|(_, d)| d.keys.is_empty() && d.walk.is_none())
            .map(|(slot, _)| *slot)
            .collect();
        if !done.is_empty() && !self.out(Repair::Dead) {
            for slot in done {
                self.dead.remove(&slot);
                w.alive(slot);
            }
        }
        let block = |sent: &Sent| matches!(sent.wanted, Wanted::Block(_));
        let blocks_out = self.sent.values().any(block);
        if let Some(hole) = self.hole.as_mut() {
            let late = hole.late.as_ref().is_some_and(BTreeSet::is_empty);
            if late && hole.slots.is_empty() && !blocks_out {
                hole.late = None;
                w.repaired_past(hole.walk_to);
            }
        }
        let hole_done = self
            .hole
            .as_ref()
            .is_some_and(|h| h.slots.is_empty() && h.walk.is_none() && h.keys.is_empty());
        if hole_done && !self.out(Repair::Hole) {
            if let Some(hole) = self.hole.take() {
                w.repaired(hole.end);
                match hole.how {
                    How::Blocks => self.report.repaired_by_blocks += 1,
                    How::Reread => self.report.repaired_by_reread += 1,
                }
                self.report.last_repaired = Some(Repaired {
                    last: hole.low,
                    end: hole.end,
                    how: hole.how,
                    took: hole.begun.elapsed(),
                });
                self.progress_at = Some(Instant::now());
            }
        }
    }

    /// **Whether the job `job` reads lost writes**: what its reads find is
    /// judged against what the store held before they are put.
    pub fn reads_lost(&self, job: u64) -> bool {
        self.sent
            .get(&job)
            .is_some_and(|sent| sent.repair == Repair::Lost)
    }

    /// A job's answer, its reads already put into the store: the job is
    /// no longer out.
    pub fn answered(&mut self, job: u64, answered: Answered, store: &Store) {
        {
            let mut state = self.desk.state();
            state.out = state.out.saturating_sub(1);
        }
        let Some(sent) = self.sent.get(&job).cloned() else {
            return;
        };
        let head = store.head();
        match (answered, &sent.wanted) {
            (Answered::Reads(reads), Wanted::Keys(keys)) => {
                self.sent.remove(&job);
                let mut unread: Vec<Address> = keys
                    .iter()
                    .filter(|k| !reads.iter().any(|r| r.key == **k))
                    .copied()
                    .collect();
                for read in &reads {
                    match sent.repair {
                        // A lost write read is progress: a backlog of them
                        // answered as they come is not stalled.
                        Repair::Lost => {
                            if self.lost.read(&read.key, read.slot, head, &mut self.report) {
                                self.progress_at = Some(Instant::now());
                            }
                        }
                        // A dead slot's write is replaced by a read of a
                        // later slot only.
                        Repair::Dead if read.slot > sent.slot => {
                            self.progress_at = Some(Instant::now());
                        }
                        Repair::Dead => unread.push(read.key),
                        Repair::Hole => self.hole_read(read, store),
                    }
                }
                if !unread.is_empty() {
                    self.requeue(sent.repair, sent.slot, unread);
                }
            }
            (Answered::Block(keys), Wanted::Block(slot)) => {
                self.sent.remove(&job);
                self.report.blocks_read += 1;
                self.progress_at = Some(Instant::now());
                let keys = keys.unwrap_or_default();
                if let Some(ahead) = self.ahead.as_mut().filter(|a| *slot > a.last) {
                    ahead.read.insert(*slot, keys);
                } else {
                    if let Some(hole) = self.hole.as_mut() {
                        hole.tries.remove(slot);
                    }
                    self.named(keys, store);
                }
            }
            // Failed, or an answer of the wrong kind: asked again.
            (Answered::Failed(_), _) | (_, _) => {
                self.report.failed += 1;
                self.again(job, true);
            }
        }
    }

    fn hole_read(&mut self, read: &Read, store: &Store) {
        let Some(hole) = self.hole.as_mut() else {
            return;
        };
        if read.slot >= hole.end {
            self.report.reads += 1;
            self.progress_at = Some(Instant::now());
            hole.is_read(&read.key);
            return;
        }
        // Below the hole's end: no answer, unless the feed wrote it since.
        if let Got::Present(_, held, _) | Got::Absent(held) = store.get(&read.key) {
            if held < hole.end {
                self.report.reads_below += 1;
                hole.queue(read.key);
                return;
            }
        }
        hole.is_read(&read.key);
    }

    fn requeue(&mut self, repair: Repair, slot: u64, keys: Vec<Address>) {
        match repair {
            Repair::Lost => self.lost.failed(&keys),
            Repair::Hole => {
                if let Some(hole) = self.hole.as_mut() {
                    for key in keys {
                        hole.queue(key);
                    }
                }
            }
            Repair::Dead => {
                if let Some(dead) = self.dead.get_mut(&slot) {
                    dead.keys.extend(keys);
                }
            }
        }
    }

    /// The job `id` is asked again: failed (`tried`), or dropped.
    fn again(&mut self, id: u64, tried: bool) {
        let Some(sent) = self.sent.remove(&id) else {
            return;
        };
        match sent.wanted {
            Wanted::Keys(keys) => self.requeue(sent.repair, sent.slot, keys),
            Wanted::Block(slot) => {
                if let Some(ahead) = self.ahead.as_mut().filter(|a| slot > a.last) {
                    ahead.failed.insert(slot);
                    return;
                }
                let Some(hole) = self.hole.as_mut() else {
                    return;
                };
                if !hole.reads_block(slot) {
                    return;
                }
                let tries = hole.tries.entry(slot).or_insert(0);
                if tried {
                    *tries += 1;
                }
                if *tries >= BLOCK_TRIES {
                    // A block the node does not give: the repair reads
                    // again what is held.
                    self.report.blocks_given_up += 1;
                    Plan::reread(hole);
                } else {
                    hole.slots.insert(slot);
                }
            }
        }
    }

    /// What waits to be read: keys, blocks, lost accounts.
    fn backlog(&self) -> u64 {
        let hole = self.hole.as_ref().map_or(0, |h| {
            h.keys.len() + h.slots.len() + usize::from(h.walk.is_some())
        });
        let dead: usize = self
            .dead
            .values()
            .map(|d| d.keys.len() + usize::from(d.walk.is_some()))
            .sum();
        (hole + dead + self.lost.backlog() + self.sent.len()) as u64
    }

    /// **Shows the background what the loop counted.**
    pub fn publish(&mut self) {
        let backlog = self.backlog();
        self.report.backlog = backlog;
        self.report.rereading = self.hole.as_ref().is_some_and(|h| h.how == How::Reread);
        if backlog == 0 {
            self.backlog_since = None;
        } else if self.backlog_since.is_none() {
            self.backlog_since = Some(Instant::now());
        }
        let mut state = self.desk.state();
        state.report = self.report.clone();
        state.progress_at = self.progress_at;
        state.backlog_since = self.backlog_since;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use dad_budget::Ledger;
    use dad_source::{AccountWrite, Gap, GapCause, WriteOrder};
    use dad_store::{Got, Origin, Role, Store, PARTS};

    use super::*;
    use crate::api::inbox;
    use crate::lost::DELAY;

    const OWNER: Address = Address::new_from_array([0xEE; 32]);

    /// **A job is out until the loop applies its answer.** A reread of
    /// 2,000 accounts held below a hole's end: the loop gives
    /// [`IN_FLIGHT`] jobs, the background answers each, and the answers
    /// wait in the inbox. Looked at again before it applies them, as a
    /// busy feed has it, the loop gives no other job; each answer it
    /// applies gives one. Red: the job no longer out once answered (the
    /// look gives eight more, the inbox holding sixteen jobs' accounts,
    /// and so on, at every look, while the feed keeps the inbox waiting).
    #[test]
    fn a_job_is_out_until_its_answer_is_applied() {
        let (ledger, _) = Ledger::new(None, &PARTS).unwrap();
        let store = Store::new(Arc::new(ledger), &[OWNER], 4);
        let mut w = store.writer().unwrap();
        w.slot(&dad_source::SlotSeen {
            slot: 10,
            parent: None,
            status: dad_source::SlotStatus::Processed,
        });
        for n in 0..2_000u32 {
            let mut key = [0u8; 32];
            key[..4].copy_from_slice(&n.to_le_bytes());
            let write = AccountWrite {
                key: Address::new_from_array(key),
                owner: OWNER,
                lamports: 1,
                data: vec![1; 8].into(),
                slot: 10,
                order: WriteOrder::UNKNOWN,
                cause: None,
            };
            assert!(w.put(write, Some(Role::Other), Origin::Feed).changed());
        }
        let (inbox, _) = inbox();
        let repairs = inbox.repairs();
        let mut plan = Plan::new(inbox.desk.clone(), false);
        let gap = Gap {
            last: 20,
            resume: 30,
            cause: GapCause::ParentMissing,
        };
        plan.hole(&gap, w.store(), true);
        plan.refill(&mut w, 0);
        let mut taken = 0;
        while let Some(job) = repairs.try_next() {
            taken += 1;
            job.read(Vec::new());
        }
        assert_eq!(taken, IN_FLIGHT);
        // Looked at again, the answers not applied: nothing more to read.
        plan.refill(&mut w, 0);
        assert!(
            repairs.try_next().is_none(),
            "a job given past the answers waiting"
        );
        assert_eq!(inbox.desk.load(), IN_FLIGHT);
        // Each answer applied frees its place.
        let mut applied = 0;
        while let Ok(Ask::Answer(answer)) = inbox.shared.take() {
            let (job, answered) = answer.parts();
            plan.answered(job, answered, w.store());
            applied += 1;
        }
        assert_eq!(applied, IN_FLIGHT);
        assert_eq!(inbox.desk.load(), 0);
        plan.refill(&mut w, 0);
        assert_eq!(inbox.desk.load(), IN_FLIGHT);
        assert!(matches!(
            w.store().get(&Address::new_from_array([0; 32])),
            Got::Present(..)
        ));
    }

    /// **The blocks of a hole are read while the feed is away.** A session
    /// ends with the head at slot 10, and nine seconds later the feed is
    /// not back: the blocks of the twenty slots confirmed since are read,
    /// one the node did not give at first too. It is back at slot 35: the
    /// other five alone are read, and the account a block read meanwhile
    /// named, at the hole's end. Red: nothing read before the feed is back,
    /// and every pool behind the gate until 25 blocks are.
    #[test]
    fn the_blocks_of_a_hole_are_read_while_the_feed_is_away() {
        let (ledger, _) = Ledger::new(None, &PARTS).unwrap();
        let store = Store::new(Arc::new(ledger), &[OWNER], 4);
        let mut w = store.writer().unwrap();
        let write = AccountWrite {
            key: numbered(1),
            owner: OWNER,
            lamports: 1,
            data: vec![1; 8].into(),
            slot: 10,
            order: WriteOrder::UNKNOWN,
            cause: None,
        };
        assert!(w.put(write, Some(Role::Other), Origin::Feed).changed());
        let seen = |slot| dad_source::SlotSeen {
            slot,
            parent: None,
            status: dad_source::SlotStatus::Processed,
        };
        w.slot(&seen(10));
        let (inbox, _) = inbox();
        let repairs = inbox.repairs();
        let mut plan = Plan::new(inbox.desk.clone(), true);
        // Every job there is, answered until none is given: the blocks read
        // and the accounts.
        let mut refused = false;
        let mut played = |plan: &mut Plan, w: &mut Writer<'_>, confirmed| {
            let (mut blocks, mut accounts) = (Vec::new(), Vec::new());
            loop {
                plan.refill(w, confirmed);
                let Some(job) = repairs.try_next() else {
                    blocks.sort_unstable();
                    return (blocks, accounts);
                };
                match job.asked() {
                    Asked::Block(15) if !std::mem::replace(&mut refused, true) => {
                        job.failed(ReadError::Transient("no block yet".to_string()));
                    }
                    Asked::Block(slot) => {
                        blocks.push(slot);
                        let keys = [numbered(1), numbered(2)];
                        job.block(Some(keys.into_iter().filter(|_| slot < 31).collect()));
                    }
                    Asked::Accounts(keys) => {
                        accounts.extend_from_slice(keys);
                        let read = |k: &Address| Read {
                            key: *k,
                            slot: 36,
                            account: None,
                        };
                        let reads = keys.iter().map(read).collect();
                        job.read(reads);
                    }
                }
                while let Ok(Ask::Answer(answer)) = inbox.shared.take() {
                    let (job, answered) = answer.parts();
                    plan.answered(job, answered, w.store());
                }
            }
        };
        plan.closed(10);
        assert_eq!(played(&mut plan, &mut w, 9), (vec![], vec![]), "at once");
        plan.ahead.as_mut().unwrap().since -= SLOT[0] * 23;
        let away = played(&mut plan, &mut w, 9);
        assert_eq!(away, ((11..=30).collect(), vec![]));
        let gap = Gap {
            last: 10,
            resume: 35,
            cause: GapCause::Detached,
        };
        w.gap(&gap);
        plan.hole(&gap, w.store(), false);
        w.slot(&seen(35));
        // Each block once its own slot is confirmed.
        assert_eq!(played(&mut plan, &mut w, 33).0, [31, 32, 33]);
        assert!(w.store().coverage().repairing());
        assert_eq!(played(&mut plan, &mut w, 35).0, [34, 35]);
        assert!(!w.store().coverage().repairing());
        assert_eq!(plan.report.reads, 1);
        assert_eq!(plan.report.repaired_by_blocks, 1);
    }

    /// **The pace is the chain's own**: 256 slots in 56 seconds are 219 ms
    /// each, not the 400 a slot took once (red: half the blocks of a hole
    /// not asked for when the feed is back); a head that jumps as the store
    /// is loaded is no pace.
    #[test]
    fn the_pace_of_the_slots_is_the_heads() {
        let now = Instant::now();
        let mut pace = Plan::new(Arc::default(), true).pace;
        pace.look(0, now);
        pace.look(1_000, now + Duration::from_secs(9));
        pace.look(1_255, now + Duration::from_secs(20));
        assert_eq!(pace.slot, SLOT[0], "not said yet");
        pace.look(1_256, now + Duration::from_secs(65));
        assert_eq!(pace.slot.as_millis(), 218);
        pace.look(90_000, now + Duration::from_secs(66));
        assert_eq!(pace.slot, SLOT[1]);
    }

    /// **Lost writes wait [`GATHER`](crate::lost::GATHER) slots for others
    /// to be read with**; those judged while a job is out go together in the
    /// next, and a second job is out beside it only where it is full (red: a
    /// job, and so a call, for each).
    #[test]
    fn lost_writes_are_gathered_and_wait_for_the_job_out_unless_they_fill_one() {
        let (ledger, _) = Ledger::new(None, &PARTS).unwrap();
        let store = Store::new(Arc::new(ledger), &[OWNER], 4);
        let mut w = store.writer().unwrap();
        for n in 0..300 {
            let write = AccountWrite {
                key: numbered(n),
                owner: OWNER,
                lamports: 1,
                data: vec![1; 8].into(),
                slot: 10,
                order: WriteOrder::UNKNOWN,
                cause: None,
            };
            assert!(w.put(write, Some(Role::Other), Origin::Feed).changed());
        }
        let (inbox, _) = inbox();
        let repairs = inbox.repairs();
        let mut plan = Plan::new(inbox.desk, false);
        // The jobs given at `head` for the writes of `lost`, missed and
        // judged as their delay ends, and those before them.
        let mut given = |lost: std::ops::Range<u32>, head: u64| {
            w.slot(&dad_source::SlotSeen {
                slot: head,
                parent: None,
                status: dad_source::SlotStatus::Processed,
            });
            let mut report = Report::default();
            for n in lost {
                plan.lost.expect(numbered(n), head - DELAY, &mut report);
            }
            plan.lost.judge(head, w.store(), &mut report);
            plan.refill(&mut w, 0);
            let jobs = std::iter::from_fn(|| repairs.try_next());
            jobs.map(|job| {
                let n = match job.asked() {
                    Asked::Accounts(keys) => keys.len(),
                    Asked::Block(_) => 0,
                };
                // Out until answered, which nobody does here.
                std::mem::forget(job);
                n
            })
            .collect::<Vec<usize>>()
        };
        assert_eq!(given(0..1, 200), [0; 0]);
        assert_eq!(given(1..5, 207), [0; 0]);
        assert_eq!(given(0..0, 208), [5], "one waited, and takes the others");
        assert_eq!(given(5..40, 230), [0; 0], "one is out");
        assert_eq!(given(40..160, 231), [100]);
    }

    /// A start from a snapshot over a store of `below` accounts at slot 10
    /// and 5 at slot 79, resuming from slot 77 to the feed's first slot,
    /// 80 ([`repaired`]).
    fn start(below: u32) -> (Vec<u64>, Vec<Address>, Report) {
        let gap = Gap {
            last: 77,
            resume: 80,
            cause: GapCause::Started,
        };
        repaired(below, &gap)
    }

    /// `gap` repaired over a store of `below` accounts at slot 10 and 5 at
    /// slot 79, every block empty and every account read 10 slots past the
    /// hole's end: the blocks read, the accounts read, and the report.
    fn repaired(below: u32, gap: &Gap) -> (Vec<u64>, Vec<Address>, Report) {
        repaired_weighing(below, gap, BLOCK_WEIGHT)
    }

    /// [`repaired`], a block weighing `weight` calls.
    fn repaired_weighing(below: u32, gap: &Gap, weight: u64) -> (Vec<u64>, Vec<Address>, Report) {
        let (ledger, _) = Ledger::new(None, &PARTS).unwrap();
        let store = Store::new(Arc::new(ledger), &[OWNER], 4);
        let mut w = store.writer().unwrap();
        for (n, slot) in (0..below)
            .map(|n| (n, 10))
            .chain((below..below + 5).map(|n| (n, 79)))
        {
            let write = AccountWrite {
                key: numbered(n),
                owner: OWNER,
                lamports: 1,
                data: vec![1; 8].into(),
                slot,
                order: WriteOrder::UNKNOWN,
                cause: None,
            };
            assert!(w.put(write, Some(Role::Other), Origin::Feed).changed());
        }
        let (inbox, _) = inbox();
        let repairs = inbox.repairs();
        let mut plan = Plan::new(inbox.desk.clone(), true);
        plan.weight = weight;
        plan.hole(gap, w.store(), false);
        let mut blocks = Vec::new();
        let mut accounts = Vec::new();
        for _ in 0..1_000 {
            plan.refill(&mut w, gap.resume + 20);
            let mut any = false;
            while let Some(job) = repairs.try_next() {
                any = true;
                match job.asked() {
                    Asked::Block(slot) => {
                        blocks.push(slot);
                        job.block(Some(Vec::new()));
                    }
                    Asked::Accounts(keys) => {
                        accounts.extend_from_slice(keys);
                        let reads = keys
                            .iter()
                            .map(|k| Read {
                                key: *k,
                                slot: gap.resume + 10,
                                account: None,
                            })
                            .collect();
                        job.read(reads);
                    }
                }
            }
            while let Ok(Ask::Answer(answer)) = inbox.shared.take() {
                let (job, answered) = answer.parts();
                plan.answered(job, answered, w.store());
            }
            if !any && plan.hole.is_none() {
                break;
            }
        }
        blocks.sort_unstable();
        accounts.sort_unstable();
        (blocks, accounts, plan.report.clone())
    }

    /// **Holes one after another lack the slots they lack, not those
    /// between them**: ten of 40 slots, 100 apart, none repaired before the
    /// next, are repaired by their 400 blocks; an eleventh of 300 has more
    /// than [`BLOCK_SLOTS`] wait, and everything is read again. Red: the
    /// seventh had everything read again, for the 640 slots from the first
    /// hole's start to its end.
    #[test]
    fn short_holes_in_a_row_are_repaired_by_their_blocks() {
        let (ledger, _) = Ledger::new(None, &PARTS).unwrap();
        let store = Store::new(Arc::new(ledger), &[OWNER], 4);
        let mut w = store.writer().unwrap();
        let (inbox, _) = inbox();
        let mut plan = Plan::new(inbox.desk.clone(), true);
        let mut hole = |plan: &mut Plan, last: u64, long: u64| {
            let gap = Gap {
                last,
                resume: last + long,
                cause: GapCause::Detached,
            };
            w.gap(&gap);
            plan.hole(&gap, w.store(), false);
            // Blocks out are still to be read.
            plan.refill(&mut w, last + long);
        };
        for n in 0..10 {
            hole(&mut plan, 1_000 + n * 100, 40);
            let held = plan.hole.as_ref().unwrap();
            assert_eq!(held.how, How::Blocks, "hole {n}");
        }
        let held = plan.hole.as_ref().unwrap();
        assert_eq!(held.slots.len() + inbox.desk.load(), 400);
        assert_eq!((held.low, held.end), (1_000, 1_940));
        hole(&mut plan, 2_000, 300);
        assert_eq!(plan.hole.as_ref().unwrap().how, How::Reread);
        assert_eq!(plan.report.blocks_given_up, 1);
    }

    /// **A short hole while everything is read again adds its blocks and
    /// undoes nothing**: of 2,000 accounts at slot 10, 800 are read again
    /// when a hole of 5 slots comes. Its blocks name one of those read and
    /// one not: both are read first, and what is held from the first hole's
    /// end on is verified while the rest is still read. No account but those
    /// two is read twice. Red: the 800 read again, nothing verified before
    /// the last.
    ///
    /// Where the node does not give a block of it, everything is read again
    /// to the new end.
    #[test]
    fn a_short_hole_while_everything_is_read_again_keeps_what_was_read() {
        for lost in [false, true] {
            let (ledger, _) = Ledger::new(None, &PARTS).unwrap();
            let store = Store::new(Arc::new(ledger), &[OWNER], 4);
            let mut w = store.writer().unwrap();
            let put = |w: &mut Writer<'_>, key: Address, slot: u64| {
                let write = AccountWrite {
                    key,
                    owner: OWNER,
                    lamports: 1,
                    data: vec![1; 8].into(),
                    slot,
                    order: WriteOrder::UNKNOWN,
                    cause: None,
                };
                assert!(w.put(write, Some(Role::Other), Origin::Feed).changed());
            };
            for n in 0..2_000 {
                put(&mut w, numbered(n), 10);
            }
            let (inbox, _) = inbox();
            let repairs = inbox.repairs();
            let mut plan = Plan::new(inbox.desk.clone(), true);
            let gap = |last, resume| Gap {
                last,
                resume,
                cause: GapCause::Detached,
            };
            w.gap(&gap(20, 1_000));
            plan.hole(&gap(20, 1_000), w.store(), false);
            let mut times: BTreeMap<Address, u32> = BTreeMap::new();
            let mut written: Vec<Address> = Vec::new();
            let mut blocks: BTreeSet<u64> = BTreeSet::new();
            let mut lifted_at = None;
            for look in 0..1_000 {
                if look == 1 {
                    assert_eq!(times.len(), IN_FLIGHT * KEYS);
                    let read = *times.keys().next().unwrap();
                    let not = (0..2_000).map(numbered).find(|k| !times.contains_key(k));
                    written = vec![read, not.unwrap()];
                    w.gap(&gap(1_020, 1_025));
                    plan.hole(&gap(1_020, 1_025), w.store(), false);
                    assert!(w.store().unverified(1_010));
                }
                plan.refill(&mut w, 1_100);
                if plan.hole.is_none() {
                    break;
                }
                if look > 0 && lifted_at.is_none() && !w.store().unverified(1_010) {
                    assert!(w.store().unverified(999), "the walk is not done");
                    assert!(written
                        .iter()
                        .all(|k| matches!(w.store().get(k), Got::Present(_, 1_050, _))));
                    lifted_at = Some(times.values().sum::<u32>());
                }
                // Before the second hole, reads of a slot before it.
                let slot = if look == 0 { 1_010 } else { 1_050 };
                while let Some(job) = repairs.try_next() {
                    match job.asked() {
                        Asked::Block(n) if lost && n == 1_022 => {
                            job.failed(ReadError::Timeout);
                        }
                        Asked::Block(n) => {
                            blocks.insert(n);
                            let keys = if n == 1_022 {
                                written.clone()
                            } else {
                                Vec::new()
                            };
                            job.block(Some(keys));
                        }
                        Asked::Accounts(keys) => {
                            let keys = keys.to_vec();
                            let mut reads = Vec::new();
                            for key in keys {
                                *times.entry(key).or_default() += 1;
                                put(&mut w, key, slot);
                                reads.push(Read {
                                    key,
                                    slot,
                                    account: None,
                                });
                            }
                            job.read(reads);
                        }
                    }
                }
                while let Ok(Ask::Answer(answer)) = inbox.shared.take() {
                    let (job, answered) = answer.parts();
                    plan.answered(job, answered, w.store());
                }
            }
            assert!(plan.hole.is_none() && !w.store().coverage().repairing());
            assert_eq!(times.len(), 2_000, "every account is read");
            assert_eq!(plan.report.repaired_by_reread, 1);
            let twice = times.values().filter(|n| **n > 1).count();
            if lost {
                assert_eq!(plan.report.blocks_given_up, 1);
                assert!(twice >= IN_FLIGHT * KEYS, "{twice} read to the new end");
                assert_eq!(lifted_at, None);
            } else {
                assert_eq!(blocks, (1_021..=1_025).collect());
                assert_eq!(plan.report.blocks_given_up, 0);
                // The one not read yet is read twice at most: the walk may
                // reach it while its read is out.
                assert_eq!(times[&written[0]], 2);
                assert!(times.iter().all(|(k, n)| *n == 1 || written.contains(k)));
                assert!(lifted_at.is_some_and(|n| n < 2_000), "{lifted_at:?}");
            }
        }
    }

    fn numbered(n: u32) -> Address {
        let mut k = [0u8; 32];
        k[..4].copy_from_slice(&n.to_le_bytes());
        Address::new_from_array(k)
    }

    /// **A start from a snapshot is read by its blocks, and what it
    /// holds above the slot it resumes from is read again**, where the
    /// blocks cost less than reading everything again: 3 blocks, weighing
    /// 48 calls, against 6,005 accounts, 60 calls. The repair reads the
    /// blocks past 77 and the 5 accounts held above it (a fork left since
    /// may have written them, which no block names), never the 6,000
    /// below. Red: a start hole from 0, read again whole, the 6,005
    /// accounts and no block.
    #[test]
    fn a_start_from_a_snapshot_reads_its_blocks_and_what_it_holds_above() {
        let (blocks, accounts, report) = start(6_000);
        assert_eq!(blocks, [78, 79, 80]);
        assert_eq!(
            accounts,
            (6_000..6_005u32).map(numbered).collect::<Vec<_>>()
        );
        assert_eq!(report.start_above, 5);
        assert_eq!(report.start_reread, 0);
        assert_eq!(report.repaired_by_blocks, 1);
        assert_eq!(report.repaired_by_reread, 0);
    }

    /// **A start from a snapshot whose blocks cost more than reading
    /// everything again reads everything again**: 3 blocks, weighing 48
    /// calls, against 105 accounts, one call. Red: the blocks read for a
    /// store that two calls read whole.
    #[test]
    fn a_small_store_starting_from_a_snapshot_reads_everything_again() {
        let (blocks, accounts, report) = start(100);
        assert!(blocks.is_empty());
        assert_eq!(accounts, (0..105u32).map(numbered).collect::<Vec<_>>());
        assert_eq!(report.start_above, 0);
        assert_eq!(report.start_reread, 1);
        assert_eq!(report.repaired_by_blocks, 0);
        assert_eq!(report.repaired_by_reread, 1);
    }

    /// **A start from a snapshot is repaired by its blocks past what a
    /// detach may lack**: of 900 slots, and of [`START_SLOTS`], the blocks
    /// and the accounts held above the slot it resumes from, none of the
    /// 6,000 below; a slot more has everything read again, each account
    /// once, and no block. The blocks weigh nothing here, where little is
    /// held. Red: the 900 read everything again.
    #[test]
    fn a_start_is_repaired_by_its_blocks_past_what_a_detach_may_lack() {
        let start = |slots: u64| Gap {
            last: 77,
            resume: 77 + slots,
            cause: GapCause::Started,
        };
        for slots in [900, START_SLOTS] {
            let (blocks, accounts, report) = repaired_weighing(6_000, &start(slots), 0);
            assert_eq!(blocks, (78..=77 + slots).collect::<Vec<_>>());
            assert_eq!(accounts.len(), 5, "{slots} slots");
            assert_eq!(
                (report.repaired_by_blocks, report.repaired_by_reread),
                (1, 0)
            );
        }
        let (blocks, accounts, report) = repaired_weighing(6_000, &start(START_SLOTS + 1), 0);
        assert!(blocks.is_empty());
        assert_eq!(accounts.len(), 6_005);
        assert_eq!(
            (report.repaired_by_blocks, report.repaired_by_reread),
            (0, 1)
        );
    }

    /// **A short hole while a long start is repaired adds its blocks**, as
    /// many as a start may lack waiting; once the repair is done a hole is
    /// held to [`BLOCK_SLOTS`] again. Red: the 5 slots, 900 waiting, had
    /// everything read again.
    #[test]
    fn a_short_hole_while_a_long_start_is_repaired_adds_its_blocks() {
        let (ledger, _) = Ledger::new(None, &PARTS).unwrap();
        let store = Store::new(Arc::new(ledger), &[OWNER], 4);
        let mut w = store.writer().unwrap();
        let (inbox, _) = inbox();
        let mut plan = Plan::new(inbox.desk.clone(), true);
        let hole = |plan: &mut Plan, w: &mut Writer<'_>, last, resume, cause| {
            let gap = Gap {
                last,
                resume,
                cause,
            };
            w.gap(&gap);
            plan.hole(&gap, w.store(), false);
        };
        // A call's worth of accounts, and blocks that weigh nothing: they
        // cost less than reading everything again.
        let write = |n: u32| AccountWrite {
            key: numbered(n),
            owner: OWNER,
            lamports: 1,
            data: vec![1; 8].into(),
            slot: 10,
            order: WriteOrder::UNKNOWN,
            cause: None,
        };
        for n in 0..KEYS as u32 {
            assert!(w.put(write(n), Some(Role::Other), Origin::Feed).changed());
        }
        plan.weight = 0;
        hole(&mut plan, &mut w, 1_000, 1_900, GapCause::Started);
        hole(&mut plan, &mut w, 1_950, 1_955, GapCause::Detached);
        let held = plan.hole.as_ref().unwrap();
        assert_eq!((held.how, held.slots.len()), (How::Blocks, 905));
        // Past what a start may lack, everything.
        hole(&mut plan, &mut w, 2_000, 2_600, GapCause::Detached);
        assert_eq!(plan.hole.as_ref().unwrap().how, How::Reread);
        // Done, and another: a detach's bound.
        plan.hole = None;
        hole(&mut plan, &mut w, 3_000, 3_601, GapCause::Detached);
        assert_eq!(plan.hole.as_ref().unwrap().how, How::Reread);
    }

    /// **A detach too long for its blocks has everything read again**: a
    /// slot past [`BLOCK_SLOTS`], every account the store holds below its
    /// end, each once, and no block. At [`BLOCK_SLOTS`] it is the blocks.
    #[test]
    fn a_detach_too_long_for_its_blocks_reads_everything_again() {
        let detach = |slots: u64| Gap {
            last: 79,
            resume: 79 + slots,
            cause: GapCause::Detached,
        };
        let (blocks, accounts, report) = repaired(6_000, &detach(BLOCK_SLOTS + 1));
        assert!(blocks.is_empty());
        let mut held: Vec<Address> = (0..6_005).map(numbered).collect();
        held.sort_unstable();
        assert_eq!(accounts, held);
        assert_eq!(report.repaired_by_reread, 1);
        let (blocks, accounts, report) = repaired(6_000, &detach(BLOCK_SLOTS));
        assert_eq!(blocks.len() as u64, BLOCK_SLOTS);
        assert!(accounts.is_empty());
        assert_eq!(report.repaired_by_blocks, 1);
    }
}
