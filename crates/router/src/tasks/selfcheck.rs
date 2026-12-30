//! **The self-check**: what the chain trades against what the router can
//! route ([`dad_selfcheck`]).
//!
//! On the writer's thread, each transaction the feed streams is cut into
//! its trades (an instruction of a venue's program that is one of the
//! swaps its module states) and each trade is offered to a bounded queue (`selfcheck.queue`):
//! a trade with no room is dropped and counted, and the writer never
//! waits. A write of a venue's pool is told too, by its slot: what says
//! whether the check sees the venue's trades at all.
//!
//! On the check's own thread (`dad-selfcheck`), each trade is looked at
//! once the head is [`SETTLE`] slots past it (what its transaction wrote
//! is then applied, [`SETTLE_WAIT`] at most): a pool the router publishes
//! among its accounts answers for every trade; for one transaction in
//! `selfcheck.sample`, a trade whose pool is not published is looked at as
//! a request would find it, read from the node in one call where nothing
//! of it is held (on the background lane, [`READ_WAIT`] at most), and a
//! pool found that way is noted in the directory and handed to the writer
//! as a read (one a mint of the trade derives is handed over and not
//! noted). A pool the venue's swaps do not write, which no feed brings,
//! is noted from every trade on it, as the trade names it and with no
//! read, and its coins are looked at again by the next request that names
//! them. Each is counted by venue and outcome: every trade of the
//! sample in one series, every trade a published pool answered in
//! another.
//!
//! Readiness warns, never reds:
//!
//! - `unroutable:<venue>`: more than ten of the venue's last thousand
//!   trades of the sample are on pools the router cannot route (the
//!   forgotten apart, which a request reads again, the stopped, which
//!   nobody trades, and those whose own transaction left the pool with
//!   nothing); the detail says how many, of what;
//! - `selfcheck_blind:<venue>`: the feed writes the venue's pools and no
//!   trade of it has reached the check for 1,024 slots, nor in the 64
//!   slots of the head since (not said while `selfcheck_off` is);
//! - `selfcheck_dropping`: more than one trade in a hundred offered lately
//!   was dropped;
//! - `selfcheck_off`: the feed of record streams no transaction, so the
//!   check sees nothing.
//!
//! A pool behind the reread gate counts routable: a gap repaired late is
//! `reread_stalled`'s red, not this check's. A pool its module refuses is
//! in no list of the index, so its trades are looked at in the sample
//! only.
//!
//! **The model against real fills** ([`fills`]): on the same thread, the
//! trades on pools whose state before the index keeps (one pool in
//! `selfcheck.sample`, by its address), and the transactions that join a
//! build the router answered, are judged: the module's quote on the state
//! the transaction found against its fill, to the atom, and a build's
//! input and drift. What the fills say of each venue is one of four words
//! (`/venues`' `oracle`); a red venue is held out of routes under
//! `selfcheck.stop_on_red` (on) and listed in `/ready`'s `red_pass`, one
//! let back in on probation in `probation`. Readiness warns, never reds:
//!
//! - `held_out:<venue>`: red and held out, its bar named;
//! - `probation:<venue>`: back in routes, its bar still named;
//! - `selfcheck_blind:<venue>` also where more than half of its last
//!   trades on pools kept were not judged;
//! - `rent_declines`: a build refused for the rent lately;
//! - `join_stalled`: builds answered, none joined, while the `swap`
//!   program's transactions land.
//!
//! **If the check's thread dies, the process stops**: it runs the
//! modules' arithmetic on states and amounts the live path never saw, and
//! a router whose check died would go on answering ready with nothing
//! checked.

use std::collections::HashMap;
use std::future::Future;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::pin::pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};

use dad_api::shapes::{Oracle, OracleViolation};
use dad_api::{ReadyView, Said, Warning};
use dad_budget::PartSpec;
use dad_cold::DirectoryError;
use dad_decode::{Decode, Decoders, Scratch};
use dad_ingest::{AccountWrite, Ask as Post, TxSeen, Writer};
use dad_metrics::{Histogram, Report};
use dad_search::market::{Edges, Held, Market, Pinned, Status};
use dad_search::route::{Route, VenueSet};
use dad_selfcheck::accuracy::Provided;
use dad_selfcheck::bars::BARS_SINCE;
use dad_selfcheck::ledger::{self, Authored, BuildId, Ledger, LegRecord};
use dad_selfcheck::routable::SPOT;
use dad_selfcheck::sample::{self, Intake, Queue};
use dad_selfcheck::verdict::{Verdict, Verdicts};
use dad_selfcheck::{look, Sight, Venues};
use dad_source::{Abilities, Lane, PoolNote, Read};
use dad_store::{Got, Put};
use dad_venue::info::VenueId;
use dad_venue::{Accounts, Address, Clock, Mode, Query, Refusal, Registry, Role, Walk};

use crate::ctx::{Ctx, Task};
use crate::extras::TradeRecord;
use crate::module::Module;
use crate::profile::Following;
use crate::settings::Settings;
use crate::start::StartError;
use crate::threads::Threads;

pub(crate) mod fills;

use fills::{Accuracy, Job, Jobs, Tally};

/// **The slots the head goes past a trade before it is looked at**: the
/// others of its slot are told by then. One that comes later than that is
/// not judged ([`fills::Job::Tx`]).
pub const SETTLE: u64 = 2;

/// **How many violations of one venue `/venues` says**, the newest.
pub const OF_A_VENUE: usize = 3;

/// The most a trade waits for the head.
pub const SETTLE_WAIT: Duration = Duration::from_secs(2);

