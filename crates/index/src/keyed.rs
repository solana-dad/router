//! **What the writer finds by an address at every event**: maps hashed with
//! a secret of their own (the standard library's), so that one address is
//! read where an ordered map read a node at each of its levels; in shards,
//! so that a map that grows places a small part of its keys again at once
//! and the writer does not wait for all of them. Nothing reads them in an
//! order: what lists addresses sorts them.

use std::collections::{BTreeSet, HashMap};

use dad_search::market::PoolId;
use dad_venue::Address;

const SHARDS: usize = 64;

/// A map by address.
pub(crate) struct Keyed<V> {
    shards: [HashMap<Address, V>; SHARDS],
    len: usize,
}

impl<V> Default for Keyed<V> {
    fn default() -> Keyed<V> {
        Keyed {
            shards: std::array::from_fn(|_| HashMap::new()),
            len: 0,
        }
    }
}

/// The shard of `key`: a byte from its middle, which no address made to
/// start or end as its owner likes has chosen. One byte ground for all the
/// same makes one shard the larger, and no more.
fn shard(key: &Address) -> usize {
    usize::from(key.as_array()[16]) % SHARDS
}

impl<V> Keyed<V> {
    pub(crate) fn get(&self, key: &Address) -> Option<&V> {
        self.shards[shard(key)].get(key)
    }

    fn get_mut(&mut self, key: &Address) -> Option<&mut V> {
        self.shards[shard(key)].get_mut(key)
    }

    pub(crate) fn contains_key(&self, key: &Address) -> bool {
        self.get(key).is_some()
    }

    pub(crate) fn insert(&mut self, key: Address, value: V) -> Option<V> {
        let was = self.shards[shard(&key)].insert(key, value);
        self.len += usize::from(was.is_none());
        was
    }

    pub(crate) fn remove(&mut self, key: &Address) -> Option<V> {
        let was = self.shards[shard(key)].remove(key);
        self.len -= usize::from(was.is_some());
        was
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }
}

/// **The pools each account marks**: most have one, and one shared by many
/// keeps them in their numbers' order.
#[derive(Default)]
pub(crate) struct Readers {
    of: Keyed<Marked>,
    pairs: usize,
}

enum Marked {
    One(PoolId),
    #[expect(
        clippy::box_collection,
        reason = "most are one, and the smaller for it"
    )]
    Many(Box<BTreeSet<PoolId>>),
}

impl Readers {
    /// `key` marks `pool` from now on.
    pub(crate) fn insert(&mut self, key: Address, pool: PoolId) {
        let new = match self.of.get_mut(&key) {
            None => self.of.insert(key, Marked::One(pool)).is_none(),
            Some(Marked::Many(pools)) => pools.insert(pool),
            Some(Marked::One(one)) if *one == pool => false,
            Some(marked) => {
                if let Marked::One(one) = *marked {
                    *marked = Marked::Many(Box::new([one, pool].into()));
                }
                true
            }
        };
        self.pairs += usize::from(new);
    }

    /// `key` marks `pool` no more.
    pub(crate) fn remove(&mut self, key: &Address, pool: PoolId) {
        let (gone, empty) = match self.of.get_mut(key) {
            None => return,
            Some(Marked::One(one)) => (*one == pool, *one == pool),
            Some(Marked::Many(pools)) => (pools.remove(&pool), pools.is_empty()),
        };
        self.pairs -= usize::from(gone);
        if empty {
            self.of.remove(key);
        }
    }

    /// The pools `key` marks, in their numbers' order.
    pub(crate) fn of(&self, key: &Address) -> impl Iterator<Item = PoolId> + '_ {
        let (one, many) = match self.of.get(key) {
            None => (None, None),
            Some(Marked::One(one)) => (Some(*one), None),
            Some(Marked::Many(pools)) => (None, Some(pools.iter().copied())),
        };
        one.into_iter().chain(many.into_iter().flatten())
    }

    /// How many pairs of an account and a pool it marks.
    pub(crate) fn len(&self) -> usize {
        self.pairs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **Whoever comes and goes, each account marks the pools an ordered
    /// set of the pairs says**, in the same order, and they are as many.
    #[test]
    fn the_pools_an_account_marks_are_those_of_an_ordered_set() {
        let mut at = 3u64;
        let mut next = |under: u64| {
            at = at.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (at >> 33) % under
        };
        let (mut readers, mut set) = (Readers::default(), BTreeSet::new());
        for _ in 0..20_000 {
            let key = Address::new_from_array([next(40) as u8; 32]);
            let pool = PoolId(next(6) as u32);
            if next(2) == 0 {
                readers.insert(key, pool);
                set.insert((key, pool));
            } else {
                readers.remove(&key, pool);
                set.remove(&(key, pool));
            }
            let range = (key, PoolId(0))..=(key, PoolId(u32::MAX));
            let want: Vec<PoolId> = set.range(range).map(|(_, pool)| *pool).collect();
            assert_eq!(readers.of(&key).collect::<Vec<_>>(), want);
            assert_eq!(readers.len(), set.len());
        }
        let keys: BTreeSet<Address> = set.iter().map(|(key, _)| *key).collect();
        assert_eq!(readers.of.len(), keys.len(), "none kept with no pool");
    }
}
