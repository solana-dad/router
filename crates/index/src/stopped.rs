//! **The last state a curve priced on** (`index.stopped`): when a pool its
//! coin derives stops trading (a curve complete), the state it was
//! published with before, where that traded, is kept, by its pair, while
//! the pair migrates
//! ([`crate::migrate`]): what a trade of the pair is measured against
//! ([`Market::stopped`](dad_search::market::Market::stopped), the guard's
//! `Against::Stopped`). It is a state, not a price: its module's
//! `at_spot` answers on it for any amount, which it refuses on a pool
//! that does not trade.
//!
//! The stop is seen before the pool's new state is published: the kept
//! state and the pair's word are published first, so a reader that finds
//! the pool stopped finds its pair migrating. In the same boundary every
//! venue's derivation of the coin is asked for its other pools, and for
//! the pools a curve of the coin migrates into (the second tier,
//! [`Venue::successors`], and the one the curve itself names,
//! [`Pool::successor`]; kept in the memo beside the coin where it holds
//! it): those not held are wanted and asked to be read
//! ([`crate::Index::fetch`]), so that the pool the coin moves to is
//! followed before the migration lands; also where the pool's last state
//! did not trade (it missed an account), which keeps nothing.
//!
//! Only a pool a coin derives is kept, and makes its pair migrate: a pool
//! found by its account that stops (a pool its owner disabled) is one
//! pool of a pair among others, and so is a pool a curve of the coin
//! migrated into, found as the second tier. A pool no coin derives that
//! stops (a curve found by its account, which names its coin) still has
//! the second tier of each coin of its pair with no other pool that
//! trades asked for, and such a coin, looked at in full, looked at again:
//! a curve a coin cannot derive moves to a pool all the same.
//!
//! [`Venue::successors`]: dad_venue::Venue::successors
//! [`Pool::successor`]: dad_venue::Pool::successor
//!
//! A memo: at its bound the oldest stop goes first, and what migrates
//! keeps migrating ([`crate::migrate`] reads the accounts too). Not kept:
//! a curve the index never opened (nothing named its coin) keeps no state
//! before the write that stops it.

use std::collections::BTreeMap;
use std::sync::Arc;

use dad_budget::{Bound, Ledger, PartId, PartSpec, Tier};
use dad_search::market::{Looked, MintId, PoolId, Status};
use dad_store::{Class, Got, Store, UnitId};

use crate::api::{state_bytes, Index};
use crate::apply::{Graph, Want};
use crate::derive::alive;
use crate::memo::Cand;
use crate::migrate::Migration;
use crate::pairs::key;
use crate::state::PoolState;

/// The part the kept states are: a memo of a quarter of a percent of the
/// budget.
pub const STOPPED: PartSpec = PartSpec {
    name: "index.stopped",
    tier: Tier::Memo,
    bound: Bound::Share { bps: 25, max: None },
};

/// **What a kept state is counted at, beside the state**: its entry and
/// its place in the map of pairs.
pub const KEPT_BYTES: u64 = (size_of::<Kept>() + size_of::<(MintId, MintId)>()) as u64;

/// The kept states as a reader finds them: by pair, in the order of the
/// pairs' numbers.
pub(crate) type Pairs = Vec<((MintId, MintId), Arc<PoolState>)>;

/// **A kept state**: the pool, the state it last priced on, and the head
/// it stopped at.
pub(crate) struct Kept {
    pub(crate) state: Arc<PoolState>,
    pub(crate) since: u64,
    bytes: u64,
}

/// **The kept states, as the writer keeps them**, and the stops seen
/// while a boundary republishes.
pub(crate) struct Stops {
    kept: BTreeMap<(MintId, MintId), Kept>,
    /// The pools a stop asked for and wants, handed to the store at the
    /// end of the boundary.
    pub(crate) wants: Vec<Want>,
    bytes: u64,
    part: Option<(Arc<Ledger>, PartId)>,
    changed: bool,
}

impl Stops {
    pub(crate) fn new(part: Option<(Arc<Ledger>, PartId)>) -> Stops {
        Stops {
            kept: BTreeMap::new(),
            wants: Vec::new(),
            bytes: 0,
            part,
            changed: false,
        }
    }

    /// **Keeps `state` for `pair`**, stopped at `since`: past the bound,
    /// the oldest stops go first, never this one.
    fn keep(&mut self, pair: (MintId, MintId), state: Arc<PoolState>, since: u64) {
        self.forget(pair, false);
        let bytes = KEPT_BYTES + state_bytes(&state);
        self.bytes += bytes;
        if let Some((ledger, part)) = &self.part {
            ledger.charge(*part, 1, bytes);
        }
        self.kept.insert(
            pair,
            Kept {
                state,
                since,
                bytes,
            },
        );
        self.changed = true;
        let Some((ledger, part)) = &self.part else {
            return;
        };
        let bound = ledger.bound(*part);
        while self.bytes > bound {
            let oldest = self
                .kept
                .iter()
                .filter(|(p, _)| **p != pair)
                .min_by_key(|(p, kept)| (kept.since, **p))
                .map(|(p, _)| *p);
            match oldest {
                Some(oldest) => self.forget(oldest, true),
                None => break,
            }
        }
    }

