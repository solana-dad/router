//! **One pool at one moment** ([`PoolState`]): the pool as its module
//! opened it and the accounts its quotes read, as the index held them at
//! a boundary between two transactions; and what every state shares
//! ([`Reads`]): the cells of the accounts read live, the store, the
//! coverage, and the count of reads outside a state's list.
//!
//! A state **is** the accounts its module reads: an account one pool
//! reads by value (its own, a vault, an array) is a copy of the moment
//! the state was published, one reference to the bytes the store holds;
//! an account many pools read (a mint of the pool's pair, a venue's
//! config, a sysvar) is read live from its cell. A key outside the list
//! falls to the store, and is counted for the pool's venue
//! ([`Reads::unbound`]): still true, never a guess.
//!
//! A state's accounts answer its own number while none it reads live moved
//! ([`crate::moment`]): its pool worked out what its quotes read of them
//! when the writer built it, and they read none.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use dad_cells::{Cell, Lent, Slab};
use dad_metrics::Counter;
use dad_search::market::{MintId, Status, VenueIx};
use dad_store::Store;
use dad_venue::{Account, Accounts, Address, Held, Pool};

use crate::moment::{Stands, NUMBERS};

/// **An account read live**, as last written, with the slot of that
/// write, and the slot it has been what it is since: a write of the same
/// owner and bytes, as a program makes of an account its call takes
/// writable and leaves as it was, moves the first alone; and the slot it
/// was at when it came to be held: what was written of it up to there may
/// never have been fed. Not held: slot 0.
#[derive(Debug, Clone)]
pub(crate) struct Live {
    pub(crate) held: Held,
    pub(crate) slot: u64,
    pub(crate) since: u64,
    pub(crate) came: u64,
}

impl Live {
    pub(crate) const NOT_HELD: Live = Live {
        held: Held::NotHeld,
        slot: 0,
        since: 0,
        came: 0,
    };

    /// Whether it is held, absent, or not held, with its slot.
    pub(crate) fn read(&self) -> Read {
        match self.held {
            Held::Present(_) => Read::Present(self.slot),
            Held::Absent => Read::Absent(self.slot),
            Held::NotHeld => Read::NotHeld,
        }
    }
}

/// The cell an account read live is published in.
#[derive(Default)]
pub(crate) struct LiveCell {
    pub(crate) at: Cell<Live>,
    /// The number of its last move of each kind ([`Reads::moved`]).
    pub(crate) moved: [AtomicU64; NUMBERS],
}

/// **What a state says of one account it read**: held with the slot it
/// was written at, proven absent at a slot, or not held. What the
/// [census](crate::Census) and the digest hold of a state's accounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Read {
    Present(u64),
    Absent(u64),
    NotHeld,
}

impl Read {
    /// The slot, where the account is held or proven absent.
    pub(crate) fn slot(self) -> Option<u64> {
        match self {
            Read::Present(slot) | Read::Absent(slot) => Some(slot),
            Read::NotHeld => None,
        }
    }
}

