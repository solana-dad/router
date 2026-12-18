//! **The index as a model**: at each boundary every pool it knows is
//! opened again on what the store holds, and the lists are drawn again
//! from every state. Slow, and plainly a function of the store, of the
//! pools' last states and of nothing else: what the [`Index`](crate::Index)
//! is held equal to, write by write, at random points of a replay
//! (`tests/rebuild.rs`). It wants nothing of the store, notes nothing and
//! counts nothing.
//!
//! - A pool is an account a venue calls a pool, and stays that venue's
//!   whatever its bytes become; it is opened by its address, its module
//!   asked again first ([`Pool::reopen`]).
//! - Its state holds its own account and what its quotes read both ways
//!   at the widest walk, as the store held them, bytes and slot; an
//!   account read live (a mint of its pair, a config, a sysvar) is read
//!   from the store when the census is taken, and so is any other a quote
//!   reads. Its depth on each side is what the vault its account names
//!   for the mint holds when it is opened.
//! - What it says of the pool: stopped where its account says it does not
//!   trade; else missing the first account of its list not held (one held
//!   not on chain is the module's to read, and lacks nothing); else behind
//!   the gate where an account of its list, or one its status rests on
//!   beside it (what its open read but its mints), is unverified in the
//!   store (`Store::unverified`: written below a hole's end while its
//!   repair runs, or at a slot the chain left and not read again since);
//!   else trading. Its slot is the oldest of the accounts it holds by
//!   value.
//! - Refused when opened again: its own account not on chain lets it go;
//!   with a last state, the last state with the refusal (missing what was
//!   not held, absent what the module found not on chain, and that behind
//!   the gate where an account of its list, one its last open read, or
//!   the account refused for is unverified); with none, a
//!   pool whose account names its mints stands in for an account its
//!   module refused it for, missing it (or absent it, refused `absent`,
//!   behind the gate likewise); any other is not held.
//! - A mint's pools are every pool held of it but those refused, in the
//!   fixed order.
//!
//! What it shares with the index: the list of accounts a state holds,
//! which of them are read live, the account a refusal names, the
//! stand-in and what a refusal makes of a state. A fault in those is the
//! same on both sides, and the comparison does not see it: their own
//! tests hold them.
//!
//! What it does not hold: a pool the index opened with the coin a
//! request derived it from. The model opens a pool by its address alone,
//! so a curve is never opened here, and the replay asks for no
//! derivation; what the index does of such a pool (its coin, a pool a
//! request opened, the memo, a curve that stops, a pair that migrates) is
//! held by `tests/derive.rs` and `tests/migrate.rs`.

use std::collections::BTreeMap;
use std::sync::Arc;

use dad_search::market::{order, text_order, Status};
use dad_store::{Got, Store};
use dad_venue::{Accounts, Address, Candidate, Held, Pool, Refusal, Registry, Role, Venue};

use crate::bound::{self, live_class, wanting, Opening, Unopened};
use crate::census::{self, fingerprint, Census, MintCensus, PoolCensus};
use crate::narrow::{is_far, Lacks};
use crate::publish::{status_of, STOPPED};
use crate::state::Read;

/// What a refusal of the pool's own account lets go.
enum Opened {
    State(Arc<State>),
    Gone,
    NotHeld,
}

/// **One pool at one moment**, as the model holds it.
#[derive(Clone)]
struct State {
    pool: Arc<dyn Pool>,
    venue: u16,
    mints: [Address; 2],
    /// Its accounts in the order of its list, each as the store held it
    /// with its slot, and whether it is read live.
    accounts: Vec<(Address, Held, Read, bool)>,
    /// What its status rests on beside its list.
    rests: Vec<Address>,
    status: Status,
    state_slot: u64,
    depth: [u64; 2],
}

/// A model's state as its module reads it: what it holds by value as it
/// held it, every other account as the store holds it now.
struct Reading<'a> {
    state: &'a State,
    store: &'a Store,
}

impl Accounts for Reading<'_> {
    fn get(&self, key: &Address) -> Held {
        match self.state.accounts.iter().find(|(k, ..)| k == key) {
            Some((_, held, _, false)) => held.clone(),
            _ => Accounts::get(self.store, key),
        }
    }
}

