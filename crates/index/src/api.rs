//! The index's face: what the router makes it from, its follower, and the
//! state a reader pins.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use dad_budget::{Bound as Bytes, Ledger, PartId, PartSpec, Tier};
use dad_cells::{Cell, Lent, Slab};
use dad_cold::{Directory, DirectoryError, DirectoryStats, PoolNote};
use dad_ingest::{AccountWrite, Evicted, Follower, Freed, Put, Role, Store, TxSeen, Writer};
use dad_metrics::{Counter, Histogram};
use dad_search::market::{Held, MintId, Pinned, VenueIx};
use dad_store::Got;
use dad_venue::{Address, Clock, Registry};

use crate::apply::{Graph, Want};
use crate::cell::PoolCell;
use crate::graph::{Keys, MintRow};
use crate::pairs::Published;
use crate::state::{Bound, PoolState, Reads};

/// The two reference counts in front of what an `Arc` holds.
pub(crate) const ARC_COUNTS: usize = 2 * size_of::<usize>();

/// **What each place for a pool is counted at**, whether a pool holds it
/// or not: the writer's entry of it and its cell, as they are laid out,
/// for each place the writer's list of entries has room for. A pool let
/// go gives back no place: the next pool takes it. The slab of cells
/// grows by segments, its first of 4,096 places and each next twice as
/// large: it holds no more places than the list has room for, but while
/// the list has room for fewer than 4,096 or its pools are within 4,096 of
/// its capacity, and what it holds past the list's is not counted. What a pool holds past its place is
/// counted beside it, as it changes: the lists its entry keeps at their
/// capacities (the accounts that mark the pool, 32 bytes each; its live
/// cells, 4 each; what it wanted of the store, an account and its class,
/// 33 each), its text with the counts of its `Arc`, and its address in
/// the map of numbers and in the set of accounts that mark pools, with
/// each account that marks it ([`POOL_ID_BYTES`](crate::POOL_ID_BYTES)).
/// Not counted: its two places in its mints' lists (4 bytes each) and
/// its live cells' places in the set of their pools (8 bytes each).
pub const POOL_BYTES: u64 = (size_of::<crate::apply::Entry>() + size_of::<PoolCell>()) as u64;
/// **What a state is counted at, beside its accounts**: the state as it
/// is laid out, and the reference counts of it, of its list of accounts
/// and of its pool. The pool its module opened is counted beside it, as it
/// is laid out and with what it worked out of its accounts past that
/// ([`dad_venue::Pool::prepared_bytes`]).
pub const STATE_BYTES: u64 = (size_of::<PoolState>() + 3 * ARC_COUNTS) as u64;
/// What a state's spots and ladders are counted at, where it carries them:
/// both, once worked out and again where an account it reads live moved
/// since, and their reference counts.
pub const LADDERS_BYTES: u64 = (size_of::<crate::state::Ladders>()
    + size_of::<crate::state::Priced>()
    + 2 * size_of::<[dad_search::market::Ladder; 2]>()
    + 4 * ARC_COUNTS) as u64;
/// What each account a state holds is counted at: its place in the
/// state's list, the account's bytes being the store's.
pub const BOUND_BYTES: u64 = size_of::<Bound>() as u64;
/// What each account a state's status rests on beside its list is
/// counted at: its address and its slot.
pub(crate) const REST_BYTES: u64 = size_of::<(Address, u64)>() as u64;

/// **What `state` is counted at**: [`STATE_BYTES`], [`BOUND_BYTES`] for
/// each account it holds, [`REST_BYTES`] for each its status rests on
/// beside them, [`LADDERS_BYTES`] where it carries ladders, and its pool:
/// as it is laid out, and what it worked out of its accounts
/// ([`dad_venue::Pool::prepared_bytes`]).
pub(crate) fn state_bytes(state: &PoolState) -> u64 {
    let ladders = if state.ladder.is_some() {
        LADDERS_BYTES
    } else {
        0
    };
    STATE_BYTES
        .saturating_add(ladders)
        .saturating_add(BOUND_BYTES.saturating_mul(state.bound.len() as u64))
        .saturating_add(REST_BYTES.saturating_mul(state.rests.len() as u64))
        .saturating_add(size_of_val(&*state.pool) as u64)
        .saturating_add(state.pool.prepared_bytes())
}

/// The part the pools are: the state tier.
pub const POOLS: PartSpec = PartSpec {
    name: "index.pools",
    tier: Tier::State,
    bound: Bytes::Rest,
};
/// The part the pools' states are: the state tier.
pub const STATES: PartSpec = PartSpec {
    name: "index.states",
    tier: Tier::State,
    bound: Bytes::Rest,
};
/// The index's parts of the ledger, which a router declares among its own
/// ([`Index::new`]): its pools and states, its two memos, the coins
/// derived and the states kept of pools that stopped, the ranks of the
/// pairs of many pools ([`RANKS`](crate::RANKS)), the states kept
/// before a trade ([`BEFORE`](crate::BEFORE)), the tables that judge
/// their order ([`BEFORE_WAITS`](crate::BEFORE_WAITS)), and the crew that
/// runs ahead of an ask ([`AHEAD`](crate::AHEAD)).
pub const PARTS: [PartSpec; 8] = [
    POOLS,
    STATES,
    crate::memo::DERIVED,
    crate::stopped::STOPPED,
    crate::ranks::RANKS,
    crate::before::BEFORE,
    crate::before::BEFORE_WAITS,
    crate::crew::AHEAD,
];

/// **How long a pair migrates**, in slots, unless it has a market again
/// before ([`IndexSettings::stopped_slots`]).
pub const STOPPED_SLOTS: u64 = 1_500;

/// The bounds, in microseconds, of what a write takes to be seen
/// ([`Index::report`]).
pub const WRITE_TO_QUOTE_US: [u64; 14] = [
    1, 2, 5, 10, 20, 50, 100, 200, 500, 1_000, 2_000, 5_000, 10_000, 100_000,
];

/// **What the index is set with.**
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexSettings {
    /// The mints most routes cross, the first three the core ones: busy
    /// whatever their count, numbered first.
    pub hubs: Vec<Address>,
    /// How long, in slots, a pair migrates from the stop of a pool its
    /// coin derives, unless it has a market again before; [`STOPPED_SLOTS`]
    /// by default.
    pub stopped_slots: u64,
    /// The most pools the store forgot whose addresses it keeps;
    /// [`FORGOT`](crate::FORGOT) by default, a test's own lower.
    pub forgot: usize,
    /// Whether each busy mint keeps what its pools with each neighbour pay
    /// ([`Market::rates`](dad_search::market::Market::rates)); off by
    /// default, and a search then tries the hubs between two busy mints.
    pub rates: bool,
    /// The most pools published again at once for one write of an account
    /// that is not their own; [`MOVED_MOST`](crate::MOVED_MOST) by default,
    /// a test's own lower.
    pub moved_most: usize,
    /// How long the writer works out what pools pay, a slot, for the busy
    /// mints' rates: past it the rest is left for the next slot, each
    /// counted as paying anything until then. No bound by default, so that
    /// what a slot leaves is the same on any machine; a router sets one
    /// ([`RATES_TIME`](crate::RATES_TIME)).
    pub rates_time: Duration,
}

impl Default for IndexSettings {
    fn default() -> IndexSettings {
        IndexSettings {
            hubs: Vec::new(),
            stopped_slots: STOPPED_SLOTS,
            forgot: crate::listed::FORGOT,
            rates: false,
            moved_most: crate::apply::MOVED_MOST,
            rates_time: Duration::MAX,
        }
    }
}

/// The ledger the index counts its parts in, and the parts.
pub(crate) struct Counted {
    pub(crate) ledger: Arc<Ledger>,
    pub(crate) pools: PartId,
    pub(crate) states: PartId,
    pub(crate) ranks: PartId,
    pub(crate) ahead: PartId,
}

/// **The index.** See the [crate](crate).
pub struct Index {
    pub(crate) registry: Arc<Registry>,
    pub(crate) reads: Arc<Reads>,
    pub(crate) counted: Option<Counted>,
    pub(crate) dir: Arc<dyn Directory>,
    pub(crate) hubs: Vec<MintId>,
    /// Whether states carry ladders ([`IndexSettings::rates`]): where not,
    /// a ladder is answered none without reading the pool.
    pub(crate) ladders: bool,
    /// Each pool's place, by its number.
    pub(crate) pools: Slab<PoolCell>,
    pub(crate) pool_count: AtomicU32,
    /// The pools behind the gate for a write of a slot the chain left, as
    /// last counted when the slots left changed.
    pub(crate) fork_gated: AtomicU64,
    /// Each mint's row, by its number.
    pub(crate) mints: Slab<MintRow>,
    pub(crate) mint_count: AtomicU32,
    pub(crate) keys: Keys,
    pub(crate) pairs: Cell<Published>,
    /// The middles of each two busy mints that keep rates
    /// ([`Market::middles_of`](dad_search::market::Market::middles_of)),
    /// the smaller number first.
    pub(crate) middles: Cell<crate::near::MiddleBooks>,
    pub(crate) clock: Cell<Clock>,
    pub(crate) head: AtomicU64,
    /// [`Index::settle`] asked: the next boundary brings what is kept
    /// behind up to date.
    pub(crate) settle: AtomicBool,
    pub(crate) write_to_quote: Option<Histogram>,
    /// What the writer did for the busy mints' rates
    /// ([`Index::rates_work`]).
    pub(crate) rates_work: crate::near::RatesCounters,
    /// The coins requests derived ([`crate::memo`]).
    pub(crate) derived: crate::memo::Published,
    /// The states kept of pools that stopped, by pair ([`crate::stopped`]).
    pub(crate) stopped: Cell<crate::stopped::Pairs>,
    /// The coins that migrate, in order ([`crate::migrate`]).
    pub(crate) migrating: Cell<Vec<MintId>>,
    /// What requests hand the writer ([`crate::open`]).
    pub(crate) posts: crate::open::Posts,
    /// The accounts the index asks to be read ([`crate::mints`]).
    pub(crate) asked: crate::mints::Asked,
    /// What the writer says of the pools forgotten it keeps the addresses
    /// of ([`crate::listed`]).
    pub(crate) left: crate::listed::Left,
    /// The accounts pools read that changed length ([`crate::outgrown`]).
    pub(crate) outgrown: crate::outgrown::Noted,
    pub(crate) stopped_slots: u64,
    /// The pools asleep readers opened on their own threads, which the
    /// writer opens at its next boundary ([`crate::forget`]).
    pub(crate) wakes: Mutex<Vec<u32>>,
    /// The places whose lives are spent, waiting for the asks that began
    /// before to end ([`crate::grace`]), and those past the store's units
    /// ([`crate::cell`]).
    pub(crate) spent: AtomicU64,
    /// The asks that run, by era: what a spent place waits for.
    pub(crate) grace: crate::grace::Grace,
    pub(crate) past_units: AtomicU64,
    /// What the store's writes were when the writer last published a
    /// boundary ([`dad_store::Store::writes`]): a pool asleep is woken on
    /// a reader's thread only while they still are ([`Index::wake`]).
    pub(crate) moment: AtomicU64,
    /// The pairs of at least `RANKED` pools, as the writer counts them, and
    /// their ranks, as the ranker made them ([`crate::ranks`]).
    pub(crate) ranked: Cell<crate::ranks::Ranked>,
    pub(crate) ranks: Cell<crate::ranks::RankMap>,
    pub(crate) rank_missed: Counter,
    /// [`Index::settle`] asked: the next pass of the ranker ranks every
    /// pair that moved, however lately it was ranked.
    pub(crate) settle_ranks: AtomicBool,
    pub(crate) ranker_given: AtomicBool,
    /// The states kept before each publish of the pools kept
    /// ([`crate::before`]).
    pub(crate) befores: crate::before::Befores,
    /// The writer's side, until the follower takes it.
    writer: Mutex<Option<Graph>>,
    /// Who runs ahead of an ask ([`crate::crew`]).
    pub(crate) crew: crate::crew::Crewed,
}