    /// Lets the state kept for `pair` go: counted as evicted where
    /// `evicted`.
    pub(crate) fn forget(&mut self, pair: (MintId, MintId), evicted: bool) {
        let Some(kept) = self.kept.remove(&pair) else {
            return;
        };
        self.bytes -= kept.bytes;
        if let Some((ledger, part)) = &self.part {
            if evicted {
                ledger.evicted(*part, 1, kept.bytes);
            } else {
                ledger.credit(*part, 1, kept.bytes);
            }
        }
        self.changed = true;
    }

    /// Publishes the kept states, where they changed.
    pub(crate) fn publish(&mut self, index: &Index) {
        if std::mem::take(&mut self.changed) {
            let pairs: Pairs = self
                .kept
                .iter()
                .map(|(pair, kept)| (*pair, kept.state.clone()))
                .collect();
            index.stopped.replace(Some(Arc::new(pairs)));
        }
    }
}

impl Index {
    /// The state kept for the pair of `a` and `b`, as last published.
    pub(crate) fn stopped_state(&self, a: MintId, b: MintId) -> Option<Arc<PoolState>> {
        let pair = key(a, b);
        self.stopped.with(|pairs| {
            let pairs = pairs?;
            let at = pairs.binary_search_by(|(p, _)| p.cmp(&pair)).ok()?;
            Some(pairs[at].1.clone())
        })
    }
}

impl Graph {
    /// **The pool `id` stops**: `now` is its new state, which says it
    /// does not trade, and `prior` what it was published as, where it was.
    /// Called before `now` is published, so that no reader sees the pool
    /// stopped and its pair not migrating.
    ///
    /// Where a coin of its pair derives it, the coin's other pools and the
    /// pools a curve of it migrates into (`Venue::successors`, and
    /// `Venue::successors_in` the stopped pool's other mint; the one its own
    /// accounts name, `Pool::successor`) are asked for, those not held
    /// wanted; and unless the pair has a market ([`crate::migrate`]), or the
    /// stop is older than `stopped_slots`, the pair migrates, `prior` kept where it traded, both published at once. A
    /// pool that stops at a write the index follows stops at the head; a
    /// pool whose first state is stopped (a curve opened complete), at
    /// the slot of the copy the store holds of its account: a feed's
    /// write, a snapshot's or a read's. See the [module](self).
    pub(crate) fn stop(
        &mut self,
        index: &Index,
        store: &Store,
        id: PoolId,
        prior: Option<&Arc<PoolState>>,
        now: &PoolState,
    ) {
        let pool = now.key;
        let Some((coin, other)) = self.coin_of(id, now) else {
            self.stop_underived(index, store, id, now);
            return;
        };
        let head = store.head();
        let since = match (prior, store.get(&pool)) {
            (None, Got::Present(_, slot, _)) => slot,
            _ => head,
        };
        let coin_key = self.mints[coin.0 as usize].key;
        let quote_key = self.mints[other.0 as usize].key;
        // Its successors are asked for at the slot of the write that
        // stopped it.
        let at = match store.get(&pool) {
            Got::Present(_, slot, _) => slot,
            _ => head,
        };
        let mut successors = Vec::new();
        let mut second = Vec::new();
        for (place, venue) in self.registry.venues().iter().enumerate() {
            for c in venue.derive(&coin_key) {
                if c.pool != pool && !successors.contains(&c.pool) {
                    successors.push(c.pool);
                }
            }
            // The second tier, and the pools of the curve's own quote that
            // the coin alone does not derive (a curve quoted in a token).
            let quoted = venue.successors_in(&coin_key, &quote_key);
            for c in venue.successors(&coin_key).into_iter().chain(quoted) {
                second.push(Cand {
                    pool: c.pool,
                    place: place as u16,
                    known: false,
                });
                if c.pool != pool && !successors.contains(&c.pool) {
                    successors.push(c.pool);
                }
            }
        }
        // And the pool its own accounts name.
        let venues = self.registry.venues();
        let named = now.pool.successor().and_then(|(program, pool)| {
            let place = venues.iter().position(|v| v.info().program == program)?;
            Some(Cand {
                pool,
                place: place as u16,
                known: false,
            })
        });
        if let Some(named) = named.filter(|n| !successors.contains(&n.pool)) {
            second.push(named);
            successors.push(named.pool);
        }
        self.memo.put_successors(coin_key, second.into());
        for s in &successors {
            if matches!(store.get(s), Got::NotHeld) {
                if self.alone(index, store, *s) {
                    self.stops.wants.push((*s, UnitId::NONE, Class::Own));
                }
                self.ask(*s, at);
            }
        }
        let migration = Migration {
            other,
            stopped: id,
            since,
            before: self.pair_pools(coin, other, id),
            successors,
        };
        let market = self.has_market(index, coin, &migration, Some(now), &store.clock());
        if market || head >= since.saturating_add(index.stopped_slots) {
            return;
        }
        if let Some(prior) = prior.filter(|p| p.status == Status::Trades) {
            self.stops.keep(key(coin, other), prior.clone(), head);
        }
        self.start(index, coin, migration);
        self.publish_migrations(index);
    }

