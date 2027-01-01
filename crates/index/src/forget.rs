//! **Forgetting pools**: what the index lets go when the store makes
//! room, least fresh first, and how what it let go is had again.
//!
//! The store files a pool's far arrays, its state and the pool itself by
//! how fresh the pool is (its latest own write, or the latest quote
//! served through it), a far array aging eight times as fast and a state
//! twice ([`dad_store::Writer::state`]): far arrays go first, then
//! states, then pools. The index's follower is told of each before it
//! goes ([`Graph::forget`]):
//!
//! - **a far array**: the pool is published again at the next boundary,
//!   [`Status::Narrowed`] ([`crate::narrow`]);
//! - **a state**: it is let go at once, its bytes credited; the pool stays
//!   in its lists, its accounts in the store. What is kept of it,
//!   [`Asleep`], is enough to open it again: a reader that reaches it
//!   opens it from the store on its own thread ([`Index::wake`]) and asks
//!   the writer to publish it again at the next boundary;
//! - **a whole pool**: where no coin derives it (its entry says so: the
//!   coin it was opened from, or a coin a request derived it from), its
//!   note is written to the directory again, as fresh as the head; it
//!   is counted on both its mints, which are listed no more until it is
//!   published again or read off chain ([`crate::listed`]); then it is
//!   let go at once (its state, its bytes, what marks it), its lists at
//!   the next boundary, and after that boundary its entry: its place is
//!   given to the next pool, its life moved (a place whose lives are spent
//!   once no ask that began before still runs, [`crate::grace`]), and its
//!   address is held only with the mints it is counted on. A pool derived
//!   from a mint is found again by deriving.
//!
//! **Room.** A pool with no state (new, or asleep) that a write marks is
//! opened only while the state tier has room ([`dad_store::Store::room`]):
//! else, where its account names its mints, it is listed asleep. One a
//! reader asked for is opened whatever the room.
//!
//! A state opened by a reader is of one moment, the last boundary's: the
//! store counts its writer's changes ([`dad_store::Store::writes`]), the
//! writer publishes the count with each boundary, and a reader opens a
//! pool asleep from the store only while the count is that before its
//! first read and after its last ([`Index::wake`]). Else the pool is not
//! held for that request (its own account missing), and the writer, asked,
//! publishes it at the next boundary.
//!
//! A pool asleep that a write marks is opened on the writer's thread for
//! what a reader would be answered ([`Graph::doze`]): where its status
//! changed since it was last kept, its mints' epochs move, as for a pool
//! published; one its module refuses is published as any pool is, in no
//! list. The accounts it was priced from are told apart as for a pool
//! published ([`Graph::marks_of`]). Where one held by value is written,
//! comes or goes, what it pays is not known, and it is opened again in its
//! turn, a few such pools a slot ([`Stale`]). It wants them of the store,
//! as a pool published does. Where one it reads live moves, what was kept
//! of what it pays is no more an answer ([`Asleep::spots`]). What is kept
//! of a pool asleep is counted in the part of the pools ([`ASLEEP_BYTES`]),
//! and so are the writer's maps of pairs and of pools the store forgot
//! ([`crate::PAIR_BYTES`]).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, PoisonError};

use dad_cold::PoolNote;
use dad_search::market::{MintId, PoolId, Status, VenueIx};
use dad_store::{Class, Evicted, Freed, Got, Store, UnitId};
use dad_venue::{Address, Candidate, Refusal, Role};

use crate::api::Index;
use crate::apply::{Graph, Want};
use crate::bound::{self, live_class, wanting, Opening, Unopened};
use crate::cell::{life, place, LIVES};
use crate::moment::Stands;
use crate::narrow::{is_far, Lacks};
use crate::publish::{status_of, STOPPED};
use crate::state::{At, Bind, Bound, PoolState, Read, Reads};

/// **The most pools readers ask the writer to open again** between two
/// boundaries; past them, a reader opens the pool on its own thread again
/// until one of its asks is taken.
pub const WAKES: usize = 256;

/// **What is kept of a pool asleep is counted at**, in the part of the
/// pools beside the pool: what is kept as it is laid out and the two
/// counts of its `Arc`; and [`LIVE_BYTES`] for each live cell it reads.
pub const ASLEEP_BYTES: u64 = (size_of::<Asleep>() + 2 * size_of::<usize>()) as u64;
/// What each live cell a pool asleep reads is counted at.
pub const LIVE_BYTES: u64 = size_of::<(Address, u32)>() as u64;

