//! **The model against real fills**, the router's side
//! ([`dad_selfcheck::accuracy`], [`dad_selfcheck::verdict`],
//! [`dad_selfcheck::ledger`]).
//!
//! On the writer's thread, a transaction is handed to the check's thread
//! (a [`Job`], in the bounded queue `selfcheck.fills`: none with no room,
//! counted) where one of its swaps names, writable, a pool whose state
//! before the index keeps ([`dad_index::Index::keep_befores`], one pool in
//! `selfcheck.sample` by its address) and the store holds as its venue's
//! pool; or where its instructions join a build the router answered. A
//! trade a provider decoded comes the same way ([`crate::Router::provided`]).
//!
//! On the check's thread, once the head is past it, each pool of the job
//! is looked at: its fill read (the module's decoder, else the payer's
//! balances of a one-instruction swap, else what the swap's own call
//! moved), the state the transaction found
//! asked of the index, and the module's quote on it judged against the
//! fill to the atom; a joined build's leg adds the input it named (the
//! wire) and what it quoted then against the same amount quoted now (the
//! drift). What each fill measured is told to the verdicts, and counted:
//! judged exact, within the bars, past them, or not judged and why.

use std::cell::Cell;
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use dad_budget::{Bound, Ledger as Bytes, PartId, PartSpec, Tier};
use dad_decode::{Decoders, Scratch};
use dad_index::{Before, Index, NoBefore};
use dad_metrics::Histogram;
use dad_search::market::{Edges, Market, Pinned};
use dad_selfcheck::accuracy::{self, Abstain, CallSeen, Fill, Judged, Provided, SwapCalls};
use dad_selfcheck::bars::{model_breach, Axis, Breach, FLOOR_UNITS};
use dad_selfcheck::ledger::{Authored, LegRecord};
use dad_selfcheck::verdict::{Measured, Verdict, Verdicts, Wire};
use dad_source::TxSeen;
use dad_store::{Got, Store};
use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_venue::info::VenueId;
use dad_venue::{Accounts, Address, Held, Mode, Query, Registry, Role, Walk};

use crate::ctx::Ctx;
use crate::profile::Following;
use crate::tasks::trial::{Price, Read, Trade};
use crate::venues::VIOLATIONS_KEPT;

/// **The part the fills' queue is**: fixed, 4 MiB.
pub const FILLS: PartSpec = PartSpec {
    name: "selfcheck.fills",
    tier: Tier::Fixed,
    bound: Bound::Bytes(4 << 20),
};

/// The bounds of the histogram of a fill's difference past the floor, in
/// basis points.
pub const BPS_BOUNDS: [u64; 11] = [0, 1, 2, 5, 10, 25, 50, 100, 250, 1_000, 10_000];

/// **What the check's thread is handed**.
pub(crate) enum Job {
    /// A transaction, the pools of it whose states before are kept (each
    /// with its venue's place), the build it joined, and what the feed
    /// followed when it came.
    Tx {
        tx: Arc<TxSeen>,
        pools: Vec<(usize, Address)>,
        authored: Option<Authored>,
        following: Option<Following>,
        /// Whether the head was [`SETTLE`](super::SETTLE) slots past it
        /// when it came.
        late: bool,
    },
    /// A trade a provider decoded, of the venue at its place, and what
    /// the feed followed when it came.
    Provided(usize, Provided, Option<Following>),
}

impl Job {
    fn slot(&self) -> u64 {
        match self {
            Job::Tx { tx, .. } => tx.slot,
            Job::Provided(_, p, _) => p.slot,
        }
    }

    /// What it is counted at: a transaction's keys, calls and balances.
    fn bytes(&self) -> u64 {
        match self {
            Job::Tx {
                tx,
                pools,
                authored,
                ..
            } => {
                let calls: usize = tx
                    .instructions
                    .iter()
                    .map(|ix| 48 + ix.accounts.len() + ix.data.len())
                    .sum();
                (160 + 33 * tx.keys.len()
                    + calls
                    + 112 * tx.balances.len()
                    + 40 * pools.len()
                    + authored.as_ref().map_or(0, |a| 64 + 128 * a.legs.len()))
                    as u64
            }
            Job::Provided(..) => 160,
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// **A call into a module, on the check's thread**: its decoder, its
/// venue's reading of an account, derivation of a pool or opening of
/// one (the index's look at a coin makes both), its pool's pair or
/// quote. A module that panics on what the chain wrote is caught: the
/// pool's trade is counted `panicked`, its venue's verdict not moved,
/// and the check runs on. The panic is still said by the process's
/// panic hook, a line on standard error by default: a library does not
/// replace it. The check's own code is not guarded: its death stops the
/// process ([`super`]).
pub(crate) fn guarded<T>(panicked: &Cell<bool>, call: impl FnOnce() -> T) -> Option<T> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(call)) {
        Ok(v) => Some(v),
        Err(_) => {
            panicked.set(true);
            None
        }
    }
}

/// **The bounded queue of jobs**: a job with no room is dropped and
/// counted, and the writer never waits.
pub(crate) struct Jobs {
    ledger: Arc<Bytes>,
    part: PartId,
    held: Mutex<(VecDeque<(Job, u64)>, u64)>,
    ready: Condvar,
    pub offered: AtomicU64,
    pub dropped: AtomicU64,
}

impl Jobs {
    pub fn new(ledger: Arc<Bytes>, part: PartId) -> Jobs {
        Jobs {
            ledger,
            part,
            held: Mutex::new((VecDeque::new(), 0)),
            ready: Condvar::new(),
            offered: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
        }
    }

