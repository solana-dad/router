//! **A pair that migrates**: from the moment a pool its coin derives stops
//! trading (a curve complete) until the pair has a market again. Between
//! the two a route through the coin is served only against a price
//! outside itself, and flagged ([`Market::migrating`]).
//!
//! A coin migrates from the stop ([`crate::stopped`]) until one of four:
//!
//! - **a pool the coin derives**, other than the one that stopped, **gives
//!   a spot price**: its successor trades. A successor is also a pool a
//!   curve of the coin migrates into, in the stopped pool's own quote
//!   where the coin alone does not derive it (`Venue::successors_in`: an
//!   AMM's pool of a curve quoted in a token), and the pool the stopped
//!   pool's own accounts name (`Pool::successor`: one under the config its
//!   platform chose);
//! - **a pool of the pair first seen after the stop gives a spot price**:
//!   the pair moved to a pool no derivation names;
//! - **the stopped pool says it moved** (`Pool::moved`), **and a pool of the
//!   pair that holds at least half of what it raised gives a spot price**,
//!   whenever it was first seen: a curve first read after its migration, its
//!   successor already listed;
//! - **`stopped_slots` slots pass** ([`crate::IndexSettings`]).
//!
//! The first three are looked at in each boundary that moves the head, and
//! in each that publishes a pool of the coin: a successor that comes to
//! price with nothing of it published (a clock held again, an account let
//! through the gate) ends the migration at the next slot.
//!
//! Any other pool that was a pool of the pair before the stop never ends it,
//! whatever it pays: it is the market a trade is to be measured against
//! another price for.
//!
//! **While the stopped pool says it has not moved, no pool ends it**, one at
//! its successor's address included: what it raised is still in it, and
//! anybody can open a pool of the pair, before the stop or after it, at an
//! address a config gives too.
//!
//! A pool gives a spot price where its state trades and its module answers
//! `at_spot` for an atom both ways.
//!
//! **It is also read from the accounts**: a pool a coin derives whose
//! first state is stopped (a curve the index opens complete) makes the
//! pair migrate as one that stops at a write does, from the slot of the
//! copy the store holds of its account (a feed's or a snapshot's write
//! slot; a read's slot for a read), unless that is `stopped_slots` or more
//! behind the head or the pair has a market as said above. So a pair loses
//! nothing of the word where the state the curve last priced on is lost:
//! forgotten at the memo's bound, or never held by an index started after
//! the stop. A curve read complete long after it completed, whose
//! successor is not on chain or does not price, migrates for
//! `stopped_slots` from that read: its routes through other pools are
//! declined as unmeasured unless the pair has another route to measure
//! them against. One that moved, and whose market is there, does not migrate.
//!
//! A pool and its pair's word are published together: the stop is seen
//! before the pool's new state is published ([`Graph::stop`]), so no reader
//! finds the pool stopped and its pair not migrating.
//!
//! [`Market::migrating`]: dad_search::market::Market::migrating

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use dad_search::market::{MintId, PoolId, Status};
use dad_store::Store;
use dad_venue::{Address, Clock, Mode, Moved, Query, Walk};

use crate::api::Index;
use crate::apply::Graph;
use crate::pairs::key;
use crate::state::{PoolState, Quiet};

/// **A coin that migrates**: the pair's other mint, the pool that stopped,
/// the head it stopped at, the pools of the pair before it, and the pools
/// the coin derives but that one.
pub(crate) struct Migration {
    pub(crate) other: MintId,
    pub(crate) stopped: PoolId,
    pub(crate) since: u64,
    pub(crate) before: Vec<PoolId>,
    pub(crate) successors: Vec<Address>,
}

/// **The coins that migrate, as the writer keeps them.**
#[derive(Default)]
pub(crate) struct Migrations {
    pub(crate) by_coin: BTreeMap<MintId, Migration>,
    /// The mints of the pools published in this boundary, while a coin
    /// migrates: whose migration may end.
    pub(crate) touched: BTreeSet<MintId>,
    changed: bool,
}

impl Migrations {
    /// **The number `id` is given up** by a pool that left: no migration
    /// takes the next pool given it for the pool that stopped, or for one
    /// of the pair's pools before the stop.
    pub(crate) fn forget(&mut self, id: PoolId) {
        for m in self.by_coin.values_mut() {
            if m.stopped == id {
                m.stopped = PoolId(u32::MAX);
            }
            m.before.retain(|b| *b != id);
        }
    }
}

/// **Whether `state` gives a spot price**: it trades, and its module
/// answers what an atom is worth both ways.
pub(crate) fn prices(state: &PoolState, clock: &Clock) -> bool {
    if state.status != Status::Trades {
        return false;
    }
    let pair = state.pool.pair();
    [pair.base.mint, pair.quote.mint].iter().all(|input| {
        state
            .pool
            .at_spot(&Query {
                accounts: &Quiet(state),
                clock,
                input: *input,
                amount: 1,
                mode: Mode::ExactIn,
                walk: Walk::WIDEST,
            })
            .is_ok()
    })
}

