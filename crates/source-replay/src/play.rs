//! **The player**: a feed and a reader that answer as a recorded provider
//! did, with the faults a script asks for.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::io;
use std::num::NonZeroU32;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use dad_source::{
    Abilities, BlockSeen, Blockhash, Event, Feed, FeedError, Gap, GapCause, Lane, PoolNote, Pushed,
    Read, ReadError, Reader, Reading, ScanFilter, SessionOpened, Sink, Stop, WantCell, Why,
    WriteOrder,
};
use dad_venue::{Account, Address};

use crate::fault::{Fault, Script};
use crate::format::{Record, Recording, Writer};

/// The slots a blockhash lives after its block: what a node answers as
/// its last valid height.
pub const BLOCKHASH_LIFE: u64 = 150;

/// The slot an event is of, where it has one.
pub(crate) fn slot_of(e: &Event) -> Option<u64> {
    match e {
        Event::Account(w) => Some(w.slot),
        Event::Transaction(tx) => Some(tx.slot),
        Event::Slot(s) => Some(s.slot),
        Event::Block(b) => Some(b.slot),
        Event::Opened(_) | Event::Gap(_) | Event::Closed(_) => None,
    }
}

impl Recording {
    /// The holes the recording has before any fault: an account read
    /// beside the feed at a slot before the feed's first is a hole from
    /// that slot to the feed's first, as what was written between was
    /// neither read nor streamed.
    pub fn holes(&self) -> Vec<Gap> {
        let s = self.stats();
        match (s.seed_low, s.first_slot) {
            (Some(low), Some(first)) if low < first => vec![Gap {
                last: low,
                resume: first,
                cause: GapCause::Started,
            }],
            _ => Vec::new(),
        }
    }
}

/// How fast events are played.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Pace {
    /// As fast as the sink takes them.
    #[default]
    Fast,
    /// At their recorded times, `speed` times faster.
    Recorded { speed: NonZeroU32 },
}

/// What the played provider holds of the chain, at the play's position:
/// every event the recording has up to there, lost by a fault or not, and
/// the accounts read beside the feed up to there.
#[derive(Debug, Default)]
struct Chain {
    accounts: HashMap<Address, (u64, Option<Account>)>,
    head: Option<u64>,
    block: Option<BlockSeen>,
    /// The slots the recording holds transactions of, and the keys their
    /// successful ones wrote.
    written: BTreeMap<u64, Vec<Address>>,
    /// The slots a slot's parent skipped, as ranges by their first.
    skipped: BTreeMap<u64, u64>,
    /// Calls the reader refuses still, while the provider restarts.
    down: u32,
    calls: u32,
    unknown: u64,
}

impl Chain {
    fn hold(&mut self, key: Address, slot: u64, account: Option<Account>) {
        let held = self.accounts.entry(key).or_insert((slot, None));
        if held.0 <= slot {
            *held = (slot, account);
        }
    }

    fn apply(&mut self, e: &Event) {
        match e {
            Event::Account(w) => {
                // An account written with no lamports is closed: not on
                // chain.
                let account = (w.lamports != 0).then(|| Account {
                    data: w.data.clone(),
                    owner: w.owner,
                    lamports: w.lamports,
                });
                self.hold(w.key, w.slot, account);
            }
            Event::Slot(s) => {
                self.head = Some(self.head.map_or(s.slot, |h| h.max(s.slot)));
                if let Some(parent) = s.parent {
                    if parent.saturating_add(1) < s.slot {
                        self.skipped.insert(parent + 1, s.slot - 1);
                    }
                }
            }
            Event::Block(b) => {
                if self.block.is_none_or(|held| held.slot <= b.slot) {
                    self.block = Some(*b);
                }
            }
            Event::Transaction(tx) => {
                let keys = self.written.entry(tx.slot).or_default();
                if tx.ok {
                    for (key, writable) in tx.keys.iter().zip(&tx.writable) {
                        if *writable && !keys.contains(key) {
                            keys.push(*key);
                        }
                    }
                }
            }
            Event::Opened(_) | Event::Gap(_) | Event::Closed(_) => {}
        }
    }