impl Index {
    /// **An index of the venues of `registry`, following `store`**,
    /// holding no pool yet: its pools and states the parts [`POOLS`] and
    /// [`STATES`] of `ledger` (where it lacks them, nothing is counted),
    /// noting the pools it holds in `dir`. A state reads an account
    /// outside its list from `store`.
    pub fn new(
        registry: Arc<Registry>,
        store: Arc<Store>,
        ledger: Arc<Ledger>,
        dir: Arc<dyn Directory>,
        s: &IndexSettings,
    ) -> Arc<Index> {
        let memos = [crate::memo::DERIVED, crate::stopped::STOPPED]
            .map(|spec| ledger.part(spec.name).map(|part| (ledger.clone(), part)));
        let counted = match (
            ledger.part(POOLS.name),
            ledger.part(STATES.name),
            ledger.part(crate::ranks::RANKS.name),
            ledger.part(crate::crew::AHEAD.name),
        ) {
            (Some(pools), Some(states), Some(ranks), Some(ahead)) => Some(Counted {
                ledger,
                pools,
                states,
                ranks,
                ahead,
            }),
            _ => None,
        };
        Arc::new(Index::make(registry, store, counted, memos, dir, s))
    }

    fn make(
        registry: Arc<Registry>,
        store: Arc<Store>,
        counted: Option<Counted>,
        memos: [Option<(Arc<Ledger>, PartId)>; 2],
        dir: Arc<dyn Directory>,
        s: &IndexSettings,
    ) -> Index {
        let unbound = registry.venues().iter().map(|_| Counter::new()).collect();
        let befores = crate::before::Befores::new(counted.as_ref().map(|c| &c.ledger));
        let mut index = Index {
            registry,
            reads: Arc::new(Reads {
                store: store.clone(),
                live: Slab::new(),
                moved: Default::default(),
                covered_since: AtomicU64::new(0),
                reread_done_to: AtomicU64::new(0),
                unread_below: AtomicU64::new(0),
                dead: Cell::default(),
                any_dead: AtomicBool::new(false),
                raised: AtomicU64::new(0),
                unbound,
                ladders: AtomicU64::new(0),
                spots: AtomicU64::new(0),
            }),
            counted,
            dir,
            hubs: Vec::new(),
            ladders: s.rates,
            pools: Slab::new(),
            pool_count: AtomicU32::new(0),
            fork_gated: AtomicU64::new(0),
            mints: Slab::new(),
            mint_count: AtomicU32::new(0),
            keys: Keys::new(),
            pairs: Cell::default(),
            middles: Cell::default(),
            clock: Cell::default(),
            head: AtomicU64::new(0),
            settle: AtomicBool::new(false),
            // Bounds that go up: a histogram.
            write_to_quote: Histogram::new(&WRITE_TO_QUOTE_US).ok(),
            rates_work: crate::near::RatesCounters::default(),
            derived: crate::memo::Published::new(),
            stopped: Cell::default(),
            migrating: Cell::default(),
            posts: crate::open::Posts::default(),
            asked: crate::mints::Asked::default(),
            left: crate::listed::Left::default(),
            outgrown: crate::outgrown::Noted::default(),
            stopped_slots: s.stopped_slots,
            wakes: Mutex::new(Vec::with_capacity(crate::forget::WAKES)),
            moment: AtomicU64::new(u64::MAX),
            spent: AtomicU64::new(0),
            grace: crate::grace::Grace::default(),
            past_units: AtomicU64::new(0),
            ranked: Cell::default(),
            ranks: Cell::default(),
            rank_missed: Counter::new(),
            settle_ranks: AtomicBool::new(false),
            ranker_given: AtomicBool::new(false),
            befores,
            writer: Mutex::new(None),
            crew: crate::crew::Crewed::default(),
        };
        let mut graph = Graph::new(&index, &store, &s.hubs, memos);
        graph.forgot_bound = s.forgot;
        graph.rates = s.rates;
        graph.moved_most = s.moved_most;
        graph.rates_time = s.rates_time;
        // Said from the start, not from the first pool forgotten.
        index.forgot_bound(s.forgot);
        index.hubs = (0..s.hubs.len() as u32).map(MintId).collect();
        index.writer = Mutex::new(Some(graph));
        index
    }

    /// **Its follower**, the first time it is asked for; `None` after.
    pub fn follower(self: &Arc<Self>) -> Option<IndexFollower> {
        let graph = self
            .writer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()?;
        Some(IndexFollower {
            index: self.clone(),
            graph,
            wants: Vec::new(),
            aged_at: u64::MAX,
        })
    }

    /// **An index of what `store` holds**, counted in no ledger and noted
    /// nowhere, with no hubs: every account it holds told to the index in
    /// the order of their addresses, as the writer's loop would tell them,
    /// then one boundary. A pool whose module refuses to open it now is
    /// not held, where an index that followed the store keeps its last
    /// state. It wants nothing of the store: its follower is its own, to
    /// follow the store on from there.
    pub fn from_store(store: &Arc<Store>, r: Arc<Registry>) -> Index {
        let index = Index::make(
            r,
            store.clone(),
            None,
            [None, None],
            Arc::new(Unnoted),
            &IndexSettings::default(),
        );
        let mut graph = index
            .writer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(graph) = graph.as_mut() {
            let mut wants = Vec::new();
            for key in store.keys() {
                if let Got::Present(account, ..) = store.get(&key) {
                    graph.written(
                        &index,
                        store,
                        key,
                        &account.owner,
                        &account.data,
                        &mut wants,
                    );
                }
                wants.clear();
            }
            graph.boundary(&index, store, false, &mut wants);
        }
        *index.writer.lock().unwrap_or_else(PoisonError::into_inner) = graph;
        // The moment rebuilt is the store's as it is now.
        index.moment.store(store.writes(), Ordering::Release);
        index
    }

    /// Asks the next boundary to bring up to date what the writer keeps
    /// behind: the neighbours of every busy mint, whatever their age; and
    /// the ranker's next pass every pair whose pools moved, however lately
    /// it was ranked ([`Ranker::pass`](crate::Ranker::pass)).
    pub fn settle(&self) {
        self.settle.store(true, Ordering::Relaxed);
        self.settle_ranks.store(true, Ordering::Release);
    }

    /// **The reads of an account outside a state's list** by the pools of
    /// `venue` since the start: each one a module's `reads` did not name,
    /// answered from the store.
    pub fn unbound_reads(&self, venue: VenueIx) -> u64 {
        self.reads
            .unbound
            .get(usize::from(venue.0))
            .map_or(0, Counter::get)
    }

    /// **Whether the gate is up**, as last published: a hole's repair
    /// runs, or a slot the chain left is not read again yet. While it is
    /// down no pool is behind it.
    pub fn gate_up(&self) -> bool {
        self.reads.lowered().is_none()
    }

    /// **The pools behind the gate for a write of a slot the chain left**,
    /// as counted when the slots left last changed: their quotes are
    /// refused (`reread_gate`) until what the fork wrote is read again or
    /// written over by the fork the chain took.
    pub fn fork_gated(&self) -> u64 {
        self.fork_gated.load(Ordering::Relaxed)
    }

    pub(crate) fn pool_count(&self, n: u32) {
        self.pool_count.store(n, Ordering::Release);
    }

    pub(crate) fn mint_count(&self, n: u32) {
        self.mint_count.store(n, Ordering::Release);
    }

    /// The address of the mint `mint`; the default where it has none.
    pub(crate) fn mint_key(&self, mint: MintId) -> Address {
        self.mints
            .get(mint.0)
            .and_then(|row| row.key.get().copied())
            .unwrap_or_default()
    }

    /// The state published at the place `at`, of whatever pool it holds:
    /// none for a pool asleep. What reads it checks the pool's address.
    pub(crate) fn state(&self, at: u32) -> Option<Arc<PoolState>> {
        self.pools.get(at).and_then(PoolCell::load)
    }

    /// **The number readers know the pool at the place `id` by**, in the
    /// place's life now ([`crate::cell::number`]): what the writer lists.
    pub(crate) fn number(&self, id: dad_search::market::PoolId) -> dad_search::market::PoolId {
        let life = self
            .pools
            .get(id.0)
            .map_or(0, |cell| cell.life.load(Ordering::Relaxed));
        crate::cell::number(id.0, life)
    }
}

/// The directory of a rebuild: it keeps nothing.
struct Unnoted;

impl Directory for Unnoted {
    fn pools_of(
        &self,
        _mint: &Address,
        _pair: Option<&Address>,
        out: &mut Vec<PoolNote>,
    ) -> Result<(), DirectoryError> {
        out.clear();
        Ok(())
    }

    fn note(&self, _n: &PoolNote) -> Result<(), DirectoryError> {
        Ok(())
    }

    fn forget(&self, _pool: &Address) -> Result<(), DirectoryError> {
        Ok(())
    }

    fn stats(&self) -> DirectoryStats {
        DirectoryStats::default()
    }
}

/// **A reader's hold on one pool state of the [`Index`]**: the state stays
/// whole while it lasts, whatever the index publishes meanwhile. It is
/// lent, with no count every reader of the pool writes, and let go soon:
/// whoever keeps it past a quote keeps it as its own
/// ([`IndexPin::kept`]).
pub struct IndexPin {
    hold: Hold,
    /// The gate read before the state was loaded holds it back, whatever
    /// it says at the price.
    gated: bool,
}

/// How a pin holds its state.
enum Hold {
    /// Lent by its place ([`dad_cells::Cell::lend`]).
    Lent(Lent<PoolState>),
    /// A reference of its own: a state opened for this reader, or one
    /// kept.
    Kept(Arc<PoolState>),
}

impl IndexPin {
    pub(crate) fn lent(state: Lent<PoolState>) -> IndexPin {
        IndexPin {
            hold: Hold::Lent(state),
            gated: false,
        }
    }

    pub(crate) fn own(state: Arc<PoolState>) -> IndexPin {
        IndexPin {
            hold: Hold::Kept(state),
            gated: false,
        }
    }

    /// The same pin, held back where `gated`.
    pub(crate) fn gated(self, gated: bool) -> IndexPin {
        IndexPin { gated, ..self }
    }

    #[inline]
    pub(crate) fn state(&self) -> &PoolState {
        match &self.hold {
            Hold::Lent(state) => state,
            Hold::Kept(state) => state,
        }
    }

    /// The same hold, with a reference of its own: what is kept past a
    /// quote.
    pub fn kept(self) -> IndexPin {
        let gated = self.gated;
        match self.hold {
            Hold::Lent(state) => IndexPin::own(Lent::kept(state)).gated(gated),
            Hold::Kept(_) => self,
        }
    }

    /// **The accounts the state reads**, the pool's own among them, in
    /// the order of the addresses: those it holds by value, reads live,
    /// holds as absent, or misses. What whoever follows the pool by
    /// address asks a feed for.
    pub fn keys(&self) -> impl Iterator<Item = Address> + '_ {
        self.state().bound.iter().map(|bound| bound.key)
    }

    /// The pool's address.
    pub fn key(&self) -> Address {
        self.state().key
    }

    /// **The slot from which the pool wants the account it misses** (see
    /// [`Status::Missing`](dad_search::market::Status::Missing)): its own
    /// account's slot in the state that first said it, where the feed's
    /// write of that account published it, carried while each state after
    /// says it of the same account; for a pool opened another way or asleep
    /// and opened again, the store's head then where past that; `u64::MAX`
    /// for a pool asleep woken for a request (wanted from the boundary
    /// that publishes it). 0 where it misses none, and in a stand-in for a
    /// pool asleep not held.
    pub fn missing_since(&self) -> u64 {
        self.state().missing_since
    }

    /// **The slot the state is of**: the oldest among the accounts it
    /// holds by value, as [`Held::state_slot`] says it, read without
    /// working out the state's status.
    pub fn state_slot(&self) -> u64 {
        self.state().state_slot
    }

    /// The two mints of the pool's pair, base then quote.
    pub fn mints(&self) -> [Address; 2] {
        let pair = self.state().pool.pair();
        [pair.base.mint, pair.quote.mint]
    }
}

impl Pinned for IndexPin {
    #[inline]
    fn held(&self) -> Held<'_> {
        let state = self.state();
        Held {
            pool: &*state.pool,
            venue: state.venue,
            accounts: state,
            key: state.key,
            text: &state.text,
            order: state.order,
            state_slot: state.state_slot,
            status: match self.gated {
                false => state.status(),
                true => state.status_gated(),
            },
        }
    }
}

/// **How many times a boundary publishes again what its wants made the
/// store hold** (balances that waited for a unit to want their account):
/// a pool's vault comes, and what the pool then reads past it.
const WANT_ROUNDS: usize = 3;