    pub fn offer(&self, job: Job) {
        self.offered.fetch_add(1, Ordering::Relaxed);
        let bytes = job.bytes();
        let mut held = lock(&self.held);
        if held.1 + bytes > self.ledger.bound(self.part) {
            drop(held);
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        held.1 += bytes;
        held.0.push_back((job, bytes));
        drop(held);
        self.ledger.charge(self.part, 1, bytes);
        self.ready.notify_one();
    }

    /// The next job, waited for `wait` at most.
    pub fn next(&self, wait: Duration) -> Option<Job> {
        let mut held = lock(&self.held);
        if held.0.is_empty() && !wait.is_zero() {
            held = self
                .ready
                .wait_timeout(held, wait)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        let (job, bytes) = held.0.pop_front()?;
        held.1 -= bytes;
        drop(held);
        self.ledger.credit(self.part, 1, bytes);
        Some(job)
    }

    /// The slot of the job at the front, if any.
    pub fn front_slot(&self) -> Option<u64> {
        lock(&self.held).0.front().map(|(j, _)| j.slot())
    }

    pub fn close(&self) {
        self.ready.notify_all();
    }
}

/// **One venue's fills, counted**: by outcome (`exact`, `within`,
/// `breach`, or why not judged), and by source of the fills judged.
#[derive(Debug, Default, Clone)]
pub(crate) struct Tally {
    pub outcomes: BTreeMap<&'static str, u64>,
    pub sources: BTreeMap<&'static str, u64>,
}

/// **The router's side of the accuracy**: see the [module](self).
pub(crate) struct Accuracy {
    pub decoders: Decoders,
    /// Whether each venue's module has a decoder, by place.
    pub decoded: Vec<bool>,
    pub verdicts: Mutex<Verdicts>,
    pub tally: Mutex<Vec<Tally>>,
    pub histograms: Vec<Histogram>,
    pub scratch: Mutex<Scratch>,
    pub breaches: AtomicU64,
    /// The venues red and held out of routes now, a bit each by place.
    pub held_out: [AtomicU64; 4],
    /// Those of them red for a hole in the feed alone.
    pub for_a_hole: [AtomicU64; 4],
    /// What turned each venue that is not clear red, by place.
    pub reds: Mutex<BTreeMap<usize, Red>>,
    pub stop_on_red: bool,
    /// What each venue's module says of its program's swaps, by place.
    pub calls: Vec<SwapCalls>,
    /// Each venue's program and id, by place: read of its module's static
    /// getter once, at the start, so that the check's thread does not call
    /// it (a getter that panics or never returns there would stop or stall
    /// every check, which no guard of a call can contain for a hang).
    pub programs: Vec<Address>,
    pub ids: Vec<VenueId>,
    /// The slots the feed of record said confirmed, and those it said
    /// dead.
    pub slots: Mutex<Marks>,
    /// The last fills that passed a bar the router acts on, of every
    /// venue, oldest first: at most [`VIOLATIONS_KEPT`].
    pub violations: Mutex<VecDeque<Violated>>,
    /// The number of the last of them.
    pub violated: AtomicU64,
}

/// **A transaction, as a fill's source knows it**: whole from the feed's
/// transactions, its first eight bytes from a provider's decoded trade.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sig {
    Tx([u8; 64]),
    Prefix([u8; 8]),
}

impl Sig {
    /// Base58 of a whole one; hex of a prefix, ending in `…`.
    pub fn said(&self) -> String {
        match self {
            Sig::Tx(bytes) => base58(bytes),
            Sig::Prefix(bytes) => {
                let mut s: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
                s.push('…');
                s
            }
        }
    }
}

/// Base58 (Bitcoin's alphabet) of `bytes`.
fn base58(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 58] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    let mut digits: Vec<u8> = Vec::with_capacity(bytes.len() * 138 / 100 + 1);
    for &byte in bytes {
        let mut carry = u32::from(byte);
        for d in &mut digits {
            carry += u32::from(*d) << 8;
            *d = (carry % 58) as u8;
            carry /= 58;
        }
        while carry > 0 {
            digits.push((carry % 58) as u8);
            carry /= 58;
        }
    }
    let zeros = bytes.iter().take_while(|&&b| b == 0).count();
    let mut s = String::with_capacity(zeros + digits.len());
    s.extend(std::iter::repeat_n('1', zeros));
    s.extend(
        digits
            .iter()
            .rev()
            .map(|&d| char::from(ALPHABET[usize::from(d)])),
    );
    s
}

/// **A fill that passed a bar the router acts on**, as the check keeps it:
/// said by [`crate::venues::Violation`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Violated {
    pub seq: u64,
    pub place: usize,
    pub pool: Address,
    pub slot: u64,
    pub signature: Sig,
    pub axis: Axis,
    pub quoted: u64,
    pub real: u64,
    pub bps: i64,
}

/// **The slots the feed said confirmed or dead**, the last
/// [`MARKS_SLOTS`] of them: what says a fill's slot, and its state
/// before's, are of the chain the cluster kept.
#[derive(Debug, Default)]
pub(crate) struct Marks {
    confirmed: std::collections::BTreeSet<u64>,
    dead: std::collections::BTreeSet<u64>,
    top: u64,
    /// The highest slot said confirmed or finalized.
    confirmed_top: u64,
    /// The highest slot the feed said processed, and how many slots it
    /// said processed since the last it said confirmed or finalized.
    processed: Option<u64>,
    streamed: u64,
}

/// **How many slots of marks are kept**: past what a state before is kept
/// ([`dad_index::BEFORE_SLOTS`]), with room.
pub const MARKS_SLOTS: u64 = 4_096;

/// **The most slots past a fill the check waits for its confirmation**,
/// by the head; past them the fill is not judged (`unconfirmed`).
pub const CONFIRM_SLOTS: u64 = 64;

/// **The slots a feed may stream without saying one confirmed** before
/// readiness says the check judges nothing (`selfcheck_unconfirmed`).
pub const UNCONFIRMED_SLOTS: u64 = 150;

impl Marks {
    pub fn saw(&mut self, slot: u64, status: dad_source::SlotStatus) {
        use dad_source::SlotStatus as S;
        match status {
            S::Confirmed | S::Finalized => {
                self.confirmed.insert(slot);
                self.confirmed_top = self.confirmed_top.max(slot);
                self.streamed = 0;
            }
            S::Dead => {
                self.dead.insert(slot);
            }
            S::Processed => {
                if self.processed.is_none_or(|top| slot > top) {
                    self.processed = Some(slot);
                    self.streamed += 1;
                }
                return;
            }
        }
        self.top = self.top.max(slot);
        let floor = self.top.saturating_sub(MARKS_SLOTS);
        self.confirmed = self.confirmed.split_off(&floor);
        self.dead = self.dead.split_off(&floor);
    }

    /// **Whether `slot` is settled**: confirmed or dead, or off the
    /// chain the cluster kept, a higher slot confirmed and not it (the
    /// cluster confirms along its chain in order): a slot of a fork it
    /// left holds no job behind it.
    pub fn settled(&self, slot: u64) -> bool {
        self.confirmed.contains(&slot) || self.dead.contains(&slot) || self.confirmed_top > slot
    }