/// What `asleep` is counted at.
pub(crate) fn kept_bytes(asleep: &Asleep) -> u64 {
    ASLEEP_BYTES + LIVE_BYTES * asleep.lives.len() as u64
}

/// **What is kept of a pool listed with no state**: enough to open it
/// again, list it, and say how deep it is and what a reader is answered.
#[derive(Debug)]
pub(crate) struct Asleep {
    pub(crate) key: Address,
    /// Which of its account's pairs it is.
    pub(crate) pair: u16,
    pub(crate) text: Arc<str>,
    pub(crate) order: u32,
    /// The place of its venue in the registry.
    pub(crate) place: usize,
    /// The coin a request derived it from, what it is opened with.
    pub(crate) coin: Option<Address>,
    pub(crate) mints: [MintId; 2],
    pub(crate) mint_keys: [Address; 2],
    /// What its vaults held, as its last state or its account said.
    pub(crate) depth: [u64; 2],
    /// What it pays at most each way, as its last state said.
    pub(crate) spot: [dad_search::market::Spot; 2],
    /// The number of the live accounts' moves its spots were worked out at
    /// ([`Reads::good`]).
    pub(crate) spot_at: AtomicU64,
    /// What a reader is answered of it, as the writer last opened it:
    /// where a write changes it, its mints' epochs move.
    pub(crate) status: Status,
    /// The live cells its last state read, by address.
    pub(crate) lives: Box<[(Address, u32)]>,
    /// An account it was priced from by value was written since: what it
    /// pays is not known until it is opened again ([`Stale`]).
    pub(crate) stale: AtomicBool,
}

/// The most pools asleep opened again a slot for an account written that is
/// not their own.
const STALE_AGAIN: usize = 64;

/// **The pools asleep an account moved under**, in the order it did: what
/// each pays is not known from the boundary that follows, and a few a slot
/// ([`STALE_AGAIN`]) are opened again. Thousands can read one account a
/// venue writes at every swap; a pool published pays for that with a state
/// a reader is served, and a pool asleep has none.
#[derive(Default)]
pub(crate) struct Stale {
    /// Since the last boundary.
    pub(crate) now: Vec<PoolId>,
    /// To be opened again.
    line: VecDeque<PoolId>,
    /// The slot some were last opened again in, and how many.
    at: (u64, usize),
}

impl Asleep {
    /// What it pays at most each way, as its last state said: not known
    /// once an account it was priced from moved.
    pub(crate) fn spots(&self, reads: &Reads) -> [dad_search::market::Spot; 2] {
        match !self.waits() && reads.good(&self.spot_at, self.lives.iter().map(|(_, id)| *id)) {
            true => self.spot,
            false => [dad_search::market::Spot::NONE; 2],
        }
    }

    /// Whether it waits to be opened again ([`Stale`]).
    pub(crate) fn waits(&self) -> bool {
        self.stale.load(Ordering::Acquire)
    }

    /// Whether it had spots, which no longer hold: an account it reads live
    /// moved. Not where it waits to be opened again ([`Stale`]).
    pub(crate) fn moved(&self, reads: &Reads) -> bool {
        !self.waits()
            && self.spot.iter().any(|spot| spot.known())
            && !self.spots(reads)[0].known()
            && !self.spots(reads)[1].known()
    }

    /// What it pays at most for `mint` in: none for a mint not its own.
    pub(crate) fn spot_of(&self, mint: MintId, reads: &Reads) -> dad_search::market::Spot {
        match self.mints {
            [base, _] if base == mint => self.spots(reads)[0],
            [_, quote] if quote == mint => self.spots(reads)[1],
            _ => dad_search::market::Spot::NONE,
        }
    }

    fn live(&self, key: &Address) -> Option<u32> {
        self.lives.iter().find(|(k, _)| k == key).map(|(_, id)| *id)
    }
}

impl Index {
    /// **A reader asks the writer to open the pool at `at` again**: one
    /// try of the list's lock, never a wait; a list full, or held by
    /// another this moment, is passed.
    pub(crate) fn ask(&self, at: u32) {
        if let Ok(mut wakes) = self.wakes.try_lock() {
            if wakes.len() < WAKES && !wakes.contains(&at) {
                wakes.push(at);
            }
        }
    }

    /// The pools asked for since the last boundary, the list emptied.
    pub(crate) fn take_wakes(&self, into: &mut Vec<u32>) {
        into.clear();
        let mut wakes = self.wakes.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::swap(&mut *wakes, into);
    }