/// The most a read of the check is waited for.
pub const READ_WAIT: Duration = Duration::from_secs(10);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the check did beside its outcomes, counted.
#[derive(Default)]
struct Counts {
    /// Trades with no outcome: out of the sample with no pool published,
    /// or a read that failed, or no clock.
    unlooked: AtomicU64,
    /// Reads of the node it made, and those that failed.
    reads: AtomicU64,
    reads_failed: AtomicU64,
    /// Pools it found and noted.
    noted: AtomicU64,
    /// Pools it noted as a trade names them, with no read.
    named: AtomicU64,
    /// Builds refused for the rent, and the head at the last.
    rent_declines: AtomicU64,
    rent_last: AtomicU64,
}

/// The self-check's task.
pub(crate) struct SelfCheck {
    registry: Arc<Registry>,
    every: u32,
    /// Whether the feed of record streams transactions.
    streams: AtomicBool,
    /// What the writer's thread does for the check, once the queue is
    /// made.
    intake: OnceLock<Intake>,
    venues: Arc<Mutex<Venues>>,
    counts: Arc<Counts>,
    /// The model against real fills ([`fills`]).
    accuracy: Accuracy,
    /// The queue of what the check judges, and the router's builds, once
    /// made; the index the writer's side asks.
    jobs: OnceLock<Arc<Jobs>>,
    ledger: OnceLock<Ledger>,
    index: OnceLock<Arc<dad_index::Index>>,
    /// Under the light profile, the router: what the feed follows is
    /// asked of its profile at each trade.
    light: OnceLock<Weak<Ctx>>,
    /// The `swap` program's deploy: its transactions are counted landed.
    swap_program: Address,
    /// Looks handed to the writer for a pool kept that a coin of its
    /// trade derives and the index had not opened.
    opened: AtomicU64,
    /// The jobs of the transaction under way, handed to the check at its
    /// boundary, once the index published what it wrote: a job looked at
    /// before would find no state kept of it. The writer's alone.
    pending: Mutex<Vec<Job>>,
    /// The published pools that trades looked at met missing an account,
    /// each with the slots of the first and the last such trade: being read
    /// while within [`dad_selfcheck::routable::FETCH_SLOTS`] of the first.
    /// One met again past four times that after the last is missed anew.
    /// At most [`MISSED_MOST`], the least lately met let go past it.
    missed: Mutex<HashMap<Address, (u64, u64)>>,
}

/// The most accounts [`SelfCheck::missed`] keeps.
const MISSED_MOST: usize = 4_096;

/// **Each venue's counts**, those of a venue its module never routes
/// ([`Module::declined`]) raising no alarm.
fn declined(registry: &Registry, modules: &[Module]) -> Venues {
    let mut venues = Venues::new(registry.len());
    for m in modules.iter().filter(|m| m.declined_why().is_some()) {
        let id = m.venue().info().id;
        if let Some(place) = registry.venues().iter().position(|v| v.info().id == id) {
            venues.decline(place);
        }
    }
    venues
}