    /// **The slots the feed streamed since the last it said confirmed**,
    /// where they are [`UNCONFIRMED_SLOTS`] or more: a feed that says no
    /// confirmation, on which the check judges nothing. Counted as they
    /// come, each slot once, not as a distance between slots: a feed back
    /// from an outage starts far past its last confirmation, having
    /// streamed one slot.
    pub fn unconfirmed(&self) -> Option<u64> {
        (self.streamed >= UNCONFIRMED_SLOTS).then_some(self.streamed)
    }

    /// **Whether a fill at `slot` on a state published at `published` is
    /// of the kept chain**: both slots confirmed and neither dead. A state
    /// published before the marks kept is older than any fork the cluster
    /// still decides.
    pub fn kept(&self, slot: u64, published: u64) -> bool {
        let floor = self.top.saturating_sub(MARKS_SLOTS);
        let of = |s: u64| s < floor || (self.confirmed.contains(&s) && !self.dead.contains(&s));
        self.confirmed.contains(&slot) && !self.dead.contains(&slot) && of(published)
    }
}

/// The venues of `words`, a bit each by place.
fn set_of(words: &[AtomicU64; 4]) -> dad_search::route::VenueSet {
    let mut set = dad_search::route::VenueSet::NONE;
    for (word, bits) in words.iter().enumerate() {
        let mut bits = bits.load(Ordering::Relaxed);
        while bits != 0 {
            let at = bits.trailing_zeros();
            bits &= bits - 1;
            set = set.with(dad_search::market::VenueIx((word * 64) as u16 + at as u16));
        }
    }
    set
}

/// What one pool of a job came to.
pub(crate) struct Looked {
    pub place: usize,
    /// The pool looked at, the fill's slot and its transaction: what a
    /// violation says ([`Violated`]).
    pub pool: Address,
    pub slot: u64,
    pub signature: Sig,
    /// What a hole in the feed told since may have lost of the state before;
    /// `None` where there is none.
    pub found: Option<Found>,
    /// The accounts of the state before, where the fill was not exact on it.
    pub read: Vec<ReadAt>,
    /// The model's axis: judged, not judged and why, or not a pool whose
    /// state before is kept.
    pub model: Option<Result<Judged, Abstain>>,
    pub source: Option<&'static str>,
    pub measured: Measured,
    /// The one fill read of it, for the build's observers.
    pub fill: Option<Fill>,
    /// The trade itself, where one fill was read of a transaction: what
    /// the proof of a build trades back ([`crate::tasks::trial`]).
    pub trade: Option<Trade>,
}

/// **The slots after a hole's repair in which a venue red for it is still
/// expected to trade**: none judged in them, nothing is to show it right, and
/// it is let back as any red venue nobody trades.
pub(crate) const QUIET: u64 = 150;

/// The most bars passed kept of a venue: past them its red is the module's.
const PASSED_KEPT: usize = 64;

/// **What turned a venue red**, since it was last clear.
#[derive(Debug, Default)]
pub(crate) struct Red {
    passed: Vec<Passed>,
    /// Whether one was passed with no doubt of the state before.
    sure: bool,
    /// The head when it was found red for a hole, or at the last look with a
    /// hole being repaired.
    since: Option<u64>,
}

/// **What says whether a state before is whole** once a hole is told: how
/// many had been when it was read ([`Before::holes`]), and the slot its
/// account written longest ago is of ([`Before::oldest`]). The trade's own
/// slot does not: a state written past a hole lacks none of it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Found {
    holes: u64,
    oldest: u64,
}

impl Found {
    fn of(before: &Before) -> Found {
        Found {
            holes: before.holes(),
            oldest: before.oldest(),
        }
    }

    /// Whether a hole told since may have lost a write of it before a trade
    /// of `slot`; `None` where that is not known any more.
    fn lost(self, store: &Store, slot: u64) -> Option<bool> {
        store.lost_since(self.holes, self.oldest, slot)
    }
}

/// **An account of a state before**, as it was judged on: the slot it was
/// written at, and what it held ([`dad_index::fingerprint`]).
#[derive(Debug, Clone)]
pub(crate) struct ReadAt {
    key: Address,
    slot: u64,
    held: u64,
    /// Whether a hole told since may have lost a write of it.
    doubted: bool,
}

/// A bar passed at a fill of `slot`, with `holes` told when its state before
/// was read, and that state's accounts.
#[derive(Debug)]
struct Passed {
    slot: u64,
    holes: u64,
    read: Vec<ReadAt>,
    /// Whether a hole lost a write of one, or it is not known that none did.
    lost: bool,
}

impl Passed {
    /// **What the holes told since lost of the state.** Of an account written
    /// before the end of one, that is not known until the hole is repaired:
    /// it is then held as the chain has it, and where it is as it was judged
    /// on, the hole lost nothing of it. One that differs may have moved in
    /// the hole or since.
    fn look(&mut self, store: &Store, told: u64, repairing: bool) {
        for account in &mut self.read {
            let lost = store.lost_since(self.holes, account.slot, self.slot);
            account.doubted |= lost == Some(true);
            if account.doubted && !repairing {
                account.doubted = false;
                self.lost |= held_now(store, &account.key) != Some(account.held);
            }
        }
        self.holes = told;
    }

    /// Whether it may be a hole's, as far as is known.
    fn of_a_hole(&self) -> bool {
        self.lost || self.read.iter().any(|account| account.doubted)
    }
}

/// What the store holds at `key` now, as [`ReadAt::held`] says it.
fn held_now(store: &Store, key: &Address) -> Option<u64> {
    match store.get(key) {
        Got::Present(account, ..) => Some(dad_index::fingerprint(&Held::Present(account))),
        Got::Absent(_) => Some(dad_index::fingerprint(&Held::Absent)),
        Got::NotHeld => None,
    }
}

/// The accounts `before` reads, where `judged` on it was not exact: kept with
/// a bar passed.
fn read_of(before: &Before, judged: &Result<Judged, Abstain>) -> Vec<ReadAt> {
    if !judged.as_ref().is_ok_and(|j| !j.exact()) {
        return Vec::new();
    }
    let read = |(key, slot): (Address, u64)| ReadAt {
        key,
        slot,
        held: dad_index::fingerprint(&before.get(&key)),
        doubted: false,
    };
    before.written().map(read).collect()
}