    /// Whether a slot's parent skipped `slot`.
    fn was_skipped(&self, slot: u64) -> bool {
        self.skipped
            .range(..=slot)
            .next_back()
            .is_some_and(|(_, last)| slot <= *last)
    }
}

#[derive(Debug)]
struct Shared {
    chain: Mutex<Chain>,
    script: Script,
    abilities: Abilities,
    fees: Vec<u64>,
    /// The recording's first slot: nothing before it is known.
    first_slot: Option<u64>,
}

impl Shared {
    fn chain(&self) -> MutexGuard<'_, Chain> {
        self.chain.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What the player does with one event of the recording.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    Push(Event),
    /// The provider is down: the reader refuses this many calls, and the
    /// stream waits for them.
    Down(u32),
    /// An account's write a fault lost, of this slot.
    Lost(u64),
}

/// The stream's faults, applied to the recording's events in their order.
#[derive(Debug)]
struct Player {
    faults: Vec<Fault>,
    /// The cuts and restarts, by their places in `faults`, and the next
    /// of them to come.
    breaks: Vec<usize>,
    next: usize,
    /// Where a break drops events: the fault, and the slot it resumes at.
    dropping: Option<(usize, u64)>,
    /// Whether the play saw a slot before a withheld range, and passed it.
    before: Vec<bool>,
    passed: Vec<bool>,
    fired: Vec<bool>,
    session: u16,
    started: bool,
    /// Each fault's lowest lost slot, and the slot it resumed at.
    lost_low: Vec<Option<u64>>,
    resumed: Vec<Option<u64>>,
}

impl Player {
    fn new(script: &Script) -> Player {
        let faults = script.stream();
        let n = faults.len();
        let breaks = (0..n)
            .filter(|i| !matches!(faults[*i], Fault::Withhold { .. }))
            .collect();
        Player {
            faults,
            breaks,
            next: 0,
            dropping: None,
            before: vec![false; n],
            passed: vec![false; n],
            fired: vec![false; n],
            session: 0,
            started: false,
            lost_low: vec![None; n],
            resumed: vec![None; n],
        }
    }

    fn lose(&mut self, fault: usize, e: &Event, out: &mut Vec<Step>) {
        if let Event::Account(w) = e {
            let low = &mut self.lost_low[fault];
            *low = Some(low.map_or(w.slot, |l| l.min(w.slot)));
            out.push(Step::Lost(w.slot));
        }
    }

    fn open(&mut self, replays_from: Option<u64>, out: &mut Vec<Step>) {
        self.session = self.session.wrapping_add(1).max(1);
        out.push(Step::Push(Event::Opened(SessionOpened {
            session: self.session,
            replays_from,
        })));
    }