    /// **A pool no coin derives stops** (a curve that names its coin, as a
    /// pool does): each coin of its pair the memo holds, not a hub, with
    /// no other pool that trades, is no longer looked at in full, and the
    /// pools a curve of it migrates into are put in the memo beside it,
    /// those not held wanted and asked to be read, and the coin worked out
    /// again at the boundary. Its word is set before the stop is
    /// published: no reader finds the pool stopped and the coin looked at
    /// in full, which would say "no route" from memory with nothing read.
    /// A coin with a pool that trades pays nothing, nor one no request
    /// looked at: its next look derives the second tier itself.
    fn stop_underived(&mut self, index: &Index, store: &Store, id: PoolId, now: &PoolState) {
        let at = match store.get(&now.key) {
            Got::Present(_, slot, _) => slot,
            _ => store.head(),
        };
        for mint in now.mints {
            let row = &self.mints[mint.0 as usize];
            if row.hub {
                continue;
            }
            let coin_key = row.key;
            let Some(coin) = self.memo.get(&coin_key).cloned() else {
                continue;
            };
            let trades = index.is_busy(mint)
                || row.members.iter().any(|p| {
                    *p != id
                        && index
                            .pools
                            .get(p.0)
                            .and_then(|c| c.load())
                            .is_some_and(|s| alive(&s.status))
                });
            if trades {
                continue;
            }
            if coin.looked() == Looked::Complete {
                coin.set_looked(Looked::Fetching);
            }
            let successors = match &coin.successors {
                Some(held) => held.clone(),
                None => {
                    let mut second = Vec::new();
                    for (place, venue) in self.registry.venues().iter().enumerate() {
                        for c in venue.successors(&coin_key) {
                            second.push(Cand {
                                pool: c.pool,
                                place: place as u16,
                                known: false,
                            });
                        }
                    }
                    let second: Box<[Cand]> = second.into();
                    self.memo.put_successors(coin_key, second.clone());
                    second
                }
            };
            for s in successors.iter().filter(|s| s.pool != now.key) {
                if matches!(store.get(&s.pool), Got::NotHeld) {
                    if self.alone(index, store, s.pool) {
                        self.stops.wants.push((s.pool, UnitId::NONE, Class::Own));
                    }
                    self.ask(s.pool, at);
                }
            }
            self.looks.insert(coin_key);
        }
    }

    /// **The coin the pool `id` is derived from**, of its pair as `state`
    /// has it, and the pair's other mint: the coin it was opened from,
    /// else a mint of its pair, not a hub, whose venues' derivations give
    /// the pool.
    fn coin_of(&self, id: PoolId, state: &PoolState) -> Option<(MintId, MintId)> {
        let [a, b] = state.mints;
        let entry = self.pools.get(id.0 as usize)?;
        let keys = [self.mints[a.0 as usize].key, self.mints[b.0 as usize].key];
        if let Some(coin) = entry.coin {
            return match keys {
                [k, _] if k == coin => Some((a, b)),
                [_, k] if k == coin => Some((b, a)),
                _ => None,
            };
        }
        for (mint, other, k) in [(a, b, keys[0]), (b, a, keys[1])] {
            if self.mints[mint.0 as usize].hub {
                continue;
            }
            let derived = self
                .registry
                .venues()
                .iter()
                .any(|v| v.derive(&k).iter().any(|c| c.pool == state.key));
            if derived {
                return Some((mint, other));
            }
        }
        None
    }

    /// The pools of the pair of `coin` and `other` listed now, but `but`.
    pub(crate) fn pair_pools(&self, coin: MintId, other: MintId, but: PoolId) -> Vec<PoolId> {
        self.mints[coin.0 as usize]
            .members
            .iter()
            .copied()
            .filter(|p| *p != but && self.across(*p, coin) == other)
            .collect()
    }
}