impl Accuracy {
    /// The venues held out of routes for their fills.
    pub fn held_out(&self) -> dad_search::route::VenueSet {
        set_of(&self.held_out)
    }

    /// Those of them held out for a hole in the feed alone.
    pub fn held_for_a_hole(&self) -> dad_search::route::VenueSet {
        set_of(&self.for_a_hole)
    }

    /// The sets held out, as the verdicts now say.
    pub fn hold(&self, verdicts: &Verdicts) {
        let bits = |places: &mut dyn Iterator<Item = usize>| {
            let mut bits = [0u64; 4];
            for place in places.filter(|place| self.stop_on_red && *place < 256) {
                bits[place / 64] |= 1 << (place % 64);
            }
            bits
        };
        let red = verdicts.red();
        let red = bits(&mut red.iter().map(|(place, _)| *place));
        let of_a_hole = bits(&mut verdicts.of_a_hole());
        for (word, (red, of_a_hole)) in red.iter().zip(of_a_hole).enumerate() {
            self.held_out[word].store(*red, Ordering::Relaxed);
            self.for_a_hole[word].store(of_a_hole, Ordering::Relaxed);
        }
    }

    /// **The feed's holes, looked at again**: which red venues are red for
    /// one alone, and which of those nobody has traded since.
    pub fn holes(&self, ctx: &Ctx) {
        if !lock(&self.reds).is_empty() {
            let mut verdicts = lock(&self.verdicts);
            self.doubt(ctx, &mut verdicts);
            self.hold(&verdicts);
        }
    }

    /// **Tells the verdicts which reds are a hole's**: every bar passed was
    /// at a fill a hole told since may have lost a write before. The hole is
    /// told once the feed resumes: a fill looked at after it is not judged on
    /// such a state ([`whole`]). Its repair says whether it lost one
    /// ([`Passed::look`]): where it lost none, the red is the module's. [`QUIET`] slots after the repair with none
    /// judged, the red is as any.
    fn doubt(&self, ctx: &Ctx, verdicts: &mut Verdicts) {
        let (store, told) = (&*ctx.store, ctx.store.holes_told());
        let (head, repairing) = (store.head(), store.coverage().repairing());
        lock(&self.reds).retain(|&place, red| {
            for p in red.passed.iter_mut().filter(|p| !p.lost) {
                p.look(store, told, repairing);
            }
            if matches!(verdicts.verdict(place), Verdict::Green | Verdict::NoData) {
                return false;
            }
            let of_a_hole = !red.sure && red.passed.iter().all(Passed::of_a_hole);
            verdicts.doubted(place, of_a_hole);
            if !of_a_hole || matches!(verdicts.verdict(place), Verdict::Probation(_)) {
                red.since = None;
                return true;
            }
            let since = red.since.get_or_insert(head);
            if repairing {
                *since = head;
            }
            let quiet = head.saturating_sub(*since) > QUIET;
            if quiet {
                verdicts.doubted(place, false);
            }
            !quiet
        });
    }

    /// A bar passed by `looked` is noted: sure, where it is not one of the
    /// model on a state before.
    fn passed(&self, looked: &Looked, breaches: &[Breach]) {
        for b in breaches.iter().filter(|b| b.axis != Axis::Drift) {
            let mut reds = lock(&self.reds);
            let red = reds.entry(looked.place).or_default();
            match looked.found.filter(|_| b.axis == Axis::Model) {
                Some(found) if red.passed.len() < PASSED_KEPT => red.passed.push(Passed {
                    slot: looked.slot,
                    holes: found.holes,
                    read: looked.read.clone(),
                    lost: false,
                }),
                _ => red.sure = true,
            }
        }
    }

    /// **Keeps the bars `looked` passed that the router acts on**: model
    /// and wire, each with what was quoted and what the chain did; a
    /// drift is said and acted on by no one.
    pub fn keep_violations(&self, looked: &Looked, breaches: &[Breach]) {
        for b in breaches {
            let amounts = match b.axis {
                Axis::Model => looked.measured.model,
                Axis::Wire => looked.measured.wire.map(|w| (w.named, w.took)),
                Axis::Drift => None,
            };
            let Some((quoted, real)) = amounts else {
                continue;
            };
            let seq = self.violated.fetch_add(1, Ordering::Relaxed) + 1;
            let mut kept = lock(&self.violations);
            if kept.len() >= VIOLATIONS_KEPT {
                kept.pop_front();
            }
            kept.push_back(Violated {
                seq,
                place: looked.place,
                pool: looked.pool,
                slot: looked.slot,
                signature: looked.signature,
                axis: b.axis,
                quoted,
                real,
                bps: b.measured_bps,
            });
        }
    }

    /// **Tells the verdicts and the counts** what a pool of a job came to:
    /// the word it is counted under, where its model's axis was looked at.
    pub fn told(&self, ctx: &Ctx, looked: &Looked) -> Option<&'static str> {
        let place = looked.place;
        let mut breaches = Vec::new();
        {
            let mut verdicts = lock(&self.verdicts);
            if !looked.measured.is_empty() {
                // Before the fill says anything of a red: whose it is.
                self.doubt(ctx, &mut verdicts);
                breaches = verdicts.observe(place, &looked.measured);
                self.passed(looked, &breaches);
            }
            self.doubt(ctx, &mut verdicts);
            self.hold(&verdicts);
        }
        self.breaches
            .fetch_add(breaches.len() as u64, Ordering::Relaxed);
        self.keep_violations(looked, &breaches);
        if ctx.tasks.trial.on() {
            let price = match (&looked.model, looked.measured.model) {
                (Some(Ok(_)), Some((quoted, real))) => Price::Read(Read {
                    quoted,
                    real,
                    passed: breaches.iter().any(|b| b.axis == Axis::Model),
                    slot: looked.slot,
                    signature: looked.signature,
                }),
                (Some(Err(Abstain::Panicked)), _) => {
                    Price::Wrong(format!("the module panicked on {}", looked.pool))
                }
                (Some(Err(why)), _) if why.hides_the_price() => Price::Unread,
                _ => Price::Unjudged,
            };
            let (slot, pool, trade) = (looked.slot, looked.pool, looked.trade);
            (ctx.tasks.trial).told(ctx, place, slot, pool, trade, price);
        }
        let bars = lock(&self.verdicts).bars(place);
        let outcome = match &looked.model {
            None => None,
            Some(Err(why)) => Some(why.label()),
            Some(Ok(j)) if j.exact() => Some("exact"),
            Some(Ok(j)) => {
                let (quoted, truth) = j.compared();
                if j.units() > FLOOR_UNITS {
                    if let (Some(h), Some(bps)) = (self.histograms.get(place), j.bps()) {
                        h.observe(bps.unsigned_abs());
                    }
                }
                let past = bars.is_some_and(|b| model_breach(&b, quoted, truth).is_some());
                Some(if past { "breach" } else { "within" })
            }
        };
        let mut tally = lock(&self.tally);
        if let Some(t) = tally.get_mut(place) {
            if let Some(outcome) = outcome {
                *t.outcomes.entry(outcome).or_default() += 1;
            }
            if let (Some(source), Some(Ok(_))) = (looked.source, &looked.model) {
                *t.sources.entry(source).or_default() += 1;
            }
            for b in breaches.iter().filter(|b| b.axis != Axis::Model) {
                *t.outcomes.entry(b.axis.label()).or_default() += 1;
            }
        }
        drop(tally);
        // A fill not judged for what the chain did (another writer of the
        // pool in the slot, no fill, a swap the module does not price by
        // design) says nothing of whether the check can judge: kept out of
        // the venue's window, as no fill.
        let structural = matches!(&looked.model,
            Some(Err(why)) if dad_selfcheck::alarm::STRUCTURAL.contains(&why.label()));
        if looked.model.is_some() && !structural {
            let judged = matches!(looked.model, Some(Ok(_)));
            ctx.tasks.selfcheck.filled(place, judged);
        }
        outcome
    }
}

