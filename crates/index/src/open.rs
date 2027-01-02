//! **What a request hands the writer**: the coins it derived, the pools it
//! opened from the store, the accounts it asked to be read
//! ([`Look::work`]); and how the writer installs them, at the start of
//! its next boundary.
//!
//! A request never publishes: the writer alone does, so every state is of
//! one moment. It opens a pool the index never opened to learn what the
//! pool lacks, and hands the pool over; the writer reopens it from what
//! the store holds then ([`Pool::reopen`], else its venue with its coin),
//! with no derivation where its module carries what it derived. Two
//! requests that opened one pool each hand it over: the pool is installed
//! once, reopened from what the store holds at the boundary from the one
//! handed over last before it, and once a state of the pool is published a
//! later hand changes nothing. A request that waits for its look to be
//! installed
//! (the loop tells a boundary after every ask) then finds the pool in the
//! index.
//!
//! The writer also wants, in no unit, every account a request asked to be
//! read, so that what is read is held, an absence included: an absence of
//! a pool a coin derives, at a slot the store follows the chain from, is
//! what says there is no such pool. The store keeps a row that awaits
//! bytes and no unit wants until bytes come: the index wants at most
//! [`ALONE`] such accounts at once, each until a write of it comes; past
//! that, the one least lately asked is let go and the store lets its row
//! go ([`Index::waiting`]), so a read that never came holds no place.
//!
//! [`Pool::reopen`]: dad_venue::Pool::reopen

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use dad_ingest::Work;
use dad_search::market::{Looked, MintId, PoolId, Status};
use dad_store::{Class, Got, Store, UnitId};
use dad_venue::{Address, Pool};

use crate::api::Index;
use crate::apply::{Graph, Want};
use crate::derive::Look;
use crate::memo::Cand;
use crate::state::PoolState;

/// **A pool a request opened** from the store, with the coin it derived
/// it from and its venue's place; or, where `successor`, a pool a curve
/// of the coin migrates into, which the coin does not derive.
pub(crate) struct Opened {
    pub(crate) pool: Arc<dyn Pool>,
    pub(crate) coin: Address,
    pub(crate) place: u16,
    pub(crate) successor: bool,
}

/// **What one look hands the writer.**
pub(crate) struct Posted {
    derived: Vec<(Address, Box<[Cand]>)>,
    successors: Vec<(Address, Box<[Cand]>)>,
    opened: Vec<Opened>,
    fetch: Vec<Address>,
    /// Every coin looked at: what the writer works out again.
    coins: Vec<Address>,
}

/// **What requests handed the writer since its last boundary.**
#[derive(Default)]
pub(crate) struct Posts {
    any: AtomicBool,
    posted: Mutex<Vec<Posted>>,
}

impl Posts {
    fn post(&self, p: Posted) {
        self.posted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(p);
        self.any.store(true, Ordering::Release);
    }