    /// **The state of the pool numbered `at`**: as published, else, for a
    /// pool asleep, opened from the store on this thread
    /// ([`Index::wake`]), the writer asked to publish it where `ask`;
    /// nothing where its place no longer holds the pool of that number's
    /// life ([`crate::cell::number`]).
    pub(crate) fn state_or_wake(&self, at: PoolId, ask: bool) -> Option<Arc<PoolState>> {
        self.held_at(place(at), Some(life(at)), ask)
    }

    /// **The state of the pool at `place`**, as [`Index::state_or_wake`]
    /// reads it, of its place's `life` where one is given, else of any.
    pub(crate) fn held_at(
        &self,
        place: u32,
        life: Option<u32>,
        ask: bool,
    ) -> Option<Arc<PoolState>> {
        let cell = self.pools.get(place)?;
        let mut published = cell.load();
        let asleep = match &published {
            Some(_) => None,
            None => cell.asleep.load(),
        };
        // Neither: the writer installed a state between the two loads, and
        // cleared what was kept asleep after it.
        if published.is_none() && asleep.is_none() {
            published = cell.load();
        }
        // What was loaded is of the life read after it.
        if life.is_some_and(|life| !cell.holds(life)) {
            return None;
        }
        if let Some(state) = published {
            return Some(state);
        }
        let asleep = asleep?;
        if ask {
            self.ask(place);
        }
        self.wake(&asleep)
    }

    /// **A state of the pool asleep, of the last boundary's moment**:
    /// opened from the store ([`Index::open_asleep`]) only where the store
    /// was not written since the writer published that boundary, before
    /// the first account is read and after the last, so that every
    /// account is as the store held it then; else a stand-in missing its
    /// own account: the pool is not held for this request, and the writer,
    /// asked, publishes it at the next boundary.
    pub(crate) fn wake(&self, asleep: &Asleep) -> Option<Arc<PoolState>> {
        let store = &*self.reads.store;
        let moment = self.moment.load(Ordering::Acquire);
        if store.writes() == moment {
            let woken = self.open_asleep(asleep);
            if store.writes() == moment {
                return woken;
            }
        }
        self.not_held(asleep)
    }

    /// **A stand-in for the pool asleep, not held for this request**: its
    /// status is its own account missing, and a quote is refused for it.
    fn not_held(&self, asleep: &Asleep) -> Option<Arc<PoolState>> {
        let venue = *self.registry.venues().get(asleep.place)?;
        let key = asleep.key;
        Some(Arc::new(PoolState {
            pool: Unopened::of(venue.info(), key, asleep.mint_keys, Refusal::NotHeld(key)),
            key,
            text: asleep.text.clone(),
            order: asleep.order,
            venue: VenueIx(asleep.place as u16),
            mints: asleep.mints,
            status: Status::Missing(key),
            state_slot: At::new(0),
            oldest: At::new(0),
            rests: bound::no_rests(),
            lives: false,
            depth: asleep.depth,
            // Missing its own account: not known ([`PoolState::priced_whole`])
            // where the index keeps the busy mints' rates.
            spot: if self.ladders {
                [dad_search::market::Spot::NONE; 2]
            } else {
                asleep.spots(&self.reads)
            },
            spot_at: self.reads.number(),
            ladder: None,
            bound: Arc::from([]),
            reads: self.reads.clone(),
            stands: Stands::never(),
            missing_since: 0,
        }))
    }

    /// **A state of the pool asleep**, opened from what the store holds
    /// now, as [`Graph`] builds one: every account read by value but those
    /// read live whose cell it kept, the pool opened with the coin it was
    /// derived from where a request derived it; `None` where its own
    /// account is not held or not on chain. A refusal to open it is a
    /// stand-in that says it ([`Unopened`]). Of one moment on the
    /// writer's thread; on a reader's, only as [`Index::wake`] checks it.
    pub(crate) fn open_asleep(&self, asleep: &Asleep) -> Option<Arc<PoolState>> {
        self.opened_asleep(asleep).map(|(state, _)| Arc::new(state))
    }

