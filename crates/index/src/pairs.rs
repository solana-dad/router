//! **The pools of two busy mints.** A busy mint publishes no list
//! ([`crate::graph`]): its pool with a coin is in the coin's list, and
//! its pools with another busy mint are here, one list a pair in the fixed
//! order, all of them in one map a reader loads with no lock.
//!
//! The writer keeps the lists by pool as they come and go; where a mint
//! turns busy or stops being so, its pairs are read again from its list.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use dad_search::market::{Edge, MintId, PoolId, VenueIx};

use crate::api::Index;
use crate::apply::Graph;
use crate::order::{self, Change};

/// The published pairs: each pair of busy mints, the smaller number
/// first, and its pools' edges in the fixed order, each edge's `other`
/// the second mint.
pub(crate) type Published = BTreeMap<(MintId, MintId), Arc<[Edge]>>;

/// A pair's key, whichever way it is named.
pub(crate) fn key(a: MintId, b: MintId) -> (MintId, MintId) {
    (a.min(b), a.max(b))
}

/// **The writer's side of the pairs.**
#[derive(Default)]
pub(crate) struct Pairs {
    lists: BTreeMap<(MintId, MintId), Vec<PoolId>>,
    published: Published,
    changed: BTreeSet<(MintId, MintId)>,
}

impl Graph {
    /// The other mint of the listed pool `pool`, across `mint`.
    pub(crate) fn across(&self, pool: PoolId, mint: MintId) -> MintId {
        match self.pools[pool.0 as usize].listed {
            Some([a, b]) if a == mint => b,
            Some([a, _]) => a,
            None => mint,
        }
    }

    /// **The pairs, after the lists of a boundary**: the pairs of each
    /// mint in `flipped` (which turned busy or stopped being so) read
    /// again from its list, and each pool that came or left between two
    /// busy mints put or taken; then the changed lists published.
    pub(crate) fn pairs(&mut self, index: &Index, flipped: &BTreeSet<MintId>) {
        let mut changes: BTreeMap<(MintId, MintId), Change> = BTreeMap::new();
        for &mint in flipped {
            let gone: Vec<(MintId, MintId)> = self
                .pairs
                .lists
                .keys()
                .filter(|(a, b)| *a == mint || *b == mint)
                .copied()
                .collect();
            for at in gone {
                self.pairs.lists.remove(&at);
                self.pairs.changed.insert(at);
            }
            if self.mints[mint.0 as usize].busy {
                for &pool in &self.mints[mint.0 as usize].members {
                    let other = self.across(pool, mint);
                    if self.mints[other.0 as usize].busy {
                        changes.entry(key(mint, other)).or_default().come.push(pool);
                    }
                }
            }
        }
        for (pool, was, now) in std::mem::take(&mut self.moved) {
            for (mints, into) in [(was, false), (now, true)] {
                let Some([a, b]) = mints else { continue };
                let busy = |m: MintId| self.mints[m.0 as usize].busy;
                if busy(a) && busy(b) && !flipped.contains(&a) && !flipped.contains(&b) {
                    let change = changes.entry(key(a, b)).or_default();
                    if into {
                        change.come.push(pool);
                    } else {
                        change.gone.insert(pool);
                    }
                }
            }
        }
        for (at, change) in changes {
            let entries = &self.pools;
            let place = |p: PoolId| {
                let e = &entries[p.0 as usize];
                (e.order, &*e.text)
            };
            let list = self.pairs.lists.entry(at).or_default();
            order::apply(list, change, place);
            if list.is_empty() {
                self.pairs.lists.remove(&at);
            }
            self.pairs.changed.insert(at);
        }
        if self.pairs.changed.is_empty() {
            return;
        }
        for at in std::mem::take(&mut self.pairs.changed) {
            match self.pairs.lists.get(&at) {
                Some(list) => {
                    let edges: Arc<[Edge]> = list
                        .iter()
                        .map(|&pool| {
                            let e = &self.pools[pool.0 as usize];
                            Edge {
                                other: at.1,
                                pool: index.number(pool),
                                venue: VenueIx(e.place as u16),
                                order: e.order,
                            }
                        })
                        .collect();
                    self.pairs.published.insert(at, edges);
                }
                None => {
                    self.pairs.published.remove(&at);
                }
            }
        }
        index
            .pairs
            .replace(Some(Arc::new(self.pairs.published.clone())));
    }
}