/// **Whether `state` holds at least half of `raised`** of the mint `quote`:
/// what tells the pool a curve moved to from one somebody else opened of the
/// pair, which costs them as much to pass for it. Half, for what is sold into
/// it before it is looked at, and the migration's fees. What it holds is what
/// its module says (`Pool::reserves`), else what its vaults do.
fn holds(state: &PoolState, quote: MintId, raised: u64, clock: &Clock) -> bool {
    let Some(side) = state.mints.iter().position(|m| *m == quote) else {
        return false;
    };
    let held = state
        .pool
        .reserves(&Quiet(state), clock)
        .unwrap_or(state.depth);
    raised > 0 && held[side] >= raised.div_ceil(2)
}

impl Graph {
    /// **`coin` migrates** as `m` says, its epoch moved: an earlier word
    /// of it is replaced.
    pub(crate) fn start(&mut self, index: &Index, coin: MintId, m: Migration) {
        self.migrations.by_coin.insert(coin, m);
        self.migrations.touched.insert(coin);
        self.migrations.changed = true;
        self.bump_now(index, coin);
    }

    /// **Ends the migrations that end** (see the [module](self)): each
    /// whose `stopped_slots` passed where the head moved, and each that has
    /// a market again, looked at where the head moved or a pool of its
    /// coin was published in this boundary; the state kept for its pair
    /// goes with it, and its epoch moves.
    ///
    /// A successor comes to price without being published again: a clock
    /// held again, its vaults read, its accounts let through the gate once
    /// a repair read them with the bytes the store held. Looked at only
    /// when a pool of its coin was published, a pair that migrates from a
    /// start (a curve opened complete before any of that) stays migrating
    /// until its successor's own account is written, or `stopped_slots`:
    /// every quote through the coin declined `impact_unknown` meanwhile.
    pub(crate) fn end_migrations(&mut self, index: &Index, store: &Store, head: u64, moved: bool) {
        let touched = std::mem::take(&mut self.migrations.touched);
        if self.migrations.by_coin.is_empty() {
            return;
        }
        let clock = store.clock();
        let mut ended = Vec::new();
        for (coin, m) in &self.migrations.by_coin {
            let expired = moved && head >= m.since.saturating_add(index.stopped_slots);
            let looked = moved || touched.contains(coin);
            let stopped = index.pools.get(m.stopped.0).and_then(|c| c.load());
            if expired || (looked && self.has_market(index, *coin, m, stopped.as_deref(), &clock)) {
                ended.push(*coin);
            }
        }
        for coin in ended {
            if let Some(m) = self.migrations.by_coin.remove(&coin) {
                self.stops.forget(key(coin, m.other), false);
                self.migrations.changed = true;
                self.bump_now(index, coin);
            }
        }
    }

    /// Whether the pair of `coin` that `m` migrates has a market again, by
    /// what `stopped`, the state of the pool that stopped, says of its move.
    pub(crate) fn has_market(
        &self,
        index: &Index,
        coin: MintId,
        m: &Migration,
        stopped: Option<&PoolState>,
        clock: &Option<Clock>,
    ) -> bool {
        let Some(clock) = clock else {
            return false;
        };
        let raised = match stopped.map(|s| s.pool.moved()).unwrap_or_default() {
            // No pool is the one it moves to yet, its address taken or not.
            Moved::Waits => return false,
            Moved::Landed { raised } => Some(raised),
            Moved::Unsaid => None,
        };
        let state = |id: PoolId| index.pools.get(id.0).and_then(|c| c.load());
        let successor = m
            .successors
            .iter()
            .filter_map(|s| self.pool_ids.get(s))
            .filter(|id| **id != m.stopped)
            .filter_map(|id| state(*id))
            .any(|s| prices(&s, clock));
        successor
            || self
                .pair_pools(coin, m.other, m.stopped)
                .into_iter()
                .filter_map(|id| Some((id, state(id)?)))
                .filter(|(id, s)| {
                    !m.before.contains(id)
                        || raised.is_some_and(|raised| holds(s, m.other, raised, clock))
                })
                .any(|(_, s)| prices(&s, clock))
    }

    /// **Publishes the coins that migrate and the states kept for their
    /// pairs**, where they changed: before the epochs that moved with
    /// them.
    pub(crate) fn publish_migrations(&mut self, index: &Index) {
        if std::mem::take(&mut self.migrations.changed) {
            let coins: Vec<MintId> = self.migrations.by_coin.keys().copied().collect();
            index.migrating.replace(Some(Arc::new(coins)));
        }
        self.stops.publish(index);
    }

    /// Moves the epoch of `mint` once its words are published: at the end
    /// of this boundary ([`Graph::settle_derived`]).
    pub(crate) fn bump_now(&mut self, _index: &Index, mint: MintId) {
        self.moved_now.insert(mint);
    }

    /// Stores the epochs of the mints whose migration started or ended in
    /// this boundary, after what was published of them.
    pub(crate) fn store_epochs(&mut self, index: &Index) {
        for mint in std::mem::take(&mut self.moved_now) {
            let entry = &mut self.mints[mint.0 as usize];
            entry.epoch = entry.epoch.wrapping_add(1);
            if let Some(row) = index.mints.get(mint.0) {
                row.epoch.store(entry.epoch, Ordering::Release);
            }
        }
    }
}

impl Index {
    /// Whether `mint` migrates, as last published.
    pub(crate) fn migrates(&self, mint: MintId) -> bool {
        self.migrating
            .with(|coins| coins.is_some_and(|coins| coins.binary_search(&mint).is_ok()))
    }
}