    /// The same, and every account its open read.
    fn opened_asleep(&self, asleep: &Asleep) -> Option<(PoolState, Vec<Address>)> {
        let store = &*self.reads.store;
        let key = asleep.key;
        let (own, own_slot) = match store.get(&key) {
            Got::Present(account, slot, _) => (account, slot),
            Got::Absent(_) | Got::NotHeld => return None,
        };
        let venue = *self.registry.venues().get(asleep.place)?;
        let at = Candidate {
            pool: key,
            mint: asleep.coin,
            pair: asleep.pair,
        };
        let opening = Opening::new(store, Vec::new());
        let (pool, refused, waits) = match venue.open(&at, &opening) {
            Ok(pool) => (pool, None, None),
            Err(Refusal::Absent(gone)) if gone == key => return None,
            Err(refusal) => (
                Unopened::of(venue.info(), key, asleep.mint_keys, refusal.clone()),
                Some(status_of(refusal.clone())),
                wanting(&refusal),
            ),
        };
        let opened = opening.read();
        let pair = pool.pair();
        let mints = [pair.base.mint, pair.quote.mint];
        let keys = bound::keys(&*pool, store);
        let near = bound::near(&*pool, store);
        let mut list = Vec::with_capacity(keys.len());
        let mut lacks = Lacks::default();
        let (mut state_slot, mut oldest, mut lives) = (None::<u64>, u64::MAX, false);
        for (at, k) in keys.iter().enumerate() {
            let (bind, read, moves) = if at == 0 {
                (Bind::Own(own.clone()), Read::Present(own_slot), true)
            } else {
                let got = store.get(k);
                let live = live_class(&self.registry, &mints, k, &got, pool.shared(k));
                match (live, asleep.live(k)) {
                    (true, Some(cell)) => {
                        lives = true;
                        (Bind::Live(cell), self.reads.live_read(cell), false)
                    }
                    _ => {
                        let (bind, read) = match got {
                            Got::Present(account, slot, _) => {
                                (Bind::Own(account), Read::Present(slot))
                            }
                            Got::Absent(slot) => (Bind::Absent, Read::Absent(slot)),
                            Got::NotHeld => (Bind::NotHeld, Read::NotHeld),
                        };
                        (bind, read, !live)
                    }
                }
            };
            if at > 0 {
                lacks.see(k, is_far(k, &key, &mints, &near), read);
            }
            if let (Some(slot), false) = (read.slot(), matches!(bind, Bind::Live(_))) {
                oldest = oldest.min(slot);
                if moves {
                    state_slot = Some(state_slot.map_or(slot, |s| s.min(slot)));
                }
            }
            list.push(Bound {
                key: *k,
                slot: At::new(read.slot().unwrap_or(0)),
                bind,
            });
        }
        list.sort_unstable_by_key(|b| b.key);
        let stopped = (venue.trading(Role::Pool, &own.data) == Some(false)).then_some(STOPPED);
        let status = refused.unwrap_or_else(|| lacks.status(stopped));
        let mut depth = [0u64; 2];
        if let Some(named) = venue.names_pair(Role::Pool, &own.data, asleep.pair) {
            for (side, vault) in named.vaults.iter().enumerate() {
                if let Some(vault) = vault {
                    depth[side] = dad_token::account::balance(store, vault).unwrap_or(0);
                }
            }
        }
        let ids = mints.map(|m| self.keys.get(&m));
        // What it misses is not wanted yet: from the boundary that
        // publishes it, at a head not known here, and a making of it
        // before that boundary is not fed. No absence of it settles on
        // this state (`u64::MAX`): the request reads it, and the state
        // published after says from when it is wanted.
        let missing_since = match status {
            Status::Missing(_) => u64::MAX,
            _ => 0,
        };
        let mut state = PoolState {
            pool,
            key,
            text: asleep.text.clone(),
            order: asleep.order,
            venue: VenueIx(asleep.place as u16),
            mints: match ids {
                [Some(a), Some(b)] => [a, b],
                _ => asleep.mints,
            },
            status,
            state_slot: At::new(state_slot.unwrap_or(0)),
            oldest: At::new(oldest),
            rests: bound::rests(store, &key, &mints, &keys, &opened, waits),
            lives,
            depth,
            spot: [dad_search::market::Spot::NONE; 2],
            spot_at: self.reads.number(),
            ladder: None,
            bound: list.into(),
            reads: self.reads.clone(),
            stands: Stands::never(),
            missing_since,
        };
        // A pool woken has no ladder until it is published again.
        state.work_out_spot(
            mints,
            dad_search::market::Market::clock(self).as_ref(),
            false,
            self.ladders,
        );
        Some((state, opened))
    }
}