/// **What every state of an index shares**: the store a read outside a
/// state's list falls to, the cells of the accounts read live, the slot
/// from which the store follows the chain without a hole, and the reads
/// outside a list, by venue.
pub(crate) struct Reads {
    pub(crate) store: Arc<Store>,
    pub(crate) live: Slab<LiveCell>,
    /// How many times the account of a live cell moved, how many times a
    /// mint's supply alone did, and the numbers of what pools pay
    /// ([`crate::moment`]).
    pub(crate) moved: [AtomicU64; NUMBERS],
    /// [`dad_store::Coverage::covered_since`], as last published.
    pub(crate) covered_since: AtomicU64,
    /// [`dad_store::Coverage::reread_done_to`], as last published.
    pub(crate) reread_done_to: AtomicU64,
    /// The slots the chain left whose writes are not read again yet, as
    /// last published; none while no slot is.
    pub(crate) dead: Cell<Vec<u64>>,
    /// Whether `dead` may hold one: what a quote reads of it. Raised
    /// before `dead` is replaced by a list, taken down after it is emptied.
    pub(crate) any_dead: AtomicBool,
    /// How many times the gate was raised: moved after each raise, so that
    /// a reader that loads a state published since reads another number
    /// ([`Reads::lowered`]). A hole's is raised before anything of its
    /// boundary is published, a dead slot's once it is.
    pub(crate) raised: AtomicU64,
    /// Reads of a key outside a state's list, by venue (its place).
    pub(crate) unbound: Box<[Counter]>,
    /// How many states' ladders were worked out ([`PoolState::ladders`]).
    pub(crate) ladders: AtomicU64,
    /// How many states' spots were worked out as they were read
    /// ([`PoolState::spots`]).
    pub(crate) spots: AtomicU64,
}

/// **The gate as a reader read it before it loads a state** that is up.
pub(crate) struct Gate {
    raised: u64,
    /// The end of the hole being repaired, where one is.
    covered_since: Option<u64>,
    /// The slots the chain left and not read again.
    dead: Option<Lent<Vec<u64>>>,
}

impl Reads {
    /// **The number of the gate's raises, where it is down.** A state is
    /// the writer's to lift only once a newer one is published, where there
    /// is one: what is loaded after the gate was read down is a state it
    /// does not hold back, unless it was raised since
    /// ([`Reads::raised_since`], read after the load).
    #[inline]
    pub(crate) fn lowered(&self) -> Option<u64> {
        let raised = self.raised.load(Ordering::Acquire);
        let covered_since = self.covered_since.load(Ordering::Acquire);
        let up = self.reread_done_to.load(Ordering::Acquire) < covered_since
            || self.any_dead.load(Ordering::Acquire);
        (!up).then_some(raised)
    }

    /// Whether the gate was raised after it was read at `raised`.
    #[inline]
    pub(crate) fn raised_since(&self, raised: u64) -> bool {
        self.raised.load(Ordering::Acquire) != raised
    }

    /// The gate, up or not, read before a state is loaded.
    pub(crate) fn gate(&self) -> Gate {
        let raised = self.raised.load(Ordering::Acquire);
        let covered_since = self.covered_since.load(Ordering::Acquire);
        let repairing = self.reread_done_to.load(Ordering::Acquire) < covered_since;
        Gate {
            raised,
            covered_since: repairing.then_some(covered_since),
            dead: self.dead.lend(),
        }
    }

    /// The account of the live cell `id`.
    pub(crate) fn live(&self, id: u32) -> Live {
        self.live
            .get(id)
            .and_then(|cell| cell.at.with(|live| live.cloned()))
            .unwrap_or(Live::NOT_HELD)
    }

    /// What the live cell `id` holds, and its slot, with no copy.
    pub(crate) fn live_read(&self, id: u32) -> Read {
        self.live
            .get(id)
            .and_then(|cell| cell.at.with(|live| live.map(Live::read)))
            .unwrap_or(Read::NotHeld)
    }
}

/// **How a state holds one account.**
#[derive(Debug, Clone)]
pub(crate) enum Bind {
    /// Read by value: the account as it was at the state's moment.
    Own(Account),
    /// Read live, from the cell of that number ([`Reads::live`]).
    Live(u32),
    /// Proven not on chain at the state's moment.
    Absent,
    /// Not held at the state's moment.
    NotHeld,
}

/// **A slot of a state**: a write that leaves an account as it was moves
/// it, on the state published ([`PoolState::again`]). The writer alone
/// sets it.
#[derive(Debug)]
pub(crate) struct At(AtomicU64);

impl At {
    pub(crate) fn new(slot: u64) -> At {
        At(AtomicU64::new(slot))
    }

    #[inline]
    pub(crate) fn get(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }

    fn set(&self, slot: u64) {
        self.0.store(slot, Ordering::Relaxed);
    }
}

impl Clone for At {
    fn clone(&self) -> At {
        At::new(self.get())
    }
}

/// **One account of a state**: its address, the slot it was written at
/// (where it is held by value or proven absent), and how it is held.
#[derive(Debug, Clone)]
pub(crate) struct Bound {
    pub(crate) key: Address,
    pub(crate) slot: At,
    pub(crate) bind: Bind,
}

impl Bound {
    /// What it is now: a live account's as its cell says.
    pub(crate) fn read(&self, reads: &Reads) -> Read {
        match &self.bind {
            Bind::Own(_) => Read::Present(self.slot.get()),
            Bind::Absent => Read::Absent(self.slot.get()),
            Bind::NotHeld => Read::NotHeld,
            Bind::Live(id) => reads.live_read(*id),
        }
    }

    pub(crate) fn held(&self, reads: &Reads) -> Held {
        match &self.bind {
            Bind::Own(account) => Held::Present(account.clone()),
            Bind::Live(id) => reads.live(*id).held,
            Bind::Absent => Held::Absent,
            Bind::NotHeld => Held::NotHeld,
        }
    }
}

/// **One pool at one moment**, as published: what a reader pins
/// ([`crate::IndexPin`]). It never changes but for the slots of what it
/// holds ([`At`]); the writer publishes another.
pub(crate) struct PoolState {
    pub(crate) pool: Arc<dyn Pool>,
    pub(crate) key: Address,
    /// The base58 text of `key`, written once.
    pub(crate) text: Arc<str>,
    /// [`dad_search::market::order`] of `text`.
    pub(crate) order: u32,
    pub(crate) venue: VenueIx,
    /// Its two mints, in the order of its pair.
    pub(crate) mints: [MintId; 2],
    /// What the state says of the pool as it was published: stopped,
    /// missing an account, refused, narrowed or trading. Whether a pool
    /// that trades, narrowed or not, is behind the gate is read when asked
    /// ([`PoolState::status`]).
    pub(crate) status: Status,
    /// The oldest slot of the accounts that move: those held by value.
    pub(crate) state_slot: At,
    /// The oldest slot of what it holds by value or proven absent, the
    /// pool's own account among them: what the gate compares.
    pub(crate) oldest: At,
    /// What its status rests on beside its list, with their slots: what
    /// its open read, the account its module refused it for
    /// ([`crate::bound::rests`]). The gate reads them as its list's.
    pub(crate) rests: Arc<[(Address, u64)]>,
    /// Whether an account of it is read live.
    pub(crate) lives: bool,
    /// What each of its mints' vaults held, as its account names them,
    /// when it was published: its depth on each side.
    pub(crate) depth: [u64; 2],
    /// What it pays at most for each of its mints in, worked out when it
    /// was published ([`Spot`](dad_search::market::Spot)); not where the
    /// index keeps the busy mints' rates, which reads them once a slot:
    /// they are then worked out the first time they are read
    /// ([`PoolState::spots`]).
    pub(crate) spot: [dad_search::market::Spot; 2],
    /// The number of the live accounts' moves `spot` was worked out at
    /// ([`Reads::good`]).
    pub(crate) spot_at: AtomicU64,
    /// What it pays with the impact of a swap for each of its mints in
    /// ([`Ladder`](dad_search::market::Ladder)), where the index keeps the
    /// busy mints' rates: worked out the first time it is read
    /// ([`PoolState::ladders`]), not when the state is published.
    /// None where the index keeps no ladders, so that a state is no larger.
    pub(crate) ladder: Option<Arc<Ladders>>,
    /// The accounts its quotes read, its own first in nothing but by
    /// address: what [`Accounts::get`] looks up.
    pub(crate) bound: Arc<[Bound]>,
    pub(crate) reads: Arc<Reads>,
    /// The number its accounts answer, while none it reads live moved.
    pub(crate) stands: Stands,
    /// **The slot from which it wants the account it misses**: that of
    /// its own account in the state that first said [`Status::Missing`]
    /// of that account, where the feed's write of that account published
    /// it, carried while each state after says it of the same; for a pool
    /// opened another way (read from a node behind, opened from the store,
    /// loaded from a snapshot) or asleep and opened again, the store's head
    /// then where past that (an account made before was not fed). A
    /// state of a pool asleep woken for a request says `u64::MAX`: it is
    /// wanted from the boundary that publishes the pool, and no absence of
    /// it settles before. A miss in turn with another account (A, B, A)
    /// or with none (A, nothing, A) starts again at each change. 0 where
    /// it misses none, and in a stand-in for a pool asleep not held for a
    /// request.
    pub(crate) missing_since: u64,
}