impl SelfCheck {
    pub fn new(
        settings: &Settings,
        registry: &Arc<Registry>,
        modules: &[Module],
    ) -> Result<SelfCheck, StartError> {
        let n = registry.len();
        let mut list: Vec<&'static dyn Decode> = Vec::new();
        for m in modules {
            if let Some(d) = m.decoded() {
                let info = m.venue().info();
                if !d.identity().programs.contains(&info.program) {
                    return Err(StartError::Decoders(format!(
                        "{} does not read the program of {}",
                        d.identity().name,
                        info.name
                    )));
                }
                list.push(d);
            }
        }
        let decoders = Decoders::new(list).map_err(|e| StartError::Decoders(e.to_string()))?;
        let kinds: Vec<_> = registry.venues().iter().map(|v| v.info().kind).collect();
        let histograms = (0..n)
            .map(|_| Histogram::new(&fills::BPS_BOUNDS))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| StartError::Unsupported("the bounds of a histogram"))?;
        Ok(SelfCheck {
            registry: registry.clone(),
            every: settings.selfcheck.sample,
            streams: AtomicBool::new(false),
            intake: OnceLock::new(),
            venues: Arc::new(Mutex::new(declined(registry, modules))),
            counts: Arc::new(Counts::default()),
            accuracy: Accuracy {
                decoders,
                decoded: modules.iter().map(|m| m.decoded().is_some()).collect(),
                verdicts: Mutex::new(Verdicts::new(&kinds)),
                tally: Mutex::new(vec![Tally::default(); n]),
                histograms,
                scratch: Mutex::new(Scratch::default()),
                breaches: AtomicU64::new(0),
                held_out: Default::default(),
                for_a_hole: Default::default(),
                reds: Default::default(),
                stop_on_red: settings.selfcheck.stop_on_red,
                calls: modules.iter().map(Module::swap_calls_of).collect(),
                programs: modules.iter().map(|m| m.venue().info().program).collect(),
                ids: modules.iter().map(|m| m.venue().info().id).collect(),
                swaps: modules.iter().map(|m| m.venue().swaps()).collect(),
                slots: Mutex::new(fills::Marks::default()),
                violations: Mutex::new(std::collections::VecDeque::new()),
                violated: AtomicU64::new(0),
            },
            jobs: OnceLock::new(),
            ledger: OnceLock::new(),
            index: OnceLock::new(),
            light: OnceLock::new(),
            swap_program: settings.swap.program,
            opened: AtomicU64::new(0),
            pending: Mutex::new(Vec::new()),
            missed: Mutex::new(HashMap::new()),
        })
    }

    /// **The venues held out of routes for their fills**: red, under
    /// `selfcheck.stop_on_red`.
    pub fn held_out(&self) -> VenueSet {
        self.accuracy.held_out()
    }

    /// Those of them held out for a hole in the feed alone, until a fill
    /// says what the module is.
    pub fn held_for_a_hole(&self) -> VenueSet {
        self.accuracy.held_for_a_hole()
    }

    /// A trade of the venue at `place` on a pool kept was judged, or not.
    fn filled(&self, place: usize, judged: bool) {
        lock(&self.venues).filled(place, judged);
    }

    /// **The router refused a request while it held a venue out for its
    /// fills**: what a starving red venue's readmission is paid in.
    pub fn refused(&self) {
        let mut verdicts = lock(&self.accuracy.verdicts);
        verdicts.refused();
        self.accuracy.hold(&verdicts);
    }

    /// **A build refused for the rent**, at the head `head`.
    pub fn rent_declined(&self, head: u64) {
        self.counts.rent_declines.fetch_add(1, Ordering::Relaxed);
        self.counts.rent_last.fetch_max(head, Ordering::Relaxed);
    }

    /// **A build the router answered**, of the routes `routes` asked
    /// `mode`, at the head `head`: kept by its instructions' identifier.
    pub fn authored(
        &self,
        instructions: &[dad_venue::Instruction],
        routes: &[Route],
        mode: Mode,
        takes_at_most: bool,
        head: u64,
    ) {
        let Some(ledger) = self.ledger.get() else {
            return;
        };
        let ixs = instructions
            .iter()
            .map(|ix| (&ix.program_id, ix.accounts.len(), &ix.data[..]));
        let Some(id) = BuildId::of(ixs, &dad_decode::walk::LEAVES) else {
            return;
        };
        let legs = routes
            .iter()
            .flat_map(|r| r.steps.iter().enumerate())
            .map(|(hop, s)| LegRecord {
                venue: usize::from(s.venue.0),
                pool: s.pool,
                input: s.input,
                output: s.output,
                amount_in: s.amount_in,
                amount_out: s.amount_out,
                exact_in: mode == Mode::ExactIn,
                hop: u8::try_from(hop).unwrap_or(u8::MAX),
                takes_at_most,
            })
            .collect();
        ledger.authored(id, Authored { legs, slot: head });
    }

    /// What the feed follows now; `None` where it brings every pool.
    fn following(&self) -> Option<Following> {
        let ctx = self.light.get()?.upgrade()?;
        ctx.tasks.profile.following(&ctx)
    }

    /// **A trade a provider decoded**, handed to the check.
    pub fn provided(&self, p: Provided) {
        let (Some(jobs), Some(place)) = (self.jobs.get(), self.place(p.venue)) else {
            return;
        };
        jobs.offer(Job::Provided(place, p, self.following()));
    }

    /// **What the fills say of the venue at `place`**, as `/venues`
    /// writes it, its bar said with the venue's name `label`.
    pub fn oracle(&self, place: usize, label: &str) -> Oracle {
        let verdicts = lock(&self.accuracy.verdicts);
        let (verdict, stats, bars) = (
            verdicts.verdict(place),
            verdicts.stats(place),
            verdicts.bars(place),
        );
        drop(verdicts);
        let bars = bars.unwrap_or(dad_selfcheck::Bars::of(dad_venue::info::Kind::Vaults));
        Oracle {
            verdict: verdict.label().to_string(),
            bars_since: BARS_SINCE.to_string(),
            model_bar_bps: bars.model_bps,
            over_bar_bps: bars.over_bps,
            drift_bar_bps: bars.drift_bps,
            model_floor_units: u32::try_from(bars.floor_units).unwrap_or(u32::MAX),
            fills: stats.fills,
            model_n: stats.model_n,
            model_abs_max_bps: stats.model_abs_max_bps,
            model_over_max_bps: stats.model_over_max_bps,
            drift_abs_max_bps: stats.drift_abs_max_bps,
            wire_breaches: stats.wire_breaches,
            breach: verdict.breach().map(|b| b.said(label)),
            violations: self.violations_of(place),
        }
    }

    /// The last [`OF_A_VENUE`] violations of the venue at `place`, oldest
    /// first, as `/venues` says them.
    fn violations_of(&self, place: usize) -> Vec<OracleViolation> {
        let kept = lock(&self.accuracy.violations);
        let mut out: Vec<OracleViolation> = kept
            .iter()
            .rev()
            .filter(|v| v.place == place)
            .take(OF_A_VENUE)
            .map(|v| OracleViolation {
                signature: v.signature.said(),
                pool: v.pool.to_string(),
                slot: v.slot,
                axis: v.axis.label().to_string(),
                quoted: v.quoted.to_string(),
                real: v.real.to_string(),
                bps: v.bps,
            })
            .collect();
        out.reverse();
        out
    }

    /// **The violations numbered past `seq`**, oldest first, each venue
    /// named by `name` of its place.
    pub fn violations_since(
        &self,
        seq: u64,
        name: impl Fn(usize) -> &'static str,
    ) -> Vec<crate::venues::Violation> {
        let kept = lock(&self.accuracy.violations);
        kept.iter()
            .filter(|v| v.seq > seq)
            .map(|v| crate::venues::Violation {
                seq: v.seq,
                venue: name(v.place),
                pool: v.pool,
                slot: v.slot,
                signature: v.signature.said(),
                axis: v.axis.label(),
                quoted: v.quoted,
                real: v.real,
                bps: v.bps,
            })
            .collect()
    }

    /// The place of `venue`, of the ids read at the start: the check's
    /// thread asks it of each trade, and calls no module's getter for it.
    fn place(&self, venue: VenueId) -> Option<usize> {
        self.accuracy.ids.iter().position(|id| *id == venue)
    }

    /// The counts, with the writes of pools told so far.
    fn venues(&self) -> MutexGuard<'_, Venues> {
        let mut venues = lock(&self.venues);
        if let Some(intake) = self.intake.get() {
            for place in 0..self.registry.len() {
                let slot = intake.last_written(place);
                if slot > 0 {
                    venues.written(place, slot);
                }
            }
        }
        venues
    }

    fn queue(&self) -> Option<&Arc<Queue>> {
        self.intake.get().map(Intake::queue)
    }
}

impl Task for SelfCheck {
    fn parts(&self) -> Vec<PartSpec> {
        vec![sample::PART, fills::FILLS, ledger::LEDGER]
    }