impl Graph {
    /// **The store is about to forget `victim`** (see the
    /// [module](self)): what the index freed of its own.
    pub(crate) fn forget(&mut self, index: &Index, store: &Store, victim: &Evicted) -> Freed {
        let id = PoolId(victim.unit.0);
        let entry = (victim.unit != UnitId::NONE)
            .then(|| self.pools.get(id.0 as usize))
            .flatten();
        let held = self.held;
        let bytes = match (victim.class, entry) {
            (Class::State, Some(_)) => self.sleep(index, id),
            (Class::Own, Some(entry)) => {
                let key = entry.key;
                self.forgot(victim);
                let mut freed = self.leave(index, store, id);
                // The pairs of one account leave together, and come back
                // so once it is written again.
                if !self.siblings.is_empty() {
                    let first = self.pool_ids.get(&key).copied();
                    let pairs = first.into_iter().chain(self.siblings_of(&key));
                    for other in pairs.filter(|other| *other != id).collect::<Vec<_>>() {
                        freed += self.leave(index, store, other);
                    }
                }
                freed
            }
            _ => {
                self.forgot(victim);
                0
            }
        };
        // What the entry let go is seen by the sweep that asked.
        self.count_maps(index);
        Freed {
            bytes: bytes + held.saturating_sub(self.held),
        }
    }

    /// **Lets the state of the pool `id` go**, now: the pool stays listed,
    /// asleep. The bytes freed: its state's, less what is kept.
    pub(crate) fn sleep(&mut self, index: &Index, id: PoolId) -> u64 {
        self.sleep_paying(index, id, true)
    }

    /// The same; what it pays is not worked out where it is not `known`: an
    /// account it was priced from was written since.
    fn sleep_paying(&mut self, index: &Index, id: PoolId, known: bool) -> u64 {
        let Some(cell) = index.pools.get(id.0) else {
            return 0;
        };
        let entry = &self.pools[id.0 as usize];
        let (Some(bytes), true) = (entry.bytes, entry.known) else {
            return 0;
        };
        let Some(state) = cell.load() else {
            return 0;
        };
        let lives = state
            .bound
            .iter()
            .filter_map(|b| match b.bind {
                Bind::Live(cell) => Some((b.key, cell)),
                _ => None,
            })
            .collect();
        let mint_keys = state.mints.map(|m| self.mints[m.0 as usize].key);
        // A state built before the clock was held has no spot: worked out
        // now, while the state is here, so that what is kept bounds the
        // pool asleep.
        let mut spot = match known {
            true => state.spots(),
            false => [dad_search::market::Spot::NONE; 2],
        };
        match dad_search::market::Market::clock(index) {
            _ if !known => {}
            Some(clock) => {
                for side in 0..2 {
                    if !spot[side].known() {
                        spot[side] = state.spot_now(mint_keys[side], &clock, index.ladders);
                    }
                }
            }
            None => self.unclocked.push(id),
        }
        let asleep = Asleep {
            key: state.key,
            pair: entry.pair,
            text: state.text.clone(),
            order: state.order,
            place: entry.place,
            coin: entry.coin,
            mints: state.mints,
            mint_keys,
            depth: state.depth,
            spot,
            spot_at: index.reads.number(),
            status: state.status.clone(),
            lives,
            stale: AtomicBool::new(false),
        };
        drop(state);
        let kept = kept_bytes(&asleep);
        index.set_asleep(id, Some(asleep));
        cell.replace_state(None);
        let entry = &mut self.pools[id.0 as usize];
        entry.bytes = None;
        entry.asleep = true;
        if let Some(c) = &index.counted {
            c.ledger.evicted(c.states, 1, bytes);
        }
        bytes.saturating_sub(kept)
    }

