//! **At a boundary**: every pool marked since the last one is republished
//! once, and every list it changed.
//!
//! - The moment: the head, the store's coverage and the clock. A hole's
//!   end, which raises the gate, is published first; a repair's end, which
//!   lifts it, last.
//! - What requests handed over since the last boundary ([`crate::open`]):
//!   the coins they derived into the memo, the pools they opened marked.
//! - The accounts read live that were written are read again; where one
//!   came or went, the pools that read it are marked.
//! - Each marked pool, in the order of its number: its own account not on
//!   chain or not held lets it go; else its module opens it again
//!   ([`Pool::reopen`], else the pool a request opened it as, reopened,
//!   else [`Venue::open`] with the coin a request derived it from, where
//!   one did). Opened, its state is its
//!   accounts as the store holds them ([`crate::bound`]), and its pool works
//!   out what its quotes read of them ([`crate::moment`]): stopped where
//!   its account says it does not trade, else missing the first account
//!   of its list not held, else trading ([`crate::narrow`]): an account
//!   held not on chain is the module's to read, and lacks nothing.
//!   Refused: its own account not on chain lets it go; with a last state,
//!   the last state with the refusal (missing what was not held, absent
//!   what the module found not on chain, stopped, or refused and in no
//!   list); with none, a pool whose account names its mints stands in
//!   ([`crate::bound::Unopened`]) missing (or absent) what the refusal
//!   names, and any other is not held. One [`dad_cells::Cell::replace`] a pool.
//! - The lists of the mints whose pools came, left, or changed what they
//!   are listed with; the pairs of busy mints.
//! - What the coins of the boundary's pools say ([`crate::stopped`],
//!   [`crate::migrate`]): a pool a coin derives that stopped, having
//!   priced, kept and its pair migrating; whether each coin a request
//!   looked at was looked at in full; the migrations that end; the memo,
//!   the coins that migrate and the states kept published, then the
//!   epochs that moved with them, and the accounts to read asked for.
//! - The mints' numbers; the neighbours of busy mints.
//!
//! What a write took to be seen is counted ([`crate::Index::report`]).

use std::collections::BTreeSet;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use dad_cold::PoolNote;
use dad_search::market::{Edge, MintId, PoolId, Status, VenueIx};
use dad_store::{Class, Got, Store, UnitId};
use dad_venue::{Account, Address, Candidate, Pool, Refusal, Role, Venue};

use crate::api::{state_bytes, Index};
use crate::apply::{Graph, Want};
use crate::bound::{self, live_class, wanting, Opening, Unopened};
use crate::graph::MintList;
use crate::moment::{Stands, Working};
use crate::narrow::{is_far, Lacks};
use crate::order;
use crate::shared::Refreshed;
use crate::state::{At, Bind, Bound, PoolState, Read, Reads};

/// The reason of a pool whose account's bytes say it does not trade.
pub(crate) const STOPPED: &str = "the pool's account says it does not trade";

/// What a refusal to open a held pool makes of its last state, but for
/// its own account not on chain, which lets it go.
pub(crate) fn status_of(refusal: Refusal) -> Status {
    match refusal {
        Refusal::NotHeld(key) => Status::Missing(key),
        Refusal::Absent(key) => Status::Absent(key),
        Refusal::Inactive(why) => Status::Stopped(why),
        other => Status::Refused(other),
    }
}

/// **What a pool's note names**: its list but its own account, then each
/// other account that marks it (`keys`: what its open read, a vault its
/// account names), once.
pub(crate) fn noted_reads(list: &[Bound], keys: &[Address], own: &Address) -> Vec<Address> {
    let mut reads: Vec<Address> = list.iter().map(|b| b.key).filter(|k| k != own).collect();
    for k in keys {
        if k != own && list.binary_search_by_key(k, |b| b.key).is_err() && !reads.contains(k) {
            reads.push(*k);
        }
    }
    reads
}

/// **`pool` works out what its quotes read of `list`**, the accounts of the
/// state it is of, where nobody else holds it: the state's moment, none
/// where it read another account to.
fn worked_out(pool: &mut Arc<dyn Pool>, list: &[Bound], reads: &Reads) -> Stands {
    let stands = Stands::new(list, reads);
    let Some(own) = Arc::get_mut(pool) else {
        return Stands::never();
    };
    let working = Working::of(list, reads, &stands);
    own.work_out(&working);
    match working.strayed.get() {
        true => Stands::never(),
        false => stands,
    }
}

/// A state built, and the live cells it holds that are not its mints':
/// with [`Graph::keys`], the accounts it holds by value or waits for,
/// what marks its pool from now on.
struct Built {
    state: PoolState,
    lives: Vec<u32>,
}

/// The most pools built before the clock was held published again a
/// boundary, their spots worked out ([`Graph::boundary`]).
const UNCLOCKED_BATCH: usize = 8_192;

impl Graph {
    /// **A boundary**: see the [module](self). `all`: every pool known is
    /// republished, marked or not.
    pub(crate) fn boundary(
        &mut self,
        index: &Index,
        store: &Store,
        all: bool,
        wants: &mut Vec<Want>,
    ) {
        let moment = (store.head(), store.coverage(), store.clock());
        if moment.0 != self.seen.0 {
            index.head.store(moment.0, Ordering::Relaxed);
        }
        if moment.2 != self.seen.2 {
            index.clock.replace(moment.2.map(Arc::new));
            if let Some(clock) = moment.2 {
                index.befores.clocked(clock);
            }
        }
        // The gate rises before anything of this boundary is published:
        // a pool written below a new hole's end is never read as trading
        // between its state's publishing and the hole's.
        if moment.1.covered_since != self.seen.1.covered_since {
            index
                .reads
                .covered_since
                .store(moment.1.covered_since, Ordering::Release);
            index.reads.raised.fetch_add(1, Ordering::Release);
        }
        // The pools whose state was built before the clock was held, a
        // batch a boundary: published again, their spots worked out.
        if moment.2.is_some() && !self.unclocked.is_empty() {
            let from = self.unclocked.len().saturating_sub(UNCLOCKED_BATCH);
            let again: Vec<PoolId> = self.unclocked.drain(from..).collect();
            for id in again {
                match self.pools.get(id.0 as usize) {
                    // Put to sleep before the clock was held: opened once
                    // more, so that what is kept of it has its spots.
                    Some(entry) if entry.asleep => index.spot_asleep(id),
                    Some(entry) if entry.known => self.mark(id),
                    _ => {}
                }
            }
        }
        // What requests handed over, first: the pools they opened are
        // published in this boundary.
        self.take_posted(index, store, moment.0, wants);
        if all {
            for at in 0..self.pools.len() {
                if self.pools[at].known {
                    self.mark(PoolId(at as u32));
                }
            }
        }
        for Refreshed {
            id,
            mint,
            came_or_went,
            pays,
        } in self
            .shared
            .refresh(&index.reads, store, |m| self.mints[m.0 as usize].busy)
        {
            if let Some(mint) = mint {
                let key = self.mints[mint.0 as usize].key;
                let live = index.reads.live(id);
                if let Some(row) = index.mints.get(mint.0) {
                    row.info
                        .replace(Some(Arc::new(dad_search::market::MintInfo::read(
                            &crate::shared::One {
                                key: &key,
                                live: &live,
                            },
                            key,
                        ))));
                }
                if came_or_went {
                    // All of them at once: none of its pools is priced
                    // without it, and a mint comes once.
                    for pool in self.mints[mint.0 as usize].members.clone() {
                        self.mark(pool);
                    }
                }
            }
            if came_or_went {
                // A shared account forgotten and read again, or come: a
                // write of it up to the slot it was read at may never
                // have come.
                if self.shared.declared.contains(&id) {
                    index.befores.lose_shared(index.reads.live(id).slot);
                }
                self.all_moved_under(self.shared.binders_of(id).collect());
            }
            if pays && !came_or_went && self.rates {
                // What its pools pay changed with no state of theirs
                // published: the busy mints' rates count them again.
                self.line.moved(id);
            }
        }
        // The pools readers opened on their own threads, opened here
        // whatever the room.
        let mut wakes = std::mem::take(&mut self.wakes);
        index.take_wakes(&mut wakes);
        for &at in &wakes {
            if let Some(entry) = self.pools.get_mut(at as usize) {
                if entry.known && entry.bytes.is_none() {
                    entry.asked = true;
                    self.mark(PoolId(at));
                }
            }
        }
        self.wakes = wakes;
        self.let_over_go(index);
        self.open_stale(index, moment.0);
        self.settle_still(index);
        let mut dirty = std::mem::take(&mut self.dirty);
        dirty.sort_unstable_by_key(|(id, _)| *id);
        for &(id, since) in &dirty {
            self.pools[id.0 as usize].marked = false;
            self.republish(index, store, id, wants);
            if let Some(histogram) = &index.write_to_quote {
                let took = since.elapsed().as_micros();
                histogram.observe(u64::try_from(took).unwrap_or(u64::MAX));
            }
        }
        dirty.clear();
        // What the cells held before this boundary is this boundary's
        // publishes' alone: one before the next refresh reads them as
        // they are.
        self.shared.was.clear();
        self.fed.clear();
        self.dirty = dirty;
        self.rows(index);
        // What the coins of this boundary's pools say: pools that stopped,
        // whether each coin was looked at in full, which migrate.
        self.settle_derived(index, store, moment.0, moment.0 != self.seen.0, wants);
        // The pools that left whole give up their numbers, now that no
        // list holds them.
        self.free_left(index);
        self.count_maps(index);
        self.publish_keys(index);
        let settle = index.settle.swap(false, Ordering::Relaxed);
        if self.keep_near(index, moment.0, settle) {
            // What the busy mints' books hold now.
            self.count_maps(index);
        }
        self.keep_rates(index, moment.0, settle);
        // Last, what lifts the gate: a pool whose accounts a repair or a
        // read again made verified is lifted once its new state is
        // published, never before.
        if moment.1.reread_done_to != self.seen.1.reread_done_to {
            index
                .reads
                .reread_done_to
                .store(moment.1.reread_done_to, Ordering::Release);
            // The gate lifted on every pool at once: a pair ranked while
            // its pools were behind it left them out, and no pool of it
            // need be published again for it to move. Every pair ranked is
            // ranked again at the ranker's next pass, and the busy mints'
            // neighbours worked out whole at the next boundary.
            self.rank_all_moved();
            index.settle();
        }
        self.seen = moment;
        if self.dead || store.has_dead() {
            let dead = store.dead_slots();
            // Remembered for the self-check: a state before written at one
            // of them is not judged, read again since or not.
            index.befores.left(&dead, moment.0);
            let changed = index
                .reads
                .dead
                .with(|was| was.map_or(&[][..], |was| &was[..]) != &dead[..]);
            if changed {
                self.dead = !dead.is_empty();
                if self.dead {
                    index.reads.any_dead.store(true, Ordering::Release);
                }
                // The pools behind the gate for them, counted once a
                // change: a fork is a few slots, a few times a minute.
                let gated = if dead.is_empty() {
                    0
                } else {
                    (0..index.pool_count.load(Ordering::Relaxed))
                        .filter(|p| {
                            index.pools.get(*p).is_some_and(|cell| {
                                cell.state.with(|s| s.is_some_and(|s| s.on(&dead)))
                            })
                        })
                        .count() as u64
                };
                index.fork_gated.store(gated, Ordering::Relaxed);
                index
                    .reads
                    .dead
                    .replace((!dead.is_empty()).then(|| Arc::new(dead)));
                if self.dead {
                    index.reads.raised.fetch_add(1, Ordering::Release);
                } else {
                    index.reads.any_dead.store(false, Ordering::Release);
                }
            }
        }
    }