impl PoolState {
    /// **What the index says of the pool now**: what it was published
    /// with, and, for a pool that trades or that its module refused for
    /// an account not on chain, behind the gate where an account it holds,
    /// a live one it reads, or one its status rests on beside its list
    /// (what its open read, the account its module refused it for), is
    /// unverified as the store's rule says
    /// ([`dad_store::Store::unverified`]) at the last boundary: written
    /// below a hole's end while its repair runs, or at a slot the chain
    /// left and not read again (an absence the store does not verify is
    /// no absence: it is read again). The dead slots are looked at only
    /// where one is, and the slots of the accounts it reads live only while a hole
    /// is being repaired: a quote reads its pool's status, and outside a
    /// repair that is two numbers and a flag, whatever the pool reads.
    #[inline]
    pub(crate) fn status(&self) -> &Status {
        if matches!(
            self.status,
            Status::Trades | Status::Narrowed | Status::Absent(_)
        ) && self.gated()
        {
            &Status::Gated
        } else {
            &self.status
        }
    }

    /// **Whether it trades on the account at `key`**, held by value, and
    /// holds it as it is `now`.
    pub(crate) fn trades_on(&self, key: &Address, now: &Account) -> bool {
        matches!(self.status, Status::Trades | Status::Narrowed)
            && self
                .bound(key)
                .is_some_and(|b| matches!(&b.bind, Bind::Own(held) if held == now))
    }

    /// **The account at `key` was written again at `slot` as the state
    /// holds it**: the state is of that slot, and nothing else of it moves,
    /// as if it were published again.
    pub(crate) fn again(&self, key: &Address, slot: u64) {
        let Some(bound) = self.bound(key).filter(|b| b.slot.get() < slot) else {
            return;
        };
        bound.slot.set(slot);
        let own = |b: &&Bound| matches!(b.bind, Bind::Own(_) | Bind::Absent);
        if let Some(oldest) = self.bound.iter().filter(own).map(|b| b.slot.get()).min() {
            self.oldest.set(oldest);
            self.state_slot.set(oldest);
        }
    }

    /// What is said of it behind the gate: what it was published with
    /// where it neither trades nor is absent an account.
    pub(crate) fn status_gated(&self) -> &Status {
        match &self.status {
            Status::Trades | Status::Narrowed | Status::Absent(_) => &Status::Gated,
            status => status,
        }
    }

    /// **Whether `gate`, read before the state was loaded, holds it back**;
    /// `None` where the gate was raised since.
    pub(crate) fn behind(&self, gate: &Gate) -> Option<bool> {
        if self.reads.raised_since(gate.raised) {
            return None;
        }
        let repaired = gate.covered_since.is_some_and(|since| self.before(since));
        Some(repaired || gate.dead.as_ref().is_some_and(|dead| self.on(dead)))
    }

