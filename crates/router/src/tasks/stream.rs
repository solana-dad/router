//! **The live quote streams**: each priced again when an account its
//! route reads is written, and only then (or at the refresh the stream's
//! protocol keeps, [`dad_api::stream`]), never by asking the request path
//! again on a timer.
//!
//! A stream watches the route it was last answered ([`Router::watch`]):
//! every account a quote of its steps reads ([`dad_venue::Pool::reads`]),
//! the pools' own among them. The writer, as it puts an account, looks
//! the account up among those watched (one load of a published map, no
//! lock), and marks each watch of it; at the boundary that follows, once
//! the index has published what the write changed, it rings each watch it
//! marked and wakes whoever waits on it ([`Watch::rung`], [`Watch::wait`]).
//! The stream's owner then prices its ask again from memory
//! ([`Router::reprice`]): no read of the node, no wait for a fetch, its
//! record kept as every quote's ([`Kind::Stream`]). A route that moved to
//! other pools is watched again by its new pools ([`Router::rewatch`]).
//!
//! The writer's cost of a write of a watched account is one look-up and
//! one swap of that account's mark, whatever the number of watches of it
//! (at most `stream.max`); at the boundary it hands the accounts it marked
//! to a background worker, which rings their watches.
//!
//! At most `stream.max` watches are held at once (1,024), counted and
//! inserted under one lock: past it a watch is refused 503
//! `stream_capacity`. A watch dropped is let go. Each change of the
//! watches publishes the map of watched accounts again whole, under that
//! lock.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
use std::task::{Context, Poll, Waker};

use dad_api::parse::Refused;
use dad_api::quote::QuoteAsk;
use dad_api::Code;
use dad_cells::Cell;
use dad_ingest::{AccountWrite, Writer};
use dad_metrics::Report;
use dad_search::market::{Edges, Market, MintId, Pinned, PoolId};
use dad_search::route::{Route, VenueSet};
use dad_store::Put;
use dad_venue::{Address, Walk};

use crate::ctx::{Ctx, Task};
use crate::quote::{Asked, Facts, Kind, Quoted, Record};
use crate::settings::Settings;
use crate::start::StartError;
use crate::threads::Threads;
use crate::Router;

/// **One watch**: rung after a write of an account it watches was
/// published.
#[derive(Default)]
struct Watched {
    /// Rung, not taken yet.
    rung: AtomicBool,
    waker: Mutex<Option<Waker>>,
    /// How many times it was rung.
    rings: AtomicU64,
}