    fn step(&mut self, e: Event, out: &mut Vec<Step>) {
        let slot = slot_of(&e);
        if !self.started {
            self.started = true;
            if !matches!(e, Event::Opened(_)) {
                self.open(None, out);
            }
        }
        // Slots withheld: never streamed.
        if let Some(s) = slot {
            for i in 0..self.faults.len() {
                let Fault::Withhold { first, last, .. } = self.faults[i] else {
                    continue;
                };
                if s < first {
                    self.before[i] = true;
                } else if s <= last {
                    self.fired[i] = true;
                    self.lose(i, &e, out);
                    return;
                }
            }
        }
        if let (None, Some(s), Some(&i)) = (self.dropping, slot, self.breaks.get(self.next)) {
            let (after, resume, why, down) = match self.faults[i] {
                Fault::Cut { after, resume } => (after, resume, Why::Broken, None),
                Fault::Restart {
                    after,
                    resume,
                    refused,
                } => (after, resume, Why::Ended, Some(refused)),
                _ => unreachable!("a break is a cut or a restart"),
            };
            if s > after {
                // The reader is down before the stream says it ended.
                if let Some(refused) = down {
                    out.push(Step::Down(refused));
                }
                out.push(Step::Push(Event::Closed(why)));
                self.fired[i] = true;
                self.dropping = Some((i, resume));
                self.next += 1;
            }
        }
        if let Some((i, resume)) = self.dropping {
            match slot {
                Some(s) if s >= resume => {
                    self.dropping = None;
                    self.resumed[i] = Some(s);
                    self.open(None, out);
                }
                _ => {
                    self.lose(i, &e, out);
                    return;
                }
            }
        }
        // A withheld range the play went from before to past: its hole is
        // made, and said where the fault says, inside the session.
        if let Some(s) = slot {
            for i in 0..self.faults.len() {
                let Fault::Withhold { last, notice, .. } = self.faults[i] else {
                    continue;
                };
                if s > last && self.before[i] && !self.passed[i] {
                    self.passed[i] = true;
                    if notice {
                        let gap = self.faults[i].gap().expect("a fault of the stream");
                        out.push(Step::Push(Event::Gap(gap)));
                    }
                }
            }
        }
        match e {
            Event::Opened(o) => self.open(o.replays_from, out),
            Event::Account(mut w) => {
                if w.order.is_known() {
                    w.order = WriteOrder::new(self.session, w.order.sequence()).unwrap_or_default();
                }
                out.push(Step::Push(Event::Account(w)));
            }
            other => out.push(Step::Push(other)),
        }
    }

    /// The hole each fault of the stream made: from the lowest slot it
    /// lost, or the slot it broke after, to the slot it resumed at. A
    /// break the recording never reached made none, nor a withheld range
    /// it never went from before to past.
    fn gaps(&self) -> Vec<Gap> {
        let mut gaps = Vec::new();
        for (i, f) in self.faults.iter().enumerate() {
            let Some(declared) = f.gap() else { continue };
            let gap = match f {
                Fault::Withhold { .. } if !self.passed[i] => continue,
                Fault::Withhold { .. } => declared,
                _ if !self.fired[i] => continue,
                _ => Gap {
                    last: self.lost_low[i].map_or(declared.last, |low| {
                        declared.last.min(low.saturating_sub(1))
                    }),
                    resume: self.resumed[i].unwrap_or(declared.resume),
                    cause: declared.cause,
                },
            };
            gaps.push(gap);
        }
        gaps
    }
}

/// A recording, to play with the faults of a script.
#[derive(Debug, Clone)]
pub struct Replay {
    recording: Recording,
    script: Script,
    pace: Pace,
    fees: Vec<u64>,
}

impl Replay {
    pub fn new(recording: Recording) -> Replay {
        Replay {
            recording,
            script: Script::new(),
            pace: Pace::Fast,
            fees: Vec::new(),
        }
    }

    /// Played with the faults of `script`.
    pub fn script(mut self, script: Script) -> Replay {
        self.script = script;
        self
    }

    pub fn pace(mut self, pace: Pace) -> Replay {
        self.pace = pace;
        self
    }

    /// What the reader answers for recent priority fees, whatever is asked.
    pub fn priority_fees(mut self, fees: Vec<u64>) -> Replay {
        self.fees = fees;
        self
    }

    /// The holes the play makes, by slot: the recording's own
    /// ([`Recording::holes`]) and each fault's, as the play makes it, from
    /// a play of the recording with nothing pushed.
    pub fn truth(&self) -> Vec<Gap> {
        let mut player = Player::new(&self.script);
        let mut out = Vec::new();
        for record in self.recording.records() {
            if let Record::Event { event, .. } = record {
                player.step(event, &mut out);
                out.clear();
            }
        }
        let mut gaps = self.recording.holes();
        gaps.extend(player.gaps());
        gaps.sort_by_key(|g| (g.last, g.resume));
        gaps
    }