/// **The index's follower**: the index's side of the writer's loop
/// ([`Index::follower`]).
pub struct IndexFollower {
    index: Arc<Index>,
    graph: Graph,
    /// What the index wants of the store, handed to the writer at once.
    wants: Vec<Want>,
    /// The bucket of slots the age of the least fresh state was last
    /// reported at.
    aged_at: u64,
}

impl IndexFollower {
    /// **What the writer's places and entries hold**, as the part of the
    /// pools counts them beside what is kept of pools asleep and the maps
    /// of pairs and of pools forgotten: each place its list of entries has
    /// room for, whether a pool holds it or not, with its cell
    /// ([`POOL_BYTES`]); what each entry holds past its place; and
    /// [`POOL_ID_BYTES`](crate::POOL_ID_BYTES) for each address with a
    /// pool's number, in the map of numbers and the set of readers.
    pub fn held(&self) -> u64 {
        self.graph.own_bytes()
    }

    /// What the index wants of the store, and what its states are now
    /// counted at, told to the store. An account a want made the store
    /// hold as an image of the balances of it that waited for a unit to
    /// want it ([`Writer::put_balance`]) is as a write of it: what reads
    /// it is published again. Whether one was.
    fn want(&mut self, w: &mut Writer<'_>) -> bool {
        let mut came = false;
        for (key, unit, class) in self.wants.drain(..) {
            let was = w.store().partial(&key);
            w.want(key, unit, class);
            if !was && w.store().partial(&key) {
                self.graph.balance(&key);
                came = true;
            }
        }
        // Then the rows of the accounts let go, but those wanted again.
        let graph = &mut self.graph;
        for key in graph.unwants.drain(..) {
            if !graph.alone.contains_key(&key) {
                w.unwant(&key);
            }
        }
        // And where the pools of the coins the memo let go are not.
        let gone = self.graph.memo.take_gone();
        if !gone.is_empty() {
            w.forget_absences(gone.iter());
        }
        for (unit, bytes) in self.graph.states.drain(..) {
            w.state(unit, bytes);
        }
        came
    }
}

/// **Whether `tx` may have written the bytes of the account at `place` of
/// its keys**: the runtime lets the program that owns an account write it,
/// and no other, and a program writes only what its call was given. An
/// arbitrage that takes the accounts of ten pools writable and trades on
/// one leaves nine as they were, and its write of those never comes. Where
/// the account is not held, or the source told no instruction, it may.
fn may_write(tx: &TxSeen, place: usize, store: &Store) -> bool {
    let Got::Present(account, ..) = store.get(&tx.keys[place]) else {
        return true;
    };
    tx.instructions.is_empty()
        || tx.instructions.iter().any(|ix| {
            tx.keys.get(usize::from(ix.program)) == Some(&account.owner)
                && ix.accounts.iter().any(|at| usize::from(*at) == place)
        })
}

impl Follower for IndexFollower {
    fn role(&self, write: &AccountWrite) -> Option<Role> {
        self.graph
            .registry
            .roles(&write.owner, &write.data)
            .next()
            .map(|(_, role)| role)
    }

    fn written(&mut self, w: &mut Writer<'_>, put: &Put, write: &AccountWrite) {
        self.graph.before.saw(write.slot, write.cause);
        if !put.changed() {
            if matches!(put, Put::Older(_)) && self.graph.kept_reads(&self.index, &write.key) {
                self.graph.before.older(&self.index, write.slot, write.key);
            }
            return;
        }
        // A write that moved a mint, or an account pools read as shared:
        // what the self-check judges a fill of its slot on.
        if let Some(cell) = self.graph.shared.moved(&self.index.reads, write) {
            self.index
                .befores
                .shared_wrote(write.slot, write.cause, cell);
        }
        self.graph.written(
            &self.index,
            w.store(),
            write.key,
            &write.owner,
            &write.data,
            &mut self.wants,
        );
        self.want(w);
    }

    fn transaction(&mut self, w: &mut Writer<'_>, tx: &TxSeen) {
        let mut cause = [0u8; 8];
        cause.copy_from_slice(&tx.signature[..8]);
        self.graph
            .before
            .saw_tx(&self.index, tx.slot, cause, tx.index);
        // A failed transaction writes nothing of a pool, nor does one that
        // never hands its account to the program that owns it.
        if tx.ok {
            let taken = tx.keys.iter().zip(&tx.writable).enumerate();
            for (place, (key, _)) in taken.filter(|(_, (_, w))| **w) {
                if self.index.befores.keeps(key)
                    && self.graph.pool_ids.contains_key(key)
                    && may_write(tx, place, w.store())
                {
                    self.graph.before.wrote(tx.slot, cause, *key);
                }
            }
        }
        for b in &tx.balances {
            self.graph.balance(&b.account);
        }
    }

    fn boundary(&mut self, w: &mut Writer<'_>) {
        self.graph
            .boundary(&self.index, w.store(), false, &mut self.wants);
        self.graph.before.told(&self.index);
        // A pool first opened wants what it read as not held; where the
        // store held balances of it that waited, a want puts them, and the
        // pool is published again on them before the boundary ends, as a
        // pool whose account names its vaults finds them wanted at its
        // own write. A few rounds at most: each wants what the last read.
        for _ in 0..WANT_ROUNDS {
            if !self.want(w) {
                break;
            }
            self.graph
                .boundary(&self.index, w.store(), false, &mut self.wants);
            self.graph.before.told(&self.index);
        }
        // How old the least fresh state is, once a bucket of slots.
        let bucket = w.store().head() / 64;
        if bucket != self.aged_at {
            self.aged_at = bucket;
            if let (Some(c), Some(age)) = (&self.index.counted, w.oldest(dad_store::Class::State)) {
                c.ledger.oldest(c.states, age);
            }
        }
        // Last: what the store's writes are at the moment published.
        self.index
            .moment
            .store(w.store().writes(), Ordering::Release);
    }

    fn forget(&mut self, store: &Store, victim: Evicted) -> Freed {
        // A far array's or an account's readers are republished at the
        // next boundary; a state or a whole pool goes now.
        self.graph.forget(&self.index, store, &victim)
    }
}

/// What the index's tests are made of: the kit's venues, a store and an
/// index on one ledger, and the writes the loop would make.
#[cfg(test)]
pub(crate) mod kit {
    use std::sync::Arc;

    use dad_budget::{Bound, Ledger, Limit, PartSpec, Tier, GIB};
    use dad_cold::memory::{MemoryDirectory, PART as NOTES};
    use dad_ingest::{AccountWrite, Follower, SlotSeen, SlotStatus, WriteOrder, Writer};
    use dad_search::market::{Market, Pinned, PoolId, Status};
    use dad_store::{Origin, Store};
    use dad_testkit::accounts::{address, Chain};
    use dad_testkit::vaults::VaultsSpec;
    use dad_testkit::{KIT_CURVE, KIT_VAULTS, KIT_WALK};
    use dad_venue::{Account, Address, Registry, Venue};

    use crate::apply::Graph;
    use crate::{Index, IndexFollower, IndexSettings};

    pub(crate) fn registry() -> Arc<Registry> {
        Arc::new(
            Registry::new([
                &KIT_CURVE as &'static dyn Venue,
                &KIT_VAULTS as &'static dyn Venue,
                &KIT_WALK as &'static dyn Venue,
            ])
            .unwrap(),
        )
    }

    pub(crate) fn mint(n: usize) -> Address {
        address(&format!("mint {n:04}"))
    }

    /// Made-up pool addresses whose texts are in no order of `n`.
    pub(crate) fn pool_key(n: usize) -> Address {
        address(&format!("{:04} pool", (n * 7_919) % 10_000))
    }

    /// A store and an index of the kit's venues counted in one ledger, a
    /// directory in memory, and the directory.
    pub(crate) fn parts() -> (Arc<Store>, Arc<Index>, Arc<MemoryDirectory>) {
        parts_of(&IndexSettings::default(), None, registry())
    }

    /// The same, the index of `r` set with `s`, and the state tier bounded
    /// at `state` bytes where it is given.
    pub(crate) fn parts_of(
        s: &IndexSettings,
        state: Option<u64>,
        r: Arc<Registry>,
    ) -> (Arc<Store>, Arc<Index>, Arc<MemoryDirectory>) {
        let mut specs = dad_store::PARTS.to_vec();
        specs.extend(crate::PARTS);
        let limit = state.map(|state| {
            let budget = Limit::from_bytes(GIB).unwrap().budget();
            // What the fixed parts and the memos take of the budget is not
            // the state tier's.
            let fixed: u64 = specs
                .iter()
                .filter_map(|s| match s.bound {
                    Bound::Bytes(b) => Some(b),
                    Bound::Share { bps, .. } => Some(budget * u64::from(bps) / 10_000),
                    _ => None,
                })
                .sum();
            specs.push(PartSpec {
                name: "test.filler",
                tier: Tier::Fixed,
                bound: Bound::Bytes(budget - fixed - state),
            });
            Limit::from_bytes(GIB).unwrap()
        });
        let (ledger, _) = Ledger::new(limit, &specs).unwrap();
        let ledger = Arc::new(ledger);
        // The notes in a ledger of their own: a bound on the state tier
        // leaves no room for a memo.
        let (notes, ids) = Ledger::new(None, &[NOTES]).unwrap();
        let dir = Arc::new(MemoryDirectory::new(Arc::new(notes), ids[0]));
        let store = Arc::new(Store::new(ledger.clone(), &[], 4));
        let index = Index::new(r, store.clone(), ledger, dir.clone(), s);
        (store, index, dir)
    }

    pub(crate) fn write(key: Address, account: &Account, slot: u64) -> AccountWrite {
        AccountWrite {
            key,
            owner: account.owner,
            lamports: account.lamports,
            data: account.data.clone(),
            slot,
            order: WriteOrder::UNKNOWN,
            cause: None,
        }
    }

    /// The account of `key` in `chain`; one of no lamports where the chain
    /// has none: its absence.
    pub(crate) fn account_of(chain: &Chain, key: &Address) -> Account {
        match dad_venue::Accounts::get(chain, key) {
            dad_venue::Held::Present(account) => account,
            _ => Account {
                data: Vec::new().into(),
                owner: Address::default(),
                lamports: 0,
            },
        }
    }

    /// Writes `keys` of `chain` at `slot`, as the loop does, with no
    /// boundary.
    pub(crate) fn put(
        w: &mut Writer<'_>,
        f: &mut IndexFollower,
        chain: &Chain,
        keys: &[Address],
        slot: u64,
    ) {
        for key in keys {
            let write = write(*key, &account_of(chain, key), slot);
            let role = f.role(&write);
            let put = w.put(write.clone(), role, Origin::Feed);
            f.written(w, &put, &write);
        }
    }

    /// Writes `keys` of `chain` at `slot`, as the loop does, then a
    /// boundary.
    pub(crate) fn feed(
        w: &mut Writer<'_>,
        f: &mut IndexFollower,
        chain: &Chain,
        keys: &[Address],
        slot: u64,
    ) {
        put(w, f, chain, keys, slot);
        w.slot(&SlotSeen {
            slot,
            parent: None,
            status: SlotStatus::Processed,
        });
        f.boundary(w);
    }

    /// What the writer keeps.
    pub(crate) fn graph(f: &IndexFollower) -> &Graph {
        &f.graph
    }

    /// Lets the state of the pool numbered `at` go, as the store making
    /// room does.
    pub(crate) fn sleep(f: &mut IndexFollower, index: &Index, at: u32) {
        assert!(f.graph.sleep(index, PoolId(at)) > 0, "asleep");
    }

    /// A pool's accounts as the feed brings them: its own first, then its
    /// vaults and mints.
    pub(crate) fn accounts_of(spec: &VaultsSpec) -> Vec<Address> {
        let s = &spec.state;
        vec![spec.key, s.base_vault, s.quote_vault, s.base, s.quote]
    }

    pub(crate) fn status(index: &Index, key: &Address) -> Option<Status> {
        state_slot(index, key).map(|(status, _)| status)
    }