/// **The swaps of `tx`**, every venue's, top level and inner: what says
/// whether a transaction's balances are one swap's. Each instruction of a
/// venue's program is asked of its module in a guard; one its module panics
/// on counts as a swap, so that no balances are taken for another's.
pub(crate) fn swaps(tx: &TxSeen, acc: &Accuracy, registry: &Registry) -> usize {
    tx.instructions
        .iter()
        .filter(|ix| {
            tx.keys
                .get(usize::from(ix.program))
                .and_then(|p| acc.programs.iter().position(|q| q == p))
                .and_then(|place| registry.venues().get(place))
                .is_some_and(|venue| {
                    guarded(&Cell::new(false), || venue.is_swap(&ix.data)).unwrap_or(true)
                })
        })
        .count()
}

/// **The pools of `tx` whose states before the index keeps**: each
/// account a swap of a venue names writable that the store holds as that
/// venue's pool, with the venue's place. A swap that writes no pool, its
/// program keeping what moves in another account, is on the pool it names
/// read-only; one it names so beside the pool it writes is not traded.
pub(crate) fn kept_pools(
    tx: &TxSeen,
    registry: &Registry,
    place_of: impl Fn(&Address) -> Option<usize>,
    index: &Index,
    store: &Store,
) -> Vec<(usize, Address)> {
    let mut out: Vec<(usize, Address)> = Vec::new();
    if !tx.ok {
        return out;
    }
    let venues = registry.venues();
    for ix in &tx.instructions {
        let Some(place) = tx.keys.get(usize::from(ix.program)).and_then(&place_of) else {
            continue;
        };
        let venue = venues[place];
        if !venue.is_swap(&ix.data) {
            continue;
        }
        let is_pool = |key: &Address| match store.get(key) {
            Got::Present(account, ..) => {
                venue.info().role(&account.owner, &account.data) == Some(Role::Pool)
            }
            _ => false,
        };
        // Each account once, however often the swap names it.
        let mut seen = [false; 256];
        let named: Vec<(&Address, bool)> = (ix.accounts.iter())
            .filter(|&&at| !std::mem::replace(&mut seen[usize::from(at)], true))
            .filter_map(|&at| {
                let at = usize::from(at);
                Some((tx.keys.get(at)?, tx.writable.get(at).copied()?))
            })
            .collect();
        let kept = |writes: bool| {
            (named.iter().filter(move |(_, w)| *w == writes))
                .map(|(key, _)| *key)
                .filter(|key| index.keeps_before(key) && is_pool(key))
        };
        let mut found: Vec<&Address> = kept(true).collect();
        if found.is_empty() {
            found.extend(kept(false));
            // One the sample leaves out is the one traded all the same.
            if !found.is_empty() && named.iter().any(|(key, writes)| *writes && is_pool(key)) {
                found.clear();
            }
        }
        for key in found {
            if !out.iter().any(|(_, k)| k == key) {
                out.push((place, *key));
            }
        }
    }
    out
}

/// **What the pool at `pool` pays now** for `amount` of `input` exact,
/// on its state published, found among the pools of its pair.
fn pays_now(
    ctx: &Ctx,
    panicked: &Cell<bool>,
    pool: &Address,
    input: &Address,
    output: &Address,
    amount: u64,
) -> Option<u64> {
    let index = &*ctx.index;
    let (a, b, clock) = (index.mint(input)?, index.mint(output)?, index.clock()?);
    let mut edges = Edges::new();
    index.pair(a, b, &mut edges);
    edges.iter().find_map(|e| {
        let pin = index.pool(e.pool)?;
        let held = pin.held();
        (held.key == *pool).then(|| {
            guarded(panicked, || {
                held.pool.quote(&Query {
                    accounts: held.accounts,
                    clock: &clock,
                    input: *input,
                    amount,
                    mode: Mode::ExactIn,
                    walk: Walk::WIDEST,
                })
            })?
            .ok()
            .map(|q| q.amount)
        })?
    })
}