    /// What was handed over, taken: one load where nothing was.
    fn take(&self) -> Vec<Posted> {
        if !self.any.swap(false, Ordering::AcqRel) {
            return Vec::new();
        }
        std::mem::take(&mut *self.posted.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl Look {
    /// **What hands the writer what this look found**, posted to the
    /// writer's loop as [`dad_ingest::Ask::Opened`]: the coins it derived,
    /// the pools it opened, the accounts it asks to be read and every coin
    /// it looked at, which the writer works out again. `None` where it
    /// found nothing the index does not know: no coin to derive, no pool to
    /// open or read, and no coin it found looked at in full where the
    /// index's last word was not (an absence the store now follows the
    /// chain past with no hole). The loop tells a boundary after it, at
    /// which every pool it opened is published.
    pub fn work(&mut self, index: &Arc<Index>) -> Option<Work> {
        if self.derived.is_empty()
            && self.successors.is_empty()
            && self.opened.is_empty()
            && self.fetch.is_empty()
            && !self.stale
        {
            return None;
        }
        let posted = Posted {
            derived: std::mem::take(&mut self.derived),
            successors: std::mem::take(&mut self.successors),
            opened: std::mem::take(&mut self.opened),
            fetch: self.fetch.clone(),
            coins: self.coins.iter().map(|(coin, _)| *coin).collect(),
        };
        let index = index.clone();
        Some(Box::new(move |_, _| index.posts.post(posted)))
    }
}

impl Graph {
    /// **Installs what requests handed over** (see the [module](self)), at
    /// the start of a boundary: the coins into the memo, each pool opened
    /// with its coin marked to be published, each account asked wanted.
    pub(crate) fn take_posted(
        &mut self,
        index: &Index,
        store: &Store,
        head: u64,
        wants: &mut Vec<Want>,
    ) {
        for p in index.posts.take() {
            for (coin, cands) in p.derived {
                for cand in cands.iter().filter(|cand| !cand.known) {
                    if let Some(&id) = self.pool_ids.get(&cand.pool) {
                        let entry = &mut self.pools[id.0 as usize];
                        entry.derived = true;
                        entry.coin.get_or_insert(coin);
                        // Held and never opened: opened with its coin now,
                        // or told what it waits for.
                        let unopened = index
                            .pools
                            .get(id.0)
                            .is_none_or(|c| c.state.with(|s| s.is_none()));
                        if entry.known && unopened {
                            self.mark(id);
                        }
                    }
                }
                self.memo.put(coin, cands, head);
                if let Some(entry) = self.memo.get(&coin) {
                    for cand in entry.cands.iter() {
                        if let Some(&id) = self.pool_ids.get(&cand.pool) {
                            entry.set_id(&cand.pool, id);
                        }
                    }
                }
            }
            // The second tier, beside the coin's pools: not pools the coin
            // derives.
            for (coin, successors) in p.successors {
                self.memo.put_successors(coin, successors);
            }
            for opened in p.opened {
                let key = opened.pool.key();
                let Some(id) = self.pool_id(index, key) else {
                    continue;
                };
                let entry = &mut self.pools[id.0 as usize];
                if !opened.successor {
                    entry.derived = true;
                    entry.coin.get_or_insert(opened.coin);
                }
                let published = index.pools.get(id.0).is_some_and(|c| c.load().is_some());
                if published {
                    // Installed by an earlier hand: one state.
                    continue;
                }
                entry.known = true;
                entry.place = usize::from(opened.place);
                self.posted.insert(id, opened.pool);
                self.mark(id);
                self.know_siblings(index, store, key, usize::from(opened.place));
            }
            for key in p.fetch {
                if self.alone(index, store, key) {
                    wants.push((key, UnitId::NONE, Class::Own));
                }
            }
            self.looks.extend(p.coins);
        }
    }
}

impl Graph {
    /// **What a published state of the pool `id` says of its coins**, where
    /// `old` was its state and `status` is its new one: a pool a coin
    /// derives that came or changed status has the coin's looks worked out
    /// again; what it misses is asked for, at `at`, the slot of the pool's
    /// own account; a pool of a coin that migrates may
    /// end it. (A pool that stops was seen before its state was published:
    /// [`Graph::stop`].)
    pub(crate) fn derived_install(
        &mut self,
        id: PoolId,
        old: Option<&Arc<PoolState>>,
        status: &Status,
        mints: [MintId; 2],
        at: u64,
    ) {
        let changed = old.is_none_or(|old| old.status != *status);
        let entry = &self.pools[id.0 as usize];
        if entry.derived && changed {
            self.looks.extend(self.memo.coins_of(&entry.key));
        }
        // What any published pool misses is asked for: a search reaches
        // only the pools it ranks, and one with no price is ranked
        // nowhere, so that a pool of two hubs missing an account written
        // seldom (a config, a token's state) stayed unroutable until a
        // request happened to name it.
        if let Status::Missing(k) = status {
            self.ask(*k, at);
        }
        if !self.migrations.by_coin.is_empty() {
            self.migrations.touched.extend(mints);
        }
    }

    /// **The end of a boundary's derivation**, once its pools and lists are
    /// published: what each coin looked at says now, the migrations that
    /// end; then the memo, the migrating coins and their kept states
    /// published, the epochs they moved, and the accounts to read asked
    /// for and wanted.
    pub(crate) fn settle_derived(
        &mut self,
        index: &Index,
        store: &Store,
        head: u64,
        moved: bool,
        wants: &mut Vec<Want>,
    ) {
        wants.append(&mut self.stops.wants);
        // A pool the store forgot, published again: its mints count it no
        // more, once their lists hold it.
        if !self.returned.is_empty() {
            for key in std::mem::take(&mut self.returned) {
                if let Some((mints, at)) = self.forgot.remove(&key) {
                    self.forgot_ages.remove(&(at, key));
                    for mint in mints {
                        if let Some(row) = index.mints.get(mint.0) {
                            row.forgotten.fetch_sub(1, Ordering::Release);
                        }
                    }
                }
            }
            index
                .left
                .held
                .store(self.forgot.len() as u64, Ordering::Relaxed);
        }
        for coin in std::mem::take(&mut self.looks) {
            self.relook(index, store, &coin);
        }
        self.end_migrations(index, store, head, moved);
        self.memo.publish(&index.derived);
        self.publish_migrations(index);
        self.store_epochs(index);
        if !self.asks.is_empty() {
            index.asked.extend(self.asks.drain(..));
        }
        index
            .asked
            .waiting
            .store(self.alone.len() as u64, Ordering::Relaxed);
    }

    /// **Asks for those of `mints` a pool written at `slot` needs read**: a
    /// mint not held, or held absent at a slot older than the pool's own
    /// account, which was on chain there.
    pub(crate) fn ask_mints(&mut self, store: &Store, mints: [Address; 2], slot: u64) {
        for m in mints {
            let stale = match store.get(&m) {
                Got::NotHeld => true,
                Got::Absent(at) => at < slot,
                Got::Present(..) => false,
            };
            if stale {
                self.ask(m, slot);
            }
        }
    }

    /// **Asks for `key` to be read at the boundary**, by a write at `slot`:
    /// once, at the earlier slot where it is asked twice: a pool missing
    /// it asks again at each write, and a node behind the newest of them
    /// still answers at the first.
    pub(crate) fn ask(&mut self, key: Address, slot: u64) {
        match self.asks.iter_mut().find(|a| a.key == key) {
            Some(a) => a.slot = a.slot.min(slot),
            None => self.asks.push(crate::mints::ReadAsk::new(key, slot)),
        }
    }

    /// **[`Graph::ask`], of what a pool with no state waits for**, said so
    /// ([`ReadAsk::opens`](crate::mints::ReadAsk)).
    pub(crate) fn ask_opens(&mut self, key: Address, slot: u64) {
        self.ask(key, slot);
        if let Some(a) = self.asks.iter_mut().find(|a| a.key == key) {
            a.opens = true;
        }
    }

    /// **Works out again whether every pool the coin at `coin_key` derives
    /// was looked at**, and every pool a curve of it migrates into where
    /// the memo holds them: published, refused for its bytes, no account
    /// of the program that owns the venue's pools, or proven absent at a slot the store follows
    /// the chain from. Anyone can send lamports to an address a coin
    /// derives: an account of another program is there, and no pool.
    fn relook(&mut self, index: &Index, store: &Store, coin_key: &Address) {
        let Some(coin) = self.memo.get(coin_key).cloned() else {
            return;
        };
        let successors = coin.successors.as_deref().unwrap_or_default();
        let complete = coin.cands.iter().chain(successors).all(|cand| {
            let entry = self.pool_ids.get(&cand.pool).map(|id| {
                let published = index
                    .pools
                    .get(id.0)
                    .is_some_and(|c| c.state.with(|s| s.is_some()));
                let e = &self.pools[id.0 as usize];
                // Refused for its bytes: it waits for no account.
                published || (e.known && e.keys.is_empty())
            });
            entry == Some(true)
                || match store.get(&cand.pool) {
                    Got::Absent(slot) => !store.unverified(slot),
                    Got::Present(account, slot, _) => {
                        let venue = self.registry.venues().get(usize::from(cand.place));
                        !store.unverified(slot)
                            && venue.is_some_and(|venue| !venue.info().owns_pools(&account.owner))
                    }
                    Got::NotHeld => false,
                }
        });
        coin.set_looked(if complete {
            Looked::Complete
        } else {
            Looked::Fetching
        });
    }
}

impl Graph {
    /// **The store forgot the pool `id`** (its own account is not held)
    /// while it was published: counted as [`Graph::forget_pool`] counts
    /// it, on the mints of its state.
    pub(crate) fn forget_published(&mut self, index: &Index, id: PoolId) {
        let Some(state) = index.pools.get(id.0).and_then(|c| c.load()) else {
            return;
        };
        self.forget_pool(index, state.key, state.mints);
    }

    /// **The store forgot the pool at `key`**, of `mints`: each mint
    /// counts it, before it is let go, until it is published again or
    /// read off chain. Its mints are neither listed nor looked at in full
    /// meanwhile ([`crate::listed`]): a directory that would list it is
    /// not read yet, and a pool only forgotten is no proof there is none.
    ///
    /// Past [`FORGOT`] such pools, or the share of the state tier they may
    /// take ([`crate::listed::FORGOT_SHARE`]), the least lately forgotten
    /// other than `key` is let go, counted: its mints count it no more, and each is
    /// marked left instead ([`Index::left`]), until a request reads the
    /// directory for it ([`Index::relist`]).
    pub(crate) fn forget_pool(&mut self, index: &Index, key: Address, mints: [MintId; 2]) {
        if self.forgot.contains_key(&key) {
            // Another pair of the account, whose own count stands for it:
            // its mints are read from the directory again.
            if !self.siblings_of(&key).is_empty() {
                for row in mints.iter().filter_map(|m| index.mints.get(m.0)) {
                    if row.left.fetch_add(1, Ordering::AcqRel) == 0 {
                        index.left.coins.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            return;
        }
        for mint in mints {
            if let Some(row) = index.mints.get(mint.0) {
                row.forgotten.fetch_add(1, Ordering::Release);
            }
        }
        let at = index.head.load(Ordering::Relaxed);
        self.forgot.insert(key, (mints, at));
        self.forgot_ages.insert((at, key));
        let bound = index.forgot_bound(self.forgot_bound);
        while self.forgot.len() > bound {
            let oldest = self.forgot_ages.iter().find(|(_, k)| *k != key).copied();
            let Some((at, old)) = oldest else {
                break;
            };
            self.forgot_ages.remove(&(at, old));
            if let Some((mints, _)) = self.forgot.remove(&old) {
                for mint in mints {
                    if let Some(row) = index.mints.get(mint.0) {
                        // Left before it is no longer forgotten: a
                        // reader never sees the mint listed between.
                        if row.left.fetch_add(1, Ordering::AcqRel) == 0 {
                            index.left.coins.fetch_add(1, Ordering::Relaxed);
                        }
                        row.forgotten.fetch_sub(1, Ordering::Release);
                    }
                }
            }
            index.left.evicted.fetch_add(1, Ordering::Relaxed);
        }
        index
            .left
            .held
            .store(self.forgot.len() as u64, Ordering::Relaxed);
    }
}

impl Index {
    /// Whether a pool of `mint` the store forgot is not published again,
    /// or one was let go past the bound and no request read the directory
    /// for the mint since.
    pub(crate) fn forgets(&self, mint: MintId) -> bool {
        self.mints.get(mint.0).is_some_and(|row| {
            row.left.load(Ordering::Acquire) > 0 || row.forgotten.load(Ordering::Acquire) > 0
        })
    }
}

/// **The most accounts the index wants in no unit at once**, each until a
/// write of it comes: an account a request asks to be read, so that a read
/// of its absence is held. Past it the one least lately asked is let go,
/// and the store lets its row go where it still awaits bytes: a read that
/// never came holds no place for good, and a new account is always wanted.
pub const ALONE: usize = 4_096;

/// **The accounts the index wants in no unit** ([`Index::waiting`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Waiting {
    /// How many it wants now.
    pub held: u64,
    /// The most it wants at once: [`ALONE`].
    pub bound: u64,
    /// How many it let go to want newer ones, since it started.
    pub forgotten: u64,
}

impl Graph {
    /// **Whether to want `key` in no unit**: not held, and not wanted so
    /// already (one wanted so is asked again: its age is renewed). Past
    /// [`ALONE`], the account least lately asked, never `key`, is let go,
    /// counted, and its row handed to the store to let go.
    pub(crate) fn alone(&mut self, index: &Index, store: &Store, key: Address) -> bool {
        if !matches!(store.get(&key), Got::NotHeld) {
            return false;
        }
        let head = store.head();
        if let Some(age) = self.alone.insert(key, head) {
            self.alone_ages.remove(&(age, key));
            self.alone_ages.insert((head, key));
            return false;
        }
        if self.alone.len() > ALONE {
            let oldest = self.alone_ages.iter().find(|(_, k)| *k != key).copied();
            if let Some((age, old)) = oldest {
                self.alone_ages.remove(&(age, old));
                self.alone.remove(&old);
                self.unwants.push(old);
                index.asked.forgotten.fetch_add(1, Ordering::Relaxed);
            }
        }
        self.alone_ages.insert((head, key));
        true
    }
}

impl Index {
    /// **The accounts the index wants in no unit**: how many now, as of the
    /// last boundary, the bound and how many it let go.
    pub fn waiting(&self) -> Waiting {
        Waiting {
            held: self.asked.waiting.load(Ordering::Relaxed),
            bound: ALONE as u64,
            forgotten: self.asked.forgotten.load(Ordering::Relaxed),
        }
    }
}