    /// What the index says of the pool at `key`, and the slot of its state.
    pub(crate) fn state_slot(index: &Index, key: &Address) -> Option<(Status, u64)> {
        (0..index.pool_count.load(std::sync::atomic::Ordering::Relaxed))
            .filter_map(|p| index.pool(PoolId(p)))
            .find(|pin| pin.held().key == *key)
            .map(|pin| (pin.held().status.clone(), pin.held().state_slot))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use dad_budget::Ledger;
    use dad_cold::memory::{MemoryDirectory, PART as NOTES};
    use dad_cold::Directory;
    use dad_ingest::{
        inbox, queue, run, Event, Follower, Gap, GapCause, Pushed, SessionOpened, Sink, SlotSeen,
        SlotStatus, Stop, QUEUE_BYTES,
    };
    use dad_search::market::{Edges, Market, MintId, Pinned, Status, BUSY};
    use dad_store::{Class, Evicted, Origin, Put, Store, UnitId};
    use dad_testkit::accounts::{address, Chain};
    use dad_testkit::vaults::{self, VaultsSpec};
    use dad_testkit::walk::{array_of, WalkSpec};
    use dad_testkit::KIT_VAULTS;
    use dad_venue::{
        Accounts, Address, Candidate, Clock, Decline, Info, Leg, LegReq, Named, Pair, Pool, Query,
        Quoted, Refusal, Registry, Role, Row, Venue, Walk,
    };

    use super::kit::*;
    use crate::model::Model;
    use crate::{Index, IndexSettings};

    /// The number of the pool at `key`.
    pub(super) fn pool_of(index: &Index, key: &Address) -> dad_search::market::PoolId {
        (0..index.pool_count.load(std::sync::atomic::Ordering::Relaxed))
            .map(dad_search::market::PoolId)
            .find(|p| index.pool(*p).is_some_and(|pin| pin.held().key == *key))
            .unwrap()
    }

    fn texts(index: &Index, edges: &Edges) -> Vec<String> {
        edges
            .iter()
            .map(|e| index.pool(e.pool).unwrap().held().text.to_string())
            .collect()
    }

    /// The model's census of what `store` holds, every account a pool's
    /// told to it in the order of the addresses.
    fn model_of(store: &Store) -> crate::Census {
        let mut model = Model::new(registry());
        for key in store.keys() {
            if let dad_store::Got::Present(a, ..) = store.get(&key) {
                model.written(key, &a.owner, &a.data);
            }
        }
        model.publish(store);
        model.census(store)
    }

    /// **The index follows the store write by write**: pools put between
    /// their mints in the order of their texts as their accounts come,
    /// what each lacks named, a state's slot the oldest of its accounts
    /// that move, a pool closed let go, a refused one kept out of every
    /// list with its last state; and at every step it equals its rebuild
    /// from the store and the model's.
    #[test]
    fn the_index_follows_the_store_and_equals_its_rebuild() {
        let (store, index, dir) = parts();
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        assert!(index.follower().is_none(), "one follower");
        let (a, b, c) = (mint(1), mint(2), mint(3));
        let mut chain = Chain::new();
        let deep = VaultsSpec::new(pool_key(1), a, b, [9_000_000, 1_000]);
        let shallow = VaultsSpec::new(pool_key(2), c, a, [1_000, 5_000]);
        let short = VaultsSpec::new(pool_key(3), a, mint(4), [7, 7]);
        for spec in [&deep, &shallow, &short] {
            spec.put(&mut chain);
        }
        let rebuilt = |store: &Arc<Store>| Index::from_store(store, registry()).digest();

        let mut keys = accounts_of(&deep);
        keys.extend(accounts_of(&shallow));
        // The third pool's own account, and not one of its vaults.
        keys.extend([
            short.key,
            short.state.base_vault,
            short.state.base,
            short.state.quote,
        ]);
        feed(&mut w, &mut f, &chain, &keys, 10);
        let ia = index.mint(&a).unwrap();
        let mut edges = Edges::new();
        assert_eq!(index.edges(ia, &mut edges), 3);
        let listed = texts(&index, &edges);
        let mut sorted = listed.clone();
        sorted.sort();
        assert_eq!(listed, sorted, "in the order of their texts");
        assert_eq!(status(&index, &deep.key), Some(Status::Trades));
        assert_eq!(
            status(&index, &short.key),
            Some(Status::Missing(short.state.quote_vault))
        );
        let pin = index.pool(edges[0].pool).unwrap();
        assert_eq!(pin.held().state_slot, 10);
        // Read without the status: the same slot, the pool's address,
        // its two mints, and its own account among what it reads.
        assert_eq!((pin.state_slot(), pin.key()), (10, pin.held().key));
        let pair = pin.held().pool.pair();
        assert_eq!(pin.mints(), [pair.base.mint, pair.quote.mint]);
        assert!(pin.mints().contains(&a));
        let reads: Vec<Address> = pin.keys().collect();
        assert!(reads.contains(&pin.key()) && reads.is_sorted());
        assert_eq!(
            (index.head(), index.mint_info(ia).mint.map(|m| m.decimals)),
            (10, Ok(6))
        );
        // Deepest first: the deep pool holds 9,000,000 of `a`.
        let mut near = [MintId::default(); 4];
        assert_eq!(index.near(ia, &mut near), 3);
        assert_eq!(near[0], index.mint(&b).unwrap());
        assert_eq!(index.digest(), rebuilt(&store));
        assert_eq!(index.census(), model_of(&store));
        // Each pool held was noted, with what its state reads.
        let mut notes = Vec::new();
        dir.pools_of(&a, None, &mut notes).unwrap();
        assert_eq!(notes.len(), 3);

        // The missing vault comes: it trades.
        let epoch = index.epoch(ia);
        feed(&mut w, &mut f, &chain, &[short.state.quote_vault], 11);
        // Its own account and one vault of 10, the other of 11; its mints
        // do not count.
        assert_eq!(state_slot(&index, &short.key), Some((Status::Trades, 10)));
        assert_ne!(index.epoch(ia), epoch);
        assert_eq!(index.digest(), rebuilt(&store));

        // A state held stays whole while the index publishes another.
        let held = index.pool(edges[0].pool).unwrap();
        let slot = held.held().state_slot;
        let deeper = VaultsSpec {
            reserves: [1, 1],
            ..deep
        };
        deeper.put(&mut chain);
        feed(&mut w, &mut f, &chain, &[deep.state.base_vault], 12);
        assert_eq!(held.held().state_slot, slot);

        // Bytes its module refuses: refused, in no list, its last state.
        let garbage = dad_testkit::accounts::account(vaults::PROGRAM, vec![9; vaults::LEN], 1);
        chain.put(shallow.key, garbage);
        feed(&mut w, &mut f, &chain, &[shallow.key], 13);
        assert!(matches!(
            status(&index, &shallow.key),
            Some(Status::Refused(_))
        ));
        assert_eq!(index.edges(ia, &mut edges), 2);
        assert_eq!(index.edges(index.mint(&c).unwrap(), &mut edges), 0);

        // Closed: let go, out of every list.
        chain.gone(deep.key);
        feed(&mut w, &mut f, &chain, &[deep.key], 14);
        assert_eq!(status(&index, &deep.key), None);
        assert_eq!(index.edges(ia, &mut edges), 1);
        assert_eq!(index.pair(ia, index.mint(&b).unwrap(), &mut edges), 0);

        // The rebuild holds no last state of a refused pool; with its
        // bytes back the two are one again.
        shallow.put(&mut chain);
        feed(&mut w, &mut f, &chain, &accounts_of(&shallow), 21);
        assert_eq!(status(&index, &shallow.key), Some(Status::Trades));
        assert_eq!(index.digest(), rebuilt(&store));
        assert_eq!(index.census(), model_of(&store));
        assert_ne!(index.digest(), [0; 32]);
    }

    /// The index behind the writer's loop: what the feed pushed, published
    /// at the boundaries the loop tells.
    #[test]
    fn the_index_is_published_by_the_loop() {
        let (store, index, _) = parts();
        let (a, b) = (mint(1), mint(2));
        let mut chain = Chain::new();
        let spec = VaultsSpec::new(pool_key(1), a, b, [1_000_000, 1_000_000]);
        spec.put(&mut chain);
        let (queue, mut sink) = queue(QUEUE_BYTES);
        let (inbox, _poster) = inbox();
        assert_eq!(
            sink.push(Event::Slot(SlotSeen {
                slot: 30,
                parent: None,
                status: SlotStatus::Processed,
            })),
            Pushed::Taken
        );
        for key in accounts_of(&spec) {
            let mut write = write(key, &account_of(&chain, &key), 30);
            write.cause = Some([1; 8]);
            assert_eq!(sink.push(Event::Account(write)), Pushed::Taken);
        }
        // A new session, replaying from past the head (else its first
        // slot is a hole), then a slot that moves the head with nothing
        // pending: published, though nothing is written.
        for e in [
            Event::Opened(SessionOpened {
                session: 2,
                replays_from: Some(31),
            }),
            Event::Slot(SlotSeen {
                slot: 41,
                parent: None,
                status: SlotStatus::Processed,
            }),
        ] {
            assert_eq!(sink.push(e), Pushed::Taken);
        }
        drop(sink);
        let follower = index.follower().unwrap();
        let stopped = run(queue, inbox, store.writer().unwrap(), follower, Stop::new());
        assert_eq!(
            stopped.boundaries, 3,
            "the head at 30, the transaction, the head at 41"
        );
        assert_eq!((index.head(), store.head()), (41, 41));
        let ia = index.mint(&a).unwrap();
        assert_eq!(
            index.pair(ia, index.mint(&b).unwrap(), &mut Edges::new()),
            1
        );
        assert_eq!(status(&index, &spec.key), Some(Status::Trades));
        assert_eq!(
            index.digest(),
            Index::from_store(&store, registry()).digest()
        );
        assert_eq!(index.clock(), store.clock());
    }

    /// Pushes `events` into a queue, closes it, and runs the loop on
    /// `store` with the index's follower.
    fn through_the_loop(store: &Store, index: &Arc<Index>, events: Vec<Event>) -> u64 {
        let (queue, mut sink) = queue(QUEUE_BYTES);
        let (inbox, _poster) = inbox();
        for e in events {
            assert_eq!(sink.push(e), Pushed::Taken);
        }
        drop(sink);
        let follower = index.follower().unwrap();
        run(queue, inbox, store.writer().unwrap(), follower, Stop::new()).boundaries
    }

    /// **A gap through the loop**: the feed brings a pool, then says it
    /// lost what came after, and nothing more. The pool is behind its
    /// gate: what the store holds of it was written before the slot the
    /// store follows the chain from again. So with the pool's transaction
    /// pending when the gap comes, whose own boundary carries the
    /// coverage, and with the session closed first, nothing pending.
    #[test]
    fn a_gap_through_the_loop_gates_the_pool() {
        for closed_first in [false, true] {
            let (store, index, _) = parts();
            let mut chain = Chain::new();
            let spec = VaultsSpec::new(pool_key(1), mint(1), mint(2), [1_000_000, 1_000_000]);
            spec.put(&mut chain);
            let mut events = vec![Event::Slot(SlotSeen {
                slot: 30,
                parent: None,
                status: SlotStatus::Processed,
            })];
            for key in accounts_of(&spec) {
                let mut write = write(key, &account_of(&chain, &key), 30);
                write.cause = Some([1; 8]);
                events.push(Event::Account(write));
            }
            if closed_first {
                events.push(Event::Closed(dad_ingest::Why::Broken));
            }
            events.push(Event::Gap(Gap {
                last: 30,
                resume: 40,
                cause: GapCause::Detached,
            }));
            through_the_loop(&store, &index, events);
            assert_eq!(store.coverage().covered_since, 40);
            assert_eq!(
                status(&index, &spec.key),
                Some(Status::Gated),
                "the session closed first: {closed_first}"
            );
        }
    }

    /// **A pool behind a hole trades once the repair
    /// is done, though the repair never read it**; and a pool whose account
    /// a slot the chain left wrote is behind the gate until that slot's
    /// writes are read again. Published at the boundary that follows, with
    /// nothing written, and as a rebuild opens it (red: the gate taken as
    /// `slot < covered_since`, which no repair lifts and no dead slot
    /// raises).
    #[test]
    fn a_pool_behind_a_hole_trades_once_the_repair_is_done_without_a_read() {
        let (store, index, _) = parts();
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut chain = Chain::new();
        let spec = VaultsSpec::new(pool_key(1), mint(1), mint(2), [1_000_000, 1_000_000]);
        spec.put(&mut chain);
        feed(&mut w, &mut f, &chain, &accounts_of(&spec), 30);
        assert_eq!(status(&index, &spec.key), Some(Status::Trades));
        let rebuilt = |store: &Arc<Store>| Index::from_store(store, registry()).digest();
        // A slot the chain left wrote its accounts: behind the gate until
        // they are read again.
        assert!(w.dead(30));
        f.boundary(&mut w);
        assert_eq!(status(&index, &spec.key), Some(Status::Gated));
        assert_eq!(index.digest(), rebuilt(&store));
        assert_eq!(index.census(), model_of(&store));
        w.alive(30);
        f.boundary(&mut w);
        assert_eq!(status(&index, &spec.key), Some(Status::Trades));
        // A hole: behind the gate while its repair runs; trades once it is
        // done, nothing of it read again.
        w.gap(&Gap {
            last: 30,
            resume: 40,
            cause: GapCause::Detached,
        });
        f.boundary(&mut w);
        assert_eq!(status(&index, &spec.key), Some(Status::Gated));
        assert_eq!(index.digest(), rebuilt(&store));
        w.repaired(40);
        f.boundary(&mut w);
        assert_eq!(status(&index, &spec.key), Some(Status::Trades));
        assert_eq!(index.digest(), rebuilt(&store));
        assert_eq!(index.census(), model_of(&store));
    }

    /// **An absence the store does not verify is no absence**: an account
    /// closed at a slot the chain then left, or below a hole's end while
    /// its repair runs, is not known to be off chain. A pool its module
    /// refuses `absent` (a walking pool whose mint is closed: no account of
    /// its list, but what its status rests on) is behind the gate while
    /// the slot is dead and while the repair runs, as one that trades is,
    /// never refused `absent`, which names nothing to read; then it is
    /// absent the mint again. A pool whose vault is closed at a slot the
    /// chain left trades on the absence its module reads, and is behind
    /// the gate until the slot is read again. As a rebuild says it.
    ///
    /// Red (an absent pool never gated): `absent` while the repair runs.
    /// Red (the gate reading the list alone): `absent` while the slot that
    /// closed the mint is dead.
    /// Red (the state's own status not gating an absence): `absent`, as a
    /// pin taken before the gate was raised reads it.
    #[test]
    fn an_absence_the_store_does_not_verify_is_behind_the_gate() {
        let (store, index, _) = parts();
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut chain = Chain::new();
        let spec = VaultsSpec::new(pool_key(1), mint(1), mint(2), [1_000_000, 1_000_000]);
        spec.put(&mut chain);
        let (a, b) = (mint(3), mint(4));
        let walk = WalkSpec::new(pool_key(2), a, b);
        walk.put(&mut chain);
        let mut keys = accounts_of(&spec);
        keys.extend([
            walk.key,
            a,
            b,
            walk.state.base_vault,
            walk.state.quote_vault,
        ]);
        keys.extend(
            walk.arrays()
                .iter()
                .filter_map(|x| array_of(&walk.key, x.index)),
        );
        feed(&mut w, &mut f, &chain, &keys, 30);
        assert_eq!(status(&index, &spec.key), Some(Status::Trades));
        assert_eq!(status(&index, &walk.key), Some(Status::Trades));
        // The vault closed at a slot the chain left.
        let vault = spec.state.base_vault;
        chain.gone(vault);
        feed(&mut w, &mut f, &chain, &[vault], 31);
        assert_eq!(status(&index, &spec.key), Some(Status::Trades));
        assert!(w.dead(31));
        f.boundary(&mut w);
        assert_eq!(status(&index, &spec.key), Some(Status::Gated), "dead");
        assert_eq!(index.census(), model_of(&store));
        w.alive(31);
        f.boundary(&mut w);
        assert_eq!(status(&index, &spec.key), Some(Status::Trades));
        // The mint closed, then a hole after it: behind the gate while its
        // repair runs.
        chain.gone(a);
        feed(&mut w, &mut f, &chain, &[a], 32);
        assert_eq!(status(&index, &walk.key), Some(Status::Absent(a)));
        // A rebuild has no last state, and stands the pool in for its mint:
        // it says what the index says of it.
        let said = |store: &Store| {
            let model = model_of(store);
            let pool = model.pools.iter().find(|p| p.key == walk.key).unwrap();
            pool.status.clone()
        };
        // The slot that closed the mint, left by the chain: the mint is no
        // account of the pool's list, but its status rests on it.
        assert!(w.dead(32));
        f.boundary(&mut w);
        assert_eq!(status(&index, &walk.key), Some(Status::Gated), "dead");
        assert_eq!(said(&store), Status::Gated);
        // What the state says of itself, as a pin that read the gate
        // before it was raised says it ([`PoolState::status`]).
        let own = |index: &Index| {
            (0..index.pool_count.load(std::sync::atomic::Ordering::Relaxed))
                .filter_map(|p| index.pool(dad_search::market::PoolId(p)))
                .find(|pin| pin.held().key == walk.key)
                .map(|pin| pin.state().status().clone())
        };
        assert_eq!(own(&index), Some(Status::Gated), "dead, as the state says");
        w.alive(32);
        f.boundary(&mut w);
        assert_eq!(status(&index, &walk.key), Some(Status::Absent(a)));
        assert_eq!(said(&store), Status::Absent(a));
        w.gap(&Gap {
            last: 32,
            resume: 40,
            cause: GapCause::Detached,
        });
        f.boundary(&mut w);
        assert_eq!(status(&index, &walk.key), Some(Status::Gated), "repair");
        assert_eq!(said(&store), Status::Gated);
        assert_eq!(
            own(&index),
            Some(Status::Gated),
            "repair, as the state says"
        );
        w.repaired(40);
        f.boundary(&mut w);
        assert_eq!(status(&index, &walk.key), Some(Status::Absent(a)));
        assert_eq!(said(&store), Status::Absent(a));
        assert_eq!(own(&index), Some(Status::Absent(a)));
    }

    /// **A state carries the order of its text**: a pool's place in the
    /// fixed order, which a price reads of the state without its text.
    #[test]
    fn a_state_carries_the_order_of_its_text() {
        let (store, index, _) = parts();
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut chain = Chain::new();
        let mut orders = Vec::new();
        for n in 1..=8 {
            let spec = VaultsSpec::new(pool_key(n), mint(1), mint(2), [1_000_000, 1_000_000]);
            spec.put(&mut chain);
            feed(&mut w, &mut f, &chain, &accounts_of(&spec), 30 + n as u64);
            let pin = (0..index.pool_count.load(std::sync::atomic::Ordering::Relaxed))
                .filter_map(|p| index.pool(dad_search::market::PoolId(p)))
                .find(|pin| pin.held().key == spec.key)
                .unwrap();
            let held = pin.held();
            assert_eq!(held.text, spec.key.to_string());
            assert_eq!(held.order, dad_search::market::order(held.text));
            orders.push(held.order);
        }
        orders.sort_unstable();
        orders.dedup();
        assert_eq!(orders.len(), 8, "eight texts, eight places");
    }

    /// Two pools, a sweep that may forget one unit: the pool whose own
    /// account is old but whose vaults were written at the head is fresh
    /// by its vaults, and the stale one goes, whole.
    #[test]
    fn a_pool_is_as_fresh_as_its_freshest_account_and_goes_whole() {
        let (store, index, _) = parts_of(&IndexSettings::default(), Some(100), registry());
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut chain = Chain::new();
        let fresh = VaultsSpec::new(pool_key(1), mint(1), mint(2), [1_000_000, 1_000_000]);
        let stale = VaultsSpec::new(pool_key(2), mint(3), mint(4), [1_000_000, 1_000_000]);
        fresh.put(&mut chain);
        stale.put(&mut chain);
        let s = fresh.state;
        // Steps under the 64 slots past the head a write may be.
        feed(&mut w, &mut f, &chain, &[fresh.key], 40);
        feed(&mut w, &mut f, &chain, &accounts_of(&stale), 45);
        feed(
            &mut w,
            &mut f,
            &chain,
            &[s.base_vault, s.quote_vault, s.base, s.quote],
            45,
        );
        feed(&mut w, &mut f, &chain, &[s.base_vault, s.quote_vault], 100);
        assert_eq!(status(&index, &fresh.key), Some(Status::Trades));
        assert_eq!(status(&index, &stale.key), Some(Status::Trades));
        let mut victims: Vec<Evicted> = Vec::new();
        let store_ref = w.store();
        w.sweep(1, &mut |v| {
            victims.push(v);
            f.forget(store_ref, v)
        });
        assert_eq!(victims.len(), 1);
        assert_eq!((victims[0].unit, victims[0].age), (UnitId(1), 55));
        f.boundary(&mut w);
        assert_eq!(status(&index, &stale.key), None, "gone whole");
        assert_eq!(status(&index, &fresh.key), Some(Status::Trades));
    }

    /// A unit forgotten takes its pool's own account with it: the next
    /// publish lets the pool go, and wants none of its accounts again.
    #[test]
    fn a_unit_forgotten_lets_its_pool_go() {
        let (store, index, _) = parts_of(&IndexSettings::default(), Some(100), registry());
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut chain = Chain::new();
        let spec = VaultsSpec::new(pool_key(1), mint(1), mint(2), [1_000_000, 1_000_000]);
        spec.put(&mut chain);
        let s = spec.state;
        feed(&mut w, &mut f, &chain, &[spec.key], 40);
        feed(
            &mut w,
            &mut f,
            &chain,
            &[s.base_vault, s.quote_vault, s.base, s.quote],
            45,
        );
        feed(&mut w, &mut f, &chain, &[spec.key], 100);
        assert_eq!(status(&index, &spec.key), Some(Status::Trades));
        let store_ref = w.store();
        let mut victims: Vec<Evicted> = Vec::new();
        w.sweep(1, &mut |v| {
            victims.push(v);
            f.forget(store_ref, v)
        });
        assert_eq!(victims.len(), 1);
        assert_eq!((victims[0].unit, victims[0].age), (UnitId(0), 0));
        f.boundary(&mut w);
        assert_eq!(status(&index, &spec.key), None);
        // No row of its vault was made again to await bytes.
        let vault = account_of(&chain, &s.base_vault);
        let put = w.put(write(s.base_vault, &vault, 101), None, Origin::Feed);
        assert_eq!(put, Put::Unwanted);
    }

    /// **The hubs** are the settings', in their order, and busy whatever
    /// their count: a hub lists none of its pools, which are read from
    /// their other mint or by the pair.
    #[test]
    fn the_hubs_are_the_settings_and_list_none_of_their_own() {
        let hubs = vec![
            Address::new_from_array([9; 32]),
            Address::new_from_array([1; 32]),
        ];
        let settings = IndexSettings {
            hubs: hubs.clone(),
            ..IndexSettings::default()
        };
        let (store, index, _) = parts_of(&settings, None, registry());
        let ids: Vec<MintId> = hubs.iter().map(|h| index.mint(h).unwrap()).collect();
        assert_eq!(ids, [MintId(0), MintId(1)]);
        assert_eq!(index.hubs(), &ids[..]);
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut chain = Chain::new();
        let coin = mint(5);
        let spec = VaultsSpec::new(pool_key(1), coin, hubs[0], [10, 10]);
        let between = VaultsSpec::new(pool_key(2), hubs[1], hubs[0], [10, 10]);
        spec.put(&mut chain);
        between.put(&mut chain);
        feed(&mut w, &mut f, &chain, &[spec.key, between.key], 10);
        let ic = index.mint(&coin).unwrap();
        let mut edges = Edges::new();
        assert_eq!(index.edges(ids[0], &mut edges), 0);
        assert_eq!(index.edges(ic, &mut edges), 1);
        assert_eq!(edges[0].other, ids[0]);
        assert_eq!(index.pair(ids[0], ic, &mut edges), 1);
        assert_eq!(edges[0].other, ic);
        // Two hubs: their pool is the pair's, both ways.
        assert_eq!(index.pair(ids[0], ids[1], &mut edges), 1);
        assert_eq!(edges[0].other, ids[1]);
        assert_eq!(index.pair(ids[1], ids[0], &mut edges), 1);
        assert_eq!(edges[0].other, ids[0]);
        assert_eq!(index.degree(ids[0]), 2);
    }

    /// **A busy mint**: past its bound a mint lists none of its pools,
    /// which its pair with another busy mint lists; and back under it, its
    /// own list again.
    #[test]
    fn a_mint_of_more_pools_than_busy_lists_none_of_its_own() {
        let hub = mint(9_999);
        let settings = IndexSettings {
            hubs: vec![hub],
            ..IndexSettings::default()
        };
        let (store, index, _) = parts_of(&settings, None, registry());
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let crowded = mint(1);
        let mut chain = Chain::new();
        let specs: Vec<VaultsSpec> = (0..=BUSY)
            .map(|n| VaultsSpec::new(pool_key(n), mint(1_000 + n), crowded, [10, 10]))
            .collect();
        for spec in &specs {
            spec.put(&mut chain);
        }
        let to_hub = VaultsSpec::new(pool_key(5_000), crowded, hub, [10, 10]);
        to_hub.put(&mut chain);
        let mut keys: Vec<Address> = specs[..BUSY - 1].iter().map(|s| s.key).collect();
        keys.push(to_hub.key);
        feed(&mut w, &mut f, &chain, &keys, 10);
        let id = index.mint(&crowded).unwrap();
        let ih = index.mint(&hub).unwrap();
        let mut edges = Edges::new();
        assert_eq!(index.edges(id, &mut edges), BUSY, "at the bound it lists");
        assert_eq!(index.pair(ih, id, &mut edges), 1, "from its list");
        feed(&mut w, &mut f, &chain, &[specs[BUSY].key], 11);
        assert_eq!(index.edges(id, &mut edges), 0);
        let other = index.mint(&mint(1_000 + BUSY)).unwrap();
        assert_eq!(index.edges(other, &mut edges), 1);
        assert_eq!(index.pair(id, other, &mut edges), 1);
        assert_eq!(index.pair(ih, id, &mut edges), 1, "the pair's list");
        assert_eq!(edges[0].other, id);
        assert_eq!(index.census(), model_of(&store));
        // One pool gone: under the bound, its list again, and no pair.
        chain.gone(specs[0].key);
        feed(&mut w, &mut f, &chain, &[specs[0].key], 12);
        assert_eq!(index.edges(id, &mut edges), BUSY);
        assert_eq!(index.pair(ih, id, &mut edges), 1);
        assert!(index.pairs.with(|p| p.is_some_and(|p| p.is_empty())));
        assert_eq!(index.census(), model_of(&store));
    }

    /// **A mint's neighbours read in no order are its neighbours**
    /// (`Index::neighbours_any`): three pools of a mint with two
    /// neighbours, one of them twice, give the two once each, as
    /// `Market::near` does, in their numbers' order (red: a neighbour of
    /// two pools read twice).
    #[test]
    fn a_mints_neighbours_read_in_no_order_are_each_once() {
        let (store, index, _) = parts();
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let coin = mint(1);
        let mut chain = Chain::new();
        let specs = [
            VaultsSpec::new(pool_key(1), coin, mint(2), [10, 10]),
            VaultsSpec::new(pool_key(2), coin, mint(3), [10, 10]),
            VaultsSpec::new(pool_key(3), mint(3), coin, [20, 20]),
        ];
        for spec in &specs {
            spec.put(&mut chain);
        }
        let keys: Vec<Address> = specs.iter().map(|s| s.key).collect();
        feed(&mut w, &mut f, &chain, &keys, 10);
        let id = index.mint(&coin).unwrap();
        let mut near = vec![MintId::default(); 8];
        let n = index.near(id, &mut near);
        let mut any = vec![MintId::default(); 8];
        let m = index.near_any(id, &mut any);
        assert_eq!(m, 2);
        let mut near = near[..n].to_vec();
        near.sort_unstable();
        assert_eq!(any[..m], near[..]);
    }

    /// **Past its places a new pool is not held, and readiness can say
    /// so**: with three places, the fourth pool gets no number, and the
    /// part of the pools counts a refusal, which readiness names; a pool
    /// numbered keeps its number. With one unit, the pools at places 1 and
    /// 2 are counted past the store's units (red: a pool past the places
    /// not counted refused; places past the units not counted).
    #[test]
    fn past_its_places_a_new_pool_is_refused_and_past_the_units_counted() {
        use dad_search::market::PoolId;
        let (store, index, _) = parts();
        let mut g = crate::apply::Graph::new(&index, &store, &[], [None, None]);
        g.places = 3;
        g.units = 1;
        let ids: Vec<Option<PoolId>> = (1..=4).map(|n| g.pool_id(&index, pool_key(n))).collect();
        assert_eq!(
            ids,
            [Some(PoolId(0)), Some(PoolId(1)), Some(PoolId(2)), None]
        );
        let refused = |index: &Index| {
            let report = index.counted.as_ref().unwrap().ledger.report();
            report.part(crate::POOLS.name).unwrap().refused
        };
        assert_eq!(refused(&index), 1, "what readiness names");
        assert_eq!(g.pool_id(&index, pool_key(2)), Some(PoolId(1)));
        assert_eq!(refused(&index), 1);
        assert_eq!(
            index.past_units.load(std::sync::atomic::Ordering::Relaxed),
            2
        );
    }

    /// A pool wants each account of the store once: written again, it
    /// wants nothing more; once its unit went, all of it again; a far
    /// array let go alone, nothing.
    #[test]
    fn a_pool_wants_each_account_once_until_its_unit_goes() {
        let (store, index, _) = parts();
        let mut g = crate::apply::Graph::new(&index, &store, &[], [None, None]);
        let spec = VaultsSpec::new(pool_key(1), mint(1), mint(2), [10, 10]);
        let account = spec.account();
        let mut wants = Vec::new();
        g.written(
            &index,
            &store,
            spec.key,
            &account.owner,
            &account.data,
            &mut wants,
        );
        let mut keys: Vec<Address> = wants.iter().map(|(k, ..)| *k).collect();
        keys.sort();
        let mut want = accounts_of(&spec);
        want.sort();
        assert_eq!(keys, want, "its own account, its vaults and its mints");
        let unit = wants[0].1;
        assert!(wants.iter().all(|(_, u, _)| *u == unit));
        let again = |g: &mut crate::apply::Graph| {
            let mut wants = Vec::new();
            g.written(
                &index,
                &store,
                spec.key,
                &account.owner,
                &account.data,
                &mut wants,
            );
            wants.len()
        };
        assert_eq!(again(&mut g), 0);
        g.forgot(&Evicted {
            unit,
            key: spec.state.base_vault,
            class: Class::Far,
            age: 0,
        });
        assert_eq!(again(&mut g), 0);
        g.forgot(&Evicted {
            unit,
            key: spec.key,
            class: Class::Own,
            age: 0,
        });
        assert_eq!(again(&mut g), 5);
    }

    /// **A pool's wants follow the class of the moment**: an array first
    /// seen far is joined again as near when the price moves onto it while
    /// the store holds it, and far again when it moves off; let go while
    /// far, it is not made again until the pool reads it near; an account
    /// let go is not made again. No venue of the kit walks past its near
    /// arrays, so the rule is held here, alone.
    #[test]
    fn a_pools_wants_follow_the_class_of_the_moment() {
        use dad_store::Class::{Far, Own};
        let (store, index, _) = parts();
        let mut w = store.writer().unwrap();
        let mut g = crate::apply::Graph::new(&index, &store, &[], [None, None]);
        let pool = g.pool_id(&index, pool_key(1)).unwrap();
        let (array, vault) = (address("an array"), address("a vault"));
        let step =
            |g: &mut crate::apply::Graph, w: &mut dad_store::Writer<'_>, key, class, held: bool| {
                if held {
                    let account = dad_testkit::accounts::account(address("someone"), vec![1], 1);
                    w.want(key, UnitId(9), Own);
                    w.put(write(key, &account, 5), None, Origin::Feed);
                }
                let mut wants = Vec::new();
                g.want(&index, &store, pool, key, class, &mut wants);
                wants.iter().map(|(k, _, c)| (*k, *c)).collect::<Vec<_>>()
            };
        // First sight: a row each.
        assert_eq!(step(&mut g, &mut w, array, Far, false), [(array, Far)]);
        assert_eq!(step(&mut g, &mut w, vault, Own, false), [(vault, Own)]);
        // Let go while far: not made again while it stays far.
        assert_eq!(step(&mut g, &mut w, array, Far, false), []);
        // The price moves onto it: made again, near.
        assert_eq!(step(&mut g, &mut w, array, Own, false), [(array, Own)]);
        // An account let go is not made again.
        assert_eq!(step(&mut g, &mut w, vault, Own, false), []);
        // Held, the price moves off the array and onto it again: joined
        // again each time; held and unchanged, nothing.
        assert_eq!(step(&mut g, &mut w, array, Far, true), [(array, Far)]);
        assert_eq!(step(&mut g, &mut w, array, Own, true), [(array, Own)]);
        assert_eq!(step(&mut g, &mut w, array, Own, true), []);
    }