/// **The state the transaction `tx` found on `pool`**: of the pair its swap
/// traded, where the pool has several ([`accuracy::mints_traded`]), and its
/// own balances before the proof of the pair's vaults, as the module at
/// `place` names them, where other writers of the slot leave no other
/// ([`Index::before_shown`]). A module that panics naming them names none,
/// and is counted.
fn before_shown(
    ctx: &Ctx,
    acc: &Accuracy,
    panicked: &Cell<bool>,
    place: usize,
    pool: &Address,
    tx: &TxSeen,
    signature: [u8; 8],
) -> Result<Before, Abstain> {
    let venue = ctx.registry.venues().get(place).copied();
    let vaults = |account: &dad_venue::Account, pair: u16| {
        let named = || venue?.names_pair(Role::Pool, &account.data, pair);
        let named = guarded(panicked, named)??;
        Some([named.vaults[0]?, named.vaults[1]?])
    };
    let several = match ctx.store.get(pool) {
        Got::Present(account, ..) => {
            guarded(panicked, || venue.map_or(1, |v| v.pairs(&account.data))).unwrap_or(1) > 1
        }
        _ => false,
    };
    let traded = match acc.programs.get(place).filter(|_| several) {
        Some(program) => {
            let calls = acc.calls.get(place).copied().unwrap_or_default();
            let mut scratch = lock(&acc.scratch);
            guarded(panicked, || {
                accuracy::mints_traded(&acc.decoders, &mut scratch, tx, pool, program, &calls)
            })
            .unwrap_or_default()
        }
        None => Vec::new(),
    };
    ctx.index
        .before_shown(pool, tx.slot, signature, &tx.balances, &traded, &vaults)
        .map_err(|why| Abstain::Before(why.label()))
}

/// **The state before, where the feed followed all it reads** when the
/// trade came (`following`; `None`: a feed that brings every pool). Under
/// the light profile a transaction tells the balances of the vaults of
/// any pool it names, and publishes the pool so; what the pool's own
/// account says, and the trades of transactions the feed was not asked
/// for, never came. No quote is served on such a state once old
/// ([`crate::profile`]), and no fill is judged on it.
fn followed(before: Before, following: Option<&Following>) -> Result<Before, Abstain> {
    match following {
        Some(following) if !following.all(before.reads()) => Err(Abstain::Unfollowed),
        _ => Ok(before),
    }
}

/// **The state before, where no hole told since the trade came may have lost
/// a write of it**: at the trade's boundary the feed had not said it.
fn whole(ctx: &Ctx, before: Before, slot: u64) -> Result<Before, Abstain> {
    match Found::of(&before).lost(&ctx.store, slot) {
        Some(false) => Ok(before),
        _ => Err(Abstain::Before(NoBefore::OtherWriter.label())),
    }
}

/// **The model's axis on `fill`** at `slot`: the module's quote on the
/// state the transaction found, where both are of the chain the cluster
/// kept ([`Marks::kept`]). A module that panics on the state is counted
/// (`panicked`) and its fill not judged: the router does not stop for a
/// module, and the venue's verdict is not moved by what no number says.
/// `called`: the call that ran the fill's swap, where the pool's program
/// prices its caller ([`dad_selfcheck::judge_called`]).
fn model(
    acc: &Accuracy,
    slot: u64,
    before: &Before,
    fill: &Fill,
    called: Option<&dad_venue::Called<'_>>,
) -> Result<Judged, Abstain> {
    judged_on(acc, slot, before.pool(), before, fill, called)
}

/// **The call `tx` made of the program of `place`'s venue on `pool`**,
/// for a pool whose program prices its caller
/// ([`dad_venue::Pool::prices_caller`]): its instructions sysvar (the
/// top-level instruction that ran it the one running), its data, its
/// accounts, how deep it ran and what called it
/// ([`dad_selfcheck::call_seen`]). `None` where the source did not say
/// the signers, or no call of the program names the pool, or more than
/// one does.
fn called_on(ctx: &Ctx, place: usize, tx: &TxSeen, pool: &Address) -> Option<CallSeen> {
    let program = ctx.registry.venues().get(place)?.info().program;
    dad_selfcheck::call_seen(tx, &program, pool)
}

/// [`model`], `pool` the state before's pool.
pub(crate) fn judged_on(
    acc: &Accuracy,
    slot: u64,
    pool: &dyn dad_venue::Pool,
    before: &Before,
    fill: &Fill,
    called: Option<&dad_venue::Called<'_>>,
) -> Result<Judged, Abstain> {
    if let Some(why) = fill.unquoted {
        return Err(why);
    }
    if !lock(&acc.slots).kept(slot, before.published()) {
        return Err(Abstain::Unconfirmed);
    }
    let clock = before.clock().ok_or(Abstain::NoClock)?;
    let judged = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        accuracy::judge_called(pool, before, &clock, fill, called)
    }))
    .map_err(|_| Abstain::Panicked)??;
    if before.read_outside() {
        return Err(Abstain::Outside);
    }
    Ok(judged)
}