impl Watched {
    fn ring(&self) {
        self.rung.store(true, Ordering::Release);
        self.rings.fetch_add(1, Ordering::Relaxed);
        let waker = self
            .waker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

/// **One account watched**: every watch of it, and whether a write marked
/// it since the writer's last boundary. The writer's cost of a write of
/// it is one look-up and one swap, however many watch it.
#[derive(Default)]
struct Entry {
    marked: AtomicBool,
    watches: Vec<Arc<Watched>>,
}

/// The watched accounts, each with its watches.
type Keys = HashMap<Address, Arc<Entry>>;

/// Every watch by its number, with the accounts it watches.
type Watches = BTreeMap<u64, (Weak<Watched>, Vec<Address>)>;

/// The streams' task.
pub(crate) struct Streams {
    /// What the writer reads at every put: published whole on each
    /// change of the watches.
    keys: Cell<Keys>,
    /// Every watch, by its number, with the accounts it watches: changed
    /// only under this lock, which publishes `keys` again.
    watches: Mutex<Watches>,
    next: AtomicU64,
    /// The accounts the writer marked since its last boundary: at most
    /// one entry each.
    marked: Mutex<Vec<Arc<Entry>>>,
    /// The router, whose background workers ring the watches: the writer
    /// only hands them over.
    ctx: OnceLock<Weak<Ctx>>,
    most: usize,
    rung: Arc<AtomicU64>,
    refused: AtomicU64,
}

impl Streams {
    pub fn new(settings: &Settings) -> Streams {
        Streams {
            keys: Cell::new(None),
            watches: Mutex::new(BTreeMap::new()),
            next: AtomicU64::new(1),
            marked: Mutex::new(Vec::new()),
            ctx: OnceLock::new(),
            most: usize::try_from(settings.stream.max).unwrap_or(usize::MAX),
            rung: Arc::new(AtomicU64::new(0)),
            refused: AtomicU64::new(0),
        }
    }

    /// Publishes the watched accounts again, from `watches`.
    fn publish(&self, watches: &Watches) {
        let mut keys: HashMap<Address, Entry> = HashMap::new();
        for (watched, accounts) in watches.values() {
            let Some(watched) = watched.upgrade() else {
                continue;
            };
            for account in accounts {
                keys.entry(*account)
                    .or_default()
                    .watches
                    .push(watched.clone());
            }
        }
        let keys: Keys = keys.into_iter().map(|(k, e)| (k, Arc::new(e))).collect();
        self.keys
            .replace((!keys.is_empty()).then(|| Arc::new(keys)));
    }

    /// **Watch `id` watches `accounts`**: a new watch only while fewer
    /// than `stream.max` are held, counted and inserted under one lock.
    fn set(&self, id: u64, watched: &Arc<Watched>, accounts: Vec<Address>, new: bool) -> bool {
        let mut watches = self.watches.lock().unwrap_or_else(PoisonError::into_inner);
        if new && watches.len() >= self.most {
            return false;
        }
        watches.insert(id, (Arc::downgrade(watched), accounts));
        self.publish(&watches);
        true
    }

    fn drop_watch(&self, id: u64) {
        let mut watches = self.watches.lock().unwrap_or_else(PoisonError::into_inner);
        if watches.remove(&id).is_some() {
            self.publish(&watches);
        }
    }

    fn held(&self) -> usize {
        self.watches
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}

/// The most pools a cycle's stream watches around its mint
/// ([`Router::around_cycle`]).
pub const CYCLE_POOLS_MOST: usize = 256;

/// `also` added to `accounts`, each once, in order.
fn joined(accounts: &mut Vec<Address>, also: &[Address]) {
    if also.is_empty() {
        return;
    }
    accounts.extend_from_slice(also);
    accounts.sort_unstable();
    accounts.dedup();
}

/// Rings each watch of `entries`, counting each ring in `rung`.
fn ring(entries: &[Arc<Entry>], rung: &AtomicU64) {
    for entry in entries {
        for watched in &entry.watches {
            watched.ring();
            rung.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl Task for Streams {
    fn spawn(&self, ctx: &Arc<Ctx>, _threads: &Threads) -> Result<(), StartError> {
        let _ = self.ctx.set(Arc::downgrade(ctx));
        Ok(())
    }

    /// One look-up and, for a watched account, one swap: the writer's
    /// whole cost of a write, whatever the number of watches of it.
    fn written(&self, _w: &mut Writer<'_>, _put: &Put, write: &AccountWrite) {
        self.keys.with(|keys| {
            let Some(entry) = keys.and_then(|keys| keys.get(&write.key)) else {
                return;
            };
            if !entry.marked.swap(true, Ordering::AcqRel) {
                self.marked
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(entry.clone());
            }
        });
    }

    /// The accounts marked since the last boundary, now published, are
    /// handed to a background worker, which rings their watches: the
    /// writer wakes nobody.
    fn boundary(&self, _w: &mut Writer<'_>) {
        let entries: Vec<Arc<Entry>> = {
            let mut marked = self.marked.lock().unwrap_or_else(PoisonError::into_inner);
            if marked.is_empty() {
                return;
            }
            marked.drain(..).collect()
        };
        for entry in &entries {
            entry.marked.store(false, Ordering::Release);
        }
        match self.ctx.get().and_then(Weak::upgrade) {
            Some(ctx) => {
                let rung = self.rung.clone();
                ctx.threads.task(async move { ring(&entries, &rung) });
            }
            None => ring(&entries, &self.rung),
        }
    }

    fn report(&self, _ctx: &Ctx, out: &mut dyn Report) {
        let gauge = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
        out.gauge(
            "stream_watches",
            "Live quotes watching the accounts their routes read.",
            &[],
            gauge(self.held()),
        );
        out.counter(
            "stream_rings_total",
            "Live quotes rung by a write of an account their routes read.",
            &[],
            self.rung.load(Ordering::Relaxed),
        );
        out.counter(
            "stream_refused_total",
            "Live quotes refused past stream.max.",
            &[],
            self.refused.load(Ordering::Relaxed),
        );
    }
}

/// **A live quote's watch** on the accounts its route reads. Dropped, it
/// is let go.
pub struct Watch {
    id: u64,
    watched: Arc<Watched>,
    ctx: Weak<Ctx>,
}

impl Watch {
    /// **Whether it was rung** since this was last asked: a write of an
    /// account it watches was published.
    pub fn rung(&self) -> bool {
        self.watched.rung.swap(false, Ordering::AcqRel)
    }

    /// How many times it was rung.
    pub fn rings(&self) -> u64 {
        self.watched.rings.load(Ordering::Relaxed)
    }

    /// **Waits until it is rung**, and takes the ring.
    pub fn wait(&self) -> impl Future<Output = ()> + '_ {
        Rung(self)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(ctx) = self.ctx.upgrade() {
            ctx.tasks.streams.drop_watch(self.id);
        }
    }
}

impl std::fmt::Debug for Watch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Watch").field("id", &self.id).finish()
    }
}

struct Rung<'a>(&'a Watch);

impl Future for Rung<'_> {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let watched = &self.0.watched;
        if watched.rung.swap(false, Ordering::AcqRel) {
            return Poll::Ready(());
        }
        *watched.waker.lock().unwrap_or_else(PoisonError::into_inner) = Some(cx.waker().clone());
        // Rung between the look and the waker set: not lost.
        if watched.rung.swap(false, Ordering::AcqRel) {
            return Poll::Ready(());
        }
        Poll::Pending
    }
}