    /// The slots the feed of record says confirmed or dead: what says a
    /// fill is of the chain the cluster kept.
    fn pushed(&self, e: &dad_source::Event) {
        if let dad_source::Event::Slot(s) = e {
            lock(&self.accuracy.slots).saw(s.slot, s.status);
        }
    }

    /// The check runs whatever the feeds; it sees something only where
    /// the feed of record streams transactions.
    fn feeds(&self, abilities: &[Abilities]) -> Result<(), StartError> {
        self.streams.store(
            abilities.first().is_some_and(|a| a.transactions),
            Ordering::Relaxed,
        );
        Ok(())
    }

    /// The queue, and the check's own thread.
    fn spawn(&self, ctx: &Arc<Ctx>, threads: &Threads) -> Result<(), StartError> {
        let part = ctx
            .ledger
            .part(sample::PART.name)
            .ok_or_else(|| StartError::Undeclared(sample::PART.name.to_string()))?;
        let queue = Arc::new(Queue::new(ctx.ledger.clone(), part));
        let _ = self.intake.set(Intake::new(
            self.registry.clone(),
            self.every,
            queue.clone(),
        ));
        let part_of = |spec: &PartSpec| {
            ctx.ledger
                .part(spec.name)
                .ok_or_else(|| StartError::Undeclared(spec.name.to_string()))
        };
        let jobs = Arc::new(Jobs::new(ctx.ledger.clone(), part_of(&fills::FILLS)?));
        let _ = self.jobs.set(jobs.clone());
        let _ = self.ledger.set(Ledger::new(Some((
            ctx.ledger.clone(),
            part_of(&ledger::LEDGER)?,
        ))));
        let _ = self.index.set(ctx.index.clone());
        if ctx.tasks.profile.is_light() {
            let _ = self.light.set(Arc::downgrade(ctx));
        }
        ctx.index.keep_befores(self.every);
        let task = ctx.clone();
        let thread = threads
            .spawn("dad-selfcheck", move || {
                if catch_unwind(AssertUnwindSafe(|| run(&task, &queue, &jobs))).is_err() {
                    died();
                }
            })
            .map_err(|e| StartError::Thread(e.to_string()))?;
        threads.keep(thread);
        Ok(())
    }

    /// Each trade of a transaction, offered to the queue; the transaction
    /// handed to the check where a swap names a pool whose state before is
    /// kept, or it joins a build.
    fn transaction(&self, w: &mut Writer<'_>, tx: &TxSeen) {
        let Some(intake) = self.intake.get() else {
            return;
        };
        intake.transaction(tx);
        let (Some(index), Some(ledger)) = (self.index.get(), self.ledger.get()) else {
            return;
        };
        let pools = fills::kept_pools(tx, &self.registry, |p| intake.place(p), index, w.store());
        let top = || {
            tx.instructions
                .iter()
                .filter(|ix| ix.inner.is_none())
                .filter_map(|ix| {
                    let program = tx.keys.get(usize::from(ix.program))?;
                    Some((program, ix.accounts.len(), &ix.data[..]))
                })
        };
        if top().any(|(p, ..)| *p == self.swap_program) {
            ledger.landed_one();
        }
        let authored = if tx.ok && ledger.holds() {
            BuildId::of(top(), &dad_decode::walk::LEAVES).and_then(|id| ledger.landed(&id, tx.slot))
        } else {
            None
        };
        if pools.is_empty() && authored.is_none() {
            return;
        }
        lock(&self.pending).push(Job::Tx {
            tx: Arc::new(tx.clone()),
            pools,
            authored,
            following: self.following(),
            late: w.store().head() >= tx.slot.saturating_add(SETTLE),
        });
    }

    /// The jobs of the transaction whose boundary this is, handed to the
    /// check: the index has published what it wrote.
    fn boundary(&self, _w: &mut Writer<'_>) {
        let Some(jobs) = self.jobs.get() else {
            return;
        };
        let mut pending = lock(&self.pending);
        for job in pending.drain(..) {
            jobs.offer(job);
        }
    }

    /// A write of a venue's pool by a transaction, by its slot: a read of
    /// it (the store's at the start, a repair's, a request's) moved
    /// nothing on chain, and says nothing of the trades the check sees.
    fn written(&self, _w: &mut Writer<'_>, _put: &Put, write: &AccountWrite) {
        if write.cause.is_none() {
            return;
        }
        if let Some(intake) = self.intake.get() {
            intake.written(&write.owner, &write.data, write.slot);
        }
    }

    fn said(&self, ctx: &Ctx, view: &mut ReadyView) {
        self.said_fills(ctx, view);
        if !self.streams.load(Ordering::Relaxed) {
            view.warnings.push(Said {
                code: Warning::SelfcheckOff,
                name: None,
                detail: "the feed of record streams no transaction: no trade is seen".to_string(),
            });
        }
        // Said whatever the transactions: a feed that streams slots and
        // says none confirmed leaves no fill judged.
        let unconfirmed = lock(&self.accuracy.slots).unconfirmed();
        if let Some(since) = unconfirmed {
            view.warnings.push(Said {
                code: Warning::SelfcheckUnconfirmed,
                name: None,
                detail: format!(
                    "the feed of record said no slot confirmed in its last {since} slots: no fill is judged"
                ),
            });
        }
        if self.queue().is_some_and(|q| q.dropping()) {
            let s = self.queue().map(|q| q.stats()).unwrap_or_default();
            view.warnings.push(Said {
                code: Warning::SelfcheckDropping,
                name: None,
                detail: format!("{} of {} trades dropped", s.dropped, s.offered),
            });
        }
        let streams = self.streams.load(Ordering::Relaxed);
        let venues = self.venues();
        let head = ctx.store.head();
        for (place, venue) in self.registry.venues().iter().enumerate() {
            let name = venue.info().name;
            if venues.unroutable(place) {
                let reasons: Vec<String> = venues
                    .reasons(place)
                    .iter()
                    .map(|(label, n)| format!("{n} {label}"))
                    .collect();
                view.warnings.push(Said {
                    code: Warning::Unroutable,
                    name: Some(name.to_string()),
                    detail: format!(
                        "of its last {} trades in the sample: {}",
                        dad_selfcheck::alarm::WINDOW,
                        reasons.join(", ")
                    ),
                });
            }
            // While no transaction is streamed, every venue would read
            // blind: `selfcheck_off` says it once.
            if streams && venues.blind(place, head) {
                view.warnings.push(Said {
                    code: Warning::SelfcheckBlind,
                    name: Some(name.to_string()),
                    detail: format!(
                        "its pools are written and no trade of it was seen for {} slots",
                        dad_selfcheck::alarm::BLIND_SLOTS
                    ),
                });
            } else if let (true, Some((not, of))) = (streams, venues.abstaining(place)) {
                view.warnings.push(Said {
                    code: Warning::SelfcheckBlind,
                    name: Some(name.to_string()),
                    detail: format!(
                        "{not} of its last {of} trades on pools kept were not judged against their fills"
                    ),
                });
            }
        }
    }