/// **Each pool of a transaction's job**, looked at: see the
/// [module](self). Of one that came `late` no state before is known: the
/// look waits for the head to pass a slot so that the slot's other
/// transactions are told by then, and those of a late one may not be.
pub(crate) fn look_tx(
    ctx: &Ctx,
    acc: &Accuracy,
    tx: &TxSeen,
    pools: &[(usize, Address)],
    authored: Option<&Authored>,
    following: Option<&Following>,
    late: bool,
) -> Vec<Looked> {
    let mut signature = [0u8; 8];
    signature.copy_from_slice(&tx.signature[..8]);
    let swaps = swaps(tx, acc, &ctx.registry);
    let mut todo: Vec<(usize, Address, bool)> = pools.iter().map(|(v, p)| (*v, *p, true)).collect();
    for leg in authored.iter().flat_map(|a| &a.legs) {
        if !todo.iter().any(|(_, p, _)| *p == leg.pool) {
            todo.push((leg.venue, leg.pool, false));
        }
    }
    let mut out = Vec::new();
    for (place, pool, kept) in todo {
        let panicked = Cell::new(false);
        let leg = authored.and_then(|a| a.legs.iter().find(|l| l.pool == pool));
        // The state before first: without it no fill is judged, and its
        // pair is what the balances are read on.
        let before = kept.then(|| {
            if late {
                return Err(Abstain::Late);
            }
            before_shown(ctx, acc, &panicked, place, &pool, tx, signature)
                .and_then(|before| followed(before, following))
                .and_then(|before| whole(ctx, before, tx.slot))
        });
        let found = (before.as_ref()).and_then(|b| Some(Found::of(b.as_ref().ok()?)));
        let pair = match &before {
            Some(Ok(b)) => guarded(&panicked, || {
                let pair = b.pool().pair();
                [pair.base, pair.quote].map(|side| (side.mint, side.native))
            }),
            _ => leg.map(|l| [(l.input, false), (l.output, false)]),
        };
        let vaults = vaults_of(
            ctx,
            &panicked,
            place,
            &pool,
            before.as_ref().and_then(|b| b.as_ref().ok()),
            pair.map(|pair| pair.map(|(mint, _)| mint)),
        );
        // No fill, and why: none read, or the balances not the swap's alone.
        let (mut fills, none) =
            match fills_of(acc, &panicked, place, tx, &pool, swaps, pair, &vaults) {
                Ok(fills) => (fills, Abstain::NoFill),
                Err(why) => (Vec::new(), why),
            };
        // An account the pool reads, moved by the transaction before its
        // swap. A mint, whose supply most pools do not price on, is not
        // looked at, and the token accounts were.
        if let (Some(Ok(b)), Some(program)) = (&before, acc.programs.get(place)) {
            let owner_of = |key: &Address| {
                (b.owner_of(key)).filter(|o| ![TOKEN_PROGRAM, TOKEN_2022_PROGRAM].contains(o))
            };
            if accuracy::moved_before(tx, program, &pool, &owner_of) {
                for f in fills.iter_mut().filter(|f| f.unquoted.is_none()) {
                    f.unquoted = Some(Abstain::OtherCall);
                }
            }
        }
        // A build of ours: where its instruction states no side, each leg
        // of an exact-in route took what it was given, exact-in. A leg of
        // an exact-out route may be built either way (most are exact-in,
        // fed what the leg before paid, or the most the wallet allows): no
        // side is said of it.
        if leg.is_some_and(|l| l.exact_in) {
            for f in fills.iter_mut().filter(|f| f.side.is_none()) {
                f.side = Some(Mode::ExactIn);
            }
        }
        if matches!(before, Some(Err(Abstain::Before(why))) if why == NoBefore::NotKept.label()) {
            open_derived(ctx, &panicked, place, &pool, tx);
        }
        let shows = Cell::new(false);
        let read = Cell::new(Vec::new());
        let model = before.map(|before| {
            let before = before?;
            match fills.as_slice() {
                [] => Err(none),
                [fill] => {
                    let called = guarded(&panicked, || before.pool().prices_caller())
                        .unwrap_or(false)
                        .then(|| called_on(ctx, place, tx, &pool))
                        .flatten();
                    let called = called.as_ref().map(CallSeen::called);
                    let judged = model(acc, tx.slot, &before, fill, called.as_ref());
                    read.set(read_of(&before, &judged));
                    if let (true, Some(clock)) = (ctx.tasks.trial.on(), before.clock()) {
                        let shown = guarded(&panicked, || {
                            let pool = before.pool();
                            accuracy::shows_price(pool, &before, &clock, fill, called.as_ref())
                        });
                        shows.set(shown.unwrap_or(false));
                    }
                    judged
                }
                _ => Err(Abstain::Twice),
            }
        });
        let (wire, drift) = match (leg, fills.as_slice()) {
            (Some(leg), [fill]) => joined(ctx, &panicked, leg, fill),
            (Some(leg), _) => (None, drift_of(ctx, &panicked, leg)),
            (None, _) => (None, None),
        };
        if panicked.get() {
            out.push(Looked {
                place,
                pool,
                slot: tx.slot,
                signature: Sig::Tx(tx.signature),
                found,
                read: Vec::new(),
                model: Some(Err(Abstain::Panicked)),
                source: None,
                measured: Measured::default(),
                fill: None,
                trade: None,
            });
            continue;
        }
        let measured = Measured {
            model: model.as_ref().and_then(|m| m.ok()).map(|j| j.compared()),
            drift,
            wire,
        };
        out.push(Looked {
            place,
            pool,
            slot: tx.slot,
            signature: Sig::Tx(tx.signature),
            found,
            read: read.take(),
            model,
            source: fills.first().map(|f| f.source.label()),
            measured,
            fill: match fills.as_slice() {
                [fill] => Some(*fill),
                _ => None,
            },
            trade: match (fills.as_slice(), pair, tx.keys.first()) {
                ([fill], Some([(base, _), _]), Some(wallet)) => Some(Trade {
                    wallet: *wallet,
                    pool,
                    input: fill.input,
                    amount_in: fill.amount_in,
                    output: fill.output,
                    amount_out: fill.amount_out,
                    buy: fill.output == base,
                    shows: shows.get(),
                }),
                _ => None,
            },
        });
    }
    out
}

/// What a joined build's leg adds: the input it named, where its
/// instruction named one, and its drift.
fn joined(
    ctx: &Ctx,
    panicked: &Cell<bool>,
    leg: &LegRecord,
    fill: &Fill,
) -> (Option<Wire>, Option<(u64, u64)>) {
    let wire = leg.names_input().then_some(Wire {
        named: leg.amount_in,
        took: fill.amount_in,
        takes_at_most: leg.takes_at_most,
    });
    (wire, drift_of(ctx, panicked, leg))
}

/// What a build's leg quoted then, and the same amount quoted now.
fn drift_of(ctx: &Ctx, panicked: &Cell<bool>, leg: &LegRecord) -> Option<(u64, u64)> {
    let now = pays_now(
        ctx,
        panicked,
        &leg.pool,
        &leg.input,
        &leg.output,
        leg.amount_in,
    )?;
    Some((leg.amount_out, now))
}