    /// The feed and the reader of the play, sharing its position: the
    /// reader holds what the recording holds up to there, the accounts read
    /// before the first event from the start, and each later one once the
    /// feed has passed it.
    pub fn start(self) -> (ReplayFeed, ReplayReader) {
        let mut chain = Chain::default();
        for record in self.recording.records() {
            match record {
                Record::Seed { read, .. } => chain.hold(read.key, read.slot, read.account),
                Record::Event { .. } => break,
                _ => {}
            }
        }
        let shared = Arc::new(Shared {
            chain: Mutex::new(chain),
            script: self.script,
            abilities: self.recording.header().abilities.clone(),
            fees: self.fees,
            first_slot: self.recording.stats().first_slot,
        });
        (
            ReplayFeed {
                recording: self.recording,
                pace: self.pace,
                shared: shared.clone(),
            },
            ReplayReader { shared },
        )
    }
}

/// The feed of a play: the recording's events, in their order, with the
/// script's faults, filtered by what is wanted. Its sessions are numbered
/// from 1 in the order it opens them, and each write's order is of the
/// session it is played in. It never cuts a session on its own: a sink
/// that is full is waited for.
#[derive(Debug)]
pub struct ReplayFeed {
    recording: Recording,
    pace: Pace,
    shared: Arc<Shared>,
}

/// Pushes `e` into `sink`, waiting while it is full; `false` if told to
/// stop meanwhile.
fn push(sink: &mut dyn Sink, mut e: Event, stop: &Stop) -> bool {
    loop {
        match sink.push(e) {
            Pushed::Taken => return true,
            Pushed::Full(again) => {
                if stop.sleep(Duration::from_millis(1)) {
                    return false;
                }
                e = again;
            }
        }
    }
}

impl Feed for ReplayFeed {
    fn abilities(&self) -> Abilities {
        self.shared.abilities.clone()
    }

    fn run(
        self: Box<Self>,
        want: Arc<WantCell>,
        mut sink: Box<dyn Sink>,
        stop: Stop,
    ) -> Result<(), FeedError> {
        let started = Instant::now();
        let (mut version, mut wanted) = want.get();
        let mut player = Player::new(&self.shared.script);
        let mut steps = Vec::new();
        let mut closed = false;
        for record in self.recording.records() {
            let (at_us, event) = match record {
                Record::Event { at_us, event } => (at_us, event),
                Record::Seed { read, .. } => {
                    self.shared.chain().hold(read.key, read.slot, read.account);
                    continue;
                }
                _ => continue,
            };
            if let Pace::Recorded { speed } = self.pace {
                let due = Duration::from_micros(at_us / u64::from(speed.get()));
                if let Some(wait) = due.checked_sub(started.elapsed()) {
                    if stop.sleep(wait) {
                        break;
                    }
                }
            }
            if stop.is_stopped() {
                break;
            }
            self.shared.chain().apply(&event);
            player.step(event, &mut steps);
            for step in steps.drain(..) {
                let e = match step {
                    Step::Push(e) => e,
                    Step::Lost(_) => continue,
                    Step::Down(refused) => {
                        self.shared.chain().down = refused;
                        continue;
                    }
                };
                if let Event::Opened(_) = e {
                    // A provider that restarts comes back once it refused
                    // what it was asked while down.
                    while self.shared.chain().down > 0 {
                        if stop.sleep(Duration::from_millis(1)) {
                            return Ok(());
                        }
                    }
                }
                if want.version() != version {
                    (version, wanted) = want.get();
                }
                let taken = match &e {
                    Event::Account(w) => wanted.takes(&w.key, &w.owner, &w.data),
                    Event::Transaction(tx) => wanted.takes_transaction(&tx.keys),
                    _ => true,
                };
                if !taken {
                    continue;
                }
                closed = matches!(e, Event::Closed(_));
                if !push(sink.as_mut(), e, &stop) {
                    return Ok(());
                }
            }
        }
        if stop.is_stopped() {
            // Told to stop: said if the sink takes it now, never waited for.
            let _ = sink.push(Event::Closed(Why::Stopped));
        } else if !closed {
            push(sink.as_mut(), Event::Closed(Why::Ended), &stop);
        }
        Ok(())
    }
}