    fn report(&self, ctx: &Ctx, out: &mut dyn Report) {
        self.report_fills(ctx, out);
        let streams = self.streams.load(Ordering::Relaxed);
        let venues = self.venues();
        let head = ctx.store.head();
        for (place, venue) in self.registry.venues().iter().enumerate() {
            let name = venue.info().name;
            if let Some(v) = venues.venue(place) {
                for (outcome, n) in &v.sampled {
                    out.counter(
                        "selfcheck_trades_total",
                        "Trades of a venue in the self-check's sample (one transaction in selfcheck.sample), by outcome: the chain's share.",
                        &[("venue", name), ("outcome", outcome)],
                        *n,
                    );
                }
                for (outcome, n) in &v.published {
                    out.counter(
                        "selfcheck_published_total",
                        "Every trade of a venue on a pool the router publishes, sampled or not, by what its status says.",
                        &[("venue", name), ("outcome", outcome)],
                        *n,
                    );
                }
            }
            out.gauge(
                "selfcheck_unroutable_share_bps",
                "Of a venue's last trades in the sample, the share on pools the router cannot route, in basis points.",
                &[("venue", name)],
                i64::try_from(venues.share_bps(place)).unwrap_or(i64::MAX),
            );
            for (alarm, on) in [
                ("unroutable", venues.unroutable(place)),
                // Blind as readiness says it: by the slots, or over half
                // of its fills kept not judged.
                (
                    "blind",
                    streams && (venues.blind(place, head) || venues.abstaining(place).is_some()),
                ),
            ] {
                out.gauge(
                    "selfcheck_alarm",
                    "Whether an alarm of the self-check is on for a venue: 1 on.",
                    &[("venue", name), ("alarm", alarm)],
                    i64::from(on),
                );
            }
        }
        drop(venues);
        if let Some(q) = self.queue() {
            let s = q.stats();
            out.counter(
                "selfcheck_offered_total",
                "Trades offered to the self-check's queue.",
                &[],
                s.offered,
            );
            out.counter(
                "selfcheck_dropped_total",
                "Trades the self-check's queue had no room for.",
                &[],
                s.dropped,
            );
        }
        let c = &self.counts;
        let n = |a: &AtomicU64| a.load(Ordering::Relaxed);
        out.counter(
            "selfcheck_unlooked_total",
            "Trades with no outcome: out of the sample with no pool published, a read that failed, no clock.",
            &[],
            n(&c.unlooked),
        );
        out.counter(
            "selfcheck_reads_total",
            "Reads of the node the self-check made, one call each.",
            &[],
            n(&c.reads),
        );
        out.counter(
            "selfcheck_reads_failed_total",
            "Reads of the self-check that failed.",
            &[],
            n(&c.reads_failed),
        );
        out.counter(
            "selfcheck_noted_total",
            "Pools the chain traded that the self-check found and noted.",
            &[],
            n(&c.noted),
        );
        out.counter(
            "selfcheck_named_total",
            "Pools the self-check noted as a trade names them, with no read.",
            &[],
            n(&c.named),
        );
    }

    fn stopping(&self, _ctx: &Ctx) {
        if let Some(q) = self.queue() {
            q.close();
        }
        if let Some(jobs) = self.jobs.get() {
            jobs.close();
        }
    }
}

impl SelfCheck {
    /// **A job looked at**: each of its pools told to the verdicts and
    /// counted.
    fn judge(&self, ctx: &Arc<Ctx>, job: &Job) {
        let looked = match job {
            Job::Tx {
                tx,
                pools,
                authored,
                following,
                late,
            } => {
                let (authored, following) = (authored.as_ref(), following.as_ref());
                fills::look_tx(ctx, &self.accuracy, tx, pools, authored, following, *late)
            }
            Job::Provided(place, p, following) => {
                fills::look_provided(ctx, *place, p, following.as_ref())
                    .into_iter()
                    .collect()
            }
        };
        for l in &looked {
            let verdict = self.accuracy.told(ctx, l);
            if let (false, Some(verdict)) = (ctx.extras.observers.is_empty(), verdict) {
                Self::tell(ctx, l, verdict);
            }
        }
    }

    /// Tells the build's observers of a trade looked at, off the check's
    /// thread.
    fn tell(ctx: &Arc<Ctx>, l: &fills::Looked, verdict: &'static str) {
        let judged = l.model.and_then(Result::ok);
        let trade = TradeRecord {
            signature: l.signature.said(),
            slot: l.slot,
            venue: ctx
                .registry
                .venues()
                .get(l.place)
                .map_or("", |v| v.info().name),
            pool: l.pool,
            fill: l
                .fill
                .map(|f| [(f.input, f.amount_in), (f.output, f.amount_out)]),
            quoted: judged.map(|j| (j.mode, j.module)),
            bps: judged.and_then(|j| j.bps()),
            verdict,
        };
        let told = ctx.clone();
        ctx.threads.task(async move {
            for observer in &told.extras.observers {
                observer.judged(&trade);
            }
        });
    }

