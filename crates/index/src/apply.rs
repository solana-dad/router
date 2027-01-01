//! **Write by write**: what the index does when the writer's loop tells
//! it of an account put into the store, of a transaction's balances, and
//! of what the store forgets. Nothing is published here: a pool a write
//! changes is marked, and republished once at the next boundary
//! ([`crate::publish`]).
//!
//! | The write is | The index does |
//! |---|---|
//! | an opened pool's account | marks it |
//! | a new pool account naming its mints | an entry, a row for each mint, wants each named vault and mint in its unit, marks it: at the boundary it is opened and its edges come |
//! | a new pool account that does not name them | marks it: opened at the boundary to learn its pair, with the coin a request derived it from where the memo holds it ([`crate::memo`]), else (a curve no request derived) nothing |
//! | a pool a coin derives, written while not opened, or an absence | the coin's looks worked out again at the boundary ([`crate::open`]) |
//! | an account a pool reads by value, or one a pool's module refused for | marks those pools |
//! | an account naming its pool (`pool_of`) | marks that pool |
//! | an account read live (a mint, a config, a sysvar) | its cell is read again at the boundary; where it came or went, its readers are marked |
//! | a balance a transaction left | as a write of its account |
//! | what the store forgets | a unit's pool, a far array's readers, a lone account's readers: marked |
//!
//! A pool's account turned absent, refused bytes, a pool that stopped:
//! what its republish finds ([`crate::publish`]); a pool a coin derives
//! that stopped having priced: what the boundary's end does of it
//! ([`crate::stopped`]).

use std::collections::{BTreeMap, BTreeSet};
use std::mem::{align_of, size_of};
use std::sync::Arc;
use std::time::Instant;

use dad_budget::{Ledger, PartId};
use dad_search::market::{order, MintId, PoolId};
use dad_store::{Class, Coverage, Evicted, Got, Origin, Store, UnitId};
use dad_venue::{Address, Clock, Pool, Registry, Role, Venue};

use crate::api::{Index, ARC_COUNTS};
use crate::graph::{shard, MintEntry, MintList};
use crate::order::Change;
use crate::outgrown::length;
use crate::pairs::Pairs;
use crate::shared::{live_of, One, Shared};

/// What the index wants of the store: an account, the unit it is wanted
/// in, and as what.
pub(crate) type Want = (Address, UnitId, Class);

/// A pool that came into or left a list: the mints it was listed
/// between, and those it is now.
pub(crate) type Moved = (PoolId, Option<[MintId; 2]>, Option<[MintId; 2]>);

/// **A pool, as the writer keeps it.**
pub(crate) struct Entry {
    pub(crate) key: Address,
    /// Which of its account's pairs it is ([`Venue::pairs`]).
    pub(crate) pair: u16,
    pub(crate) text: Arc<str>,
    pub(crate) order: u32,
    /// The place of its venue in the registry.
    pub(crate) place: usize,
    /// Its account is held and a venue calls it a pool.
    pub(crate) known: bool,
    /// The mints its account names, in the order of its pair.
    pub(crate) named: Option<[Address; 2]>,
    /// The mints in whose lists it is.
    pub(crate) listed: Option<[MintId; 2]>,
    /// The accounts whose writes mark it, besides its own.
    pub(crate) keys: Vec<Address>,
    /// The live cells it holds that are not its mints'.
    pub(crate) lives: Vec<u32>,
    /// What it wanted of the store, with the class it last wanted each as,
    /// in the order of the accounts.
    pub(crate) wanted: Vec<(Address, Class)>,
    /// Noted in the directory.
    pub(crate) noted: bool,
    /// Marked, to be republished at the next boundary.
    pub(crate) marked: bool,
    /// The bytes its state is counted at; `None` where it has none.
    pub(crate) bytes: Option<u64>,
    /// The coin it was derived from, where a request derived it: what it
    /// is opened with, its account not naming it ([`crate::derive`]).
    pub(crate) coin: Option<Address>,
    /// A coin the memo holds derives it: its writes are what the coin's
    /// looks are worked out again on.
    pub(crate) derived: bool,
    /// Listed with no state, counted as a pool ([`crate::forget`]).
    pub(crate) asleep: bool,
    /// Asleep, and an account it was priced from was written since
    /// ([`crate::forget::Stale`]).
    pub(crate) stale: bool,
    /// In the line of the pools to open again for it.
    pub(crate) queued: bool,
    /// A reader asked for it: opened at the next boundary, whatever the
    /// room.
    pub(crate) asked: bool,
}

impl Entry {
    /// A place no pool holds.
    pub(crate) fn free() -> Entry {
        Entry::of(Address::default(), 0, Arc::from(""))
    }

