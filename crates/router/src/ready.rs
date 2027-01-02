//! **Whether the router is ready**, as stable codes.
//!
//! Readiness is a gate: while anything is red every quote and build is
//! answered 503; a reader of `/ready` reads 200 for green and 503 for red
//! ([`dad_api::ReadyView::status`]), and the body lists each red with its
//! code beside its sentence, then each warning. One task keeps the verdict
//! in a cell, every [`EVERY`] and at once when something it reads changes;
//! [`Router::ready`] loads it with no lock. The verdict a start returns
//! with is already the first: a router never says green before it looked.
//! A verdict older than [`LATE`] verdicts' time stands, with a warning: a
//! busy machine keeps its task waiting a moment. One older than [`STALE`]
//! verdicts' time is not believed: the task is not running, and readiness
//! reads red. A task that panicked reads red at once, whatever the
//! verdict's age.
//!
//! The reds this file reads, in this order:
//!
//! | Code | Red while |
//! |---|---|
//! | `store_cold` | no account the feed pushed was applied since the start (a read from the node, or a snapshot's record, does not count) |
//! | `store_unread` | what the store held at the start (a snapshot's records) is not read again yet: the repair of the first hole is not done; or, later on and for [`BLOCKED`], holes kept nearly every pool behind the gate, with no read that lifts it, or a repair that reads everything again kept most of them there, or one a quote between the first two hubs looks at |
//! | `memory_cap_too_small` | the store forgets what was written or used less than [`CUTOFF_LEAST`] slots ago ([`dad_store::Store::cutoff`]) |
//! | `cannot_admit:<part>` | a part of the ledger counted a refusal (a module's tap included) |
//! | `internal` | a task of the router, or work it gave a blocking thread, panicked; or the verdict is stale |
//!
//! then each task's own, in the order of the tasks. Warnings read here:
//! `memory_unlimited` (no limit is set), `memory_accounted_only` (no figure
//! of the kernel was fed, and the limit is held on what is counted alone),
//! `bound_near:<part>` (at least 90 % of a finite bound that is a limit:
//! the state tier's, or a fixed part's that holds work, not one full by
//! design), `unclaimed:<venue>` (writes dropped under its program),
//! `outgrown:<venue>` (an account a pool reads changed length:
//! [`dad_index::Index::outgrown`]), and `verdict_late` (the verdict is past
//! [`LATE`]).
//!
//! **The kernel's figure** of what the process holds is read every
//! [`RESIDENT_EVERY`] from its words (`/proc/self/status`, on blocking work)
//! and fed to the ledger, which from 90 % of the limit on lowers the state
//! tier's bound to what the figure leaves room for; where the kernel says
//! nothing, the warning stays.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use dad_api::shapes::Memory;
use dad_api::{Code, ReadyView, Said, Warning};
use dad_budget::{Tier, ROOM_PERCENT};
use dad_cells::Cell;
use dad_metrics::Report;
use dad_search::guard::Limits;
use dad_search::market::{Edges, Market, VenueIx};
use dad_search::route::{Ask, VenueSet};
use dad_source::AccountWrite;
use dad_store::CUTOFF_LEAST;
use dad_venue::{Address, Mode};

use crate::ctx::Ctx;
use crate::quote::{from_memory_gated, Asked, Facts};
use crate::tasks::verify::held_out;
use crate::threads::{Either, Signal};
use crate::Router;

/// How often the verdict is kept when nothing wakes it sooner.
pub const EVERY: Duration = Duration::from_millis(250);

/// A verdict older than this many times [`EVERY`] stands, with a warning.
pub const LATE: u32 = 4;

/// A verdict older than this many times [`EVERY`] reads red: 5 s, twice
/// the longest a task that did run was seen to wait on a loaded machine.
pub const STALE: u32 = 20;

/// The most accounts the feed pushed that readiness remembers while none
/// was applied: past them, each pushed forgets the oldest.
pub const WARMING: usize = 4_096;

/// **A gate that refuses nearly every quote for this long is red
/// `store_unread`**.
///
/// Longer than one hole does so on a node that keeps up: a hole ends at
/// the feed's head, and a read lifts the gate once the node is past it. A
/// node as far behind the feed as the router lets the feed be behind the
/// node (`LATE_MOST`, 25 slots) is there
/// within 10 s at 400 ms a slot, and its slot is known within
/// `LATE_ASK`, 2 s. Past those 12 s it is
/// not one hole being repaired; three more are for a busy machine.
///
/// Nor is a repair that reads everything again red sooner: where little is
/// held it is done by then.
pub const BLOCKED: Duration = Duration::from_secs(15);