    /// The name a venue is said by: the build's dialect's.
    fn label(ctx: &Ctx, place: usize) -> &'static str {
        let Some(venue) = ctx.registry.venues().get(place) else {
            return "";
        };
        let info = venue.info();
        match &ctx.extras.dialect {
            Some(d) => d.venue_label(info),
            None => info.label,
        }
    }

    /// What the fills say to readiness: `red_pass` and `probation`, and
    /// their warnings; the rent and the join.
    fn said_fills(&self, ctx: &Ctx, view: &mut ReadyView) {
        let (red, probation) = {
            let v = lock(&self.accuracy.verdicts);
            (v.red(), v.probation())
        };
        for (place, b) in red {
            let said = b.said(Self::label(ctx, place));
            if self.accuracy.stop_on_red {
                view.warnings.push(Said {
                    code: Warning::HeldOut,
                    name: Some(self.registry.venues()[place].info().name.to_string()),
                    detail: format!("held out of routes: its quotes missed its fills: {said}"),
                });
            }
            view.red_pass.push(said);
        }
        for (place, b) in probation {
            let said = b.said(Self::label(ctx, place));
            view.warnings.push(Said {
                code: Warning::Probation,
                name: Some(self.registry.venues()[place].info().name.to_string()),
                detail: format!("back in routes, not yet proved: {said}"),
            });
            view.probation.push(said);
        }
        let (n, last) = (
            self.counts.rent_declines.load(Ordering::Relaxed),
            self.counts.rent_last.load(Ordering::Relaxed),
        );
        if n > 0 && ctx.store.head().saturating_sub(last) <= dad_selfcheck::alarm::BLIND_SLOTS {
            view.warnings.push(Said {
                code: Warning::RentDeclines,
                name: None,
                detail: format!("{n} builds refused for the rent, the last at slot {last}"),
            });
        }
        if let Some(l) = self.ledger.get().filter(|l| l.stalled()) {
            let s = l.stats();
            view.warnings.push(Said {
                code: Warning::JoinStalled,
                name: None,
                detail: format!(
                    "{} builds answered and none joined, while {} transactions of the swap program landed",
                    s.authored, s.landed
                ),
            });
        }
    }

    /// The fills' metrics.
    fn report_fills(&self, ctx: &Ctx, out: &mut dyn Report) {
        let verdicts = lock(&self.accuracy.verdicts).clone();
        let tally = lock(&self.accuracy.tally).clone();
        let mut red = 0;
        for (place, venue) in self.registry.venues().iter().enumerate() {
            let name = venue.info().name;
            let verdict = verdicts.verdict(place);
            red += i64::from(matches!(verdict, Verdict::Red(_)));
            for label in Verdict::LABELS {
                out.gauge(
                    "oracle_verdict",
                    "What a venue's fills say of its quotes, 1 at its verdict: nodata, green, probation or red.",
                    &[("venue", name), ("verdict", label)],
                    i64::from(verdict.label() == label),
                );
            }
            let stats = verdicts.stats(place);
            out.counter(
                "oracle_fills_total",
                "Fills of a venue judged on one axis at least: the model on the state before, a build's input or its drift.",
                &[("venue", name)],
                stats.fills,
            );
            out.gauge(
                "selfcheck_exact_share_bps",
                "Of a venue's fills judged on the model, the share its module quoted to the atom, in basis points.",
                &[("venue", name)],
                i64::try_from((stats.exact_n * 10_000).checked_div(stats.model_n).unwrap_or(0))
                    .unwrap_or(i64::MAX),
            );
            if let Some(t) = tally.get(place) {
                for (outcome, n) in &t.outcomes {
                    out.counter(
                        "selfcheck_fills_total",
                        "Trades of a venue on pools whose state before is kept, and builds joined, by what the check made of them: exact, within, breach, wire, drift, or why not judged.",
                        &[("venue", name), ("outcome", outcome)],
                        *n,
                    );
                }
                for (source, n) in &t.sources {
                    out.counter(
                        "selfcheck_fill_sources_total",
                        "Fills judged on the model, by where the fill was read: the module's decoder, a provider, the balances of a one-instruction swap, or what the swap's own call moved.",
                        &[("venue", name), ("source", source)],
                        *n,
                    );
                }
            }
            if let Some(h) = self.accuracy.histograms.get(place) {
                out.histogram(
                    "selfcheck_fill_bps",
                    "Of a venue's fills judged on the model and past the floor of four base units, the difference in basis points.",
                    &[("venue", name)],
                    h,
                );
            }
        }
        out.gauge(
            "oracle_red_venues",
            "Venues whose fills say red now.",
            &[],
            red,
        );
        out.counter(
            "oracle_breaches_total",
            "Bars passed by a fill, every axis and venue.",
            &[],
            self.accuracy.breaches.load(Ordering::Relaxed),
        );
        if let Some(jobs) = self.jobs.get() {
            out.counter(
                "selfcheck_fills_offered_total",
                "Transactions handed to the check for their fills.",
                &[],
                jobs.offered.load(Ordering::Relaxed),
            );
            out.counter(
                "selfcheck_fills_dropped_total",
                "Transactions the fills' queue had no room for.",
                &[],
                jobs.dropped.load(Ordering::Relaxed),
            );
        }
        if let Some(l) = self.ledger.get() {
            let s = l.stats();
            for (name, help, n) in [
                (
                    "ledger_authored_total",
                    "Builds the router answered, kept to join what lands.",
                    s.authored,
                ),
                (
                    "ledger_landed_total",
                    "Transactions of the swap program that landed, whoever's.",
                    s.landed,
                ),
                (
                    "ledger_joined_total",
                    "Transactions that joined a build the router answered.",
                    s.joined,
                ),
                (
                    "ledger_evicted_total",
                    "Builds let go unjoined, for room or age.",
                    s.evicted,
                ),
            ] {
                out.counter(name, help, &[], n);
            }
            out.gauge(
                "ledger_queued",
                "Entries of the queue the oldest builds are let go in, one a build answered within the slots it is kept.",
                &[],
                i64::try_from(s.queued).unwrap_or(i64::MAX),
            );
        }
        let b = ctx.index.befores();
        out.gauge(
            "selfcheck_befores_tracked",
            "Pools whose last publish the writer remembers, to tell the next one's state before.",
            &[],
            i64::try_from(b.tracked).unwrap_or(i64::MAX),
        );
        out.counter(
            "selfcheck_befores_kept_total",
            "Publishes of pools whose state before is kept, since the start.",
            &[],
            b.kept,
        );
        out.counter(
            "selfcheck_befores_evicted_total",
            "States before let go for room or age.",
            &[],
            b.evicted,
        );
        out.counter(
            "selfcheck_opened_total",
            "Pools kept that a coin of their trade derives and no request had opened, looked at so that the index opens them.",
            &[],
            self.opened.load(Ordering::Relaxed),
        );
        out.counter(
            "selfcheck_rent_declines_total",
            "Builds refused for the rent: no rate the router can read.",
            &[],
            self.counts.rent_declines.load(Ordering::Relaxed),
        );
    }
}