    /// The entry of the pool at `key`, whose text is `text`, known of
    /// nothing else yet.
    fn of(key: Address, pair: u16, text: Arc<str>) -> Entry {
        Entry {
            key,
            pair,
            order: order(&text),
            text,
            place: 0,
            known: false,
            named: None,
            listed: None,
            keys: Vec::new(),
            lives: Vec::new(),
            wanted: Vec::new(),
            noted: false,
            marked: false,
            bytes: None,
            coin: None,
            derived: false,
            asleep: false,
            stale: false,
            queued: false,
            asked: false,
        }
    }

    /// Whether it has no state, waits to be opened again and is not marked
    /// yet ([`crate::forget::Stale`]).
    pub(crate) fn waits(&self) -> bool {
        self.stale && !self.marked && self.bytes.is_none()
    }

    /// **What the entry holds past its layout**, as allocated: its lists
    /// at their capacities (an account 32 bytes, a live cell 4, an account
    /// wanted with its class 33), and its text with the two counts of its
    /// `Arc`, rounded up to a pointer's alignment.
    pub(crate) fn held(&self) -> u64 {
        let text = (ARC_COUNTS + self.text.len()).next_multiple_of(align_of::<usize>());
        (self.keys.capacity() * size_of::<Address>()
            + self.lives.capacity() * size_of::<u32>()
            + self.wanted.capacity() * size_of::<(Address, Class)>()
            + text) as u64
    }
}