    /// Whether an account the state holds, or a live one it reads, is
    /// unverified at the last boundary.
    #[inline]
    fn gated(&self) -> bool {
        let reads = &*self.reads;
        let covered_since = reads.covered_since.load(Ordering::Acquire);
        let repairing = reads.reread_done_to.load(Ordering::Acquire) < covered_since;
        (repairing && self.before(covered_since))
            || (reads.any_dead.load(Ordering::Acquire) && self.on_dead())
    }

    /// Whether the oldest of what it reads is of a slot before
    /// `covered_since`.
    #[cold]
    fn before(&self, covered_since: u64) -> bool {
        let mut oldest = self
            .rests
            .iter()
            .fold(self.oldest.get(), |o, (_, s)| o.min(*s));
        if self.lives {
            for bound in self.bound.iter() {
                if let Bind::Live(id) = bound.bind {
                    if let Some(slot) = self.reads.live_read(id).slot() {
                        oldest = oldest.min(slot);
                    }
                }
            }
        }
        oldest < covered_since
    }

    /// Whether an account of its list is of a slot the chain left.
    #[cold]
    fn on_dead(&self) -> bool {
        self.reads
            .dead
            .with(|dead| dead.is_some_and(|dead| self.on(dead)))
    }

    /// Whether an account of its list, or one its status rests on beside
    /// it, is of one of the slots `dead`.
    pub(crate) fn on(&self, dead: &[u64]) -> bool {
        !dead.is_empty()
            && (self.bound.iter().any(|bound| {
                bound
                    .read(&self.reads)
                    .slot()
                    .is_some_and(|slot| dead.binary_search(&slot).is_ok())
            }) || self
                .rests
                .iter()
                .any(|(_, slot)| dead.binary_search(slot).is_ok()))
    }

    /// A word of each line a quote reads of it.
    #[inline]
    pub(crate) fn touch(&self) -> u64 {
        self.stands.touch()
            ^ self.state_slot.get()
            ^ u64::from(self.order)
            ^ u64::from(self.mints[0].0)
            ^ u64::from(self.key.as_array()[0])
            ^ u64::from(self.key.as_array()[31])
            ^ u64::from(matches!(self.status, Status::Trades))
    }

    /// The account at `key` as the state holds it, if it is in its list.
    pub(crate) fn bound(&self, key: &Address) -> Option<&Bound> {
        self.bound
            .binary_search_by(|bound| bound.key.cmp(key))
            .ok()
            .map(|at| &self.bound[at])
    }

    /// What it pays at most for `mint` in: none for a mint not its own.
    pub(crate) fn spot_of(&self, mint: MintId) -> dad_search::market::Spot {
        match self.mints {
            [base, _] if base == mint => self.spots()[0],
            [_, quote] if quote == mint => self.spots()[1],
            _ => dad_search::market::Spot::NONE,
        }
    }

    /// Whether what was worked out at the number `at` of its live accounts
    /// is what they say now ([`Reads::good`]).
    fn good(&self, at: &AtomicU64) -> bool {
        match self.stands.cells() {
            Some(cells) => self.reads.good(at, cells),
            None => {
                let lives = self.bound.iter().filter_map(|bound| match bound.bind {
                    Bind::Live(id) => Some(id),
                    _ => None,
                });
                self.reads.good(at, lives)
            }
        }
    }

    /// **What it pays at most for each of its mints in**, at the clock it
    /// was published at, on its own accounts read without counting
    /// ([`Quiet`]): worked out the first time they are read, by the
    /// writer's rates or a search, and kept with the state, where the index
    /// keeps the busy mints' rates; else as they were worked out when it
    /// was published. A pool written at each of a slot's boundaries had
    /// them worked out at each, for one state of the slot read.
    ///
    /// **Good while no account it reads live moves**: a mint whose fee
    /// falls, a config, publishes no state again, and the pool may then pay
    /// more than it did. Worked out again where one moved since, else not
    /// known, and the pool is read. A supply alone counts as a move where
    /// its mint is not busy ([`crate::moment::PAYS`]).
    pub(crate) fn spots(&self) -> [dad_search::market::Spot; 2] {
        match self.ladder.as_ref() {
            Some(at) => self.priced(at, |priced| priced.spots),
            None if self.good(&self.spot_at) => self.spot,
            None => [dad_search::market::Spot::NONE; 2],
        }
    }