impl Router {
    /// **Watches the accounts `routes` read**: a write of one rings the
    /// watch once the index published it. Refused 503 `stream_capacity`
    /// past `stream.max` watches.
    pub fn watch(&self, routes: &[Route]) -> Result<Watch, Refused> {
        self.watch_with(routes, &[])
    }

    /// [`Router::watch`], and the accounts `also` beside what `routes`
    /// read: a cycle's pools around its mint ([`Router::around_cycle`]).
    pub fn watch_with(&self, routes: &[Route], also: &[Address]) -> Result<Watch, Refused> {
        let streams = &self.ctx.tasks.streams;
        let watch = Watch {
            id: streams.next.fetch_add(1, Ordering::Relaxed),
            watched: Arc::new(Watched::default()),
            ctx: Arc::downgrade(&self.ctx),
        };
        let mut accounts = self.read_by(routes);
        joined(&mut accounts, also);
        if !streams.set(watch.id, &watch.watched, accounts, true) {
            streams.refused.fetch_add(1, Ordering::Relaxed);
            // Not held: its drop lets nothing go.
            return Err(Refused::new(
                Code::StreamCapacity,
                "too many live quotes on this router",
            ));
        }
        Ok(watch)
    }

    /// **Watches what `routes` read now**, in place of what `watch`
    /// watched: the route of a live quote moved to other pools.
    pub fn rewatch(&self, watch: &Watch, routes: &[Route]) {
        self.rewatch_with(watch, routes, &[]);
    }

    /// [`Router::rewatch`], with the accounts `also`.
    pub fn rewatch_with(&self, watch: &Watch, routes: &[Route], also: &[Address]) {
        let mut accounts = self.read_by(routes);
        joined(&mut accounts, also);
        self.ctx
            .tasks
            .streams
            .set(watch.id, &watch.watched, accounts, false);
    }