/// **The check's thread died**: the process stops, saying so.
fn died() -> ! {
    eprintln!("the self-check's thread died: the process stops");
    std::process::abort()
}

/// Waits until the head is [`SETTLE`] slots past `slot`, [`SETTLE_WAIT`]
/// at most.
fn settle(ctx: &Ctx, slot: u64) {
    let until = Instant::now() + SETTLE_WAIT;
    while ctx.store.head() < slot.saturating_add(SETTLE)
        && Instant::now() < until
        && !ctx.stop.is_stopped()
    {
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Set by a test to make the check's own loop die at its next turn: what
/// proves that its death stops the process.
#[cfg(test)]
pub(crate) static DIE: AtomicBool = AtomicBool::new(false);

/// **The check's thread**: each job and each trade, once settled, looked
/// at and counted, until the router stops.
fn run(ctx: &Arc<Ctx>, queue: &Queue, jobs: &Jobs) {
    let check = &ctx.tasks.selfcheck;
    while !ctx.stop.is_stopped() {
        #[cfg(test)]
        assert!(!DIE.load(Ordering::Relaxed), "the check's own loop dies");
        lock(&check.venues).begin(ctx.store.head());
        check.accuracy.holes(ctx);
        // The jobs whose slots are settled first, one at a time: the head
        // past them, and the feed's word on their slots (confirmed or
        // dead), or the head far enough past them that none will come.
        while let Some(slot) = jobs.front_slot() {
            let head = ctx.store.head();
            let settled = head >= slot.saturating_add(SETTLE)
                && (lock(&check.accuracy.slots).settled(slot)
                    || head >= slot.saturating_add(fills::CONFIRM_SLOTS));
            if !settled || ctx.stop.is_stopped() {
                break;
            }
            if let Some(job) = jobs.next(Duration::ZERO) {
                check.judge(ctx, &job);
            }
        }
        let wait = if jobs.front_slot().is_some() { 5 } else { 50 };
        let Some(trade) = queue.next(Duration::from_millis(wait)) else {
            continue;
        };
        settle(ctx, trade.slot);
        let Some(place) = check.place(trade.venue) else {
            continue;
        };
        // The trade's look reads the venue's module: one that panics on
        // what the chain wrote leaves the trade unlooked, and the check
        // runs on.
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            look(&trade, &check.registry, &Seen { ctx }, trade.sampled)
        }))
        .unwrap_or(None);
        let mut venues = lock(&check.venues);
        venues.traded(place, trade.slot);
        match outcome {
            Some(outcome) => venues.looked(place, outcome, trade.sampled),
            None => {
                check.counts.unlooked.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

/// What the router lets the check see.
struct Seen<'a> {
    ctx: &'a Ctx,
}

impl Seen<'_> {
    /// **The account not on chain that a pool said to trade is refused
    /// for, both ways.** The index hands a module the absences the store
    /// holds as they are (an oracle never made is read as none), so a pool
    /// whose vault is held not on chain trades by its status and has every
    /// quote refused `absent`: what the quote says is what the check says.
    /// The rate at the spot, as a pool not published is asked it.
    fn gone(&self, held: &Held<'_>) -> Option<Address> {
        let clock = self.ctx.store.clock()?;
        let pair = held.pool.pair();
        let refused = |input: Address| match held.pool.at_spot(&Query {
            accounts: held.accounts,
            clock: &clock,
            input,
            amount: SPOT,
            mode: Mode::ExactIn,
            walk: Walk::default(),
        }) {
            Err(Refusal::Absent(gone)) => Some(gone),
            _ => None,
        };
        let gone = refused(pair.base.mint)?;
        refused(pair.quote.mint).map(|_| gone)
    }
}

impl Sight for Seen<'_> {
    /// From the pool's own account where the store holds it as the
    /// venue's pool: the pools of its pair where its bytes name it, else
    /// those of each mint of the trade the index lists.
    fn published(
        &self,
        venue: VenueId,
        key: &Address,
        mints: &[Address],
    ) -> Option<Result<(), Refusal>> {
        let (ctx, index) = (self.ctx, &*self.ctx.index);
        let v = ctx.registry.by_id(venue)?;
        let Got::Present(account, ..) = ctx.store.get(key) else {
            return None;
        };
        if v.info().role(&account.owner, &account.data) != Some(Role::Pool) {
            return None;
        }
        let mut edges = Edges::new();
        let found = |edges: &Edges| {
            edges.iter().find_map(|e| {
                let pin = index.pool(e.pool)?;
                let held = pin.held();
                (held.key == *key).then(|| match held.status {
                    Status::Trades | Status::Narrowed => match self.gone(&held) {
                        Some(gone) => Status::Absent(gone),
                        None => held.status.clone(),
                    },
                    status => status.clone(),
                })
            })
        };
        let status = match v.names(Role::Pool, &account.data) {
            Some(named) => {
                let (a, b) = (index.mint(&named.mints[0])?, index.mint(&named.mints[1])?);
                index.pair(a, b, &mut edges);
                found(&edges)
            }
            None => mints.iter().find_map(|m| {
                let id = index.mint(m)?;
                index.edges(id, &mut edges);
                found(&edges)
            }),
        }?;
        if !matches!(status, Status::Missing(_)) {
            lock(&ctx.tasks.selfcheck.missed).remove(key);
        }
        Some(match status {
            Status::Trades | Status::Narrowed | Status::Gated => Ok(()),
            Status::Missing(k) => Err(Refusal::NotHeld(k)),
            Status::Absent(k) => Err(Refusal::Absent(k)),
            Status::Stopped(why) => Err(Refusal::Inactive(why)),
            Status::Refused(refusal) => Err(refusal),
        })
    }

    fn held(&self) -> &dyn Accounts {
        &*self.ctx.store
    }

    /// Among the directory's notes of each mint of the trade that is not a
    /// hub.
    fn noted(&self, key: &Address, mints: &[Address]) -> Option<PoolNote> {
        let mut notes = Vec::new();
        mints
            .iter()
            .filter(|m| !self.ctx.settings.route.hubs.contains(m))
            .find_map(|m| match self.ctx.dir.pools_of(m, None, &mut notes) {
                Ok(()) => notes.iter().find(|n| n.pool == *key).cloned(),
                Err(DirectoryError::ByPair { .. } | DirectoryError::Failed(_)) => None,
            })
    }

    /// Noted in the directory where it is not yet, with no read; each of
    /// its coins is looked at again by the next request that names it. A
    /// pool of two hubs is not: no request reads the directory for a hub.
    fn traded(&self, note: PoolNote) {
        let hubs = &self.ctx.settings.route.hubs;
        let coins = note.mints;
        let mut coins = coins.iter().filter(|m| !hubs.contains(m)).peekable();
        if coins.peek().is_none() {
            return;
        }
        if self.noted(&note.pool, &note.mints).is_none() {
            let counts = &self.ctx.tasks.selfcheck.counts;
            counts.named.fetch_add(1, Ordering::Relaxed);
            if self.ctx.dir.note(&note).is_err() {
                return;
            }
        }
        for coin in coins {
            self.ctx.index.noted(coin);
        }
    }

    /// Met first less than `FETCH_SLOTS` before `slot`; a pool met again
    /// past them misses an account still, the same or the next of those it
    /// reads, and counts. One met missing none is forgotten
    /// ([`Sight::published`]).
    fn fetching(&self, key: &Address, slot: u64) -> bool {
        use dad_selfcheck::routable::FETCH_SLOTS;
        let mut missed = lock(&self.ctx.tasks.selfcheck.missed);
        if missed.len() >= MISSED_MOST && !missed.contains_key(key) {
            let oldest = missed.iter().min_by_key(|(_, s)| s.1).map(|(k, _)| *k);
            if let Some(oldest) = oldest {
                missed.remove(&oldest);
            }
        }
        let seen = missed.entry(*key).or_insert((slot, slot));
        if slot > seen.1.saturating_add(4 * FETCH_SLOTS) {
            seen.0 = slot;
        }
        seen.1 = seen.1.max(slot);
        slot < seen.0.saturating_add(FETCH_SLOTS)
    }

    fn read(&self, keys: &[Address]) -> Option<Vec<Read>> {
        read(self.ctx, keys)
    }

    /// Noted in the directory.
    fn note(&self, note: PoolNote) {
        self.ctx
            .tasks
            .selfcheck
            .counts
            .noted
            .fetch_add(1, Ordering::Relaxed);
        let _ = self.ctx.dir.note(&note);
    }

    /// Handed to the writer as a read: the index lists a pool whose bytes
    /// name its pair, and holds a curve a request derives.
    fn found(&self, account: Read) {
        self.ctx.poster.post(Post::Read(vec![account]));
    }

    fn clock(&self) -> Option<Clock> {
        self.ctx.store.clock()
    }
}