/// **The writer's side of the index**: every pool and mint it knows, what
/// marks each pool, and what is marked since the last boundary.
pub(crate) struct Graph {
    pub(crate) registry: Arc<Registry>,
    pub(crate) pools: Vec<Entry>,
    pub(crate) pool_ids: BTreeMap<Address, PoolId>,
    /// The other pairs of the accounts that trade more than one
    /// ([`Venue::pairs`]), by the account and the pair's place, from 1.
    pub(crate) siblings: BTreeMap<(Address, u16), PoolId>,
    pub(crate) mints: Vec<MintEntry>,
    /// The mints' numbers, by the shard a reader finds them in.
    pub(crate) shards: Vec<BTreeMap<Address, MintId>>,
    pub(crate) shards_dirty: BTreeSet<usize>,
    /// Each account a pool holds by value or waits for, and the pool.
    pub(crate) readers: BTreeSet<(Address, PoolId)>,
    pub(crate) shared: Shared,
    /// The pools to republish, each with when it was first marked.
    pub(crate) dirty: Vec<(PoolId, Instant)>,
    /// The pools whose own account the feed last wrote since the last
    /// boundary: emptied at each.
    pub(crate) fed: BTreeSet<PoolId>,
    /// The accounts whose writes mark the pool being republished: a
    /// buffer kept from one republish to the next.
    pub(crate) keys: Vec<Address>,
    /// The mints whose lists changed.
    pub(crate) dirty_mints: BTreeSet<MintId>,
    /// What comes into each mint's list and what leaves it.
    pub(crate) changes: BTreeMap<MintId, Change>,
    /// The pools that came into or left a list since the last boundary:
    /// the mints they were listed between, and those they are now.
    pub(crate) moved: Vec<Moved>,
    pub(crate) pairs: Pairs,
    /// The busy mints whose neighbours are to be worked out again.
    pub(crate) near: BTreeSet<MintId>,
    /// Each busy mint's neighbours as last worked out ([`crate::near`]).
    pub(crate) books: BTreeMap<MintId, crate::near::NearBook>,
    /// The live accounts that moved, whose pools' rates are to be read
    /// again.
    pub(crate) line: crate::near::Line,
    /// The mints whose epochs move at this boundary.
    pub(crate) epochs: BTreeSet<MintId>,
    /// The head, the coverage and the clock as last published.
    pub(crate) seen: (u64, Coverage, Option<Clock>),
    /// Whether a slot the chain left was published as such: the store's
    /// dead slots are read at a boundary only while one is or was.
    pub(crate) dead: bool,
    /// The coins requests derived ([`crate::memo`]).
    pub(crate) memo: crate::memo::Memo,
    /// The pools requests opened, each until its first state: reopened
    /// from what the store holds then ([`crate::open`]).
    pub(crate) posted: BTreeMap<PoolId, Arc<dyn Pool>>,
    /// The coins whose pools changed or that a request looked at: what is
    /// worked out of them again at the boundary.
    pub(crate) looks: BTreeSet<Address>,
    /// The states kept of pools that stopped ([`crate::stopped`]).
    pub(crate) stops: crate::stopped::Stops,
    /// The coins that migrate ([`crate::migrate`]).
    pub(crate) migrations: crate::migrate::Migrations,
    /// The accounts to ask to be read at the boundary, each with the slot
    /// of the write that asked ([`crate::mints`]).
    pub(crate) asks: Vec<crate::mints::ReadAsk>,
    /// What the last open of a pool read, kept for its room
    /// ([`crate::bound::Opening`]).
    pub(crate) opened: Vec<Address>,
    /// The mints whose epochs move at the end of the boundary, once what
    /// migrates is published.
    pub(crate) moved_now: BTreeSet<MintId>,
    /// The pools the store forgot, by address, with the mints counted for
    /// each ([`crate::graph::MintRow::forgotten`]) and the head they were
    /// forgotten at: kept past the pool's number, which a pool that left
    /// gives up, at most [`crate::listed::FORGOT`] of them.
    pub(crate) forgot: BTreeMap<Address, ([MintId; 2], u64)>,
    /// The same, by age: the least lately forgotten first, which goes
    /// first past the bound.
    pub(crate) forgot_ages: BTreeSet<(u64, Address)>,
    /// The pools of [`Graph::forgot`] published again or read off chain in
    /// this boundary.
    pub(crate) returned: Vec<Address>,
    /// The accounts wanted in no unit and not written since, each with
    /// the head it was last asked for at ([`crate::open::ALONE`]).
    pub(crate) alone: BTreeMap<Address, u64>,
    /// The same, by age: the least lately asked first.
    pub(crate) alone_ages: BTreeSet<(u64, Address)>,
    /// The accounts of [`Graph::alone`] let go, whose rows the store is to
    /// let go too where they still await bytes.
    pub(crate) unwants: Vec<Address>,
    /// What each pool's state is counted at, as changed since the store
    /// was last told ([`dad_store::Writer::state`]).
    pub(crate) states: Vec<(UnitId, u64)>,
    /// The pools that left whole since the last boundary.
    pub(crate) leaving: Vec<PoolId>,
    /// The numbers no pool holds, the next pool's first.
    pub(crate) free: Vec<PoolId>,
    /// The places whose lives are spent, in the era now and in the one
    /// before: given back as the era moves on ([`crate::grace`]).
    pub(crate) spent_now: Vec<PoolId>,
    pub(crate) spent_before: Vec<PoolId>,
    /// The pools readers asked for, as last taken.
    pub(crate) wakes: Vec<u32>,
    /// What the entries hold past their layout, together ([`Entry::held`]):
    /// kept as each changes.
    pub(crate) held: u64,
    /// What the places, the entries' holdings and the maps of numbers, of
    /// pairs and of pools forgotten are charged at now
    /// ([`Graph::count_maps`]).
    pub(crate) maps_bytes: u64,
    /// The most places it numbers pools at ([`crate::cell::PLACES`]), and
    /// the store's units ([`dad_store::UNITS`]): a test's own, lower.
    pub(crate) places: u32,
    pub(crate) units: u32,
    /// The most pools forgotten it keeps the addresses of
    /// ([`crate::listed::FORGOT`]): a test's own, lower.
    /// The pools whose state was built before the clock was held, its
    /// spot not worked out: published again once it is
    /// ([`Graph::boundary`](crate::apply::Graph)).
    pub(crate) unclocked: Vec<PoolId>,
    /// The pools asleep an account moved under ([`crate::forget::Stale`]).
    pub(crate) stale: crate::forget::Stale,
    /// The pools past [`Graph::moved_most`] an account moved under since
    /// the last boundary: let go at the next, to be opened again in their
    /// turn.
    pub(crate) over: Vec<PoolId>,
    /// The balances since the last boundary that left an account as a
    /// pool's state holds it, and the slots the store holds them of
    /// ([`Graph::settle_still`]).
    pub(crate) still: Vec<(PoolId, Address, u64)>,
    /// The most pools published again at once for one write of an account
    /// that is not their own.
    pub(crate) moved_most: usize,
    /// The middles of each two busy mints, as last published
    /// ([`Graph::keep_middles`](crate::near)).
    pub(crate) middles: crate::near::MiddleBooks,
    /// Whether each busy mint keeps its rates ([`Graph::keep_rates`]).
    pub(crate) rates: bool,
    /// How long what pools pay is worked out for them a slot
    /// ([`IndexSettings::rates_time`](crate::IndexSettings::rates_time)).
    pub(crate) rates_time: std::time::Duration,
    /// The book after the one the last time ran out in: the next slot's
    /// first.
    pub(crate) rates_from: Option<MintId>,
    /// The last slot some was worked out in, and how long it took.
    pub(crate) rates_spent: (u64, std::time::Duration),
    pub(crate) forgot_bound: usize,
    /// How many pools each pair lists, the smaller number first; the pairs
    /// of at least `RANKED`, and whether that map changed
    /// ([`crate::ranks`]).
    pub(crate) counts: BTreeMap<(MintId, MintId), u32>,
    pub(crate) ranked: crate::ranks::Ranked,
    pub(crate) ranked_changed: bool,
    /// The moment of the boundary under way, and when each pool whose
    /// states before are kept was last published ([`crate::before`]).
    pub(crate) before: crate::before::Keeping,
}