    /// **Republishes the pool `id`**: see the [module](self).
    fn republish(&mut self, index: &Index, store: &Store, id: PoolId, wants: &mut Vec<Want>) {
        let entry = &self.pools[id.0 as usize];
        if !entry.known {
            return;
        }
        let (key, pair, place) = (entry.key, entry.pair, entry.place);
        let (named, coin) = (entry.named, entry.coin);
        // A pool a request opened is reopened from that pool, and one
        // derived from a coin opened with it ([`crate::open`]).
        let posted = self.posted.remove(&id);
        let Some(venue) = self.registry.venues().get(place).copied() else {
            return;
        };
        // No state, no reader or request asked, no room: listed asleep
        // where its account names its mints, opened when a reader reaches
        // it.
        let opens = entry.bytes.is_some()
            || entry.asked
            || posted.is_some()
            || named.is_none()
            || store.room();
        let entry = &mut self.pools[id.0 as usize];
        (entry.asked, entry.stale) = (false, false);
        let own = match store.get(&key) {
            Got::Present(account, slot, _) => (account, slot),
            Got::Absent(_) => {
                // Forgotten by the store, then closed: counted no more.
                if self.forgot.contains_key(&key) {
                    self.returned.push(key);
                }
                return self.remove(index, id, false);
            }
            Got::NotHeld => {
                // Forgotten by the store, not closed on chain.
                self.forget_published(index, id);
                return self.remove(index, id, false);
            }
        };
        if !opens && self.doze(index, store, id, own.1, wants) {
            return;
        }
        let last = index.pools.get(id.0).and_then(|cell| cell.load());
        // Opened again from its last state, its module has what it derived
        // for the list that state read; from a request's pool or its
        // venue, not yet ([`Graph::build`]). What the open reads is kept
        // ([`Opening`]).
        let opening = Opening::new(store, std::mem::take(&mut self.opened));
        let (again, first) = match last.as_ref().and_then(|s| s.pool.reopen(&opening)) {
            Some(again) => (again, false),
            None => match posted.and_then(|p| p.reopen(&opening)) {
                Some(again) => (again, true),
                None => (
                    venue.open(
                        &Candidate {
                            pool: key,
                            mint: coin,
                            pair,
                        },
                        &opening,
                    ),
                    true,
                ),
            },
        };
        let opened = opening.read();
        let built = match again {
            Ok(pool) => {
                let built = self.build(
                    index,
                    store,
                    id,
                    (place, venue),
                    (pool, first, &opened),
                    &own,
                    wants,
                );
                self.opened = opened;
                built
            }
            Err(Refusal::Absent(gone)) if gone == key => {
                self.opened = opened;
                return self.remove(index, id, false);
            }
            Err(refusal) => {
                self.opened = opened;
                // Refused: it pays nothing; missing an account, not known
                // till a request reads it ([`PoolState::priced_whole`]),
                // where the index keeps the busy mints' rates.
                let spot = match refusal {
                    Refusal::NotHeld(_) if self.rates => dad_search::market::Spot::NONE,
                    _ => dad_search::market::Spot::NOTHING,
                };
                let waits = wanting(&refusal);
                match (last, named, waits) {
                    (Some(last), ..) => {
                        let mut keys = std::mem::take(&mut self.keys);
                        keys.clear();
                        keys.extend_from_slice(&self.pools[id.0 as usize].keys);
                        if let Some(k) = waits.filter(|k| !keys.contains(k)) {
                            keys.push(k);
                        }
                        self.keys = keys;
                        // What it waits for is wanted in its unit, as a
                        // pool not opened yet wants it: the read that
                        // brings an account no venue claims (one its open
                        // reads beside its list) is kept only in a row
                        // held, and was dropped, the pool never opened.
                        if let Some(k) = waits {
                            self.want(index, store, id, k, Class::Own, wants);
                        }
                        let pair = last.pool.pair();
                        // The account refused for rests on its slot in the
                        // store, even where it is of the list: the last
                        // state's list read it as it was then.
                        let list: Vec<Address> = (last.bound.iter())
                            .map(|b| b.key)
                            .filter(|k| Some(*k) != waits)
                            .collect();
                        let beside: Vec<Address> = last.rests.iter().map(|(k, _)| *k).collect();
                        let rests = bound::rests(
                            store,
                            &last.key,
                            &[pair.base.mint, pair.quote.mint],
                            &list,
                            &beside,
                            waits,
                        );
                        Built {
                            state: PoolState {
                                pool: last.pool.clone(),
                                key: last.key,
                                text: last.text.clone(),
                                order: last.order,
                                venue: last.venue,
                                mints: last.mints,
                                status: status_of(refusal),
                                state_slot: last.state_slot.clone(),
                                oldest: last.oldest.clone(),
                                rests,
                                lives: last.lives,
                                depth: last.depth,
                                spot: [spot; 2],
                                spot_at: index.reads.number(),
                                ladder: None,
                                bound: last.bound.clone(),
                                reads: last.reads.clone(),
                                // Its pool and its accounts are the last
                                // state's.
                                stands: last.stands.kept(),
                                missing_since: 0,
                            },
                            lives: self.pools[id.0 as usize].lives.clone(),
                        }
                    }
                    (None, Some(mints), Some(_)) => {
                        let pool = Unopened::of(venue.info(), key, mints, refusal.clone());
                        let mut built = self.build(
                            index,
                            store,
                            id,
                            (place, venue),
                            (pool, false, &[]),
                            &own,
                            wants,
                        );
                        built.state.status = status_of(refusal);
                        let list: Vec<Address> = built.state.bound.iter().map(|b| b.key).collect();
                        built.state.rests = bound::rests(store, &key, &mints, &list, &[], waits);
                        // Its wait is asked for, whether or not a search
                        // reaches it to name it.
                        if let Some(k) = waits.filter(|k| matches!(store.get(k), Got::NotHeld)) {
                            self.ask(k, own.1);
                        }
                        built
                    }
                    _ => {
                        // Not held: it waits for what its module refused
                        // for, wanted and asked for, as no search reaches
                        // a pool with no state to name it.
                        if let Some(k) = waits {
                            if self.alone(index, store, k) {
                                wants.push((k, UnitId::NONE, Class::Own));
                                self.ask(k, own.1);
                            }
                        }
                        self.undoze(index, id);
                        self.keys.clear();
                        self.keys.extend(waits);
                        self.register(id, Vec::new());
                        return;
                    }
                }
            }
        };
        self.install(index, store, id, venue, built);
    }