/// **Whether an account of `accounts`, or one of `rests`, is unverified
/// in `store`** (one read live, or beside the list, as the store holds it
/// now).
fn unverified(accounts: &[(Address, Held, Read, bool)], rests: &[Address], store: &Store) -> bool {
    let now = |k: &Address| match store.get(k) {
        Got::Present(_, slot, _) | Got::Absent(slot) => Some(slot),
        Got::NotHeld => None,
    };
    let listed = accounts.iter().any(|(k, _, read, live)| {
        let slot = if *live { now(k) } else { read.slot() };
        slot.is_some_and(|s| store.unverified(s))
    });
    listed
        || rests
            .iter()
            .any(|k| now(k).is_some_and(|s| store.unverified(s)))
}

/// **What a pool's status rests on beside its list** (what its open read,
/// the account its module refused it for), as the index keeps it
/// ([`bound::rests`]).
fn rests_of(
    store: &Store,
    pool: &dyn Pool,
    accounts: &[(Address, Held, Read, bool)],
    opened: &[Address],
    refused: Option<Address>,
) -> Vec<Address> {
    let pair = pool.pair();
    let keys: Vec<Address> = accounts.iter().map(|(k, ..)| *k).collect();
    bound::rests(
        store,
        &pool.key(),
        &[pair.base.mint, pair.quote.mint],
        &keys,
        opened,
        refused,
    )
    .iter()
    .map(|(k, _)| *k)
    .collect()
}

/// **`status`, behind the gate where it is absent an account and an
/// account its status rests on is unverified in `store`**: as the index
/// says a state it keeps or stands in.
fn gated(status: Status, state: &State, store: &Store) -> Status {
    match status {
        Status::Absent(_) if unverified(&state.accounts, &state.rests, store) => Status::Gated,
        status => status,
    }
}

/// **The model.** See the [module](self).
pub struct Model {
    registry: Arc<Registry>,
    /// The pools' accounts, each with its venue's place.
    known: BTreeMap<Address, usize>,
    states: BTreeMap<Address, Arc<State>>,
}

impl Model {
    /// A model of the venues of `registry`, holding nothing.
    pub fn new(registry: Arc<Registry>) -> Model {
        Model {
            registry,
            known: BTreeMap::new(),
            states: BTreeMap::new(),
        }
    }

    /// **An account was written**: a pool's is known from now on.
    pub fn written(&mut self, key: Address, owner: &Address, data: &[u8]) {
        let pool = self
            .registry
            .venues()
            .iter()
            .position(|v| v.info().role(owner, data) == Some(Role::Pool));
        if let Some(place) = pool {
            self.known.insert(key, place);
        }
    }

    /// **A boundary**: every pool known opened again on what `store`
    /// holds.
    pub fn publish(&mut self, store: &Store) {
        let mut states = BTreeMap::new();
        let known: Vec<(Address, usize)> = self.known.iter().map(|(k, p)| (*k, *p)).collect();
        for (key, place) in known {
            match self.open(store, key, place) {
                Opened::State(state) => {
                    states.insert(key, state);
                }
                Opened::Gone => {
                    self.known.remove(&key);
                }
                Opened::NotHeld => {}
            }
        }
        self.states = states;
    }

    fn open(&self, store: &Store, key: Address, place: usize) -> Opened {
        let Got::Present(own, ..) = store.get(&key) else {
            return Opened::Gone;
        };
        let Some(venue) = self.registry.venues().get(place).copied() else {
            return Opened::NotHeld;
        };
        let last = self.states.get(&key);
        let opening = Opening::new(store, Vec::new());
        let again = match last.and_then(|s| s.pool.reopen(&opening)) {
            Some(again) => again,
            None => venue.open(&Candidate::account(key), &opening),
        };
        let opened = opening.read();
        match again {
            Ok(pool) => Opened::State(Arc::new(
                self.state(store, venue, place, pool, &own.data, &opened),
            )),
            Err(Refusal::Absent(gone)) if gone == key => Opened::Gone,
            Err(refusal) => match (last, venue.names(Role::Pool, &own.data), wanting(&refusal)) {
                (Some(last), ..) => {
                    let mut state = (**last).clone();
                    // The account refused for, at its slot in the store
                    // even where it is of the list (as the index keeps it).
                    let refused = wanting(&refusal);
                    let listed: Vec<_> = (state.accounts.iter())
                        .filter(|(k, ..)| Some(*k) != refused)
                        .cloned()
                        .collect();
                    state.rests = rests_of(store, &*state.pool, &listed, &last.rests, refused);
                    state.status = gated(status_of(refusal), &state, store);
                    Opened::State(Arc::new(state))
                }
                (None, Some(named), Some(_)) => {
                    let waits = wanting(&refusal);
                    let pool = Unopened::of(venue.info(), key, named.mints, refusal.clone());
                    let mut state = self.state(store, venue, place, pool, &own.data, &[]);
                    state.rests = rests_of(store, &*state.pool, &state.accounts, &[], waits);
                    state.status = gated(status_of(refusal), &state, store);
                    Opened::State(Arc::new(state))
                }
                _ => Opened::NotHeld,
            },
        }
    }