    /// **A mint's degree and its neighbours** are the double's on the same
    /// pools: every pool counted, a busy mint's and a hub's as any other's,
    /// a refused one not; every neighbour answered, deepest first, as many
    /// as the list has places for, a busy mint's whole.
    #[test]
    fn degree_and_neighbours_are_the_doubles_on_the_same_pools() {
        let (hub, crowded, coin) = (mint(0), mint(1), mint(2));
        let mut chain = Chain::new();
        let mut specs = vec![
            VaultsSpec::new(pool_key(1), coin, hub, [10, 10]),
            VaultsSpec::new(pool_key(2), coin, mint(3), [10, 10]),
        ];
        // More neighbours than a busy mint's bound, each shallower than
        // the one before.
        specs.extend((0..300).map(|n| {
            VaultsSpec::new(
                pool_key(100 + n),
                crowded,
                mint(1_000 + n),
                [10_000 - n as u64, 1],
            )
        }));
        for spec in &specs {
            spec.put(&mut chain);
        }
        let ledger = Arc::new(Ledger::new(None, &[]).unwrap().0);
        let (notes, ids) = Ledger::new(None, &[NOTES]).unwrap();
        let dir = Arc::new(MemoryDirectory::new(Arc::new(notes), ids[0]));
        let store = Arc::new(Store::new(ledger.clone(), &[], 4));
        let settings = IndexSettings {
            hubs: vec![hub],
            ..IndexSettings::default()
        };
        let index = Index::new(registry(), store.clone(), ledger, dir, &settings);
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let keys: Vec<Address> = specs.iter().flat_map(accounts_of).collect();
        feed(&mut w, &mut f, &chain, &keys, 10);
        let mut double =
            dad_search::market::memory::MemoryMarket::new(&registry(), Arc::new(chain.clone()));
        double.set_hubs(&[hub]);
        for spec in &specs {
            double.open(spec.candidate()).unwrap();
        }
        // The degree, and every neighbour by address, of `key` in both.
        let both = |double: &dad_search::market::memory::MemoryMarket, key: Address| {
            let (i, d) = (index.mint(&key).unwrap(), double.mint(&key).unwrap());
            assert_eq!(index.degree(i), double.degree(d), "the degree of {key}");
            let mut a = vec![MintId::default(); index.degree(i) + 1];
            let mut b = a.clone();
            let n = index.near(i, &mut a);
            assert_eq!(n, double.near(d, &mut b), "the neighbours of {key}");
            let at_i: Vec<Address> = a[..n].iter().map(|m| index.mint_info(*m).key).collect();
            let at_d: Vec<Address> = b[..n].iter().map(|m| double.mint_info(*m).key).collect();
            assert_eq!(at_i, at_d, "the neighbours of {key}");
            (index.degree(i), at_i)
        };
        // A pool's depth on each side, as the double's.
        for spec in &specs[..4] {
            let (ip, dp) = (
                pool_of(&index, &spec.key),
                double.pool_id(&spec.key).unwrap(),
            );
            for m in [spec.state.base, spec.state.quote] {
                let (i, d) = (index.mint(&m).unwrap(), double.mint(&m).unwrap());
                assert_eq!(index.depth(ip, i), double.depth(dp, d), "{m}");
            }
            let foreign = [coin, hub, crowded]
                .into_iter()
                .find(|m| *m != spec.state.base && *m != spec.state.quote)
                .unwrap();
            assert_eq!(index.depth(ip, index.mint(&foreign).unwrap()), 0);
        }
        let (degree, near) = both(&double, crowded);
        assert_eq!(degree, 300);
        let deepest: Vec<Address> = (0..300).map(|n| mint(1_000 + n)).collect();
        assert_eq!(near, deepest, "every neighbour, deepest first");
        let c = index.mint(&crowded).unwrap();
        assert!(degree > BUSY);
        assert_eq!(index.edges(c, &mut Edges::new()), 0, "busy");
        assert_eq!(index.near(c, &mut [MintId::default(); 50]), 50);
        assert_eq!(both(&double, hub).0, 1, "a hub");
        assert_eq!(both(&double, coin).0, 2);
        assert_eq!(both(&double, mint(1_000)).0, 1);
        assert_eq!(index.degree(MintId(99_999)), 0, "not held");
        // A pool refused is in no list and counts for none.
        let garbage = dad_testkit::accounts::account(vaults::PROGRAM, vec![9; vaults::LEN], 1);
        chain.put(pool_key(2), garbage);
        feed(&mut w, &mut f, &chain, &[pool_key(2)], 11);
        double.set_accounts(Arc::new(chain.clone()));
        assert_eq!(both(&double, coin).0, 1);
        assert_eq!(both(&double, mint(3)).0, 0);
        // A busy mint's neighbours follow its pools' depth: the shallowest
        // made the deepest, seen after the slots the writer keeps them
        // for, or at once once settled.
        let last = VaultsSpec::new(pool_key(399), crowded, mint(1_299), [1_000_000, 1]);
        last.put(&mut chain);
        feed(&mut w, &mut f, &chain, &[last.state.base_vault], 12);
        let mut first = [MintId::default(); 1];
        index.near(c, &mut first);
        assert_eq!(index.mint_info(first[0]).key, mint(1_000), "kept");
        index.settle();
        feed(&mut w, &mut f, &chain, &[], 12);
        index.near(c, &mut first);
        assert_eq!(index.mint_info(first[0]).key, mint(1_299), "settled");
        double.set_accounts(Arc::new(chain.clone()));
        both(&double, crowded);
    }