    /// **The state of `pool`**, opened by `venue` (with its place) from
    /// its own account `own` (with its slot), on what `store` holds; and
    /// what the pool wants of the store.
    ///
    /// A pool opened `first` without what its module derives for it (an
    /// array's address) derives it as its list is read, and keeps it;
    /// opened again then ([`Pool::reopen`]), it works out what its quotes
    /// read of those accounts ([`Pool::prepared_bytes`]), as a pool opened
    /// again from its last state has. The same answers either way, and
    /// the same list. What its open read beside its list (`opened`, see
    /// [`crate::bound`]) marks it and is wanted in its unit.
    #[expect(clippy::too_many_arguments, reason = "one state, from its parts")]
    fn build(
        &mut self,
        index: &Index,
        store: &Store,
        id: PoolId,
        (place, venue): (usize, &'static dyn Venue),
        (pool, first, opened): (Arc<dyn Pool>, bool, &[Address]),
        own: &(Account, u64),
        wants: &mut Vec<Want>,
    ) -> Built {
        let key = pool.key();
        let pair = pool.pair();
        let mints = [pair.base.mint, pair.quote.mint];
        let keys = bound::keys(&*pool, store);
        let mut pool = match first.then(|| pool.reopen(store)).flatten() {
            Some(Ok(again)) => again,
            _ => pool,
        };
        let near = bound::near(&*pool, store);
        let mut list = Vec::with_capacity(keys.len());
        let mut readers = std::mem::take(&mut self.keys);
        readers.clear();
        let mut lives = Vec::new();
        let mut lacks = Lacks::default();
        let mut state_slot: Option<u64> = None;
        let mut oldest = u64::MAX;
        let mut live_any = false;
        for (at, k) in keys.iter().enumerate() {
            let (bind, read) = if at == 0 {
                (Bind::Own(own.0.clone()), Read::Present(own.1))
            } else {
                let got = store.get(k);
                let shared = pool.shared(k);
                if live_class(&self.registry, &mints, k, &got, shared) {
                    let cell = self.shared.id(&index.reads, *k, &got);
                    if !mints.contains(k) {
                        lives.push(cell);
                        if shared {
                            self.shared.declare(cell, pool.paid(k));
                        }
                    }
                    live_any = true;
                    (Bind::Live(cell), index.reads.live_read(cell))
                } else {
                    readers.push(*k);
                    match got {
                        Got::Present(account, slot, _) => (Bind::Own(account), Read::Present(slot)),
                        Got::Absent(slot) => (Bind::Absent, Read::Absent(slot)),
                        Got::NotHeld => (Bind::NotHeld, Read::NotHeld),
                    }
                }
            };
            if at > 0 {
                lacks.see(k, is_far(k, &key, &mints, &near), read);
            }
            if let (Some(slot), false) = (read.slot(), matches!(bind, Bind::Live(_))) {
                state_slot = Some(state_slot.map_or(slot, |s| s.min(slot)));
                oldest = oldest.min(slot);
            }
            list.push(Bound {
                key: *k,
                slot: At::new(read.slot().unwrap_or(0)),
                bind,
            });
        }
        list.sort_unstable_by_key(|b| b.key);
        let stands = worked_out(&mut pool, &list, &index.reads);
        let stopped = (venue.trading(Role::Pool, &own.0.data) == Some(false)).then_some(STOPPED);
        let status = lacks.status(stopped);
        // Its depth on each side: what the vault its account names holds.
        // A write of that vault marks the pool, whether or not its quotes
        // read it: its depth is of its state's moment.
        let mut depth = [0u64; 2];
        let pair = self.pools[id.0 as usize].pair;
        if let Some(named) = venue.names_pair(Role::Pool, &own.0.data, pair) {
            for (side, vault) in named.vaults.iter().enumerate() {
                if let Some(vault) = vault {
                    depth[side] = dad_token::account::balance(store, vault).unwrap_or(0);
                    if !readers.contains(vault) {
                        readers.push(*vault);
                    }
                }
            }
        }
        // What its open read beside its list, but its mints.
        for k in opened {
            if *k != key && !mints.contains(k) && !keys.contains(k) && !readers.contains(k) {
                readers.push(*k);
                self.want(index, store, id, *k, Class::Own, wants);
            }
        }
        // What it wants: its own account, its mints and what it reads near
        // its price in its unit; arrays past them as far ones.
        for k in keys.iter().chain(&mints) {
            let class = if *k == key || near.iter().flatten().any(|n| n == k) || mints.contains(k) {
                Class::Own
            } else {
                Class::Far
            };
            self.want(index, store, id, *k, class, wants);
        }
        self.keys = readers;
        let mint_ids = mints.map(|m| self.mint(index, store, m));
        // A mint not held when the pool is first opened is asked for,
        // whether or not its quotes read it: no route moves it until it is
        // ([`crate::mints`]); so is one held absent at a slot older than
        // the pool's own account, which was on chain there (read from a
        // node behind the feed, or loaded from a snapshot). Asked at the
        // slot of the pool's account. One the store let go since is not:
        // the store made room.
        if self.pools[id.0 as usize].bytes.is_none() {
            self.ask_mints(store, mints, own.1);
        }
        let entry = &self.pools[id.0 as usize];
        let mut built = Built {
            state: PoolState {
                pool,
                key,
                text: entry.text.clone(),
                order: entry.order,
                venue: VenueIx(place as u16),
                mints: mint_ids,
                status,
                state_slot: At::new(state_slot.unwrap_or(0)),
                oldest: At::new(oldest),
                rests: bound::rests(store, &key, &mints, &keys, opened, None),
                lives: live_any,
                depth,
                spot: [dad_search::market::Spot::NONE; 2],
                spot_at: index.reads.number(),
                ladder: None,
                bound: list.into(),
                reads: index.reads.clone(),
                stands,
                missing_since: 0,
            },
            lives,
        };
        // What it pays at most each way, worked out once a state: a search
        // reads it with its depth ([`Market::spot`]).
        built
            .state
            .work_out_spot(mints, store.clock().as_ref(), self.rates, self.rates);
        if store.clock().is_none() {
            self.unclocked.push(id);
        }
        built
    }

    /// **Publishes `built` as the pool `id`'s state**: one replace of its
    /// cell, its bytes counted, its lists and its mints' epochs, what
    /// marks it from now on, and its note in the directory the first time.
    fn install(
        &mut self,
        index: &Index,
        store: &Store,
        id: PoolId,
        venue: &dyn Venue,
        built: Built,
    ) {
        let Built { mut state, lives } = built;
        let status = state.status.clone();
        let mints = state.mints;
        let listed = !matches!(status, Status::Refused(_));
        let bytes = state_bytes(&state);
        let note = (!self.pools[id.0 as usize].noted).then(|| {
            // Its list, then what else marks it: what its open read.
            let reads = noted_reads(&state.bound, &self.keys, &state.key);
            PoolNote::new(
                state.key,
                venue.info().id,
                mints.map(|m| self.mints[m.0 as usize].key),
                reads,
                store.head(),
            )
        });
        let Some(cell) = index.pools.get(id.0) else {
            return;
        };
        // A pool a coin derives that stops: what it last priced on kept
        // and its pair migrating, published before its new state is.
        if matches!(status, Status::Stopped(_)) {
            let prior = cell.load();
            if prior
                .as_ref()
                .is_none_or(|p| !matches!(p.status, Status::Stopped(_)))
            {
                self.stop(index, store, id, prior.as_ref(), &state);
            }
        }
        // The slot it began to miss what it misses at, carried while it
        // misses the same account.
        state.missing_since = match &state.status {
            Status::Missing(key) => match cell.load() {
                Some(prior) if prior.status == Status::Missing(*key) && prior.missing_since > 0 => {
                    prior.missing_since
                }
                // A pool asleep, opened again, wants what it misses from the
                // head it is opened at: its account's slot may be older than
                // the making of an account it did not want while asleep.
                _ if self.pools[id.0 as usize].asleep => {
                    let own = match store.get(&state.key) {
                        Got::Present(_, slot, _) => slot,
                        _ => 0,
                    };
                    store.head().max(own)
                }
                // A state published on the feed's write of its own account
                // wants it from that write's slot. Published another way
                // (read from a node behind the feed, opened from the store
                // by a coin that derives it, loaded from a snapshot, marked
                // by another account), it wants it from the head it is
                // published at: a making of it between its account's slot
                // and now was not fed.
                _ => match store.get(&state.key) {
                    Got::Present(_, slot, _) if self.fed.contains(&id) => slot,
                    Got::Present(_, slot, _) => store.head().max(slot),
                    _ => store.head(),
                },
            },
            _ => 0,
        };
        let new = Arc::new(state);
        let old = cell.replace_state(Some(new.clone()));
        let (key, pair) = (
            self.pools[id.0 as usize].key,
            self.pools[id.0 as usize].pair,
        );
        self.before.published(
            index,
            store,
            &self.shared,
            id,
            (key, pair),
            old.clone(),
            &new,
        );
        if !self.forgot.is_empty() && self.forgot.contains_key(&key) {
            self.returned.push(key);
        }
        let at = match store.get(&key) {
            Got::Present(_, slot, _) => slot,
            _ => store.head(),
        };
        self.derived_install(id, old.as_ref(), &status, mints, at);
        let entry = &mut self.pools[id.0 as usize];
        if let Some(c) = &index.counted {
            match (entry.bytes, entry.asleep) {
                (Some(was), _) => c.ledger.credit(c.states, 1, was),
                (None, true) => {}
                (None, false) => c.ledger.charge(c.pools, 1, 0),
            }
            c.ledger.charge(c.states, 1, bytes);
        }
        if std::mem::take(&mut entry.asleep) {
            index.set_asleep(id, None);
        }
        if entry.bytes != Some(bytes) {
            self.states.push((UnitId(id.0), bytes));
        }
        let entry = &mut self.pools[id.0 as usize];
        entry.bytes = Some(bytes);
        if let Some(note) = note {
            entry.noted = true;
            // A note is a hypothesis: one not written costs a later read,
            // never a quote.
            let _ = index.dir.note(&note);
        }
        let changed = old
            .as_ref()
            .is_none_or(|old| old.status != status || old.mints != mints);
        if changed {
            let mut moved: Vec<MintId> = old.iter().flat_map(|old| old.mints).collect();
            moved.extend(mints);
            self.bump(&moved);
        }
        self.list(id, listed.then_some(mints));
        self.rank_moved(crate::pairs::key(mints[0], mints[1]));
        self.near_touch(id, &mints);
        for mint in mints {
            if self.mints[mint.0 as usize].busy {
                self.near.insert(mint);
            }
        }
        self.register(id, lives);
    }

    /// **Lets the pool `id` go**: out of its cell, its lists and every
    /// account's readers; its bytes credited, as evicted where the store
    /// forgot it (`evicted`); it wants nothing more until its account is
    /// written again.
    pub(crate) fn remove(&mut self, index: &Index, id: PoolId, evicted: bool) {
        index.set_asleep(id, None);
        let old = index
            .pools
            .get(id.0)
            .and_then(|cell| cell.replace_state(None));
        self.before.left(index, id);
        let entry = &mut self.pools[id.0 as usize];
        entry.known = false;
        let held = entry.held();
        entry.wanted = Vec::new();
        self.held = self.held + entry.held() - held;
        let state = entry.bytes.take();
        let counted = state.is_some() || std::mem::take(&mut entry.asleep);
        if let Some(c) = &index.counted {
            let let_go = |part, bytes| match evicted {
                true => c.ledger.evicted(part, 1, bytes),
                false => c.ledger.credit(part, 1, bytes),
            };
            if let Some(was) = state {
                let_go(c.states, was);
            }
            if counted {
                let_go(c.pools, 0);
            }
        }
        if state.is_some() {
            self.states.push((UnitId(id.0), 0));
        }
        if let Some(old) = old {
            self.bump(&old.mints);
        } else if let Some(mints) = self.pools[id.0 as usize].listed {
            self.bump(&mints);
        }
        self.list(id, None);
        self.keys.clear();
        self.register(id, Vec::new());
        // A pool a coin derives let go: the coin is to be looked at again.
        let entry = &self.pools[id.0 as usize];
        if entry.derived {
            self.looks.extend(self.memo.coins_of(&entry.key));
        }
    }

    /// Moves the epochs of `mints`, once a boundary each: published after
    /// the lists of the boundary ([`Graph::rows`]).
    fn bump(&mut self, mints: &[MintId]) {
        self.epochs.extend(mints.iter().copied());
    }

    /// **Puts the pool `id` into the lists of `now`** (both its mints, in
    /// the fixed order), out of those it was in: at [`Graph::rows`], with
    /// every other change of the boundary.
    pub(crate) fn list(&mut self, id: PoolId, now: Option<[MintId; 2]>) {
        let was = self.pools[id.0 as usize].listed;
        if was == now {
            return;
        }
        for mint in was.iter().flatten() {
            if now.is_none_or(|now| !now.contains(mint)) {
                self.changes.entry(*mint).or_default().gone.insert(id);
                self.dirty_mints.insert(*mint);
            }
        }
        for mint in now.iter().flatten() {
            if was.is_none_or(|was| !was.contains(mint)) {
                self.changes.entry(*mint).or_default().come.push(id);
                self.dirty_mints.insert(*mint);
            }
        }
        // Listed between other mints, or in the same in another order.
        if was.is_some() && now.is_some() {
            for mint in was.iter().chain(now.iter()).flatten() {
                self.dirty_mints.insert(*mint);
            }
        }
        self.moved.push((id, was, now));
        self.pools[id.0 as usize].listed = now;
        self.rank_list(was, now);
    }

    /// **What marks the pool `id` from now on**: the accounts in
    /// [`Graph::keys`] it holds by value or waits for, and the live cells
    /// `lives`.
    pub(crate) fn register(&mut self, id: PoolId, lives: Vec<u32>) {
        let entry = &mut self.pools[id.0 as usize];
        let held = entry.held();
        if entry.keys != self.keys {
            for key in &entry.keys {
                self.readers.remove(&(*key, id));
            }
            for key in &self.keys {
                self.readers.insert((*key, id));
            }
            entry.keys = self.keys.clone();
        }
        if entry.lives != lives {
            for live in &entry.lives {
                self.shared.binders.remove(&(*live, id));
            }
            for live in &lives {
                self.shared.binders.insert((*live, id));
            }
            entry.lives = lives;
        }
        self.held = self.held + entry.held() - held;
    }

    /// **Publishes the lists of the mints whose pools changed**, each
    /// busy or not as its pools now say, then the pairs.
    pub(crate) fn rows(&mut self, index: &Index) {
        let mut flipped = BTreeSet::new();
        for (mint, change) in std::mem::take(&mut self.changes) {
            if let Some(book) = self.books.get_mut(&mint) {
                book.touch(change.come.iter().chain(change.gone.iter()).copied());
            }
            let entries = &self.pools;
            let place = |p: PoolId| {
                let e = &entries[p.0 as usize];
                (e.order, &*e.text)
            };
            order::apply(&mut self.mints[mint.0 as usize].members, change, place);
        }
        for mint in std::mem::take(&mut self.dirty_mints) {
            let at = mint.0 as usize;
            let busy = self.mints[at].busy_now();
            if busy != self.mints[at].busy {
                self.mints[at].busy = busy;
                flipped.insert(mint);
                if !busy {
                    self.books.remove(&mint);
                }
            }
            let edges: Box<[Edge]> = if busy {
                Box::new([])
            } else {
                self.mints[at]
                    .members
                    .iter()
                    .map(|&pool| {
                        let e = &self.pools[pool.0 as usize];
                        Edge {
                            other: self.across(pool, mint),
                            pool: index.number(pool),
                            venue: VenueIx(e.place as u16),
                            order: e.order,
                        }
                    })
                    .collect()
            };
            if busy {
                self.near.insert(mint);
            }
            if let Some(row) = index.mints.get(mint.0) {
                row.list.replace(Some(Arc::new(MintList {
                    busy,
                    degree: self.mints[at].members.len() as u32,
                    edges,
                })));
            }
        }
        self.pairs(index, &flipped);
        self.publish_ranked(index);
        // Last, the epochs: a reader that loads a mint's new epoch sees
        // the lists published with it.
        for mint in std::mem::take(&mut self.epochs) {
            let entry = &mut self.mints[mint.0 as usize];
            entry.epoch = entry.epoch.wrapping_add(1);
            if let Some(row) = index.mints.get(mint.0) {
                row.epoch.store(entry.epoch, Ordering::Release);
            }
        }
    }

    /// Publishes each shard of the mints' numbers a mint came to.
    pub(crate) fn publish_keys(&mut self, index: &Index) {
        for at in std::mem::take(&mut self.shards_dirty) {
            index.keys.publish(at, self.shards[at].clone());
        }
    }
}

/// **Defects of today's code**, each a test seen to fail with the old
/// rule put back.
#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use dad_ingest::{
        inbox, queue, run, AccountWrite, BalanceWrite, Event, Evicted, Follower, Freed, Pushed,
        Put, Sink, SlotSeen, SlotStatus, Stop, TxSeen, Writer, QUEUE_BYTES,
    };
    use dad_search::guard::Limits;
    use dad_search::market::{Edges, Market, Pinned, Status, VenueIx};
    use dad_search::route::{
        self, Answer, Ask, Buildable, NoAnswer, Route, Scratch, Shape, VenueSet,
    };
    use dad_store::{Origin, Store};
    use dad_testkit::accounts::{address, Chain};
    use dad_testkit::vaults::{self, KitVaults, VaultsSpec};
    use dad_testkit::walk::{array_of, WalkSpec};
    use dad_testkit::{Wrong, KIT_CURVE, KIT_VAULTS, KIT_WALK};
    use dad_token::address::{CLOCK_SYSVAR, TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
    use dad_venue::{Account, Address, Held, Mode, Query, Refusal, Registry, Venue, Walk};

    use crate::api::kit::*;
    use crate::bound::SYSVAR_OWNER;
    use crate::{Index, IndexFollower, IndexSettings, Read};

    /// The `Clock` sysvar at `slot`, of the kit's epoch.
    fn clock(slot: u64) -> Account {
        let mut bytes = vec![0u8; 40];
        bytes[..8].copy_from_slice(&slot.to_le_bytes());
        bytes[16..24].copy_from_slice(&dad_testkit::CLOCK.epoch.to_le_bytes());
        bytes[32..40].copy_from_slice(&dad_testkit::CLOCK.unix_timestamp.to_le_bytes());
        dad_testkit::accounts::account(SYSVAR_OWNER, bytes, 1)
    }

    /// The chain's clock written into the store at `slot`.
    fn tick(w: &mut Writer<'_>, f: &mut IndexFollower, slot: u64) {
        let mut chain = Chain::new();
        chain.put(CLOCK_SYSVAR, clock(slot));
        feed(w, f, &chain, &[CLOCK_SYSVAR], slot);
    }

    /// A build that takes every route.
    struct Builds;

    impl Buildable for Builds {
        fn shape(&self, _routes: &[Route], _ask: &Ask) -> Result<Shape, &'static str> {
            Ok(Shape {
                keys: 20,
                compute_units: 100_000,
                loaded_bytes: 10_000,
                wire_bytes: 600,
                spend: None,
            })
        }
    }

    /// An exact-in ask of `amount` of `input` for `output` in at most
    /// `steps` steps on `venues`.
    fn ask(input: Address, output: Address, amount: u64, steps: u8, venues: VenueSet) -> Ask {
        Ask {
            input,
            output,
            amount,
            mode: Mode::ExactIn,
            slippage_bps: 50,
            max_steps: steps,
            venues,
            split: false,
            deposit: None,
            reserve_keys: 0,
            limits: Limits::DEFAULT,
            work: 1_024,
            until: None,
            sample_deep: false,
        }
    }

    /// The search's answer on the index.
    #[expect(clippy::result_large_err, reason = "the search's own answer")]
    fn quote(index: &Index, ask: &Ask) -> Result<Answer, NoAnswer> {
        route::quote(index, &Builds, ask, None, &mut Scratch::new())
    }

    /// The pools of an answer's route.
    fn pools(answer: &Answer) -> Vec<Address> {
        answer.routes[0].steps.iter().map(|s| s.pool).collect()
    }

    /// What the index holds of `pool`'s accounts.
    fn reads(index: &Index, pool: &Address) -> Vec<(Address, Read)> {
        index
            .census()
            .pool(pool)
            .map(|p| p.reads.iter().map(|(k, read, _)| (*k, *read)).collect())
            .unwrap_or_default()
    }

    /// **The index behind a probe**: after each write is told, what the
    /// index publishes of one pool's accounts is noted.
    struct Probe {
        index: Arc<Index>,
        real: IndexFollower,
        pool: Address,
        seen: Vec<Vec<(Address, Read)>>,
    }

    impl Follower for Probe {
        fn role(&self, write: &AccountWrite) -> Option<dad_store::Role> {
            self.real.role(write)
        }

        fn written(&mut self, w: &mut Writer<'_>, put: &Put, write: &AccountWrite) {
            self.real.written(w, put, write);
            self.seen.push(reads(&self.index, &self.pool));
        }

        fn transaction(&mut self, w: &mut Writer<'_>, tx: &TxSeen) {
            self.real.transaction(w, tx);
        }

        fn boundary(&mut self, w: &mut Writer<'_>) {
            self.real.boundary(w);
            self.seen.push(reads(&self.index, &self.pool));
        }

        fn forget(&mut self, store: &Store, victim: Evicted) -> Freed {
            self.real.forget(store, victim)
        }
    }

    /// **Two writes of one transaction are seen together.** A
    /// transaction writes a pool's own account (its fee) and both its
    /// vaults, accounts of another program: through the writer's loop, no
    /// reader ever sees the pool's state of one moment with a vault of
    /// another; after the transaction's boundary, all three of the new.
    #[test]
    fn one_transactions_writes_are_seen_together() {
        let (store, index, _) = parts();
        let mut chain = Chain::new();
        let spec = VaultsSpec::new(pool_key(1), mint(1), mint(2), [1_000, 2_000]);
        spec.put(&mut chain);
        let (queue, mut sink) = queue(QUEUE_BYTES);
        let (inbox, _poster) = inbox();
        let mut events = Vec::new();
        for (slot, cause, keys) in [
            (10, [1; 8], accounts_of(&spec)),
            (
                20,
                [2; 8],
                vec![spec.key, spec.state.base_vault, spec.state.quote_vault],
            ),
        ] {
            if slot == 20 {
                VaultsSpec {
                    reserves: [5_000, 9_000],
                    ..spec.fee(77)
                }
                .put(&mut chain);
            }
            events.push(Event::Slot(SlotSeen {
                slot,
                parent: None,
                status: SlotStatus::Processed,
            }));
            for key in keys {
                let mut write = write(key, &account_of(&chain, &key), slot);
                write.cause = Some(cause);
                events.push(Event::Account(write));
            }
        }
        for e in events {
            assert_eq!(sink.push(e), Pushed::Taken);
        }
        drop(sink);
        let probe = Probe {
            real: index.follower().unwrap(),
            index,
            pool: spec.key,
            seen: Vec::new(),
        };
        let mut probe = probe;
        let follower = &mut probe;
        let _ = run(
            queue,
            inbox,
            store.writer().unwrap(),
            Wrapped(follower),
            Stop::new(),
        );
        let moment = [spec.key, spec.state.base_vault, spec.state.quote_vault];
        let mut moments = Vec::new();
        for seen in &probe.seen {
            let slots: Vec<Option<u64>> = moment
                .iter()
                .map(|k| {
                    seen.iter()
                        .find(|(key, _)| key == k)
                        .and_then(|(_, r)| r.slot())
                })
                .collect();
            if slots.iter().all(Option::is_none) {
                continue;
            }
            assert!(
                slots.windows(2).all(|w| w[0] == w[1]),
                "a state of two moments: {slots:?}"
            );
            moments.push(slots[0]);
        }
        moments.dedup();
        assert_eq!(moments, [Some(10), Some(20)]);
    }

    /// A follower lent to the loop.
    struct Wrapped<'a>(&'a mut Probe);

    impl Follower for Wrapped<'_> {
        fn role(&self, write: &AccountWrite) -> Option<dad_store::Role> {
            self.0.role(write)
        }
        fn written(&mut self, w: &mut Writer<'_>, put: &Put, write: &AccountWrite) {
            self.0.written(w, put, write);
        }
        fn transaction(&mut self, w: &mut Writer<'_>, tx: &TxSeen) {
            self.0.transaction(w, tx);
        }
        fn boundary(&mut self, w: &mut Writer<'_>) {
            self.0.boundary(w);
        }
        fn forget(&mut self, store: &Store, victim: Evicted) -> Freed {
            self.0.forget(store, victim)
        }
    }

    /// **A pool a quote went through outlives one written since**: the
    /// quoted pool was last written 190 slots before the other, and a
    /// quote through it at the head makes it the fresher; over the bound,
    /// the store forgets the other whole and keeps the quoted one (red:
    /// the index stamps its own cell alone, and the store forgets the
    /// quoted pool by its last write).
    #[test]
    fn a_pool_a_quote_went_through_outlives_one_written_since() {
        let (store, index, _) = parts_of(&IndexSettings::default(), Some(100), registry());
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut chain = Chain::new();
        let quoted = VaultsSpec::new(pool_key(1), mint(1), mint(2), [1_000_000_000; 2]);
        let other = VaultsSpec::new(pool_key(2), mint(3), mint(4), [1_000_000_000; 2]);
        quoted.put(&mut chain);
        other.put(&mut chain);
        tick(&mut w, &mut f, 10);
        feed(&mut w, &mut f, &chain, &accounts_of(&quoted), 10);
        tick(&mut w, &mut f, 150);
        feed(&mut w, &mut f, &chain, &accounts_of(&other), 200);
        for at in [260, 320, 380, 400] {
            tick(&mut w, &mut f, at);
        }
        let answer = quote(&index, &ask(mint(1), mint(2), 1_000, 1, VenueSet::ALL));
        assert_eq!(pools(&answer.expect("a route")), [quoted.key]);
        let store_ref = w.store();
        let mut gone = Vec::new();
        w.sweep(1, &mut |v| {
            gone.push(v.age);
            f.forget(store_ref, v)
        });
        f.boundary(&mut w);
        assert_eq!(gone, [200], "the other pool, as old as its last write");
        assert_eq!(status(&index, &other.key), None, "forgotten whole");
        assert!(
            status(&index, &quoted.key).is_some(),
            "the quoted pool is held"
        );
    }

    /// **A new pool routes on the next quote**, with no
    /// rebuild: its accounts written, the next quote is through it, and
    /// the index is what a rebuild from the store holds.
    #[test]
    fn a_new_pool_routes_on_the_next_quote() {
        let (store, index, _) = parts();
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        tick(&mut w, &mut f, 10);
        let (a, b) = (mint(1), mint(2));
        let mut chain = Chain::new();
        let spec = VaultsSpec::new(pool_key(1), a, b, [1_000_000_000, 1_000_000_000]);
        spec.put(&mut chain);
        let all = ask(a, b, 1_000, 1, VenueSet::ALL);
        assert!(quote(&index, &all).is_err());
        feed(&mut w, &mut f, &chain, &accounts_of(&spec), 11);
        assert_eq!(pools(&quote(&index, &all).unwrap()), [spec.key]);
        assert_eq!(
            index.digest(),
            Index::from_store(&store, registry()).digest()
        );
    }

    /// **A new pool is the middle of a route of three steps on
    /// the first quote**: A to X and Y to B held, the pool of X and Y
    /// comes, and the next quote of A for B goes through it; the epochs of
    /// its two mints moved with it.
    #[test]
    fn a_new_pool_is_the_middle_of_three_steps_on_the_first_quote() {
        let (store, index, _) = parts();
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        tick(&mut w, &mut f, 10);
        let (a, x, y, b) = (mint(1), mint(2), mint(3), mint(4));
        let deep = [1_000_000_000_000, 1_000_000_000_000];
        let mut chain = Chain::new();
        let ax = VaultsSpec::new(pool_key(1), a, x, deep);
        let yb = VaultsSpec::new(pool_key(2), y, b, deep);
        let xy = VaultsSpec::new(pool_key(3), x, y, deep);
        for spec in [&ax, &yb, &xy] {
            spec.put(&mut chain);
        }
        let mut keys = accounts_of(&ax);
        keys.extend(accounts_of(&yb));
        feed(&mut w, &mut f, &chain, &keys, 11);
        let three = ask(a, b, 1_000_000, 3, VenueSet::ALL);
        assert!(quote(&index, &three).is_err());
        let ids = [x, y].map(|m| index.mint(&m).unwrap());
        let epochs = ids.map(|m| index.epoch(m));
        feed(&mut w, &mut f, &chain, &accounts_of(&xy), 12);
        assert_ne!(ids.map(|m| index.epoch(m))[0], epochs[0]);
        assert_ne!(ids.map(|m| index.epoch(m))[1], epochs[1]);
        assert_eq!(
            pools(&quote(&index, &three).unwrap()),
            [ax.key, xy.key, yb.key]
        );
    }

    /// **A pool gone bad is refused by the next quote**: its
    /// bytes refused at one write, it is in no list at the next boundary,
    /// and no route crosses it.
    #[test]
    fn a_pool_gone_bad_is_refused_by_the_next_quote() {
        let (store, index, _) = parts();
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        tick(&mut w, &mut f, 10);
        let (a, b) = (mint(1), mint(2));
        let mut chain = Chain::new();
        let spec = VaultsSpec::new(pool_key(1), a, b, [1_000_000_000, 1_000_000_000]);
        spec.put(&mut chain);
        feed(&mut w, &mut f, &chain, &accounts_of(&spec), 11);
        let one = ask(a, b, 1_000, 1, VenueSet::ALL);
        assert!(quote(&index, &one).is_ok());
        chain.put(
            spec.key,
            dad_testkit::accounts::account(vaults::PROGRAM, vec![9; vaults::LEN], 1),
        );
        feed(&mut w, &mut f, &chain, &[spec.key], 12);
        assert!(matches!(
            status(&index, &spec.key),
            Some(Status::Refused(_))
        ));
        let (ia, ib) = (index.mint(&a).unwrap(), index.mint(&b).unwrap());
        assert_eq!(index.pair(ia, ib, &mut Edges::new()), 0);
        assert!(quote(&index, &one).is_err());
    }

    /// **A hundred thousand pools wait for one mint, and all
    /// open when it comes.** Every pool of a mint of Token-2022 (whose
    /// quotes read it) waits for it, missing it; it is written once, and
    /// at the next boundary every one trades. Their pair lists them all,
    /// in the order of their texts: edges in text order on 100,000
    /// addresses.
    #[test]
    fn a_hundred_thousand_pools_waiting_for_one_mint_all_open_when_it_comes() {
        const POOLS: usize = 100_000;
        let (store, index, _) = parts();
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let (m, n) = (mint(1), mint(2));
        let mut chain = Chain::new();
        let mut keys = Vec::with_capacity(3 * POOLS);
        // Each pool's vaults at made-up addresses: no address derived.
        let made = VaultsSpec::new(pool_key(0), m, n, [1_000, 1_000])
            .programs(TOKEN_2022_PROGRAM, TOKEN_PROGRAM);
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        for _ in 0..POOLS {
            let mut bytes = [0u8; 32];
            for byte in &mut bytes {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                *byte = x as u8;
            }
            let mut spec = made;
            spec.key = Address::new_from_array(bytes);
            bytes[0] ^= 0x5A;
            spec.state.base_vault = Address::new_from_array(bytes);
            bytes[1] ^= 0x5A;
            spec.state.quote_vault = Address::new_from_array(bytes);
            spec.put(&mut chain);
            keys.extend([spec.key, spec.state.base_vault, spec.state.quote_vault]);
        }
        keys.push(n);
        feed(&mut w, &mut f, &chain, &keys, 10);
        // What the index says of its pools, each once with how many.
        let said = |index: &Index| {
            let mut said: Vec<(Status, usize)> = Vec::new();
            for at in 0..index.pool_count.load(std::sync::atomic::Ordering::Relaxed) {
                if let Some(state) = index.pools.get(at).and_then(|cell| cell.load()) {
                    let status = state.status().clone();
                    match said.iter_mut().find(|(s, _)| *s == status) {
                        Some((_, n)) => *n += 1,
                        None => said.push((status, 1)),
                    }
                }
            }
            said
        };
        assert_eq!(said(&index), [(Status::Missing(m), POOLS)]);
        feed(&mut w, &mut f, &chain, &[m], 11);
        assert_eq!(said(&index), [(Status::Trades, POOLS)]);
        let (im, i_n) = (index.mint(&m).unwrap(), index.mint(&n).unwrap());
        let mut edges = Edges::new();
        assert_eq!(index.pair(im, i_n, &mut edges), POOLS);
        let texts: Vec<String> = edges
            .iter()
            .map(|e| index.pool(e.pool).unwrap().held().text.to_string())
            .collect();
        assert!(
            texts.windows(2).all(|t| t[0] < t[1]),
            "in the order of their texts"
        );
        assert!(edges.iter().all(|e| e.other == i_n));
    }

    /// A venue that is the kit's pools of vaults under a program of its
    /// own, number and names: one of many in one build.
    struct Many {
        info: &'static dad_venue::Info,
    }

    /// The accounts a venue of many is opened on: its pool's account as
    /// the kit's program's.
    struct AsKit<'a> {
        accounts: &'a dyn dad_venue::Accounts,
        pool: Address,
    }

    impl dad_venue::Accounts for AsKit<'_> {
        fn get(&self, key: &Address) -> Held {
            match self.accounts.get(key) {
                Held::Present(account) if *key == self.pool => Held::Present(Account {
                    owner: vaults::PROGRAM,
                    ..account
                }),
                held => held,
            }
        }
    }

    impl Venue for Many {
        fn info(&self) -> &'static dad_venue::Info {
            self.info
        }

        fn names(&self, role: dad_venue::Role, data: &[u8]) -> Option<dad_venue::Named> {
            KIT_VAULTS.names(role, data)
        }

        fn trading(&self, role: dad_venue::Role, data: &[u8]) -> Option<bool> {
            KIT_VAULTS.trading(role, data)
        }

        fn open(
            &self,
            at: &dad_venue::Candidate,
            accounts: &dyn dad_venue::Accounts,
        ) -> Result<Arc<dyn dad_venue::Pool>, Refusal> {
            KIT_VAULTS.open(
                at,
                &AsKit {
                    accounts,
                    pool: at.pool,
                },
            )
        }

        fn row(&self) -> dad_venue::Row {
            KIT_VAULTS.row()
        }
    }

    /// **Two hundred venues, and a filter on the last.** A
    /// build of 200 modules: the pool of the 200th is listed with its
    /// place, a quote asked of that venue alone goes through it, and one
    /// asked of every other has none.
    #[test]
    fn two_hundred_venues_and_a_filter_on_the_last() {
        let kit = *KIT_VAULTS.info();
        let venues: Vec<&'static dyn Venue> = (0..200u16)
            .map(|n| {
                let program = address(&format!("many program {n}"));
                let watch: &'static [dad_venue::Watch] = Box::leak(
                    kit.watch
                        .iter()
                        .map(|w| dad_venue::Watch {
                            owner: program,
                            ..*w
                        })
                        .collect::<Vec<_>>()
                        .into_boxed_slice(),
                );
                let name: &'static str = Box::leak(format!("Many{n}").into_boxed_str());
                let info: &'static dad_venue::Info = Box::leak(Box::new(dad_venue::Info {
                    id: dad_venue::VenueId(1_000 + n),
                    name,
                    label: name,
                    aliases: &[],
                    program,
                    watch,
                    ..kit
                }));
                &*Box::leak(Box::new(Many { info })) as &'static dyn Venue
            })
            .collect();
        let last = venues[199].info().program;
        let registry = Arc::new(Registry::new(venues).unwrap());
        let (store, index, _) = parts_of(&IndexSettings::default(), None, registry);
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        tick(&mut w, &mut f, 10);
        let (a, b) = (mint(1), mint(2));
        let mut chain = Chain::new();
        let spec = VaultsSpec::new(pool_key(1), a, b, [1_000_000_000, 1_000_000_000]);
        spec.put(&mut chain);
        let mut own = account_of(&chain, &spec.key);
        own.owner = last;
        chain.put(spec.key, own);
        feed(&mut w, &mut f, &chain, &accounts_of(&spec), 11);
        let mut edges = Edges::new();
        index.pair(index.mint(&a).unwrap(), index.mint(&b).unwrap(), &mut edges);
        assert_eq!(edges[0].venue, VenueIx(199));
        assert_eq!(
            index.pool(edges[0].pool).unwrap().held().venue,
            VenueIx(199)
        );
        let only = VenueSet::NONE.with(VenueIx(199));
        assert_eq!(
            pools(&quote(&index, &ask(a, b, 1_000, 1, only)).unwrap()),
            [spec.key]
        );
        let others = VenueSet::ALL.without(VenueIx(199));
        assert!(quote(&index, &ask(a, b, 1_000, 1, others)).is_err());
    }

    /// **A pool that lacks an account is missing it, by
    /// name**: listed, its status the vault it lacks, its quote refused
    /// with it.
    #[test]
    fn a_pool_that_lacks_an_account_is_missing_it_by_name() {
        let (store, index, _) = parts();
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut chain = Chain::new();
        let spec = VaultsSpec::new(pool_key(1), mint(1), mint(2), [1_000, 1_000]);
        spec.put(&mut chain);
        feed(
            &mut w,
            &mut f,
            &chain,
            &[spec.key, spec.state.base_vault],
            10,
        );
        let vault = spec.state.quote_vault;
        assert_eq!(status(&index, &spec.key), Some(Status::Missing(vault)));
        let ids = [mint(1), mint(2)].map(|m| index.mint(&m).unwrap());
        let mut edges = Edges::new();
        assert_eq!(index.pair(ids[0], ids[1], &mut edges), 1);
        let pin = index.pool(edges[0].pool).unwrap();
        let held = pin.held();
        let quoted = held.pool.quote(&Query {
            accounts: held.accounts,
            clock: &dad_testkit::CLOCK,
            input: mint(1),
            amount: 10,
            mode: Mode::ExactIn,
            walk: Walk::WIDEST,
        });
        assert_eq!(quoted.map(|q| q.amount), Err(Refusal::NotHeld(vault)));
    }

    /// **A pool is in the graph before any of its mints is
    /// held.** A walking pool, whose module opens it only once its mints
    /// are held, is written alone: listed between its mints, missing the
    /// first, every quote refused with it. Its mints and arrays come: it
    /// is opened, and trades.
    #[test]
    fn a_pool_is_in_the_graph_before_its_mints_are_held() {
        let (store, index, _) = parts();
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let (a, b) = (mint(1), mint(2));
        let mut chain = Chain::new();
        let spec = WalkSpec::new(pool_key(1), a, b);
        spec.put(&mut chain);
        feed(&mut w, &mut f, &chain, &[spec.key], 10);
        let ids = [a, b].map(|m| index.mint(&m).unwrap());
        let mut edges = Edges::new();
        assert_eq!(index.pair(ids[0], ids[1], &mut edges), 1);
        assert_eq!(status(&index, &spec.key), Some(Status::Missing(a)));
        let pin = index.pool(edges[0].pool).unwrap();
        let held = pin.held();
        let q = Query {
            accounts: held.accounts,
            clock: &dad_testkit::CLOCK,
            input: a,
            amount: 1_000,
            mode: Mode::ExactIn,
            walk: Walk::WIDEST,
        };
        assert_eq!(
            held.pool.quote(&q).map(|q| q.amount),
            Err(Refusal::NotHeld(a))
        );
        let mut keys = vec![a, b, spec.state.base_vault, spec.state.quote_vault];
        keys.extend(
            spec.arrays()
                .iter()
                .filter_map(|x| array_of(&spec.key, x.index)),
        );
        feed(&mut w, &mut f, &chain, &keys, 11);
        assert_eq!(status(&index, &spec.key), Some(Status::Trades));
        let pin = index.pool(edges[0].pool).unwrap();
        let held = pin.held();
        let q = Query {
            accounts: held.accounts,
            ..q
        };
        assert!(held.pool.quote(&q).is_ok());
    }

    /// **An account the module reads not on chain is no lack**: a walking
    /// pool whose last array the chain does not have (its walk ends there,
    /// as a real pool's ends at a tick array never made, and as a pair's
    /// bitmap extension or a pool's oracle never made is read as none) is
    /// priced by its module on what the store holds. The index says it
    /// trades, so that a quote reaches the module.
    ///
    /// Red (an absence held taken for a lack): `Absent(<the array>)`,
    /// every quote refused `absent` though the module prices it; and
    /// before that, `Missing`, and `fetching` for ever.
    #[test]
    fn an_account_the_module_reads_not_on_chain_is_no_lack() {
        let (store, index, _) = parts();
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let (a, b) = (mint(1), mint(2));
        let mut chain = Chain::new();
        let spec = WalkSpec::new(pool_key(1), a, b);
        spec.put(&mut chain);
        let arrays: Vec<Address> = spec
            .arrays()
            .iter()
            .filter_map(|x| array_of(&spec.key, x.index))
            .collect();
        let last = *arrays.last().unwrap();
        chain.gone(last);
        let mut keys = vec![
            spec.key,
            a,
            b,
            spec.state.base_vault,
            spec.state.quote_vault,
        ];
        keys.extend(arrays.iter().copied());
        feed(&mut w, &mut f, &chain, &keys, 10);
        // Wanted once the pool is opened: its absence is held.
        feed(&mut w, &mut f, &chain, &[last], 11);
        assert!(matches!(store.get(&last), dad_store::Got::Absent(11)));
        let ids = [a, b].map(|m| index.mint(&m).unwrap());
        let mut edges = Edges::new();
        assert_eq!(index.pair(ids[0], ids[1], &mut edges), 1);
        let pin = index.pool(edges[0].pool).unwrap();
        let held = pin.held();
        for input in [a, b] {
            let q = Query {
                accounts: &*store,
                clock: &dad_testkit::CLOCK,
                input,
                amount: 1_000,
                mode: Mode::ExactIn,
                walk: Walk::WIDEST,
            };
            assert!(held.pool.quote(&q).is_ok(), "the module prices it");
        }
        assert_eq!(status(&index, &spec.key), Some(Status::Trades));
    }

    /// **A shared account does not age a state.** A pool
    /// whose quotes read its mint of Token-2022, the mint written at slot
    /// 1 and the pool and its vaults at 300: its state is of slot 300.
    #[test]
    fn a_shared_account_does_not_age_a_state() {
        let (store, index, _) = parts();
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut chain = Chain::new();
        let spec = VaultsSpec::new(pool_key(1), mint(1), mint(2), [1_000, 1_000])
            .programs(TOKEN_2022_PROGRAM, TOKEN_PROGRAM);
        spec.put(&mut chain);
        feed(&mut w, &mut f, &chain, &[spec.key, mint(1)], 1);
        for slot in (64..300).step_by(64) {
            feed(&mut w, &mut f, &chain, &[], slot);
        }
        let s = spec.state;
        feed(
            &mut w,
            &mut f,
            &chain,
            &[spec.key, s.base_vault, s.quote_vault, mint(2)],
            300,
        );
        assert_eq!(state_slot(&index, &spec.key), Some((Status::Trades, 300)));
        // Its mint is in its state, read live, with its own slot.
        assert!(reads(&index, &spec.key).contains(&(mint(1), Read::Present(1))));
    }

    /// **A balance that did not move publishes no pool again**: the state
    /// published stays, of the balance's slot, as a new one would say. One
    /// that moved publishes another.
    ///
    /// Red (every balance marks its readers): another state at slot 12.
    #[test]
    fn a_balance_that_did_not_move_publishes_no_state() {
        let (store, index, _) = parts();
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut chain = Chain::new();
        let spec = VaultsSpec::new(pool_key(1), mint(1), mint(2), [1_000, 2_000]);
        spec.put(&mut chain);
        let s = spec.state;
        let all = [spec.key, s.base_vault, s.quote_vault, mint(1), mint(2)];
        feed(&mut w, &mut f, &chain, &all, 10);
        let state = || index.pools.get(0).unwrap().load().unwrap();
        let mut left = |vault: Address, mint: Address, amount: u64, slot: u64| {
            let b = BalanceWrite {
                account: vault,
                mint,
                wallet: spec.key,
                token_program: TOKEN_PROGRAM,
                amount,
                before: None,
                slot,
                tx_index: 0,
            };
            w.put_balance(&b);
            let tx = TxSeen {
                signature: [slot as u8; 64],
                slot,
                index: 0,
                ok: true,
                keys: Vec::new(),
                writable: Vec::new(),
                signers: None,
                instructions: Vec::new(),
                balances: vec![b],
            };
            f.transaction(&mut w, &tx);
            f.boundary(&mut w);
        };
        let first = state();
        left(s.base_vault, mint(1), 1_000, 12);
        assert!(Arc::ptr_eq(&first, &state()), "published again");
        let slot_of = |k| {
            reads(&index, &spec.key)
                .iter()
                .find(|r| r.0 == k)
                .map(|r| r.1)
        };
        assert_eq!(slot_of(s.base_vault), Some(Read::Present(12)));
        assert_eq!(slot_of(s.quote_vault), Some(Read::Present(10)));
        left(s.base_vault, mint(1), 1_001, 13);
        assert!(!Arc::ptr_eq(&first, &state()), "a balance moved");
        assert_eq!(state().depth, [1_001, 2_000]);
    }

    /// **A state is of one moment, and a read outside it is true and
    /// counted.** A state held keeps the balance of its moment while the
    /// index publishes another; a key its module's list did not name is
    /// read from the store, as the store holds it, and counted for its
    /// venue; a key of the list is not counted.
    #[test]
    fn a_state_is_of_one_moment_and_a_read_outside_it_is_true_and_counted() {
        let (store, index, _) = parts();
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut chain = Chain::new();
        let spec = VaultsSpec::new(pool_key(1), mint(1), mint(2), [1_000, 1_000]);
        spec.put(&mut chain);
        feed(&mut w, &mut f, &chain, &accounts_of(&spec), 10);
        let id = index.mint(&mint(1)).unwrap();
        let mut edges = Edges::new();
        index.edges(id, &mut edges);
        let then = index.pool(edges[0].pool).unwrap();
        VaultsSpec {
            reserves: [7_000, 1_000],
            ..spec
        }
        .put(&mut chain);
        feed(&mut w, &mut f, &chain, &[spec.state.base_vault], 11);
        let now = index.pool(edges[0].pool).unwrap();
        let vault = spec.state.base_vault;
        let balance = |pin: &crate::IndexPin| {
            dad_token::account::balance(pin.held().accounts, &vault).unwrap()
        };
        assert_eq!((balance(&then), balance(&now)), (1_000, 7_000));
        let venue = VenueIx(1);
        assert_eq!(index.unbound_reads(venue), 0, "bound reads are not counted");
        // The pool's mint of the token program is not in its list.
        let outside = mint(1);
        let read = then.held().accounts.get(&outside);
        assert_eq!(read, dad_venue::Accounts::get(&*store, &outside));
        assert!(matches!(read, Held::Present(_)));
        assert_eq!(index.unbound_reads(venue), 1);
        assert_eq!(then.held().accounts.get(&address("nobody")), Held::NotHeld);
        assert_eq!(index.unbound_reads(venue), 2);
        assert_eq!(index.unbound_reads(VenueIx(2)), 0);
    }

    /// The kit's pools of vaults with no pair named from their account.
    static VAULTS_NO_NAMES: KitVaults = KitVaults::twin(Wrong::NoNames);

    /// **A module that names no pair** (a third party's): its pool is
    /// opened at the first boundary to learn its pair, wants its vaults
    /// and mints, and routes once they are held, its mints last.
    #[test]
    fn the_twin_without_names_routes_once_its_mints_are_held() {
        let registry = Arc::new(
            Registry::new([
                &KIT_CURVE as &'static dyn Venue,
                &VAULTS_NO_NAMES as &'static dyn Venue,
                &KIT_WALK as &'static dyn Venue,
            ])
            .unwrap(),
        );
        let (store, index, _) = parts_of(&IndexSettings::default(), None, registry);
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        tick(&mut w, &mut f, 10);
        let (a, b) = (mint(1), mint(2));
        let mut chain = Chain::new();
        let spec = VaultsSpec::new(pool_key(1), a, b, [1_000_000_000, 1_000_000_000]);
        spec.put(&mut chain);
        feed(&mut w, &mut f, &chain, &[spec.key], 11);
        assert_eq!(
            status(&index, &spec.key),
            Some(Status::Missing(spec.state.base_vault))
        );
        // Its vaults and mints were wanted: each is taken when it comes.
        let s = spec.state;
        for key in [s.base_vault, s.quote_vault] {
            let put = w.put(
                write(key, &account_of(&chain, &key), 12),
                None,
                Origin::Feed,
            );
            assert!(put.changed(), "{key} wanted");
            f.written(&mut w, &put, &write(key, &account_of(&chain, &key), 12));
        }
        f.boundary(&mut w);
        assert_eq!(status(&index, &spec.key), Some(Status::Trades));
        let one = ask(a, b, 1_000, 1, VenueSet::ALL);
        assert!(quote(&index, &one).is_err(), "its mints are not held");
        for key in [a, b] {
            let put = w.put(
                write(key, &account_of(&chain, &key), 13),
                None,
                Origin::Feed,
            );
            assert!(put.changed(), "{key} wanted");
            f.written(&mut w, &put, &write(key, &account_of(&chain, &key), 13));
        }
        f.boundary(&mut w);
        assert_eq!(pools(&quote(&index, &one).unwrap()), [spec.key]);
    }
}