/// The fills of `pool` in `tx`: the module's decoder's, else the payer's
/// balances of the pool's `pair` (each mint, and whether it is native SOL)
/// where the transaction's one swap is the trade, else the transfers its
/// swap's call made; where none is read, why.
#[expect(
    clippy::too_many_arguments,
    reason = "one pool of one transaction, and what was read of it"
)]
fn fills_of(
    acc: &Accuracy,
    panicked: &Cell<bool>,
    place: usize,
    tx: &TxSeen,
    pool: &Address,
    swaps: usize,
    pair: Option<[(Address, bool); 2]>,
    vaults: &[Address],
) -> Result<Vec<Fill>, Abstain> {
    let calls = acc.calls.get(place).copied().unwrap_or_default();
    if acc.decoded.get(place).copied().unwrap_or(false) {
        let mut scratch = lock(&acc.scratch);
        return Ok(guarded(panicked, || {
            accuracy::decoded(&acc.decoders, &mut scratch, tx, pool, vaults, &calls)
        })
        .unwrap_or_default());
    }
    let Some(program) = acc.programs.get(place) else {
        return Err(Abstain::NoFill);
    };
    let Some(pair) = pair else {
        return Err(Abstain::NoFill);
    };
    let mints = pair.map(|(mint, _)| mint);
    let mut fill = match accuracy::from_balances(tx, pool, program, mints, vaults, swaps) {
        Ok(fill) => fill,
        // Not the payer's one swap: what the swap's own call moved.
        Err(why) => {
            let mut scratch = lock(&acc.scratch);
            let fills = guarded(panicked, || {
                accuracy::from_transfers(
                    &acc.decoders,
                    &mut scratch,
                    tx,
                    pool,
                    program,
                    pair,
                    vaults,
                    &calls,
                )
            })
            .unwrap_or_default();
            return match fills.is_empty() {
                true => Err(why),
                false => Ok(fills),
            };
        }
    };
    // The one swap's call, the venue's own naming the pool: the side it
    // pins, and whether it is quoted.
    if let Some(ix) = tx.instructions.iter().find(|ix| {
        tx.keys.get(usize::from(ix.program)) == Some(program)
            && ix
                .accounts
                .iter()
                .any(|a| tx.keys.get(usize::from(*a)) == Some(pool))
            && calls.names(&ix.data)
    }) {
        (fill.side, fill.unquoted) = accuracy::stated(tx, ix.outer, ix.inner, program, &calls);
        fill.may_stop = accuracy::may_stop(tx, ix.outer, ix.inner, program, &calls, &fill);
        if fill.unquoted.is_none()
            && accuracy::short(tx, ix.outer, ix.inner, program, &calls, &fill)
        {
            fill.unquoted = Some(Abstain::Short);
        }
    }
    Ok(vec![fill])
}

/// **A pool kept that the index did not publish at the trade's
/// boundary, which a coin of the trade derives** (a launch curve no
/// request opened: the index opens such a pool only once its coin is
/// named): the coin looked at, as a request would, and what the look
/// found handed to the writer; what it asks to be read (the coin's mint,
/// which nothing held) read from the node in one call on the background
/// lane and handed over too, so that a look at its next trade opens it
/// and the trades after are judged.
fn open_derived(ctx: &Ctx, panicked: &Cell<bool>, place: usize, pool: &Address, tx: &TxSeen) {
    let Some(venue) = ctx.registry.venues().get(place) else {
        return;
    };
    let mut coins: Vec<Address> = Vec::new();
    for b in &tx.balances {
        let derives = || venue.derive(&b.mint).iter().any(|c| c.pool == *pool);
        if !coins.contains(&b.mint) && guarded(panicked, derives) == Some(true) {
            coins.push(b.mint);
        }
    }
    if panicked.get() {
        return;
    }
    if coins.is_empty() {
        return;
    }
    // The look derives the coin at every venue, opens each pool the store
    // holds and asks its pair: the modules' code, on this thread. What it
    // asks was wanted from the head it saw, no earlier.
    let head = ctx.store.head();
    let mut look = dad_index::Look::new();
    let Some(work) = guarded(panicked, || {
        ctx.index.look(&coins, &mut look);
        look.work(&ctx.index)
    }) else {
        return;
    };
    let fetch = look.fetch().to_vec();
    if let Some(work) = work {
        ctx.poster.post(dad_ingest::Ask::Opened(work));
        ctx.tasks.selfcheck.opened.fetch_add(1, Ordering::Relaxed);
    }
    if !fetch.is_empty() {
        if let Some(mut reads) = super::read(ctx, &fetch) {
            // Not on chain below that head: a node behind the feed, no
            // absence (the pool traded, so it is on chain), not handed.
            reads.retain(|r| r.account.is_some() || r.slot >= head);
            if !reads.is_empty() {
                ctx.poster.post(dad_ingest::Ask::Read(reads));
            }
        }
    }
}

/// **The vaults the pool's own account names** for its pair of `mints` (its
/// first, where none is said), as the state before held it, else as the
/// store holds it now: the pool's side of its balances.
fn vaults_of(
    ctx: &Ctx,
    panicked: &Cell<bool>,
    place: usize,
    pool: &Address,
    before: Option<&Before>,
    mints: Option<[Address; 2]>,
) -> Vec<Address> {
    let Some(venue) = ctx.registry.venues().get(place) else {
        return Vec::new();
    };
    let held = match before {
        Some(b) => dad_venue::Accounts::get(b, pool),
        None => dad_venue::Accounts::get(&*ctx.store, pool),
    };
    let dad_venue::Held::Present(account) = held else {
        return Vec::new();
    };
    guarded(panicked, || {
        let of = |named: &dad_venue::Named| {
            mints.is_none_or(|mints| mints.iter().all(|mint| named.mints.contains(mint)))
        };
        (0..venue.pairs(&account.data))
            .filter_map(|pair| venue.names_pair(Role::Pool, &account.data, pair))
            .find(of)
            .map(|n| n.vaults.iter().flatten().copied().collect())
            .unwrap_or_default()
    })
    .unwrap_or_default()
}

/// **A trade a provider decoded**, looked at as a transaction's pool is.
pub(crate) fn look_provided(
    ctx: &Ctx,
    place: usize,
    p: &Provided,
    following: Option<&Following>,
) -> Option<Looked> {
    if !ctx.index.keeps_before(&p.fill.pool) {
        return None;
    }
    let acc = &ctx.tasks.selfcheck.accuracy;
    let traded = [p.fill.input, p.fill.output];
    let before =
        ctx.index
            .before_shown(&p.fill.pool, p.slot, p.signature, &[], &traded, &|_, _| {
                None
            });
    let before = before
        .map_err(|why| Abstain::Before(why.label()))
        .and_then(|before| followed(before, following))
        .and_then(|before| whole(ctx, before, p.slot));
    let found = before.as_ref().ok().map(Found::of);
    let mut read = Vec::new();
    let model = before.and_then(|before| {
        if p.legs_on_pool > 1 {
            Err(Abstain::Twice)
        } else {
            let judged = model(acc, p.slot, &before, &p.fill, None);
            read = read_of(&before, &judged);
            judged
        }
    });
    Some(Looked {
        place,
        pool: p.fill.pool,
        slot: p.slot,
        signature: Sig::Prefix(p.signature),
        found,
        read,
        measured: Measured {
            model: model.ok().map(|j| j.compared()),
            ..Measured::default()
        },
        model: Some(model),
        source: Some(p.fill.source.label()),
        fill: Some(p.fill),
        trade: None,
    })
}

#[cfg(test)]
mod tests;