/// A wait the reader's answer makes, woken by a thread of its own.
#[derive(Debug)]
struct Delay {
    until: Instant,
    waker: Option<Arc<Mutex<Waker>>>,
}

impl Future for Delay {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if Instant::now() >= self.until {
            return Poll::Ready(());
        }
        match &self.waker {
            Some(held) => {
                held.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone_from(cx.waker());
            }
            None => {
                let held = Arc::new(Mutex::new(cx.waker().clone()));
                let until = self.until;
                let woken = held.clone();
                std::thread::spawn(move || {
                    if let Some(wait) = until.checked_duration_since(Instant::now()) {
                        std::thread::sleep(wait);
                    }
                    woken
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .wake_by_ref();
                });
                self.waker = Some(held);
            }
        }
        Poll::Pending
    }
}

/// The reader of a play: what the recorded provider holds at the play's
/// position. An account is answered with the slot of the play's head, or
/// of its own read where that is later; a key the recording does not hold
/// is no answer, and counted ([`ReplayReader::unknown`]). The script's
/// faults of the reader are made on the calls they name.
#[derive(Debug, Clone)]
pub struct ReplayReader {
    shared: Arc<Shared>,
}

impl ReplayReader {
    /// The calls made so far.
    pub fn calls(&self) -> u32 {
        self.shared.chain().calls
    }

    /// The calls the recording cannot answer: an account it does not
    /// hold, the writes of a slot it holds no transactions of.
    pub fn unknown(&self) -> u64 {
        self.shared.chain().unknown
    }

    /// Numbers a call and makes its faults, then answers it from the
    /// chain as it is now.
    fn answer<'a, T: Send + 'a>(
        &'a self,
        offered: bool,
        f: impl FnOnce(&mut Chain) -> Result<T, ReadError>,
    ) -> Reading<'a, T> {
        let (delay, out) = {
            let mut chain = self.shared.chain();
            let n = chain.calls;
            chain.calls += 1;
            let mut delay = None;
            let out = if chain.down > 0 {
                chain.down -= 1;
                Err(ReadError::Transient("the provider restarts".to_string()))
            } else if !offered {
                Err(ReadError::NotOffered)
            } else {
                let mut out = None;
                for fault in self.shared.script.faults() {
                    if !fault.covers_call(n) {
                        continue;
                    }
                    match *fault {
                        Fault::Limited { wait_ms, .. } => {
                            out = Some(Err(ReadError::Limited { wait_ms }));
                        }
                        Fault::Slow { delay: d, .. } => delay = Some(d),
                        _ => {}
                    }
                }
                out.unwrap_or_else(|| f(&mut chain))
            };
            (delay, out)
        };
        Box::pin(async move {
            if let Some(d) = delay {
                Delay {
                    until: Instant::now() + d,
                    waker: None,
                }
                .await;
            }
            out
        })
    }
}

impl Reader for ReplayReader {
    fn abilities(&self) -> Abilities {
        self.shared.abilities.clone()
    }

    fn accounts<'a>(&'a self, keys: &'a [Address], _lane: Lane) -> Reading<'a, Vec<Read>> {
        self.answer(true, |chain| {
            let head = chain.head.unwrap_or(0);
            let mut reads = Vec::with_capacity(keys.len());
            for key in keys {
                let Some((slot, account)) = chain.accounts.get(key) else {
                    chain.unknown += 1;
                    return Err(ReadError::Failed(format!(
                        "the recording does not hold {key}"
                    )));
                };
                reads.push(Read {
                    key: *key,
                    slot: head.max(*slot),
                    account: account.clone(),
                });
            }
            Ok(reads)
        })
    }