/// **The router serves while one pool in this many is not behind the
/// gate.** Red refuses every quote, those of the pools served too, so it is
/// said only where there are next to none; or, while everything is read
/// again, where most are not.
pub const SERVED_ONE_IN: u32 = 20;

/// The most pools one verdict looks at for that, spread over all of them.
pub const LOOKED: u32 = 1_024;

/// What the quote between the hubs gives: one wrapped SOL, by default the
/// first of them.
const HUB_AMOUNT: u64 = 1_000_000_000;

/// How often the kernel's figure of what the process holds is read.
pub const RESIDENT_EVERY: Duration = Duration::from_secs(1);

/// Where the kernel says what the process holds.
const STATUS: &str = "/proc/self/status";

/// **Whether the feed wrote the store**: the accounts the feed pushed to
/// the writer's queue until one of them is applied, and whether one was.
/// Any of them warms the store, so that one the writer's loop drops before
/// its follower sees it leaves no red behind.
#[derive(Default)]
pub(crate) struct Warm {
    pushed: Mutex<VecDeque<(Address, u64)>>,
    taken: AtomicBool,
    applied: AtomicBool,
}

impl Warm {
    /// The feed pushes an account, `key` at `slot`: noted before the queue
    /// has it, so that the writer, which may apply it at once, finds it
    /// noted. The [`WARMING`] latest are kept.
    pub fn take(&self, key: Address, slot: u64) {
        let mut pushed = self.pushed.lock().unwrap_or_else(PoisonError::into_inner);
        if pushed.len() == WARMING {
            pushed.pop_front();
        }
        pushed.push_back((key, slot));
        self.taken.store(true, Ordering::Release);
    }

    /// The writer applied `w`: whether it is an account the feed pushed,
    /// the first applied. The writer applies what the feed pushed with the
    /// key and slot the feed gave (or one of the same bytes, read from the
    /// node at that slot).
    pub fn written(&self, w: &AccountWrite) -> bool {
        if self.is_warm() || !self.taken.load(Ordering::Acquire) {
            return false;
        }
        let mut pushed = self.pushed.lock().unwrap_or_else(PoisonError::into_inner);
        if pushed.contains(&(w.key, w.slot)) && !self.applied.swap(true, Ordering::AcqRel) {
            pushed.clear();
            return true;
        }
        false
    }

    pub fn is_warm(&self) -> bool {
        self.applied.load(Ordering::Acquire)
    }
}

/// **The verdict, when it was kept, and what wakes the task that keeps
/// it.**
pub(crate) struct Readiness {
    view: Cell<ReadyView>,
    born: Instant,
    /// When the last verdict was kept, in milliseconds since `born`.
    kept: AtomicU64,
    /// How often the verdict is kept: [`EVERY`], but in a test.
    every: Duration,
    gate: Mutex<Gate>,
    pub signal: Arc<Signal>,
}

impl Readiness {
    pub fn new(every: Duration) -> Readiness {
        Readiness {
            view: Cell::new(None),
            born: Instant::now(),
            kept: AtomicU64::new(0),
            every,
            gate: Mutex::new(Gate::default()),
            signal: Arc::new(Signal::default()),
        }
    }

    fn keep(&self, view: ReadyView) {
        self.view.replace(Some(Arc::new(view)));
        self.kept.store(self.now(), Ordering::Release);
    }