impl Graph {
    /// The writer's side of `index`, its hubs the mints at `hubs`, numbered
    /// first in that order, each read from `store`.
    pub(crate) fn new(
        index: &Index,
        store: &Store,
        hubs: &[Address],
        [derived, stopped]: [Option<(Arc<Ledger>, PartId)>; 2],
    ) -> Graph {
        let mut graph = Graph {
            registry: index.registry.clone(),
            pools: Vec::new(),
            pool_ids: BTreeMap::new(),
            siblings: BTreeMap::new(),
            mints: Vec::new(),
            shards: vec![BTreeMap::new(); crate::graph::SHARDS],
            shards_dirty: BTreeSet::new(),
            readers: BTreeSet::new(),
            shared: Shared::default(),
            dirty: Vec::new(),
            fed: BTreeSet::new(),
            keys: Vec::new(),
            dirty_mints: BTreeSet::new(),
            changes: BTreeMap::new(),
            moved: Vec::new(),
            pairs: Pairs::default(),
            unclocked: Vec::new(),
            stale: crate::forget::Stale::default(),
            over: Vec::new(),
            still: Vec::new(),
            moved_most: MOVED_MOST,
            middles: crate::near::MiddleBooks::new(),
            rates: false,
            rates_time: std::time::Duration::MAX,
            rates_from: None,
            rates_spent: (0, std::time::Duration::ZERO),
            near: BTreeSet::new(),
            books: BTreeMap::new(),
            line: crate::near::Line::default(),
            epochs: BTreeSet::new(),
            seen: (0, Coverage::default(), None),
            dead: false,
            memo: crate::memo::Memo::new(derived),
            posted: BTreeMap::new(),
            looks: BTreeSet::new(),
            stops: crate::stopped::Stops::new(stopped),
            migrations: crate::migrate::Migrations::default(),
            asks: Vec::new(),
            opened: Vec::new(),
            moved_now: BTreeSet::new(),
            forgot: BTreeMap::new(),
            forgot_ages: BTreeSet::new(),
            returned: Vec::new(),
            alone: BTreeMap::new(),
            alone_ages: BTreeSet::new(),
            unwants: Vec::new(),
            states: Vec::new(),
            leaving: Vec::new(),
            free: Vec::new(),
            spent_now: Vec::new(),
            spent_before: Vec::new(),
            wakes: Vec::new(),
            held: 0,
            maps_bytes: 0,
            places: crate::cell::PLACES,
            forgot_bound: crate::listed::FORGOT,
            units: dad_store::UNITS,
            counts: BTreeMap::new(),
            ranked: BTreeMap::new(),
            ranked_changed: false,
            before: crate::before::Keeping::default(),
        };
        for hub in hubs {
            let id = graph.mint(index, store, *hub);
            graph.mints[id.0 as usize].hub = true;
            graph.dirty_mints.insert(id);
        }
        graph.rows(index);
        graph.publish_keys(index);
        graph
    }

    /// The venue, with its place, that calls an account of `owner` and
    /// `data` a pool.
    fn pool_venue(&self, owner: &Address, data: &[u8]) -> Option<(usize, &'static dyn Venue)> {
        self.registry
            .venues()
            .iter()
            .copied()
            .enumerate()
            .find(|(_, v)| v.info().role(owner, data) == Some(Role::Pool))
    }

    /// The place of the pool at `key`, given now if it had none: one a
    /// pool that left let go first ([`Graph::free_left`]); none past the
    /// places a number names ([`crate::cell::PLACES`]), which the part of
    /// the pools counts as a refusal, so that readiness is red and names
    /// it. A place past the store's units is counted: its pool is no unit
    /// of the store, which never forgets it whole.
    pub(crate) fn pool_id(&mut self, index: &Index, key: Address) -> Option<PoolId> {
        self.pair_id(index, key, 0)
    }