    fn state(
        &self,
        store: &Store,
        venue: &dyn Venue,
        place: usize,
        pool: Arc<dyn Pool>,
        own: &[u8],
        opened: &[Address],
    ) -> State {
        let pair = pool.pair();
        let mints = [pair.base.mint, pair.quote.mint];
        let keys = bound::keys(&*pool, store);
        let accounts: Vec<(Address, Held, Read, bool)> = keys
            .iter()
            .enumerate()
            .map(|(at, k)| {
                let got = store.get(k);
                let live = at > 0 && live_class(&self.registry, &mints, k, &got, pool.shared(k));
                let (held, read) = match got {
                    Got::Present(account, slot, _) => (Held::Present(account), Read::Present(slot)),
                    Got::Absent(slot) => (Held::Absent, Read::Absent(slot)),
                    Got::NotHeld => (Held::NotHeld, Read::NotHeld),
                };
                (*k, held, read, live)
            })
            .collect();
        // A far array not held narrows the pool; anything else lacking
        // makes it missing the first.
        let near = bound::near(&*pool, store);
        let mut lacks = Lacks::default();
        for (k, _, read, _) in &accounts[1..] {
            lacks.see(k, is_far(k, &pool.key(), &mints, &near), *read);
        }
        let stopped = (venue.trading(Role::Pool, own) == Some(false)).then_some(STOPPED);
        let mut status = lacks.status(stopped);
        let rests = rests_of(store, &*pool, &accounts, opened, None);
        let stale = accounts
            .iter()
            .any(|(_, _, read, _)| read.slot().is_some_and(|s| store.unverified(s)))
            || unverified(&[], &rests, store);
        if matches!(
            status,
            Status::Trades | Status::Narrowed | Status::Absent(_)
        ) && stale
        {
            status = Status::Gated;
        }
        let state_slot = accounts
            .iter()
            .filter(|(.., live)| !live)
            .filter_map(|(_, _, read, _)| read.slot())
            .min()
            .unwrap_or(0);
        let mut depth = [0u64; 2];
        if let Some(named) = venue.names(Role::Pool, own) {
            for (side, vault) in named.vaults.iter().enumerate() {
                if let Some(vault) = vault {
                    depth[side] = dad_token::account::balance(store, vault).unwrap_or(0);
                }
            }
        }
        State {
            pool,
            venue: place as u16,
            mints,
            accounts,
            rests,
            status,
            state_slot,
            depth,
        }
    }

    /// **What the model holds** ([`Census`]), what it reads live read from
    /// `store` now.
    pub fn census(&self, store: &Store) -> Census {
        let mut pools = Vec::new();
        let mut lists: BTreeMap<Address, Vec<(u32, String, Address)>> = BTreeMap::new();
        let clock = store.clock().unwrap_or(census::CLOCK);
        for (key, state) in &self.states {
            let mut reads: Vec<(Address, Read, u64)> = state
                .accounts
                .iter()
                .map(|(k, held, read, live)| match (live, store.get(k)) {
                    (false, _) => (*k, *read, fingerprint(held)),
                    (true, Got::Present(account, slot, _)) => (
                        *k,
                        Read::Present(slot),
                        fingerprint(&Held::Present(account)),
                    ),
                    (true, Got::Absent(slot)) => (*k, Read::Absent(slot), 0),
                    (true, Got::NotHeld) => (*k, Read::NotHeld, 0),
                })
                .collect();
            reads.sort_unstable_by_key(|r| r.0);
            pools.push(PoolCensus {
                key: *key,
                venue: state.venue,
                status: state.status.clone(),
                state_slot: state.state_slot,
                mints: state.mints,
                depth: state.depth,
                quotes: census::quotes(&*state.pool, &Reading { state, store }, &clock),
                reads,
            });
            if !matches!(state.status, Status::Refused(_)) {
                let text = key.to_string();
                for mint in state.mints {
                    lists
                        .entry(mint)
                        .or_default()
                        .push((order(&text), text.clone(), *key));
                }
            }
        }
        let mints = lists
            .into_iter()
            .map(|(key, mut pools)| {
                pools.sort_by(|a, b| text_order((a.0, &a.1), (b.0, &b.1)));
                MintCensus {
                    key,
                    pools: pools.into_iter().map(|(.., pool)| pool).collect(),
                }
            })
            .collect();
        Census { pools, mints }
    }
}