    /// **The accounts of the pools a cycle of `mint` may cross first or
    /// last**, on `venues`: where `middles` names none, the pools of the
    /// mint's pairs as the index lists them (none for a hub or a busy
    /// mint, whose pools are read by the pair); where it names some, the
    /// pools between the mint and each, and those of the pairs among them;
    /// each pool's own account and those a quote of it from the mint (or
    /// from the first mint of its pair) reads. At most
    /// [`CYCLE_POOLS_MOST`] pools, in the order the index lists them. What
    /// a cycle's stream watches beside its route, so that a write that
    /// makes a cycle pay rings it, a route or none.
    pub fn around_cycle(
        &self,
        mint: &Address,
        venues: VenueSet,
        middles: &[Address],
    ) -> Vec<Address> {
        let index = &*self.ctx.index;
        let Some(at) = index.mint(mint) else {
            return Vec::new();
        };
        let middle_ids: Vec<(MintId, Address)> = middles
            .iter()
            .filter_map(|m| Some((index.mint(m)?, *m)))
            .collect();
        let mut pools: Vec<(PoolId, Address)> = Vec::new();
        let mut edges = Edges::new();
        if middles.is_empty() {
            // A hub's or a busy mint's pools are not listed from it: none.
            index.edges(at, &mut edges);
            for edge in edges.iter().filter(|edge| venues.has(edge.venue)) {
                pools.push((edge.pool, *mint));
            }
        }
        for (middle, _) in &middle_ids {
            edges.clear();
            index.pair(at, *middle, &mut edges);
            for edge in edges.iter().filter(|edge| venues.has(edge.venue)) {
                pools.push((edge.pool, *mint));
            }
        }
        for (n, (a, input)) in middle_ids.iter().enumerate() {
            for (b, _) in &middle_ids[n + 1..] {
                edges.clear();
                index.pair(*a, *b, &mut edges);
                for edge in edges.iter().filter(|edge| venues.has(edge.venue)) {
                    pools.push((edge.pool, *input));
                }
            }
        }
        pools.truncate(CYCLE_POOLS_MOST);
        let mut accounts = Vec::new();
        for (pool, input) in pools {
            if let Some(pin) = index.pool(pool) {
                let held = pin.held();
                accounts.push(held.key);
                accounts.extend(held.pool.reads(&input, Walk::default(), held.accounts));
            }
        }
        accounts.sort_unstable();
        accounts.dedup();
        accounts
    }

    /// Every account a quote of `routes` reads, the pools' own among them.
    fn read_by(&self, routes: &[Route]) -> Vec<Address> {
        let index = &*self.ctx.index;
        let mut accounts: Vec<Address> = Vec::new();
        for step in routes.iter().flat_map(|route| route.steps.iter()) {
            accounts.push(step.pool);
            if let Some(pin) = index.pool(step.pool_id) {
                let held = pin.held();
                if held.key == step.pool {
                    accounts.extend(held.pool.reads(&step.input, step.walk, held.accounts));
                }
            }
        }
        accounts.sort_unstable();
        accounts.dedup();
        accounts
    }

    /// **A live quote priced again**, from memory: no read of the node,
    /// no wait for a fetch; with the fee a build's policy sets, as a quote
    /// request's; its ticket where the router has a secret; its record kept
    /// as every quote's ([`Kind::Stream`]), or 503 `log_behind`; 503
    /// `not_ready` while the router is red.
    pub async fn reprice(&self, asked: &QuoteAsk) -> Result<Quoted, Refused> {
        let begun = std::time::Instant::now();
        self.serving()?;
        let (asked, _) = self.with_policy(asked);
        let asked = &asked;
        let facts = Facts {
            fee: asked.fee,
            tip: asked.tip,
            ..Facts::default()
        };
        let holes = self.ctx.tasks.selfcheck.held_for_a_hole();
        let held = self.held_out_of(&Asked {
            ask: asked.ask,
            facts,
        });
        let answer = crate::quote::from_memory_kept(&self.ctx, &held);
        let answer = crate::profile::proven(&self.ctx, &held.ask, answer);
        let mut answer = match self.lost_to_a_hole(&asked.ask, facts, holes, &answer) {
            true => Err(dad_search::route::NoAnswer::Gated),
            false => answer,
        };
        if let Ok(found) = &mut answer {
            self.mark_unverified(&mut found.routes);
        }
        self.hold_tokens(&mut answer);
        let answer = crate::quote::no_losing_cycle(answer, asked);
        let quote_id = self.ctx.calls.next_id();
        let micros = u64::try_from(begun.elapsed().as_micros()).unwrap_or(u64::MAX);
        let record = Record {
            kind: Kind::Stream,
            quote_id,
            ask: asked.ask,
            answer,
            head: self.ctx.store.head(),
            micros,
        };
        self.kept(&record)
            .await
            .map_err(|_| crate::quote::behind(quote_id))?;
        self.observed(&record);
        let answer = record.answer;
        self.ctx.calls.served.fetch_add(1, Ordering::Relaxed);
        let ticket = answer
            .as_ref()
            .ok()
            .and_then(|found| self.ticket(found, asked, quote_id));
        Ok(Quoted {
            asked: *asked,
            answer,
            quote_id,
            ticket,
            micros,
        })
    }
}