    /// **`read` of what it pays**, worked out where it is not yet, or where
    /// an account it reads live moved since it was ([`Reads::good`]).
    fn priced<R>(&self, at: &Ladders, read: impl FnOnce(&Priced) -> R) -> R {
        let work_out = || {
            self.reads.spots.fetch_add(1, Ordering::Relaxed);
            // Its number before its accounts: a move while they are read
            // is one since.
            let number = self.reads.number();
            Priced {
                at: number,
                spots: at.keys.map(|input| {
                    dad_search::market::Spot::of(&*self.pool, &Quiet(self), &at.clock, input)
                }),
                ladders: std::sync::OnceLock::new(),
            }
        };
        let first = at.first.get_or_init(work_out);
        if self.good(&first.at) {
            return read(first);
        }
        let mut again = at.again.lock().unwrap_or_else(PoisonError::into_inner);
        let good = |priced: &&Arc<Priced>| self.good(&priced.at);
        let priced = match again.as_ref().filter(good) {
            Some(priced) => priced.clone(),
            None => again.insert(Arc::new(work_out())).clone(),
        };
        drop(again);
        read(&priced)
    }

    /// **Its ladders**, each side's from its spot and what its vault of
    /// the other mint holds, at the clock it was published at, on its own
    /// accounts read without counting ([`Quiet`]): worked out the first
    /// time they are read, by the writer's rates or a search, and kept
    /// with the state as its spots are ([`PoolState::spots`]). None where
    /// it has none (the index keeps no ladders, no clock was held, or no
    /// side is known).
    ///
    /// Worked out when the state was published, a pool written at each of
    /// a slot's boundaries had its ladders (a few quotes a side) worked out
    /// at each, though the rates read them once a slot and a search only
    /// for the pools its spots do not bound.
    pub(crate) fn ladders<R>(
        &self,
        read: impl FnOnce(Option<&Arc<[dad_search::market::Ladder; 2]>>) -> R,
    ) -> R {
        let Some(at) = self.ladder.as_ref() else {
            return read(None);
        };
        self.priced(at, |priced| {
            let made = priced.ladders.get_or_init(|| {
                self.reads.ladders.fetch_add(1, Ordering::Relaxed);
                let ladder = [0, 1].map(|side| {
                    dad_search::market::Ladder::of(
                        &*self.pool,
                        &Quiet(self),
                        &at.clock,
                        at.keys[side],
                        priced.spots[side],
                        self.depth[1 - side],
                    )
                });
                ladder.iter().any(|l| l.known()).then(|| Arc::new(ladder))
            });
            read(made.as_ref())
        })
    }

    /// What it pays with impact for `mint` in: none for a mint not its own.
    pub(crate) fn ladder_of(&self, mint: MintId) -> dad_search::market::Ladder {
        self.ladders(|ladder| match (ladder, self.mints) {
            (Some(ladder), [base, _]) if base == mint => ladder[0],
            (Some(ladder), [_, quote]) if quote == mint => ladder[1],
            _ => dad_search::market::Ladder::NONE,
        })
    }

    /// **What it pays at most for `input` in**, worked out now at `clock`
    /// on its own accounts, read without counting ([`Quiet`]): none while
    /// it misses an account ([`PoolState::priced_whole`]), where `whole`
    /// asks for it (the index keeps the busy mints' rates).
    pub(crate) fn spot_now(
        &self,
        input: Address,
        clock: &dad_venue::Clock,
        whole: bool,
    ) -> dad_search::market::Spot {
        if whole && !self.priced_whole() {
            return dad_search::market::Spot::NONE;
        }
        dad_search::market::Spot::of(&*self.pool, &Quiet(self), clock, input)
    }