    /// **A busy mint's neighbours, kept from the pools that changed, are
    /// the list worked out whole** (`crate::near`): over rounds in which
    /// pools of a busy mint grow and shrink, are refused and come back or
    /// are closed, and new ones come, some neighbours with two pools, each
    /// list kept past
    /// [`crate::near::NEAR_SLOTS`] is the double's, which reads every pool.
    #[test]
    fn a_busy_mints_neighbours_kept_from_what_changed_are_the_whole_list() {
        let (hub, crowded) = (mint(0), mint(1));
        let mut chain = Chain::new();
        // 300 pools of 260 neighbours: the first 40 neighbours have two.
        let reserve = |n: usize, round: u64| 1_000 + (n as u64 * 7919 + round * 104_729) % 5_000;
        let mut specs: Vec<VaultsSpec> = (0..300)
            .map(|n| {
                VaultsSpec::new(
                    pool_key(100 + n),
                    crowded,
                    mint(1_000 + n % 260),
                    [reserve(n, 0), 1],
                )
            })
            .collect();
        for spec in &specs {
            spec.put(&mut chain);
        }
        let ledger = Arc::new(Ledger::new(None, &[]).unwrap().0);
        let (notes, ids) = Ledger::new(None, &[NOTES]).unwrap();
        let dir = Arc::new(MemoryDirectory::new(Arc::new(notes), ids[0]));
        let store = Arc::new(Store::new(ledger.clone(), &[], 4));
        let settings = IndexSettings {
            hubs: vec![hub],
            ..IndexSettings::default()
        };
        let index = Index::new(registry(), store.clone(), ledger, dir, &settings);
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let keys: Vec<Address> = specs.iter().flat_map(accounts_of).collect();
        feed(&mut w, &mut f, &chain, &keys, 10);
        let mut double =
            dad_search::market::memory::MemoryMarket::new(&registry(), Arc::new(chain.clone()));
        double.set_hubs(&[hub]);
        for spec in &specs {
            double.open(spec.candidate()).unwrap();
        }
        let c = index.mint(&crowded).unwrap();
        let same = |double: &dad_search::market::memory::MemoryMarket, round: u64| {
            let d = double.mint(&crowded).unwrap();
            let mut a = vec![MintId::default(); index.degree(c) + 1];
            let mut b = a.clone();
            let n = index.near(c, &mut a);
            assert_eq!(n, double.near(d, &mut b), "round {round}: how many");
            let at_i: Vec<Address> = a[..n].iter().map(|m| index.mint_info(*m).key).collect();
            let at_d: Vec<Address> = b[..n].iter().map(|m| double.mint_info(*m).key).collect();
            assert_eq!(at_i, at_d, "round {round}: the neighbours in order");
        };
        same(&double, 0);
        let garbage = dad_testkit::accounts::account(vaults::PROGRAM, vec![9; vaults::LEN], 1);
        let (mut refused, mut closed): (Vec<usize>, Vec<usize>) = (Vec::new(), Vec::new());
        let mut slot = 10;
        for round in 1..=30u64 {
            let mut fed = Vec::new();
            // A few pools deeper or shallower (a neighbour's deepest among
            // them), one refused, one refused before back, one new.
            for k in 0..6u64 {
                let at = ((round * 37 + k * 53) % specs.len() as u64) as usize;
                if refused.contains(&at) || closed.contains(&at) {
                    continue;
                }
                specs[at].reserves[0] = reserve(at, round);
                specs[at].put(&mut chain);
                fed.push(specs[at].state.base_vault);
            }
            let bad = ((round * 101) % specs.len() as u64) as usize;
            if !refused.contains(&bad) && !closed.contains(&bad) {
                chain.put(specs[bad].key, garbage.clone());
                fed.push(specs[bad].key);
                refused.push(bad);
            }
            if round % 3 == 0 {
                let back = refused.remove(0);
                specs[back].put(&mut chain);
                fed.extend(accounts_of(&specs[back]));
            }
            // One closed: its account not on chain any more, the pool let go.
            let gone = ((round * 151 + 7) % specs.len() as u64) as usize;
            if !refused.contains(&gone) && !closed.contains(&gone) {
                chain.gone(specs[gone].key);
                fed.push(specs[gone].key);
                closed.push(gone);
            }
            let n = specs.len();
            let new = VaultsSpec::new(
                pool_key(100 + n),
                crowded,
                mint(1_000 + n % 290),
                [reserve(n, round), 1],
            );
            new.put(&mut chain);
            fed.extend(accounts_of(&new));
            specs.push(new);
            slot += crate::near::NEAR_SLOTS;
            feed(&mut w, &mut f, &chain, &fed, slot);
            double.set_accounts(Arc::new(chain.clone()));
            double.open(specs.last().unwrap().candidate()).unwrap();
            same(&double, round);
        }
    }