    /// [`Graph::pool_id`] for the account's pair at the place `pair`.
    fn pair_id(&mut self, index: &Index, key: Address, pair: u16) -> Option<PoolId> {
        let had = match pair {
            0 => self.pool_ids.get(&key),
            _ => self.siblings.get(&(key, pair)),
        };
        if let Some(&id) = had {
            return Some(id);
        }
        // The pairs of one account in one mint's list, each at a place of
        // its own.
        let text: Arc<str> = match pair {
            0 => key.to_string().into(),
            _ => format!("{key}#{pair}").into(),
        };
        let id = match self.free.pop() {
            Some(id) => {
                let entry = Entry::of(key, pair, text);
                self.held += entry.held();
                let was = std::mem::replace(&mut self.pools[id.0 as usize], entry);
                self.held -= was.held();
                id
            }
            None if self.pools.len() as u64 >= u64::from(self.places) => {
                if let Some(c) = &index.counted {
                    c.ledger.refused(c.pools);
                }
                return None;
            }
            None => {
                let id = PoolId(self.pools.len() as u32);
                let entry = Entry::of(key, pair, text);
                self.held += entry.held();
                // Its room is counted: grown by an eighth, not doubled.
                if self.pools.len() == self.pools.capacity() {
                    self.pools.reserve_exact((self.pools.len() / 8).max(4));
                }
                self.pools.push(entry);
                index.pools.reserve(id.0 + 1);
                index.pool_count(self.pools.len() as u32);
                if id.0 >= self.units {
                    index
                        .past_units
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                id
            }
        };
        let entry = &mut self.pools[id.0 as usize];
        entry.coin = self.memo.coins_of(&key).next();
        entry.derived = self.memo.derives(&key);
        if pair > 0 {
            self.siblings.insert((key, pair), id);
            return Some(id);
        }
        self.pool_ids.insert(key, id);
        self.memo.number(&key, id);
        Some(id)
    }

    /// **The numbers of the other pairs of the account at `key`**, where it
    /// trades more than one.
    pub(crate) fn siblings_of(&self, key: &Address) -> Vec<PoolId> {
        if self.siblings.is_empty() {
            return Vec::new();
        }
        self.siblings
            .range((*key, 1)..=(*key, u16::MAX))
            .map(|(_, id)| *id)
            .collect()
    }

    /// **The number of the mint at `key`**, given now if it had none: its
    /// row made, and its account's cell read from `store`.
    pub(crate) fn mint(&mut self, index: &Index, store: &Store, key: Address) -> MintId {
        let at = shard(&key);
        if let Some(&id) = self.shards[at].get(&key) {
            return id;
        }
        let id = MintId(self.mints.len() as u32);
        let got = store.get(&key);
        let live = self.shared.id(&index.reads, key, &got);
        self.shared.keys[live as usize].1 = Some(id);
        self.mints.push(MintEntry {
            key,
            live,
            members: Vec::new(),
            busy: false,
            hub: false,
            epoch: 0,
            near_at: None,
        });
        self.shards[at].insert(key, id);
        self.shards_dirty.insert(at);
        index.mints.reserve(id.0 + 1);
        if let Some(row) = index.mints.get(id.0) {
            let _ = row.key.set(key);
            row.list.replace(Some(Arc::new(MintList::default())));
            let live = live_of(&got);
            row.info
                .replace(Some(Arc::new(dad_search::market::MintInfo::read(
                    &One {
                        key: &key,
                        live: &live,
                    },
                    key,
                ))));
        }
        index.mint_count(self.mints.len() as u32);
        id
    }

    /// Marks the pool `id`, to be republished at the next boundary.
    pub(crate) fn mark(&mut self, id: PoolId) {
        if let Some(entry) = self.pools.get_mut(id.0 as usize) {
            if !entry.marked {
                entry.marked = true;
                self.dirty.push((id, Instant::now()));
            }
        }
    }

    /// **An account the pool `id` was priced from was written, or came or
    /// went**: marked, but asleep, only in the line of those to open again
    /// ([`crate::forget::Stale`]).
    pub(crate) fn moved_under(&mut self, id: PoolId) {
        match self.pools.get(id.0 as usize) {
            Some(entry) if entry.asleep => self.open_later(id),
            _ => self.mark(id),
        }
    }

    /// The pool `id`, with no state, in the line of those to open again,
    /// unless it is marked.
    pub(crate) fn open_later(&mut self, id: PoolId) {
        if let Some(entry) = self.pools.get_mut(id.0 as usize) {
            if !entry.marked && !entry.stale {
                entry.stale = true;
                self.stale.now.push(id);
            }
        }
    }

    /// **One account moved under `pools`** ([`Graph::moved_under`]), and no
    /// more than [`Graph::moved_most`] of them are published again for it at
    /// the next boundary: the writer's work for one write is bounded,
    /// whatever reads the account. The rest are let go there
    /// ([`Graph::let_over_go`]), as what they answer is of the account
    /// before.
    pub(crate) fn all_moved_under(&mut self, pools: Vec<PoolId>) {
        let mut room = self.moved_most;
        for id in pools {
            let Some(entry) = self.pools.get(id.0 as usize) else {
                continue;
            };
            if entry.asleep || entry.marked {
                // One marked takes its room: the account written again
                // before the boundary marks no others.
                room = room.saturating_sub(usize::from(entry.marked));
                self.moved_under(id);
            } else if room > 0 {
                room -= 1;
                self.mark(id);
            } else {
                self.over.push(id);
            }
        }
    }

    /// Marks every pool that holds the account at `key` by value, or waits
    /// for it ([`Graph::moved_under`]).
    fn mark_readers(&mut self, key: &Address) {
        let readers = self.readers_of(key);
        self.all_moved_under(readers);
    }

    /// The pools that hold the account at `key` by value, or wait for it.
    fn readers_of(&self, key: &Address) -> Vec<PoolId> {
        self.readers
            .range((*key, PoolId(0))..=(*key, PoolId(u32::MAX)))
            .map(|(_, pool)| *pool)
            .collect()
    }

    /// **What the pool `id` wants of the store for `key`**, as `class`,
    /// the class of the moment: a row the first time it wants it, and
    /// again for an array it wanted far and now reads near; a row the
    /// store holds joined again where its class changed; nothing made
    /// again for an account the store let go.
    pub(crate) fn want(
        &mut self,
        index: &Index,
        store: &Store,
        id: PoolId,
        key: Address,
        class: Class,
        wants: &mut Vec<Want>,
    ) {
        let Some(entry) = self.pools.get_mut(id.0 as usize) else {
            return;
        };
        let was = match entry.wanted.binary_search_by(|(k, _)| k.cmp(&key)) {
            Ok(at) => Some(std::mem::replace(&mut entry.wanted[at].1, class)),
            Err(at) => {
                let held = entry.held();
                entry.wanted.insert(at, (key, class));
                self.held = self.held + entry.held() - held;
                None
            }
        };
        let again = match was {
            None => true,
            Some(Class::Far) if class != Class::Far => true,
            Some(was) => was != class && !matches!(store.get(&key), Got::NotHeld),
        };
        if again {
            wants.push((key, UnitId(id.0), class));
        }
        if was.is_none() {
            // Written before the pool read it, at a length it does not.
            if let Got::Present(held, ..) = store.get(&key) {
                self.note(index, id, key, &held.owner, &held.data);
            }
        }
    }

    /// **An account was put and changed what the store holds** (see the
    /// [module](self)).
    pub(crate) fn written(
        &mut self,
        index: &Index,
        store: &Store,
        key: Address,
        owner: &Address,
        data: &[u8],
        wants: &mut Vec<Want>,
    ) {
        let venue = self.pool_venue(owner, data);
        let first = venue.and_then(|_| self.pool_id(index, key));
        for pair in 0..venue.map_or(0, |(_, venue)| venue.pairs(data)) {
            let id = match pair {
                0 => first,
                _ => self.pair_id(index, key, pair),
            };
            let (Some((place, venue)), Some(id)) = (venue, id) else {
                break;
            };
            let named = venue.names_pair(Role::Pool, data, pair);
            let entry = &mut self.pools[id.0 as usize];
            entry.known = true;
            entry.place = place;
            entry.named = named.map(|n| n.mints);
            self.want(index, store, id, key, Class::Own, wants);
            if let Some(named) = named {
                for k in named.vaults.iter().flatten().chain(&named.mints) {
                    self.want(index, store, id, *k, Class::Own, wants);
                }
                for mint in named.mints {
                    self.mint(index, store, mint);
                }
            }
            // Its own account last written by the feed: what it misses at
            // its first state is wanted from that write ([`crate::publish`]).
            if store.origin(&key) == Some(Origin::Feed) {
                self.fed.insert(id);
            } else {
                self.fed.remove(&id);
            }
            self.mark(id);
            // A pool a coin derives, not opened: the coin's looks are
            // worked out again (a state of it says so when installed).
            let unopened = index
                .pools
                .get(id.0)
                .is_none_or(|c| c.state.with(|s| s.is_none()));
            if self.pools[id.0 as usize].derived && unopened {
                self.looks.extend(self.memo.coins_of(&key));
            }
        }
        // Its venue calls it a pool no more: opened again, and refused.
        let mut near = first.is_none() && self.mark_known(&key);
        self.mark_readers(&key);
        self.shared.touch(&key);
        // An account wanted in no unit is so no more once written.
        if let Some(age) = self.alone.remove(&key) {
            self.alone_ages.remove(&(age, key));
        }
        // A pool the store forgot, seen not on chain: counted no more.
        if data.is_empty() && self.forgot.contains_key(&key) {
            self.returned.push(key);
        }
        // The absence of a pool a coin derives: the coin's looks are
        // worked out again.
        if data.is_empty() {
            self.looks.extend(self.memo.coins_of(&key));
        }
        // An account that names its pool: an array of a pool that walks.
        let mut claimed = false;
        let named = self.registry.roles(owner, data).find_map(|(venue, role)| {
            claimed = true;
            near |= role != Role::Pool && length(venue.info(), owner, data, false).is_some();
            venue.pool_of(role, data)
        });
        if let Some(pool) = named {
            self.mark_known(&pool);
        }
        if near || !claimed {
            self.outgrew(index, key, owner, data);
        }
    }

    /// **The other pairs of the pool at `key`, known** as the account the
    /// store holds says, each numbered and marked: where a request opened
    /// the pool's first pair, and no write of the account told them.
    pub(crate) fn know_siblings(
        &mut self,
        index: &Index,
        store: &Store,
        key: Address,
        place: usize,
    ) {
        let Some(venue) = self.registry.venues().get(place).copied() else {
            return;
        };
        let Got::Present(account, ..) = store.get(&key) else {
            return;
        };
        for pair in 1..venue.pairs(&account.data) {
            let Some(id) = self.pair_id(index, key, pair) else {
                break;
            };
            let named = venue.names_pair(Role::Pool, &account.data, pair);
            let entry = &mut self.pools[id.0 as usize];
            entry.known = true;
            entry.place = place;
            entry.named = named.map(|n| n.mints);
            self.mark(id);
        }
    }

    /// Marks every pair of the pool at `key` that is known; whether one is.
    fn mark_known(&mut self, key: &Address) -> bool {
        let first = self.pool_ids.get(key).copied();
        let mut known = false;
        for id in first.into_iter().chain(self.siblings_of(key)) {
            if self.pools[id.0 as usize].known {
                known = true;
                self.mark(id);
            }
        }
        known
    }

    /// **Whether `key` is a pool whose states before are kept, or an
    /// account one holds by value or reads live**: the writes refused as
    /// older that the order within a slot is judged on. One read live is
    /// so too: its cell, forgotten and read again from a node behind the
    /// slot, can hold a write older than the one refused. A mint is taken
    /// as read by a kept pool, its pools being many.
    pub(crate) fn kept_reads(&self, index: &Index, key: &Address) -> bool {
        let kept = |id: &PoolId| {
            self.pools
                .get(id.0 as usize)
                .is_some_and(|e| index.befores.keeps(&e.key))
        };
        (index.befores.keeps(key) && self.pool_ids.contains_key(key))
            || self
                .readers
                .range((*key, PoolId(0))..=(*key, PoolId(u32::MAX)))
                .any(|(_, id)| kept(id))
            || self.shared.ids.get(key).is_some_and(|&cell| {
                self.shared
                    .keys
                    .get(cell as usize)
                    .is_some_and(|(_, mint)| mint.is_some())
                    || self.shared.binders_of(cell).any(|id| kept(&id))
            })
    }

    /// **A transaction of `slot` left a balance in `account`**: as a write
    /// of it, but a pool whose state holds the account as `store` does now
    /// is not marked: at the boundary its state is of that slot
    /// ([`Graph::settle_still`]). A transaction names the balance of every
    /// token account it was handed, and most did not move. One the store
    /// holds of a later slot (read from a node ahead of the feed) marks its
    /// pools.
    pub(crate) fn balance(&mut self, index: &Index, store: &Store, account: &Address, slot: u64) {
        let mut readers = self.readers_of(account);
        if !readers.is_empty() {
            if let Got::Present(now, at, _) = store.get(account) {
                readers.retain(|id| {
                    let still = at <= slot
                        && index.pools.get(id.0).is_some_and(|cell| {
                            let holds = |s: &crate::state::PoolState| s.trades_on(account, &now);
                            cell.state.with(|s| s.is_some_and(holds))
                        });
                    if still {
                        self.still.push((*id, *account, at));
                    }
                    !still
                });
            }
            self.all_moved_under(readers);
        }
        self.shared.touch(account);
    }

    /// **The balances that did not move since the last boundary**: the
    /// states that hold them are of their slots, as if published again. A
    /// pool marked since is published instead, and every later change of
    /// such an account marks it.
    pub(crate) fn settle_still(&mut self, index: &Index) {
        for (id, account, slot) in self.still.drain(..) {
            if self.pools.get(id.0 as usize).is_some_and(|p| p.marked) {
                continue;
            }
            if let Some(cell) = index.pools.get(id.0) {
                cell.state.with(|s| {
                    if let Some(s) = s {
                        s.again(&account, slot);
                    }
                });
            }
        }
    }

    /// **The store is about to forget `victim`**: a whole unit's pool is
    /// republished (its own account goes with it, and it is let go), and
    /// wants its accounts again only once its own is written again; a far
    /// array's pool misses it, and does not want it again until it reads
    /// it near; a lone account's readers miss it. What is read live of
    /// them is read again.
    pub(crate) fn forgot(&mut self, victim: &Evicted) {
        self.mark_readers(&victim.key);
        self.shared.touch(&victim.key);
        if victim.unit == UnitId::NONE {
            return;
        }
        let id = PoolId(victim.unit.0);
        let Some(entry) = self.pools.get_mut(id.0 as usize) else {
            return;
        };
        if victim.class != Class::Far {
            let held = entry.held();
            entry.wanted = Vec::new();
            self.held = self.held + entry.held() - held;
            let mut lives = entry.lives.clone();
            if let Some(mints) = entry.listed {
                lives.extend(mints.iter().map(|m| self.mints[m.0 as usize].live));
            }
            let named: Vec<Address> = entry.named.iter().flatten().copied().collect();
            self.shared.touched.extend(lives);
            for key in named {
                self.shared.touch(&key);
            }
        }
        self.mark(id);
    }
}

/// **The most pools published again at once for one write** of an account
/// that is not their own: a pool takes ten to
/// thirty microseconds, so a write a few milliseconds. The accounts mainnet
/// writes at every slot are read by value by a hundred pools at most (a
/// price book of a whole venue); a module whose account thousands read
/// declares it shared ([`Pool::shared`](dad_venue::Pool::shared)). The rest
/// are let go, and opened again a few a slot.
pub const MOVED_MOST: usize = 256;

/// **What each pair the writer counts the pools of is counted at**, in the
/// part of the pools: its key and count, twice, what a map's node holds of
/// an entry at most, half full.
pub const PAIR_BYTES: u64 = 2 * std::mem::size_of::<((MintId, MintId), u32)>() as u64;
/// **What each pair of at least `RANKED` pools is counted at**: its entry
/// in the writer's map and in the one published, each twice, and the
/// number of its own the two share with its two counts.
pub const RANKED_BYTES: u64 =
    (4 * std::mem::size_of::<((MintId, MintId), Arc<std::sync::atomic::AtomicU32>)>()
        + std::mem::size_of::<std::sync::atomic::AtomicU32>()
        + 2 * std::mem::size_of::<usize>()) as u64;
/// **What each address with a pool's number is counted at**, in the
/// writer's map of numbers and in its set of the accounts that mark pools:
/// the two, twice, what a map's node holds of an entry at most, half full.
pub const POOL_ID_BYTES: u64 = 2 * size_of::<(Address, PoolId)>() as u64;
/// **What each pool the store forgot, kept by its address, is counted
/// at**: its entry and its age, each twice.
pub const FORGOT_BYTES: u64 = 2
    * (std::mem::size_of::<(Address, ([MintId; 2], u64))>() + std::mem::size_of::<(u64, Address)>())
        as u64;

impl Graph {
    /// **What the places of the pools and the entries hold**: each place
    /// the writer's list has room for, whether a pool holds it or not, with
    /// its cell ([`POOL_BYTES`](crate::POOL_BYTES)), [`Graph::held`], and
    /// [`POOL_ID_BYTES`] for each entry of the map of numbers and of the
    /// set of readers.
    pub(crate) fn own_bytes(&self) -> u64 {
        self.pools.capacity() as u64 * crate::POOL_BYTES
            + self.held
            + (self.pool_ids.len() + 2 * self.siblings.len() + self.readers.len()) as u64
                * POOL_ID_BYTES
    }

    /// **The places of the pools, what their entries hold, and the maps of
    /// numbers, of pairs and of pools forgotten, counted as they are now**,
    /// in the part of the pools: [`Graph::own_bytes`], and [`PAIR_BYTES`],
    /// [`RANKED_BYTES`] and [`FORGOT_BYTES`] for each entry of their maps. Once a boundary, and
    /// after each forgetting, so that what it freed is seen at once: what
    /// changed since charged or credited.
    pub(crate) fn count_maps(&mut self, index: &Index) {
        let now = self.own_bytes()
            + self.near_bytes()
            + self.counts.len() as u64 * PAIR_BYTES
            + self.ranked.len() as u64 * RANKED_BYTES
            + self.forgot.len() as u64 * FORGOT_BYTES;
        let was = std::mem::replace(&mut self.maps_bytes, now);
        if let Some(c) = &index.counted {
            match now.cmp(&was) {
                std::cmp::Ordering::Greater => c.ledger.charge(c.pools, 0, now - was),
                std::cmp::Ordering::Less => c.ledger.credit(c.pools, 0, was - now),
                std::cmp::Ordering::Equal => {}
            }
        }
    }
}