    /// **Whether what it answers now is what it will answer**: not while it
    /// misses an account (a mint not held yet). A request reads it, and the
    /// pool may then pay more than it answers without it: no spot bounds it
    /// till then.
    pub(crate) fn priced_whole(&self) -> bool {
        !matches!(self.status, Status::Missing(_))
    }

    /// **Has what it pays at most each way worked out** at `clock`, on its
    /// own accounts, read without counting ([`Quiet`]): now, or (`ladders`)
    /// with its ladders, the first time they are read
    /// ([`PoolState::spots`], [`PoolState::ladders`]); none while it misses
    /// an account ([`PoolState::priced_whole`]), where `whole` asks for it
    /// (the index keeps the busy mints' rates).
    pub(crate) fn work_out_spot(
        &mut self,
        mint_keys: [Address; 2],
        clock: Option<&dad_venue::Clock>,
        ladders: bool,
        whole: bool,
    ) {
        let clock = clock.filter(|_| !whole || self.priced_whole());
        self.ladder = None;
        self.spot = [dad_search::market::Spot::NONE; 2];
        match clock {
            Some(clock) if ladders => {
                self.ladder = Some(Arc::new(Ladders {
                    clock: *clock,
                    keys: mint_keys,
                    first: std::sync::OnceLock::new(),
                    again: Mutex::new(None),
                }));
            }
            Some(clock) => {
                self.spot_at = self.reads.number();
                self.spot = mint_keys.map(|input| {
                    dad_search::market::Spot::of(&*self.pool, &Quiet(self), clock, input)
                });
            }
            None => {}
        }
    }
}

/// **What a state's spots and ladders are worked out at**, and them once
/// worked out ([`PoolState::spots`], [`PoolState::ladders`]).
pub(crate) struct Ladders {
    /// The clock the state was published at.
    pub(crate) clock: dad_venue::Clock,
    /// Its mints' addresses, as its `mints`.
    pub(crate) keys: [Address; 2],
    first: std::sync::OnceLock<Priced>,
    /// The last worked out since an account the state reads live moved.
    again: Mutex<Option<Arc<Priced>>>,
}

/// **What a state pays**, worked out while its live accounts stood at the
/// number `at` of their moves ([`Reads::good`]).
pub(crate) struct Priced {
    at: AtomicU64,
    spots: [dad_search::market::Spot; 2],
    ladders: std::sync::OnceLock<Option<Arc<[dad_search::market::Ladder; 2]>>>,
}

/// **A state's accounts, read without counting**: its list, else the
/// store, as its module reads them but for the count; what the census
/// quotes a state through, so that taking one counts nothing.
pub(crate) struct Quiet<'a>(pub(crate) &'a PoolState);

impl Accounts for Quiet<'_> {
    fn get(&self, key: &Address) -> Held {
        match self.0.bound(key) {
            Some(bound) => bound.held(&self.0.reads),
            None => Accounts::get(&*self.0.reads.store, key),
        }
    }

    fn moment(&self) -> u64 {
        self.0.moment()
    }

    fn supply_moment(&self) -> u64 {
        self.0.supply_moment()
    }
}

/// **A state's accounts, as its module reads them**: the list, else the
/// store, counted.
impl Accounts for PoolState {
    fn get(&self, key: &Address) -> Held {
        match self.bound(key) {
            Some(bound) => bound.held(&self.reads),
            None => {
                if let Some(count) = self.reads.unbound.get(usize::from(self.venue.0)) {
                    count.inc();
                }
                Accounts::get(&*self.reads.store, key)
            }
        }
    }

    fn moment(&self) -> u64 {
        self.stands.moment(&self.reads)
    }

    fn supply_moment(&self) -> u64 {
        self.stands.supply_moment(&self.reads)
    }
}