    /// From the transactions the recording holds of `slot`, and `None`
    /// where a slot's parent skipped it. A slot before the recording's
    /// first, or one it holds no transaction of and saw no parent skip, is
    /// no answer, and counted: the recording cannot say what it wrote.
    fn block_writes<'a>(&'a self, slot: u64) -> Reading<'a, Option<Vec<Address>>> {
        let first = self.shared.first_slot;
        self.answer(self.shared.abilities.blocks, move |chain| {
            if first.is_none_or(|first| slot < first) {
                chain.unknown += 1;
                return Err(ReadError::Failed(format!(
                    "slot {slot} is before the recording"
                )));
            }
            if chain.head.is_none_or(|head| slot > head) {
                return Err(ReadError::Transient(format!(
                    "slot {slot} is not played yet"
                )));
            }
            if let Some(keys) = chain.written.get(&slot) {
                return Ok(Some(keys.clone()));
            }
            if chain.was_skipped(slot) {
                return Ok(None);
            }
            chain.unknown += 1;
            Err(ReadError::Failed(format!(
                "the recording holds no transactions of slot {slot}"
            )))
        })
    }

    fn scan<'a>(&'a self, f: &'a ScanFilter) -> Reading<'a, Vec<Address>> {
        self.answer(self.shared.abilities.program_scan, |chain| {
            let mut keys: Vec<Address> = chain
                .accounts
                .iter()
                .filter(|(_, (_, a))| a.as_ref().is_some_and(|a| f.takes(&a.owner, &a.data)))
                .map(|(k, _)| *k)
                .collect();
            keys.sort();
            Ok(keys)
        })
    }

    /// A recording holds no lookup of pools: not offered.
    fn pools_of<'a>(&'a self, _mint: &'a Address) -> Reading<'a, Option<Vec<PoolNote>>> {
        self.answer(true, |_| Ok(None))
    }

    fn blockhash<'a>(&'a self) -> Reading<'a, Blockhash> {
        self.answer(true, |chain| match chain.block {
            Some(b) => Ok(Blockhash {
                hash: b.blockhash,
                last_valid_block_height: b.height.saturating_add(BLOCKHASH_LIFE),
                slot: b.slot,
            }),
            None => Err(ReadError::Transient("no block is played yet".to_string())),
        })
    }

    fn priority_fees<'a>(&'a self, _accounts: &'a [Address]) -> Reading<'a, Vec<u64>> {
        let fees = self.shared.fees.clone();
        self.answer(true, move |_| Ok(fees))
    }
}

/// A sink that keeps what a feed pushes, with the time each came at: a
/// feed recorded, to compare or to write as a recording.
#[derive(Debug, Clone)]
pub struct Tape {
    started: Instant,
    events: Arc<Mutex<Vec<(u64, Event)>>>,
}

impl Default for Tape {
    fn default() -> Tape {
        Tape::new()
    }
}

impl Tape {
    pub fn new() -> Tape {
        Tape {
            started: Instant::now(),
            events: Arc::default(),
        }
    }

    /// What was pushed so far, in its order.
    pub fn events(&self) -> Vec<Event> {
        self.held().iter().map(|(_, e)| e.clone()).collect()
    }

    fn held(&self) -> MutexGuard<'_, Vec<(u64, Event)>> {
        self.events.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Writes what was pushed into `w`, each event at its time.
    pub fn write(&self, w: &mut Writer) -> io::Result<()> {
        for (at_us, event) in self.held().iter() {
            w.put(&Record::Event {
                at_us: *at_us,
                event: event.clone(),
            })?;
        }
        Ok(())
    }
}

impl Sink for Tape {
    fn push(&mut self, e: Event) -> Pushed {
        let at_us = u64::try_from(self.started.elapsed().as_micros()).unwrap_or(u64::MAX);
        self.held().push((at_us, e));
        Pushed::Taken
    }
}