    /// **What the part of the pools counts, worked out of what the writer
    /// holds**: each place its list of entries has room for, with its cell,
    /// each entry's lists at their capacities and its
    /// text, the addresses in its map of numbers and set of readers, its
    /// maps of pairs and of pools forgotten, and the busy mints' books of
    /// neighbours. On a 64-bit target.
    fn held_by(f: &crate::IndexFollower) -> u64 {
        let g = &f.graph;
        let entries: usize = g
            .pools
            .iter()
            .map(|e| {
                e.keys.capacity() * 32
                    + e.lives.capacity() * 4
                    + e.wanted.capacity() * 33
                    + (16usize + e.text.len()).next_multiple_of(8)
            })
            .sum();
        let places = g.pools.capacity()
            * (size_of::<crate::apply::Entry>() + size_of::<crate::cell::PoolCell>());
        (places + entries + (g.pool_ids.len() + g.readers.len()) * 72) as u64
            + g.counts.len() as u64 * crate::PAIR_BYTES
            + g.ranked.len() as u64 * crate::RANKED_BYTES
            + g.forgot.len() as u64 * crate::FORGOT_BYTES
            + g.books
                .values()
                .map(|b| {
                    b.pools.len() as u64 * crate::near::NEAR_POOL_BYTES
                        + b.others.len() as u64 * crate::near::NEAR_OTHER_BYTES
                        + b.rate_bytes()
                })
                .sum::<u64>()
            + g.middles_held()
    }

    /// **A pool and its state are counted at what they hold**, as laid
    /// out: its place, what its entry holds, its address with its number
    /// and with each account that marks it, the state with its three
    /// reference counts, its pool, and each account of its list, and the
    /// count of its pair's pools the writer keeps; the state counted again
    /// at each publish, the old one credited. Gone, the pool and its state
    /// are counted no more, and what its entry still holds and its place
    /// are.
    #[cfg(target_pointer_width = "64")]
    #[test]
    fn a_pool_and_its_state_are_counted_at_what_they_hold() {
        assert_eq!(
            (
                crate::POOL_BYTES,
                crate::POOL_ID_BYTES,
                crate::STATE_BYTES,
                crate::BOUND_BYTES
            ),
            (336, 72, 336, 104)
        );
        let (store, index, _) = parts();
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut chain = Chain::new();
        let spec = VaultsSpec::new(pool_key(1), mint(1), mint(2), [1_000, 1_000]);
        spec.put(&mut chain);
        let counted = |index: &Index| {
            let report = index.counted.as_ref().unwrap().ledger.report();
            let part = |name: &str| {
                let p = report.part(name).unwrap();
                (p.entries, p.bytes)
            };
            (part("index.pools"), part("index.states"))
        };
        feed(&mut w, &mut f, &chain, &accounts_of(&spec), 10);
        // Its own account and its two vaults, and the pool as it is laid
        // out.
        let opened = KIT_VAULTS.open(&spec.candidate(), &chain).unwrap();
        let laid = size_of_val(&*opened) as u64;
        assert!(laid > 200, "a pool of {laid} bytes is counted");
        let state = crate::STATE_BYTES + 3 * crate::BOUND_BYTES + laid;
        // The four places the list has room for; the entry's two vaults
        // that mark it, its account and the four it named wanted, and its
        // text of 43 or 44 characters; its address with its number and
        // with each vault.
        let g = &f.graph;
        let e = &g.pools[0];
        assert_eq!(g.pools.capacity(), 4);
        assert_eq!((e.keys.capacity(), e.lives.capacity()), (2, 0));
        assert_eq!((e.wanted.len(), e.wanted.capacity()), (5, 8));
        let place = 4 * crate::POOL_BYTES;
        let pool = place + 2 * 32 + 8 * 33 + 64 + 3 * 72 + crate::PAIR_BYTES;
        assert_eq!(pool, held_by(&f));
        assert_eq!(counted(&index), ((1, pool), (1, state)));
        feed(&mut w, &mut f, &chain, &[spec.state.base_vault], 11);
        assert_eq!(counted(&index), ((1, pool), (1, state)));
        chain.gone(spec.key);
        feed(&mut w, &mut f, &chain, &[spec.key], 12);
        // Its entry keeps its text and its number until the store lets it
        // go.
        assert_eq!(counted(&index), ((0, place + 64 + 72), (0, 0)));
        assert_eq!(held_by(&f), place + 64 + 72);
    }