    fn now(&self) -> u64 {
        u64::try_from(self.born.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// How long ago the last verdict was kept.
    fn age(&self) -> Duration {
        let kept = self.kept.load(Ordering::Acquire);
        Duration::from_millis(self.now().saturating_sub(kept))
    }
}

/// **The verdict as a reader takes it**, `age` after it was kept, by a task
/// that keeps one `every` so long: as it is while it is fresh, with a
/// warning past [`LATE`], red past [`STALE`]; and red at once where a task
/// panicked, for that may be the one that would say so.
fn standing(
    view: Option<Arc<ReadyView>>,
    age: Duration,
    every: Duration,
    panics: u64,
) -> Arc<ReadyView> {
    let told = |view: &ReadyView| view.reds.iter().any(|red| red.code == Code::Internal);
    let late = age > every.saturating_mul(LATE);
    let stale = view.is_none() || age > every.saturating_mul(STALE);
    let mut read = match view {
        Some(view) if !late && (panics == 0 || told(&view)) => return view,
        Some(view) => (*view).clone(),
        None => ReadyView::default(),
    };
    if panics > 0 && !told(&read) {
        read.reds.push(panicked(panics));
    }
    let kept = format!("readiness was last kept {} ms ago", age.as_millis());
    if stale {
        read.reds.push(said(
            Code::Internal,
            None,
            format!("{kept}: the task that keeps it is not running"),
        ));
    } else if late {
        read.warnings.push(said(Warning::VerdictLate, None, kept));
    }
    Arc::new(read)
}

/// The red of tasks that panicked.
fn panicked(tasks: u64) -> Said<Code> {
    said(
        Code::Internal,
        None,
        format!("{tasks} tasks of the router panicked"),
    )
}

/// **Whether what the store held at the start is still unverified**: a
/// repair runs and none was done since the start. Every account a
/// snapshot loaded is below the first hole's end, so until its repair is
/// done every pool it holds is behind the gate (`reread_gate`) and a quote
/// is answered on the few pools the feed wrote since: the router is not
/// ready. Asked only where a load put accounts in the store: a cold start
/// holds nothing to read again. A hole later in its life, once a repair
/// was done, is not this: a request reads the pools it leaves unverified,
/// and the others are served. Where holes keep either from happening,
/// [`kept_behind`] says it.
pub(crate) fn held_at_start_unread(c: dad_store::Coverage) -> bool {
    c.repairing() && c.reread_done_to == 0
}

/// **What a look at the gate finds.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seen {
    /// No hole is being repaired, or enough pools are served.
    Served,
    /// Nearly every pool is behind the gate, and a request that reads one
    /// lifts it: the node is past the hole's end, and the repair reads what
    /// the hole's blocks wrote, soon done.
    Readable,
    /// Nearly every pool is behind the gate, and no read lifts it; or the
    /// repair reads everything again, and most are, or one between the hubs.
    Blocked,
}

/// **How long the gate has refused nearly every quote**, less the time it
/// did not. Holes that come one after another each move the end the repair
/// is to reach: it goes on, is never done, and `reread_stalled` never sees
/// it stand still.
#[derive(Debug, Default)]
struct Gate {
    owed: Duration,
    red: bool,
    looked: Option<Instant>,
    /// The accounts the repairs had read past their hole's end.
    reads: u64,
}

impl Gate {
    /// A look `since` the last one: whether it is red. Time blocked adds
    /// up to `least`, and any other takes as much off, so that a moment
    /// between two holes does not start it again, nor do holes repaired in
    /// less time than lies between them ever add up. Red ends at once
    /// where pools are served, and is then as far off as at first; where
    /// they could be read and none is yet, once all of it is taken off, so
    /// that it does not come and go with each hole.
    fn look(&mut self, seen: Seen, since: Duration, least: Duration) -> bool {
        self.owed = match seen {
            Seen::Blocked => self.owed.saturating_add(since).min(least),
            Seen::Served if self.red => Duration::ZERO,
            _ => self.owed.saturating_sub(since),
        };
        self.red =
            seen != Seen::Served && (self.owed >= least || (self.red && !self.owed.is_zero()));
        self.red
    }
}

/// **What the gate does to quotes now**, and how many of the pools looked at
/// are behind it. A read lifts it where the node is at the hole's end: it
/// said so of its slot, or answered the repair past it since the last look
/// (`read`). The pools are looked at only where that can turn the verdict:
/// no read lifts the gate, or time is `owed`.
///
/// **While everything held is read again (`rereading`) a request's own reads
/// are not counted on**: they bring [`crate::profile::REREAD_POOLS`] pools
/// each, twice, and a request whose search meets more is refused, as nearly
/// all are that go through a coin many pools trade. Such a repair lasts
/// minutes where much is held, and its own reads keep a request's waiting.
/// There a router serves where half of its pools are, and no pool a quote
/// between the first two hubs looks at is behind ([`hubs_wait`]).
fn seen(ctx: &Ctx, read: bool, rereading: bool, owed: bool) -> (Seen, (u32, u32)) {
    let c = ctx.store.coverage();
    let readable = !rereading && (read || ctx.tasks.chain.node_slot() >= c.covered_since);
    if !c.repairing() || (readable && !owed) {
        return (Seen::Served, (0, 0));
    }
    let (gated, looked) = ctx.index.behind_the_gate(LOOKED);
    let behind = match rereading {
        true => most(gated, looked) || hubs_wait(ctx),
        false => nearly_all(gated, looked),
    };
    let seen = match (behind, readable) {
        (false, _) => Seen::Served,
        (true, true) => Seen::Readable,
        (true, false) => Seen::Blocked,
    };
    (seen, (gated, looked))
}

/// **Whether a quote of the first hub for the second meets a pool behind the
/// gate**: most routes cross one of the two, and are refused while it does.
/// The search of a request, from memory, on the venues not held out, asked
/// only while everything held is read again and half of the pools are served.
/// A router that holds no pool of the two is not judged by it.
fn hubs_wait(ctx: &Ctx) -> bool {
    let &[input, output, ..] = ctx.settings.route.hubs.as_slice() else {
        return false;
    };
    let index = &*ctx.index;
    let (Some(a), Some(b)) = (index.mint(&input), index.mint(&output)) else {
        return false;
    };
    if index.pair(a, b, &mut Edges::new()) == 0 {
        return false;
    }
    let out = held_out(ctx);
    let venues = (0..VenueSet::PLACES).map(VenueIx);
    let venues = venues
        .filter(|venue| out.has(*venue))
        .fold(VenueSet::ALL, VenueSet::without);
    let ask = Ask {
        input,
        output,
        amount: HUB_AMOUNT,
        mode: Mode::ExactIn,
        slippage_bps: 50,
        max_steps: 3,
        venues,
        split: false,
        deposit: None,
        reserve_keys: 0,
        limits: Limits::DEFAULT,
        work: 1_024,
        until: None,
        sample_deep: false,
    };
    let facts = Facts::default();
    let mut met = Vec::new();
    // The pools met say it, whether the search found a route or not.
    let _ = from_memory_gated(ctx, &Asked { ask, facts }, &mut met);
    !met.is_empty()
}

/// Whether fewer than one in [`SERVED_ONE_IN`] of `looked` is not `gated`.
fn nearly_all(gated: u32, looked: u32) -> bool {
    looked > 0 && looked.saturating_sub(gated).saturating_mul(SERVED_ONE_IN) < looked
}

/// Whether more than half of `looked` are `gated`.
fn most(gated: u32, looked: u32) -> bool {
    looked.saturating_sub(gated) < gated
}

/// **`store_unread` of a router that served before**: the gate refused
/// nearly every quote for [`BLOCKED`], and pools are not served since.
fn kept_behind(ctx: &Ctx) -> Option<Said<Code>> {
    let mut gate = ctx
        .ready
        .gate
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let report = ctx.repairs.report();
    let read = std::mem::replace(&mut gate.reads, report.reads) != report.reads;
    let now = Instant::now();
    // A task that waited long looked at nothing meanwhile.
    let since = (gate.looked.replace(now))
        .map_or(Duration::ZERO, |last| now.duration_since(last))
        .min(ctx.ready.every.saturating_mul(2));
    let owed = !gate.owed.is_zero();
    let (seen, (gated, looked)) = seen(ctx, read, report.rereading, owed);
    let red = gate.look(seen, since, ctx.times.blocked);
    red.then(|| {
        said(
            Code::StoreUnread,
            None,
            format!("{gated} of {looked} pools wait behind holes in the feed"),
        )
    })
}

fn said<C>(code: C, name: Option<&str>, detail: String) -> Said<C> {
    Said {
        code,
        name: name.map(str::to_string),
        detail,
    }
}

/// **The verdict as it stands**: the reds and warnings of this file, then
/// each task's.
pub(crate) fn verdict(ctx: &Ctx) -> ReadyView {
    let mut view = ReadyView::default();
    if !ctx.warm.is_warm() {
        view.reds.push(said(Code::StoreCold, None, String::new()));
    } else if ctx.tasks.snapshot.held_at_start() && held_at_start_unread(ctx.store.coverage()) {
        view.reds.push(said(Code::StoreUnread, None, String::new()));
    } else {
        view.reds.extend(kept_behind(ctx));
    }
    view.reds.extend(too_small(ctx.store.cutoff()));
    for tapped in &ctx.taps {
        tapped.sync(&ctx.ledger);
    }
    let report = ctx.ledger.report();
    for part in report.parts.iter().filter(|p| p.refused > 0) {
        view.reds.push(said(
            Code::CannotAdmit,
            Some(part.name),
            format!("{} refused", part.refused),
        ));
    }
    let panics = ctx.panics.load(Ordering::Relaxed);
    if panics > 0 {
        view.reds.push(panicked(panics));
    }
    let m = report.memory;
    view.memory = Some(Memory {
        limit_bytes: m.limit,
        budget_bytes: m.budget,
        state_bound_bytes: (m.state_bound != u64::MAX).then_some(m.state_bound),
        state_bytes: m.state_bytes,
        resident_bytes: m.resident,
        cut_bytes: m.cut,
    });
    if m.limit.is_none() {
        view.warnings
            .push(said(Warning::MemoryUnlimited, None, String::new()));
    }
    if m.resident.is_none() {
        view.warnings
            .push(said(Warning::MemoryAccountedOnly, None, String::new()));
    }
    view.warnings.extend(near_bounds(&report));
    for (owner, dropped) in ctx.store.known_drops() {
        let mut venues = ctx.registry.venues().iter();
        if let Some(venue) = venues.find(|venue| venue.info().owns_pools(&owner)) {
            view.warnings.push(said(
                Warning::Unclaimed,
                Some(venue.info().name),
                format!("dropped writes since start: {dropped}"),
            ));
        }
    }
    view.warnings.extend(outgrown(ctx));
    for task in ctx.tasks.each() {
        task.said(ctx, &mut view);
    }
    view
}

/// **The accounts pools read that changed length** ([`dad_index::Outgrown`]),
/// a warning a venue: the first by address, and how many more.
fn outgrown(ctx: &Ctx) -> Vec<Said<Warning>> {
    let mut venues: BTreeMap<&'static str, (dad_index::Outgrown, usize)> = BTreeMap::new();
    for o in ctx.index.outgrown(&ctx.store) {
        venues.entry(o.venue).or_insert((o, 0)).1 += 1;
    }
    let named = venues.into_iter().map(|(venue, (o, count))| {
        let more = match count {
            1 => String::new(),
            n => format!("; {} more", n - 1),
        };
        let detail = format!(
            "{} of the pool {} is {} bytes long, read at {}{more}",
            o.account, o.pool, o.len, o.watched
        );
        said(Warning::Outgrown, Some(venue), detail)
    });
    named.collect()
}

/// **The fixed parts full by design**, which readiness does not warn
/// near their bound: the store's shards, made whole as it starts
/// ([`dad_store::SHARDS`]); the addresses of every thread that answers,
/// charged whole as the router starts ([`crate::addresses::PART`]); the
/// latest balances that wait, the oldest let go as more come
/// ([`dad_store::BALANCES`]); the coins found clean, a place each, one
/// another coin takes let go ([`crate::tasks::cold::CLEAN_PART`]); and the
/// states kept for the self-check, the least fresh forgotten
/// ([`dad_index::BEFORE`]). At their bound they work as they should. A
/// bound too small for the traffic shows where it costs: a fill the
/// self-check could not judge for want of its state before (`not_kept`,
/// and `selfcheck_blind`), a coin looked at again.
const FULL_BY_DESIGN: [&str; 5] = [
    dad_store::SHARDS.name,
    crate::addresses::PART,
    dad_store::BALANCES.name,
    crate::tasks::cold::CLEAN_PART.name,
    dad_index::BEFORE.name,
];

/// **The parts near a bound that is a limit**, as warnings: each fixed
/// part that holds work (a queue, the flights of the cold path, the log's
/// ring), not one full by design ([`FULL_BY_DESIGN`]); then the state
/// tier, as one. A memo sits at its share by design: forgotten first, it
/// is computed again.
fn near_bounds(report: &dad_budget::Report) -> Vec<Said<Warning>> {
    let m = report.memory;
    report
        .parts
        .iter()
        .filter(|p| p.tier == Tier::Fixed && !FULL_BY_DESIGN.contains(&p.name))
        .filter_map(|p| near(p.name, p.bytes, p.bound))
        .chain(near(Tier::State.name(), m.state_bytes, m.state_bound))
        .collect()
}

/// Warn on occupancy, not on a cumulative count: it clears when room is
/// made. The state tier has one shared bound, not a bound for each part.
fn near(name: &str, bytes: u64, bound: u64) -> Option<Said<Warning>> {
    (bound != u64::MAX
        && bytes > 0
        && u128::from(bytes) * 100 >= u128::from(bound) * u128::from(ROOM_PERCENT))
    .then(|| {
        said(
            Warning::BoundNear,
            Some(name),
            format!("{bytes} of {bound} bytes"),
        )
    })
}

/// **The limit too small**: red while the store forgets what was written or
/// used less than [`CUTOFF_LEAST`] slots ago, its `cutoff`; not while it
/// never had to forget, nor once it forgot nothing that fresh.
fn too_small(cutoff: Option<u64>) -> Option<Said<Code>> {
    let slots = cutoff.filter(|slots| *slots < CUTOFF_LEAST)?;
    Some(said(
        Code::MemoryCapTooSmall,
        None,
        format!("the store forgets what was written or used {slots} slots ago"),
    ))
}

/// **Feeds the kernel's figure to the ledger**, every [`RESIDENT_EVERY`],
/// read on blocking work: nothing where the kernel says nothing.
fn resident(ctx: &Arc<Ctx>) {
    let (task, timer) = (ctx.clone(), ctx.threads.timer());
    ctx.threads.task(async move {
        let ctx = task;
        loop {
            let status = ctx
                .threads
                .blocking(|| std::fs::read_to_string(STATUS).ok())
                .await;
            if let Some(bytes) = status
                .flatten()
                .as_deref()
                .and_then(dad_store::resident_bytes)
            {
                ctx.ledger.resident(bytes);
            }
            if ctx.stop.is_stopped() {
                return;
            }
            timer.sleep(RESIDENT_EVERY).await;
        }
    });
}

/// Keeps the first verdict, and starts the task that keeps the others and
/// the one that feeds the kernel's figure.
pub(crate) fn start(ctx: &Arc<Ctx>) {
    resident(ctx);
    ctx.ready.keep(verdict(ctx));
    let (task, timer) = (ctx.clone(), ctx.threads.timer());
    ctx.threads.task(async move {
        let ctx = task;
        loop {
            let seen = ctx.ready.signal.seen();
            ctx.ready.keep(verdict(&ctx));
            if ctx.stop.is_stopped() {
                return;
            }
            Either(timer.sleep(ctx.ready.every), ctx.ready.signal.after(seen)).await;
        }
    });
}

impl Router {
    /// **Whether the router is ready**, as the last verdict says; with a
    /// warning where that verdict is late, and red `internal` where it is
    /// stale, its task not running, or a task panicked.
    pub fn ready(&self) -> Arc<ReadyView> {
        let ready = &self.ctx.ready;
        let panics = self.ctx.panics.load(Ordering::Relaxed);
        standing(ready.view.load(), ready.age(), ready.every, panics)
    }