    /// **The pool `id` is listed asleep**: not opened for want of room,
    /// its account naming its mints. It is opened here, on the writer's
    /// thread, for what a reader would be answered and its depth, and the
    /// state let go: where that answer changed since it was last kept, its
    /// mints' epochs move, as for a pool published. What marks it from now
    /// on, and the live cells it is read by, are those of the state
    /// ([`Graph::marks_of`]). A mint of it not held is asked for at
    /// `slot`, its own account's, as for a pool opened: the feed brings back
    /// a pool the store forgot without its mints, and no request may come
    /// for it. Any other account it misses may be younger than the pool, and
    /// waits for a request. `false`, and nothing done, where its module
    /// refuses it, or its account is not held: it is published as any pool
    /// is, a pool refused being in no list.
    pub(crate) fn doze(
        &mut self,
        index: &Index,
        store: &Store,
        id: PoolId,
        slot: u64,
        wants: &mut Vec<Want>,
    ) -> bool {
        let entry = &self.pools[id.0 as usize];
        let Some(named) = entry.named else {
            return false;
        };
        let pair = entry.pair;
        let (key, text, order, place, coin) = (
            entry.key,
            entry.text.clone(),
            entry.order,
            entry.place,
            entry.coin,
        );
        let mints = named.map(|m| self.mint(index, store, m));
        let lives = named
            .iter()
            .zip(mints)
            .map(|(k, m)| (*k, self.mints[m.0 as usize].live))
            .collect();
        let mut asleep = Asleep {
            key,
            pair,
            text,
            order,
            place,
            coin,
            mints,
            mint_keys: named,
            depth: [0; 2],
            spot: [dad_search::market::Spot::NONE; 2],
            spot_at: index.reads.number(),
            status: Status::Trades,
            lives,
            stale: AtomicBool::new(false),
        };
        let Some((state, opened)) = index.opened_asleep(&asleep) else {
            return false;
        };
        if matches!(state.status, Status::Refused(_)) {
            return false;
        }
        asleep.depth = state.depth;
        asleep.spot = state.spots();
        asleep.status = state.status.clone();
        let mut lives = asleep.lives.into_vec();
        lives.extend(self.marks_of(index, store, id, &state, &opened, wants));
        asleep.lives = lives.into();
        drop(state);
        self.ask_mints(store, named, slot);
        // Opened before the clock was held: no spot yet, worked out with
        // the states built before it, once it is ([`Index::spot_asleep`]).
        if dad_search::market::Market::clock(index).is_none() {
            self.unclocked.push(id);
        }
        let status = asleep.status.clone();
        let was = index.set_asleep(id, Some(asleep));
        // Listed again: a pool the store forgot is in memory once more.
        if self.forgot.contains_key(&key) {
            self.returned.push(key);
        }
        let entry = &mut self.pools[id.0 as usize];
        if !entry.asleep && entry.bytes.is_none() {
            entry.asleep = true;
            if let Some(c) = &index.counted {
                c.ledger.charge(c.pools, 1, 0);
            }
            self.epochs.extend(mints);
        } else if was.is_none_or(|was| was.status != status) {
            self.epochs.extend(mints);
        }
        self.list(id, Some(mints));
        self.near_touch(id, &mints);
        true
    }

    /// **The pools past the bound of one account's write**
    /// ([`Graph::all_moved_under`]), at the boundary that follows it: the
    /// state of each is let go, for what it answers is of the account
    /// before, and it is in the line of those to open again; a reader that
    /// reaches it before opens it on its own thread, as any pool asleep.
    /// One marked since is published at this boundary, and keeps it.
    pub(crate) fn let_over_go(&mut self, index: &Index) {
        for id in std::mem::take(&mut self.over) {
            let entry = &self.pools[id.0 as usize];
            if entry.marked || !entry.known {
                continue;
            }
            if entry.bytes.is_some() {
                self.sleep_paying(index, id, false);
                self.states.push((UnitId(id.0), 0));
            }
            self.open_later(id);
        }
    }

    /// **The pools asleep an account moved under, dealt with** at a boundary
    /// of the slot `head` ([`Stale`]): what each pays is not known, and the
    /// next few of the line are marked, to be opened again.
    pub(crate) fn open_stale(&mut self, index: &Index, head: u64) {
        for id in std::mem::take(&mut self.stale.now) {
            let entry = &mut self.pools[id.0 as usize];
            if !entry.waits() {
                continue;
            }
            if let Some(cell) = index.pools.get(id.0) {
                cell.asleep.with(|asleep| {
                    if let Some(asleep) = asleep {
                        asleep.stale.store(true, Ordering::Release);
                    }
                });
            }
            if !std::mem::replace(&mut entry.queued, true) {
                self.stale.line.push_back(id);
            }
            for mint in entry.listed.iter().flatten() {
                if let Some(book) = self.books.get_mut(mint) {
                    book.unknown(id);
                }
            }
        }
        if self.stale.at.0 != head {
            self.stale.at = (head, 0);
        }
        while self.stale.at.1 < STALE_AGAIN {
            let Some(id) = self.stale.line.pop_front() else {
                break;
            };
            let entry = &mut self.pools[id.0 as usize];
            entry.queued = false;
            if entry.waits() {
                self.stale.at.1 += 1;
                self.mark(id);
            }
        }
    }