    /// **The part of the pools follows what the writer holds**, capacity
    /// for capacity: a pool that wants many accounts, its list grown; one
    /// the store lets go whole, credited as it goes, its place free and
    /// still counted; the next pool in that place. Red: an entry's list
    /// counted at its length, or not counted as it grows; a place counted
    /// for each pool and not for each the list has room for.
    #[cfg(target_pointer_width = "64")]
    #[test]
    fn the_index_counts_what_its_entries_and_places_hold() {
        let (store, index, _) = parts();
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut chain = Chain::new();
        let bytes = |index: &Index| {
            let report = index.counted.as_ref().unwrap().ledger.report();
            report.part("index.pools").unwrap().bytes
        };
        let specs: Vec<VaultsSpec> = (1..=3)
            .map(|n| VaultsSpec::new(pool_key(n), mint(1), mint(1 + n), [1_000, 1_000]))
            .collect();
        for spec in &specs {
            spec.put(&mut chain);
            feed(&mut w, &mut f, &chain, &accounts_of(spec), 10);
        }
        assert_eq!((f.graph.pools.len(), f.graph.pools.capacity()), (3, 4));
        assert_eq!(bytes(&index), held_by(&f));
        // Forty more accounts wanted: its list of eight grows to 64.
        let first = pool_of(&index, &specs[0].key);
        let mut wants = Vec::new();
        for n in 0..40 {
            let key = address(&format!("wanted {n}"));
            f.graph
                .want(&f.index, w.store(), first, key, Class::Own, &mut wants);
        }
        assert_eq!(wants.len(), 40);
        assert_eq!(f.graph.pools[0].wanted.capacity(), 64);
        feed(&mut w, &mut f, &chain, &[], 11);
        assert_eq!(bytes(&index), held_by(&f));
        // The store lets the second go whole: credited at once.
        let second = pool_of(&index, &specs[1].key);
        let was = bytes(&index);
        f.forget(
            w.store(),
            Evicted {
                unit: UnitId(second.0),
                key: specs[1].key,
                class: Class::Own,
                age: 0,
            },
        );
        assert_eq!(bytes(&index), held_by(&f));
        assert!(bytes(&index) < was);
        // After the boundary its entry goes, its place free and counted.
        feed(&mut w, &mut f, &chain, &[], 12);
        assert_eq!(f.graph.free, [second]);
        assert_eq!((f.graph.pools.len(), f.graph.pools.capacity()), (3, 4));
        assert_eq!(f.graph.pool_ids.len(), 2);
        assert_eq!(bytes(&index), held_by(&f));
        // The next pool takes the place.
        let next = VaultsSpec::new(pool_key(4), mint(1), mint(9), [1_000, 1_000]);
        next.put(&mut chain);
        feed(&mut w, &mut f, &chain, &accounts_of(&next), 13);
        assert!(f.graph.free.is_empty());
        assert_eq!(f.graph.pools.len(), 3);
        assert_eq!(bytes(&index), held_by(&f));
    }

    /// The kit's pools of vaults, each opening counted: a pool opened
    /// again ([`Pool::reopen`]) is one more, and says it worked out a
    /// kilobyte of its accounts at each ([`Pool::prepared_bytes`]).
    struct Worked;

    static WORKED: Worked = Worked;

    struct WorkedPool {
        inner: Arc<dyn Pool>,
        at: Candidate,
        opened: u64,
    }

    impl Pool for WorkedPool {
        fn info(&self) -> &'static Info {
            self.inner.info()
        }
        fn key(&self) -> Address {
            self.inner.key()
        }
        fn pair(&self) -> Pair {
            self.inner.pair()
        }
        fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
            self.inner.reads(input, walk, accounts)
        }
        fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
            self.inner.quote(q)
        }
        fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
            self.inner.at_spot(q)
        }
        fn leg(
            &self,
            req: &LegReq,
            accounts: &dyn Accounts,
            clock: &Clock,
        ) -> Result<Leg, Decline> {
            self.inner.leg(req, accounts, clock)
        }
        fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
            Some(KIT_VAULTS.open(&self.at, accounts).map(|inner| {
                Arc::new(WorkedPool {
                    inner,
                    at: self.at,
                    opened: self.opened + 1,
                }) as Arc<dyn Pool>
            }))
        }
        fn prepared_bytes(&self) -> u64 {
            1_000 * self.opened
        }
    }

    impl Venue for Worked {
        fn info(&self) -> &'static Info {
            KIT_VAULTS.info()
        }
        fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
            KIT_VAULTS.names(role, data)
        }
        fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
            KIT_VAULTS.trading(role, data)
        }
        fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
            KIT_VAULTS.open(at, accounts).map(|inner| {
                Arc::new(WorkedPool {
                    inner,
                    at: *at,
                    opened: 1,
                }) as Arc<dyn Pool>
            })
        }
        fn row(&self) -> Row {
            KIT_VAULTS.row()
        }
    }

    /// **A state is counted with what its pool worked out of its
    /// accounts**, and a pool opened from its venue is opened again once
    /// its list is read, so that it works out what that list derived: its
    /// first state is of a pool opened twice, its second of one opened
    /// again from it, each counted at what it says, the one before
    /// credited.
    #[test]
    fn a_state_is_counted_with_what_its_pool_worked_out() {
        let registry = Arc::new(Registry::new([&WORKED as &'static dyn Venue]).unwrap());
        let (store, index, _) = parts_of(&IndexSettings::default(), None, registry);
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut chain = Chain::new();
        let spec = VaultsSpec::new(pool_key(1), mint(1), mint(2), [1_000, 1_000]);
        spec.put(&mut chain);
        let states = |index: &Index| {
            let report = index.counted.as_ref().unwrap().ledger.report();
            let p = report.part("index.states").unwrap();
            (p.entries, p.bytes)
        };
        let laid = size_of::<WorkedPool>() as u64;
        let listed = crate::STATE_BYTES + 3 * crate::BOUND_BYTES + laid;
        feed(&mut w, &mut f, &chain, &accounts_of(&spec), 10);
        assert_eq!(states(&index), (1, listed + 2_000));
        feed(&mut w, &mut f, &chain, &[spec.state.base_vault], 11);
        assert_eq!(states(&index), (1, listed + 3_000));
        chain.gone(spec.key);
        feed(&mut w, &mut f, &chain, &[spec.key], 12);
        assert_eq!(states(&index), (0, 0));
    }

    /// The kit's pools of vaults, whose open refuses `absent` a base vault
    /// held not on chain, as a module whose open reads an account of its
    /// list does (a pool whose open reads its vault).
    struct Strict;

    static STRICT: Strict = Strict;

    struct StrictPool {
        inner: Arc<dyn Pool>,
        at: Candidate,
    }

    fn strict_open(at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        let inner = KIT_VAULTS.open(at, accounts)?;
        if let dad_venue::Held::Present(own) = accounts.get(&at.pool) {
            if let Some(named) = KIT_VAULTS.names(Role::Pool, &own.data) {
                if let Some(vault) = named.vaults[0] {
                    if accounts.get(&vault) == dad_venue::Held::Absent {
                        return Err(Refusal::Absent(vault));
                    }
                }
            }
        }
        Ok(Arc::new(StrictPool { inner, at: *at }))
    }

    impl Pool for StrictPool {
        fn info(&self) -> &'static Info {
            self.inner.info()
        }
        fn key(&self) -> Address {
            self.inner.key()
        }
        fn pair(&self) -> Pair {
            self.inner.pair()
        }
        fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
            self.inner.reads(input, walk, accounts)
        }
        fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
            self.inner.quote(q)
        }
        fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
            self.inner.at_spot(q)
        }
        fn leg(
            &self,
            req: &LegReq,
            accounts: &dyn Accounts,
            clock: &Clock,
        ) -> Result<Leg, Decline> {
            self.inner.leg(req, accounts, clock)
        }
        fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
            Some(strict_open(&self.at, accounts))
        }
    }

    impl Venue for Strict {
        fn info(&self) -> &'static Info {
            KIT_VAULTS.info()
        }
        fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
            KIT_VAULTS.names(role, data)
        }
        fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
            KIT_VAULTS.trading(role, data)
        }
        fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
            strict_open(at, accounts)
        }
        fn row(&self) -> Row {
            KIT_VAULTS.row()
        }
    }

    /// **An absence a pool's open refuses, of an account of its list, is
    /// behind the gate on a dead slot**: the pool is kept with its last
    /// state and the refusal; the vault's absence is at a slot the chain
    /// left.
    #[test]
    fn an_open_refused_for_an_account_of_its_list_closed_on_a_dead_slot_is_gated() {
        let registry = Arc::new(Registry::new([&STRICT as &'static dyn Venue]).unwrap());
        let (store, index, _) = parts_of(&IndexSettings::default(), None, registry);
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut chain = Chain::new();
        let spec = VaultsSpec::new(pool_key(1), mint(1), mint(2), [1_000_000, 1_000_000]);
        spec.put(&mut chain);
        feed(&mut w, &mut f, &chain, &accounts_of(&spec), 30);
        assert_eq!(status(&index, &spec.key), Some(Status::Trades));
        let vault = spec.state.base_vault;
        chain.gone(vault);
        feed(&mut w, &mut f, &chain, &[vault], 31);
        assert_eq!(status(&index, &spec.key), Some(Status::Absent(vault)));
        assert!(w.dead(31));
        f.boundary(&mut w);
        assert_eq!(status(&index, &spec.key), Some(Status::Gated), "dead");
        w.alive(31);
        f.boundary(&mut w);
        assert_eq!(status(&index, &spec.key), Some(Status::Absent(vault)));
    }

    /// **An account a pool names is asked at the slot it was first named
    /// at**: a pool of a Token-2022 coin, whose list reads its mint, comes
    /// at 20 without its mint and is written again at 21 and 22, missing
    /// it each time. The mint was on chain at 20, where a node a slot
    /// behind the pool's newest write can read it: the ask says 20, and
    /// does not follow the pool's writes.
    ///
    /// Red (an ask keeps the later slot of two): 22.
    #[test]
    fn an_account_a_pool_names_is_asked_at_the_slot_it_was_first_named() {
        let (store, index, _) = parts();
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut chain = Chain::new();
        let coin = mint(1);
        let spec = VaultsSpec::new(pool_key(1), coin, mint(2), [1_000_000, 1_000_000]).programs(
            dad_token::address::TOKEN_2022_PROGRAM,
            dad_token::address::TOKEN_PROGRAM,
        );
        spec.put(&mut chain);
        let s = spec.state;
        feed(
            &mut w,
            &mut f,
            &chain,
            &[spec.key, s.base_vault, s.quote_vault, s.quote],
            20,
        );
        assert_eq!(status(&index, &spec.key), Some(Status::Missing(coin)));
        for slot in [21u16, 22] {
            chain.put(spec.key, spec.fee(slot).account());
            feed(&mut w, &mut f, &chain, &[spec.key], u64::from(slot));
            assert_eq!(status(&index, &spec.key), Some(Status::Missing(coin)));
        }
        let mut asked = Vec::new();
        index.fetch_some(64, &mut asked);
        let ask = asked
            .iter()
            .find(|a| a.key == coin)
            .expect("the mint asked");
        assert_eq!(ask.slot, 20, "{asked:?}");
    }

    /// **An account two pools ask for in one boundary is asked at the
    /// earlier of their slots**: two pools of a Token-2022 coin, whose
    /// lists read its mint, miss it. The first comes at 20 and asks for
    /// it; its ask is taken (a reader reads it). At 22 the second comes,
    /// and a vault of the first is written, which opens the first again
    /// in the same boundary at its own account's slot, 20: both ask for
    /// the mint there, at 22 and at 20. The mint was on chain at 20: the
    /// ask says 20.
    ///
    /// Red (the boundary's asks keep the later slot of two): 22.
    #[test]
    fn an_account_two_pools_ask_for_in_one_boundary_is_asked_at_the_earlier_slot() {
        let (store, index, _) = parts();
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut chain = Chain::new();
        let coin = mint(1);
        let t22 = |n: usize, quote: Address| {
            VaultsSpec::new(pool_key(n), coin, quote, [1_000_000, 1_000_000]).programs(
                dad_token::address::TOKEN_2022_PROGRAM,
                dad_token::address::TOKEN_PROGRAM,
            )
        };
        let (one, two) = (t22(1, mint(2)), t22(2, mint(3)));
        one.put(&mut chain);
        two.put(&mut chain);
        let (a, b) = (one.state, two.state);
        feed(
            &mut w,
            &mut f,
            &chain,
            &[one.key, a.base_vault, a.quote_vault, a.quote],
            20,
        );
        assert_eq!(status(&index, &one.key), Some(Status::Missing(coin)));
        let mut taken = Vec::new();
        index.fetch_some(64, &mut taken);
        assert!(
            taken.iter().any(|t| t.key == coin && t.slot == 20),
            "{taken:?}"
        );
        // The first pool's base vault, written again: more of the coin.
        VaultsSpec {
            reserves: [2_000_000, 1_000_000],
            ..one
        }
        .put(&mut chain);
        feed(
            &mut w,
            &mut f,
            &chain,
            &[two.key, b.base_vault, b.quote_vault, b.quote, a.base_vault],
            22,
        );
        assert_eq!(status(&index, &one.key), Some(Status::Missing(coin)));
        assert_eq!(status(&index, &two.key), Some(Status::Missing(coin)));
        let mut asked = Vec::new();
        index.fetch_some(64, &mut asked);
        let ask = asked
            .iter()
            .find(|a| a.key == coin)
            .expect("the mint asked");
        assert_eq!(ask.slot, 20, "{asked:?}");
    }
}