    /// **What the router counts**, for a scrape: every part of the ledger
    /// (`part_entries`, `part_bytes`, `part_bound_bytes`,
    /// `part_evicted_total`, `part_evicted_bytes_total`, `part_refused_total`,
    /// `part_oldest_slots`, each by `part`), the memory, readiness, then each
    /// task's own.
    pub fn report(&self, out: &mut dyn Report) {
        let report = self.ctx.ledger.report();
        let gauge = |n: u64| i64::try_from(n).unwrap_or(i64::MAX);
        for p in &report.parts {
            let labels = [("part", p.name)];
            out.gauge(
                "part_entries",
                "Entries a part holds.",
                &labels,
                gauge(p.entries),
            );
            out.gauge(
                "part_bytes",
                "Bytes a part holds, as counted.",
                &labels,
                gauge(p.bytes),
            );
            out.gauge(
                "part_bound_bytes",
                "Bytes a part may hold; -1: no bound.",
                &labels,
                if p.bound == u64::MAX {
                    -1
                } else {
                    gauge(p.bound)
                },
            );
            out.counter(
                "part_evicted_total",
                "Entries a part forgot to make room.",
                &labels,
                p.evicted,
            );
            out.counter(
                "part_evicted_bytes_total",
                "Bytes a part forgot to make room.",
                &labels,
                p.evicted_bytes,
            );
            out.counter(
                "part_refused_total",
                "Entries a part could not admit.",
                &labels,
                p.refused,
            );
            out.gauge(
                "part_oldest_slots",
                "The age in slots of the least fresh entry of a part; -1: never said.",
                &labels,
                p.oldest_slots.map_or(-1, gauge),
            );
        }
        let m = report.memory;
        out.gauge(
            "memory_limit_bytes",
            "The limit set; 0: none.",
            &[],
            gauge(m.limit.unwrap_or(0)),
        );
        out.gauge(
            "memory_budget_bytes",
            "The bytes the parts share.",
            &[],
            gauge(m.budget),
        );
        out.gauge(
            "memory_held_bytes",
            "The bytes every part holds together.",
            &[],
            gauge(report.parts.iter().map(|p| p.bytes).sum()),
        );
        out.gauge(
            "memory_state_bytes",
            "The bytes of the accounts and pool states.",
            &[],
            gauge(m.state_bytes),
        );
        let view = self.ready();
        out.gauge(
            "ready",
            "1 ready, 0 not: every quote and build is answered 503.",
            &[],
            i64::from(view.ready()),
        );
        out.counter(
            "task_panics_total",
            "Tasks of the router, and work given to its blocking threads, that panicked.",
            &[],
            self.ctx.panics.load(Ordering::Relaxed),
        );
        for task in self.ctx.tasks.each() {
            task.report(&self.ctx, out);
        }
        self.ctx.calls.report(out);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use dad_api::{Code, ReadyView, Warning};
    use dad_budget::{Memory, PartReport, Report, Tier};
    use dad_store::Coverage;

    use super::{
        held_at_start_unread, most, near_bounds, nearly_all, standing, too_small, Gate, Seen,
        BLOCKED, EVERY, FULL_BY_DESIGN, LATE, STALE,
    };

    /// **The time a gate refuses nearly every quote, both ways at its
    /// constant**: green at 14.75 s, red at 15 s; green at the first look
    /// that finds pools served, and at 15 s of a node that could be read
    /// and no pool served yet, not before. Holes that block a third of the
    /// time are never red; those that block two thirds of it are, and stay
    /// so between two holes.
    #[test]
    fn a_gate_is_red_once_it_blocked_for_15_s_more_than_it_served() {
        use Seen::{Blocked, Readable, Served};
        let look = |gate: &mut Gate, seen| gate.look(seen, EVERY, BLOCKED);
        assert_eq!(BLOCKED, EVERY * 60);
        let red = || {
            let mut gate = Gate::default();
            assert!((1..60).all(|_| !look(&mut gate, Blocked)));
            assert!(look(&mut gate, Blocked));
            gate
        };
        assert!(!look(&mut red(), Served));
        let mut gate = red();
        assert!((1..60).all(|_| look(&mut gate, Readable)));
        assert!(!look(&mut gate, Readable));
        assert!(!look(&mut gate, Blocked), "it starts again");
        let mut gate = red();
        assert!(!look(&mut gate, Served));
        assert!((1..60).all(|_| !look(&mut gate, Blocked)), "and here");
        assert!(look(&mut gate, Blocked));

        let of_three = |blocked: u32| {
            let mut gate = Gate::default();
            let seen = |n: u32| if n % 3 < blocked { Blocked } else { Readable };
            let reds: Vec<bool> = (0..3_000).map(|n| look(&mut gate, seen(n))).collect();
            reds
        };
        assert!(of_three(1).iter().all(|red| !red));
        let reds = of_three(2);
        let first = reds.iter().position(|red| *red).expect("red");
        assert!(
            reds[first..].iter().all(|red| *red),
            "it does not come and go"
        );
    }

    /// **Next to none served, and not a few refused**: 19 pools in 20
    /// behind the gate leave the router serving, one more does not; no
    /// pool that would trade is no reason.
    #[test]
    fn one_pool_in_twenty_served_is_a_router_that_serves() {
        assert!(!nearly_all(19, 20));
        assert!(nearly_all(20, 20));
        assert!(nearly_all(974, 1_024));
        assert!(!nearly_all(972, 1_024));
        assert!(!nearly_all(0, 0));
        assert!(!nearly_all(1, 1_000));
        assert!(nearly_all(1, 1));
    }

    /// While everything is read again, half of the pools served is enough.
    #[test]
    fn half_the_pools_served_is_a_router_that_serves_while_it_rereads() {
        assert!(!most(512, 1_024));
        assert!(most(513, 1_024));
        assert!(!most(0, 0));
        assert!(most(1, 1));
    }

    /// **`bound_near` only where the bound is a limit**: a fixed part that
    /// holds work at 90 % of its bound is warned of, and so is the state
    /// tier at 90 % of its own; the parts full by design at their whole
    /// bound are not, nor a memo at its share.
    #[test]
    fn only_a_bound_that_is_a_limit_is_warned_near() {
        let part = |name, tier, bytes, bound| PartReport {
            name,
            tier,
            entries: 1,
            bytes,
            bound,
            evicted: 0,
            evicted_bytes: 0,
            refused: 0,
            oldest_slots: None,
            reported: true,
        };
        let mut parts = vec![
            part(dad_cold::flight::PART.name, Tier::Fixed, 90, 100),
            part(dad_index::DERIVED.name, Tier::Memo, 100, 100),
            part(dad_store::ROWS.name, Tier::State, 900, 1_000),
        ];
        parts.extend(FULL_BY_DESIGN.map(|name| part(name, Tier::Fixed, 100, 100)));
        let report = |state_bytes| Report {
            memory: Memory {
                limit: Some(4 << 30),
                budget: 3 << 30,
                state_bound: 1_000,
                state_bytes,
                resident: None,
                cut: 0,
            },
            parts: parts.clone(),
        };
        let named = |state_bytes| {
            near_bounds(&report(state_bytes))
                .into_iter()
                .map(|w| (w.code, w.name))
                .collect::<Vec<_>>()
        };
        let near = |name: &str| (Warning::BoundNear, Some(name.to_string()));
        assert_eq!(
            named(900),
            [near(dad_cold::flight::PART.name), near(Tier::State.name())]
        );
        assert_eq!(named(899), [near(dad_cold::flight::PART.name)]);
    }

    /// **What the store held at the start is red until the first repair
    /// is done**, and a hole later in the router's life is not red.
    #[test]
    fn what_was_held_at_the_start_is_red_until_its_repair_is_done_and_a_later_hole_is_not() {
        let at = |reread_done_to, covered_since| Coverage {
            covered_since,
            reread_done_to,
            unread_below: covered_since,
        };
        // A snapshot loaded: its hole noted, no repair done.
        assert!(held_at_start_unread(at(0, 478_134_277)));
        // Its repair done.
        assert!(!held_at_start_unread(at(478_134_277, 478_134_277)));
        // A hole later on, under repair: the pools it leaves unverified
        // are refused by name, the router stays ready.
        assert!(!held_at_start_unread(at(478_134_277, 478_135_000)));
        // Nothing held, no hole.
        assert!(!held_at_start_unread(at(0, 0)));
    }

    /// **`memory_cap_too_small` both ways**: red under 150 slots, not at
    /// 150, nor while the store never had to forget.
    #[test]
    fn a_cutoff_under_150_slots_is_red_and_one_at_150_is_not() {
        let red = too_small(Some(149)).expect("red");
        assert_eq!(
            (red.code, red.name, red.detail.as_str()),
            (
                Code::MemoryCapTooSmall,
                None,
                "the store forgets what was written or used 149 slots ago"
            )
        );
        assert!(too_small(Some(0)).is_some());
        assert!(too_small(Some(150)).is_none());
        assert!(too_small(None).is_none());
    }

    /// **A verdict late by a moment stands**, green or red as it was, with
    /// a warning; past [`STALE`] turns it reads red, as one never kept
    /// does; and a task that panicked reads red at once, on a fresh
    /// verdict that does not say it yet too.
    #[test]
    fn a_late_verdict_stands_and_a_stale_one_or_a_panic_reads_red() {
        let green = || Some(Arc::new(ReadyView::default()));
        let read = |view, age, panics| {
            let view = standing(view, age, EVERY, panics);
            let reds: Vec<_> = view.reds.iter().map(|red| red.code).collect();
            let warnings: Vec<_> = view.warnings.iter().map(|w| w.code).collect();
            (reds, warnings)
        };
        let ms = Duration::from_millis(1);
        let (late, stale) = (EVERY * LATE, EVERY * STALE);
        assert_eq!(read(green(), late, 0), (vec![], vec![]));
        let warned = (vec![], vec![Warning::VerdictLate]);
        assert_eq!(read(green(), late + ms, 0), warned);
        assert_eq!(read(green(), stale, 0), warned);
        let internal = (vec![Code::Internal], vec![]);
        assert_eq!(read(green(), stale + ms, 0), internal);
        assert_eq!(read(None, Duration::ZERO, 0), internal);
        assert_eq!(read(green(), Duration::ZERO, 1), internal);

        let mut cold = ReadyView::default();
        cold.reds
            .push(super::said(Code::StoreCold, None, String::new()));
        assert_eq!(
            read(Some(Arc::new(cold)), late + ms, 0),
            (vec![Code::StoreCold], vec![Warning::VerdictLate])
        );
    }
}