    /// **What marks the pool `id`, asleep, from now on** ([`Graph::register`]):
    /// as for a pool published, the accounts `state` holds by value, the
    /// vaults its account names and what its open read (`opened`); and the
    /// cells of those it reads live beside its mints, which are answered.
    /// Never opened before, its account alone marked it: a write of its
    /// vault, or of a vault or a config many pools read, left what it was
    /// said to pay at most as it was.
    fn marks_of(
        &mut self,
        index: &Index,
        store: &Store,
        id: PoolId,
        state: &PoolState,
        opened: &[Address],
        wants: &mut Vec<Want>,
    ) -> Vec<(Address, u32)> {
        let pair = state.pool.pair();
        let mints = [pair.base.mint, pair.quote.mint];
        let entry = &self.pools[id.0 as usize];
        let named = self
            .registry
            .venues()
            .get(entry.place)
            .zip(state.bound(&state.key))
            .and_then(|(venue, own)| match &own.bind {
                Bind::Own(own) => venue.names_pair(Role::Pool, &own.data, entry.pair),
                _ => None,
            });
        let vaults = named.into_iter().flat_map(|n| n.vaults).flatten();
        let mut readers = std::mem::take(&mut self.keys);
        readers.clear();
        let mut lives = Vec::new();
        for bound in state.bound.iter() {
            let key = bound.key;
            if key == state.key || mints.contains(&key) {
                continue;
            }
            let got = store.get(&key);
            let shared = state.pool.shared(&key);
            if live_class(&self.registry, &mints, &key, &got, shared) {
                let cell = self.shared.id(&index.reads, key, &got);
                if shared {
                    self.shared.declare(cell, state.pool.paid(&key));
                }
                lives.push((key, cell));
            } else {
                readers.push(key);
            }
        }
        for key in vaults.chain(opened.iter().copied()) {
            if key != state.key
                && !mints.contains(&key)
                && state.bound(&key).is_none()
                && !readers.contains(&key)
            {
                readers.push(key);
            }
        }
        // Each held is wanted in its unit, as a pool published wants it:
        // held for another pool alone, it went with that pool, and its
        // writes after were told to none.
        let near = bound::near(&*state.pool, store);
        for key in lives.iter().map(|(key, _)| key).chain(&readers) {
            if matches!(store.get(key), Got::Present(..)) {
                // What its open alone read is near, as in a pool published.
                let read = state.bound(key).is_some();
                let class = match read && is_far(key, &state.key, &mints, &near) {
                    true => Class::Far,
                    false => Class::Own,
                };
                self.want(index, store, id, *key, class, wants);
            }
        }
        self.keys = readers;
        self.register(id, lives.iter().map(|(_, cell)| *cell).collect());
        lives
    }

    /// **The pool `id`, listed asleep, is so no more**: out of its lists,
    /// not counted, as a pool its module did not open is.
    pub(crate) fn undoze(&mut self, index: &Index, id: PoolId) {
        let entry = &mut self.pools[id.0 as usize];
        if !std::mem::take(&mut entry.asleep) {
            return;
        }
        if let Some(c) = &index.counted {
            c.ledger.credit(c.pools, 1, 0);
        }
        let listed = entry.listed;
        index.set_asleep(id, None);
        if let Some(mints) = listed {
            self.epochs.extend(mints);
        }
        self.list(id, None);
    }

    /// **Lets the whole pool `id` go**, now (see the [module](self)): the
    /// bytes of its state freed. Its place stays, counted, and what its
    /// entry still holds goes with it after the next boundary
    /// ([`Graph::free_left`]).
    pub(crate) fn leave(&mut self, index: &Index, store: &Store, id: PoolId) -> u64 {
        let entry = &self.pools[id.0 as usize];
        let freed = entry.bytes.unwrap_or(0);
        if entry.known && (entry.bytes.is_some() || entry.asleep) {
            let (key, place) = (entry.key, entry.place);
            // A pool a coin derives, as the entry knows: found again by
            // deriving, with no note and no derivation here.
            let derived = entry.coin.is_some() || entry.derived;
            let state = index.pools.get(id.0).and_then(|cell| cell.load());
            let listed = entry.listed;
            let mints = listed.map(|m| m.map(|m| self.mints[m.0 as usize].key));
            let reads: Vec<Address> = match &state {
                Some(state) => crate::publish::noted_reads(&state.bound, &entry.keys, &key),
                None => entry.keys.clone(),
            };
            if let (Some(venue), Some(mints)) = (self.registry.venues().get(place).copied(), mints)
            {
                if !derived {
                    let note = PoolNote::new(key, venue.info().id, mints, reads, store.head());
                    // A note is a hypothesis: one not written costs a
                    // later read, never a quote.
                    let _ = index.dir.note(&note);
                }
            }
            // Its mints are listed no more until it is in memory again.
            if let Some(counted) = state.as_ref().map(|s| s.mints).or(listed) {
                self.forget_pool(index, key, counted);
            }
        }
        self.remove(index, id, true);
        self.leaving.push(id);
        freed
    }