/// **`keys` read from the node in one call**, on the background lane,
/// [`READ_WAIT`] at most; counted, and each that failed.
fn read(ctx: &Ctx, keys: &[Address]) -> Option<Vec<Read>> {
    let counts = &ctx.tasks.selfcheck.counts;
    counts.reads.fetch_add(1, Ordering::Relaxed);
    let answer = wait(
        ctx.reader.accounts(keys, Lane::Background),
        Instant::now() + READ_WAIT,
        &ctx.stop,
    );
    match answer {
        Some(Ok(reads)) if reads.len() == keys.len() => Some(reads),
        _ => {
            counts.reads_failed.fetch_add(1, Ordering::Relaxed);
            None
        }
    }
}

/// `f` run to its end on this thread, until `until` at most or the
/// router's stop: `None` then, and `f` dropped.
fn wait<F: Future>(f: F, until: Instant, stop: &dad_source::Stop) -> Option<F::Output> {
    struct Unpark(std::thread::Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut f = pin!(f);
    loop {
        if let Poll::Ready(out) = f.as_mut().poll(&mut cx) {
            return Some(out);
        }
        let now = Instant::now();
        if now >= until || stop.is_stopped() {
            return None;
        }
        std::thread::park_timeout((until - now).min(Duration::from_millis(50)));
    }
}

#[cfg(test)]
mod tests;