    /// **The pools that left since the last boundary let go of their
    /// entries**, once their lists were published: each address held
    /// nowhere but with the mints it is counted on, each place free for
    /// the next pool, its life moved, so that the next pool's number is
    /// one no reader holds; a place whose lives are spent waits to be
    /// given back ([`Graph::give_back`]). One written again meanwhile is
    /// kept.
    pub(crate) fn free_left(&mut self, index: &Index) {
        for id in std::mem::take(&mut self.leaving) {
            let Some(entry) = self.pools.get_mut(id.0 as usize) else {
                continue;
            };
            if entry.known || entry.listed.is_some() || entry.marked {
                continue;
            }
            let (key, pair) = (entry.key, entry.pair);
            let held = match pair {
                0 => self.pool_ids.get(&key),
                _ => self.siblings.get(&(key, pair)),
            };
            if held != Some(&id) {
                continue;
            }
            match pair {
                0 => self.pool_ids.remove(&key),
                _ => self.siblings.remove(&(key, pair)),
            };
            let was = std::mem::replace(entry, crate::apply::Entry::free());
            self.held = self.held + entry.held() - was.held();
            // Nothing holds the number for the pool that left.
            self.posted.remove(&id);
            self.migrations.forget(id);
            // A new life, before any state of the next pool is published
            // in it; a place whose lives are spent is given to none until
            // no ask that began before this still runs.
            index.set_asleep(id, None);
            let life = index.pools.get(id.0).map_or(LIVES, |cell| {
                cell.replace_state(None);
                cell.used.store(0, Ordering::Relaxed);
                cell.life.fetch_add(1, Ordering::Release) + 1
            });
            if life < LIVES {
                self.free.push(id);
            } else {
                // Spent: the place, counted as every place is, waits to
                // be given back.
                index.spent.fetch_add(1, Ordering::Relaxed);
                self.spent_now.push(id);
            }
        }
        self.give_back(index);
    }

    /// **The spent places no ask can hold a number of given back**, their
    /// lives started again: the era moved on twice since each was spent
    /// ([`crate::grace`]), at most twice a boundary, and only while a
    /// place waits.
    pub(crate) fn give_back(&mut self, index: &Index) {
        for _ in 0..2 {
            if self.spent_now.is_empty() && self.spent_before.is_empty() {
                return;
            }
            if !index.grace.advance(index.head.load(Ordering::Relaxed)) {
                return;
            }
            // Spent before the era that just ended began: every ask that
            // began before them has ended.
            for id in self.spent_before.drain(..) {
                if let Some(cell) = index.pools.get(id.0) {
                    cell.life.store(0, Ordering::Release);
                }
                index.spent.fetch_sub(1, Ordering::Relaxed);
                self.free.push(id);
            }
            std::mem::swap(&mut self.spent_now, &mut self.spent_before);
        }
    }
}

impl Index {
    /// **The spots of the pool `id` asleep, worked out** where what is kept
    /// of it has none, or an account it reads live moved since: opened from
    /// what the store holds, at the clock now.
    pub(crate) fn spot_asleep(&self, id: PoolId) {
        let Some(asleep) = self.pools.get(id.0).and_then(|cell| cell.asleep.load()) else {
            return;
        };
        if asleep.spots(&self.reads).iter().all(|spot| spot.known()) {
            return;
        }
        let Some(state) = self.open_asleep(&asleep) else {
            return;
        };
        let spot = state.spots();
        drop(state);
        let again = Asleep {
            key: asleep.key,
            pair: asleep.pair,
            text: asleep.text.clone(),
            order: asleep.order,
            place: asleep.place,
            coin: asleep.coin,
            mints: asleep.mints,
            mint_keys: asleep.mint_keys,
            depth: asleep.depth,
            spot,
            spot_at: self.reads.number(),
            status: asleep.status.clone(),
            lives: asleep.lives.clone(),
            stale: AtomicBool::new(asleep.waits()),
        };
        self.set_asleep(id, Some(again));
    }

    /// **What is kept of the pool `id` asleep is `asleep` now**, in its
    /// cell, counted in the part of the pools ([`ASLEEP_BYTES`]), what was
    /// kept before credited: the writer's alone. What was kept before.
    pub(crate) fn set_asleep(&self, id: PoolId, asleep: Option<Asleep>) -> Option<Arc<Asleep>> {
        let cell = self.pools.get(id.0)?;
        let new = asleep.map(Arc::new);
        let charged = new.as_deref().map_or(0, kept_bytes);
        let old = cell.replace_asleep(new);
        let credited = old.as_deref().map_or(0, kept_bytes);
        if let Some(c) = &self.counted {
            if charged > 0 {
                c.ledger.charge(c.pools, 0, charged);
            }
            if credited > 0 {
                c.ledger.credit(c.pools, 0, credited);
            }
        }
        old
    }
}
