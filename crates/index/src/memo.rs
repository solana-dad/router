//! **The derived memo** (`index.derived`): for each coin a request named,
//! the pools its venues keep one market per coin at ([`Venue::derive`]),
//! each with its venue; and the other way, the coin a derived pool is
//! found from, so that the writer opens a pool whose account does not name
//! its coin (a launch curve) when its account comes.
//!
//! The writer keeps it and publishes it in [`SHARDS`] cells a request
//! reads with no lock, as it does the mints' numbers. Beside a coin's
//! pools it holds what the writer last worked out of them ([`Looked`]) and
//! when a request last read it.
//!
//! Beside them, once a request derived them, it holds the pools a curve
//! of the coin migrates into ([`Venue::successors`]): a second tier, which
//! a request derives only where the coin has no pool that trades
//! ([`crate::derive`]), and which is in no map from pools to coins: a pool
//! found that way is not one its coin derives.
//!
//! It is a memo: at its bound the coins least lately read go first, and
//! the coin being put is always put. A coin it forgot is derived again by
//! the next request that names it, one derivation a venue: nothing the
//! router answers depends on the memo still holding a coin, and no table
//! of curves and coins is kept anywhere else.
//!
//! [`Venue::derive`]: dad_venue::Venue::derive
//! [`Venue::successors`]: dad_venue::Venue::successors

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;

use dad_budget::{Bound, Ledger, PartId, PartSpec, Tier};
use dad_cells::Cell;
use dad_search::market::{Looked, PoolId};
use dad_venue::Address;

use crate::cell::USE_SLOTS;
use crate::graph::{shard, SHARDS};

/// The part the memo is: a memo of half a percent of the budget.
pub const DERIVED: PartSpec = PartSpec {
    name: "index.derived",
    tier: Tier::Memo,
    bound: Bound::Share { bps: 50, max: None },
};

/// The two reference counts in front of what an `Arc` holds.
const ARC_COUNTS: usize = 2 * size_of::<usize>();

/// **What a coin is counted at, beside its pools**: the entry as it is
/// laid out with its reference counts, and its place in its shard's map.
/// Not counted: the map's own nodes, and the copy of a shard's map a
/// publish makes while a reader holds the old one.
pub const COIN_BYTES: u64 =
    (size_of::<Coin>() + ARC_COUNTS + size_of::<(Address, Arc<Coin>)>()) as u64;
/// What each pool a coin derives is counted at: its place in the coin's
/// list with its number, and in the map from pools to coins.
pub const CAND_BYTES: u64 =
    (size_of::<Cand>() + size_of::<AtomicU32>() + size_of::<(Address, Address)>()) as u64;
/// What each pool a curve of a coin migrates into is counted at, once a
/// request derived them: its place in the coin's list of them.
pub const SUCCESSOR_BYTES: u64 = size_of::<Cand>() as u64;

/// The most pools of coins let go that are handed to the store at once: the
/// memo lets a tenth of its coins go in one pass, some twenty-five pools
/// each, and the writer does nothing else meanwhile.
const GONE: usize = 512;

/// No pool's number: a pool the index holds no entry of.
const NO_POOL: u32 = u32::MAX;

/// **One pool a coin derives**: its address and its venue's place in the
/// registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Cand {
    pub(crate) pool: Address,
    pub(crate) place: u16,
    /// Named by its venue as a pool of the coin, not derived from it
    /// ([`dad_venue::Venue::known`]): looked at with the coin's pools, and
    /// no market of the coin's own.
    pub(crate) known: bool,
}

/// **A coin, as the memo holds it**: its pools, each with its number in
/// the index where it has one, what the writer last worked out of them,
/// and when a request last read it.
pub(crate) struct Coin {
    pub(crate) key: Address,
    pub(crate) cands: Box<[Cand]>,
    /// The pools a curve of the coin migrates into, once a request
    /// derived them: none before.
    pub(crate) successors: Option<Box<[Cand]>>,
    /// The number of each pool of `cands`, in that order, where the index
    /// gave it one: a request finds its published state with no list.
    ids: Box<[AtomicU32]>,
    looked: AtomicU8,
    /// Whether the directory was given a pool of it that nobody read,
    /// since a request last read the directory for it ([`Index::noted`]).
    ///
    /// [`Index::noted`]: crate::Index::noted
    noted: AtomicBool,
    used: AtomicU64,
}

impl Coin {
    /// Whether every pool it derives was looked at, as the writer last
    /// worked it out.
    pub(crate) fn looked(&self) -> Looked {
        match self.looked.load(Ordering::Acquire) {
            2 => Looked::Complete,
            1 => Looked::Fetching,
            _ => Looked::Unknown,
        }
    }

    /// The writer's word on whether every pool it derives was looked at.
    pub(crate) fn set_looked(&self, looked: Looked) {
        let n = match looked {
            Looked::Complete => 2,
            Looked::Fetching => 1,
            Looked::Unknown => 0,
        };
        self.looked.store(n, Ordering::Release);
    }

    /// The directory was given a pool of it that nobody read, or a request
    /// is about to read it. What was said last.
    pub(crate) fn set_noted(&self, noted: bool) -> bool {
        self.noted.swap(noted, Ordering::AcqRel)
    }

    pub(crate) fn noted(&self) -> bool {
        self.noted.load(Ordering::Acquire)
    }

    /// The number of the pool at `at` of its pools, where it has one.
    pub(crate) fn id(&self, at: usize) -> Option<PoolId> {
        let id = self.ids.get(at)?.load(Ordering::Acquire);
        (id != NO_POOL).then_some(PoolId(id))
    }

    /// The writer's word: the pool `pool` of it is numbered `id`.
    pub(crate) fn set_id(&self, pool: &Address, id: PoolId) {
        for (cand, place) in self.cands.iter().zip(self.ids.iter()) {
            if cand.pool == *pool {
                place.store(id.0, Ordering::Release);
            }
        }
    }

    /// A request read it at `head`: written where the last stamp is
    /// [`USE_SLOTS`] or more behind.
    pub(crate) fn use_at(&self, head: u64) {
        let last = self.used.load(Ordering::Relaxed);
        if head >= last.saturating_add(USE_SLOTS) {
            self.used.store(head, Ordering::Relaxed);
        }
    }

    fn bytes(&self) -> u64 {
        let successors = self.successors.as_ref().map_or(0, |s| s.len() as u64);
        COIN_BYTES + CAND_BYTES * self.cands.len() as u64 + SUCCESSOR_BYTES * successors
    }
}

/// One shard's coins, by address.
type Shard = BTreeMap<Address, Arc<Coin>>;

/// **The memo as a request reads it**: each shard's map of coins, as the
/// writer last published it.
pub(crate) struct Published {
    shards: Box<[Cell<Shard>]>,
}

impl Published {
    pub(crate) fn new() -> Published {
        Published {
            shards: (0..SHARDS).map(|_| Cell::default()).collect(),
        }
    }

    /// The coin at `key`, where the memo holds it.
    pub(crate) fn get(&self, key: &Address) -> Option<Arc<Coin>> {
        self.shards[shard(key)].with(|map| map.and_then(|map| map.get(key).cloned()))
    }
}

/// **The memo as the writer keeps it.**
pub(crate) struct Memo {
    shards: Vec<BTreeMap<Address, Arc<Coin>>>,
    dirty: BTreeSet<usize>,
    /// Each pool a coin derives, and the coin.
    by_pool: BTreeSet<(Address, Address)>,
    bytes: u64,
    /// The coins let go and their pools, whose absences the store is to let
    /// go with them ([`Memo::take_gone`]).
    gone: Vec<Address>,
    /// The part it is counted in, where the ledger has it: else it is
    /// bounded by nothing.
    part: Option<(Arc<Ledger>, PartId)>,
}

/// The least and the greatest address: a range of the map from pools to
/// coins over one pool.
const LEAST: Address = Address::new_from_array([0; 32]);
const MOST: Address = Address::new_from_array([0xff; 32]);

impl Memo {
    pub(crate) fn new(part: Option<(Arc<Ledger>, PartId)>) -> Memo {
        Memo {
            shards: vec![BTreeMap::new(); SHARDS],
            dirty: BTreeSet::new(),
            by_pool: BTreeSet::new(),
            bytes: 0,
            gone: Vec::new(),
            part,
        }
    }

    /// The coin at `key`.
    pub(crate) fn get(&self, key: &Address) -> Option<&Arc<Coin>> {
        self.shards[shard(key)].get(key)
    }

    /// The coins the pool at `pool` is derived from, in the order of
    /// their addresses.
    pub(crate) fn coins_of(&self, pool: &Address) -> impl Iterator<Item = Address> + '_ {
        self.by_pool
            .range((*pool, LEAST)..=(*pool, MOST))
            .map(|(_, coin)| *coin)
    }

    /// The writer's word: the pool at `pool`, of every coin that derives
    /// it, is numbered `id`.
    pub(crate) fn number(&self, pool: &Address, id: PoolId) {
        for coin in self.coins_of(pool) {
            if let Some(entry) = self.get(&coin) {
                entry.set_id(pool, id);
            }
        }
    }

    /// Whether the pool at `pool` is derived from a coin the memo holds.
    pub(crate) fn derives(&self, pool: &Address) -> bool {
        self.coins_of(pool).next().is_some()
    }

    /// The bytes it holds.
    #[cfg(test)]
    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    /// The coins it holds.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.shards.iter().map(BTreeMap::len).sum()
    }

    /// **Puts the pools `coin` derives**, read by a request at `head`; past
    /// its bound, what it holds least lately read goes first, and never the
    /// coin put. A coin it holds with the same pools is only read again.
    pub(crate) fn put(&mut self, coin: Address, cands: Box<[Cand]>, head: u64) {
        let at = shard(&coin);
        if let Some(had) = self.shards[at].get(&coin) {
            if had.cands == cands {
                had.use_at(head);
                return;
            }
            self.remove(&coin, false);
        }
        let entry = Arc::new(Coin {
            key: coin,
            ids: cands.iter().map(|_| AtomicU32::new(NO_POOL)).collect(),
            cands,
            successors: None,
            looked: AtomicU8::new(0),
            noted: AtomicBool::new(false),
            used: AtomicU64::new(head),
        });
        for cand in entry.cands.iter().filter(|cand| !cand.known) {
            self.by_pool.insert((cand.pool, coin));
        }
        let bytes = entry.bytes();
        self.bytes += bytes;
        if let Some((ledger, part)) = &self.part {
            ledger.charge(*part, 1, bytes);
        }
        self.shards[at].insert(coin, entry);
        self.dirty.insert(at);
        self.trim(&coin);
    }

    /// **Puts the pools a curve of `coin` migrates into**, beside what it
    /// derives: the coin as it was, with them. Nothing where the memo
    /// does not hold the coin (a request derives them again), nor where it
    /// holds these already.
    pub(crate) fn put_successors(&mut self, coin: Address, successors: Box<[Cand]>) {
        let at = shard(&coin);
        let Some(had) = self.shards[at].get(&coin) else {
            return;
        };
        if had.successors.as_ref() == Some(&successors) {
            return;
        }
        let entry = Arc::new(Coin {
            key: coin,
            cands: had.cands.clone(),
            successors: Some(successors),
            ids: had
                .ids
                .iter()
                .map(|id| AtomicU32::new(id.load(Ordering::Acquire)))
                .collect(),
            looked: AtomicU8::new(had.looked.load(Ordering::Acquire)),
            noted: AtomicBool::new(had.noted()),
            used: AtomicU64::new(had.used.load(Ordering::Relaxed)),
        });
        let (before, after) = (had.bytes(), entry.bytes());
        self.bytes = self.bytes - before + after;
        if let Some((ledger, part)) = &self.part {
            ledger.credit(*part, 1, before);
            ledger.charge(*part, 1, after);
        }
        self.shards[at].insert(coin, entry);
        self.dirty.insert(at);
        self.trim(&coin);
    }

    /// **Forgets the coins least lately read** while the memo is over its
    /// bound, down to nine tenths of it, the coin `keep` last of all and
    /// never: one pass a tenth of the bound.
    fn trim(&mut self, keep: &Address) {
        let Some((ledger, part)) = &self.part else {
            return;
        };
        let bound = ledger.bound(*part);
        if self.bytes <= bound {
            return;
        }
        let target = bound / 10 * 9;
        let mut all: Vec<(u64, Address)> = self
            .shards
            .iter()
            .flat_map(|map| {
                map.values()
                    .map(|coin| (coin.used.load(Ordering::Relaxed), coin.key))
            })
            .filter(|(_, key)| key != keep)
            .collect();
        // Least lately read first; of two read at once, the lesser address.
        all.sort_unstable();
        for (_, key) in all {
            if self.bytes <= target {
                break;
            }
            self.remove(&key, true);
        }
    }

    /// Forgets the coin at `key`: counted as evicted where `evicted`.
    fn remove(&mut self, key: &Address, evicted: bool) {
        let at = shard(key);
        let Some(entry) = self.shards[at].remove(key) else {
            return;
        };
        for cand in entry.cands.iter() {
            self.by_pool.remove(&(cand.pool, *key));
        }
        let second = entry.successors.iter().flat_map(|s| s.iter());
        let derived = entry.cands.iter().chain(second);
        self.gone
            .extend(derived.filter(|c| !c.known).map(|c| c.pool));
        self.gone.push(*key);
        let bytes = entry.bytes();
        self.bytes -= bytes;
        if let Some((ledger, part)) = &self.part {
            if evicted {
                ledger.evicted(*part, 1, bytes);
            } else {
                ledger.credit(*part, 1, bytes);
            }
        }
        self.dirty.insert(at);
    }

    /// **The coins it let go and their pools, at most [`GONE`] a call**, but
    /// those a coin it holds derives, or that it holds again: where nothing
    /// is on chain there, a request that names the coin again derives them
    /// and reads them again.
    pub(crate) fn take_gone(&mut self) -> Vec<Address> {
        let mut gone = self.gone.split_off(self.gone.len().saturating_sub(GONE));
        gone.retain(|key| !self.derives(key) && self.get(key).is_none());
        gone
    }

    /// **Publishes each shard a coin came to or left**.
    pub(crate) fn publish(&mut self, published: &Published) {
        for at in std::mem::take(&mut self.dirty) {
            if let Some(cell) = published.shards.get(at) {
                cell.replace(Some(Arc::new(self.shards[at].clone())));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use dad_budget::{Bound, Ledger, PartSpec, Tier};

    use super::*;

    fn coin(n: u32) -> Address {
        let mut bytes = [0u8; 32];
        bytes[..4].copy_from_slice(&n.to_le_bytes());
        bytes[31] = 7;
        Address::new_from_array(bytes)
    }

    fn cands(n: u32) -> Box<[Cand]> {
        let mut pool = coin(n).to_bytes();
        pool[30] = 1;
        vec![Cand {
            pool: Address::new_from_array(pool),
            place: 0,
            known: false,
        }]
        .into()
    }

    /// A memo bounded at `coins` coins of one pool each.
    fn bounded(coins: u64) -> (Memo, Arc<Ledger>) {
        let spec = PartSpec {
            name: DERIVED.name,
            tier: Tier::Memo,
            bound: Bound::Share {
                bps: 50,
                max: Some(coins * (COIN_BYTES + CAND_BYTES)),
            },
        };
        let (ledger, ids) = Ledger::new(None, &[spec]).unwrap();
        let ledger = Arc::new(ledger);
        (Memo::new(Some((ledger.clone(), ids[0]))), ledger)
    }

    /// **At its bound the memo forgets the coins least lately read**, down
    /// to nine tenths, and puts the new one: the ledger holds what it
    /// holds, and says what it let go.
    #[test]
    fn at_its_bound_the_memo_forgets_the_least_lately_read_and_puts_the_new() {
        let (mut memo, ledger) = bounded(100);
        for n in 0..100 {
            memo.put(coin(n), cands(n), u64::from(n) * USE_SLOTS);
        }
        assert_eq!(memo.len(), 100);
        // The first coin read again: it is the freshest now.
        memo.get(&coin(0)).unwrap().use_at(1_000 * USE_SLOTS);
        memo.put(coin(100), cands(100), 1_001 * USE_SLOTS);
        assert_eq!(memo.len(), 90, "down to nine tenths");
        assert!(memo.get(&coin(100)).is_some(), "the new coin is put");
        assert!(memo.get(&coin(0)).is_some(), "read lately: kept");
        assert!(memo.get(&coin(1)).is_none(), "least lately read: forgotten");
        assert!(memo.get(&coin(11)).is_none() && memo.get(&coin(12)).is_some());
        let part = ledger.report().parts[0];
        assert_eq!((part.entries, part.bytes), (90, memo.bytes()));
        assert_eq!(part.evicted, 11);
        // Its pool's coin is forgotten with it.
        assert!(!memo.derives(&cands(1)[0].pool));
        assert_eq!(memo.coins_of(&cands(0)[0].pool).next(), Some(coin(0)));
        // A coin bigger than the whole bound is put all the same.
        let (mut tiny, _) = bounded(0);
        tiny.put(coin(1), cands(1), 0);
        assert_eq!(tiny.len(), 1);
    }

    /// The same coin put again with the same pools is only read again; with
    /// other pools it is replaced, and counted once.
    #[test]
    fn a_coin_put_again_is_one_entry() {
        let (mut memo, ledger) = bounded(10);
        memo.put(coin(1), cands(1), 0);
        memo.put(coin(1), cands(1), 5 * USE_SLOTS);
        memo.put(coin(1), cands(2), 6 * USE_SLOTS);
        assert_eq!(memo.len(), 1);
        assert!(!memo.derives(&cands(1)[0].pool));
        assert!(memo.derives(&cands(2)[0].pool));
        let part = ledger.report().parts[0];
        assert_eq!((part.entries, part.evicted), (1, 0));
        let published = Published::new();
        assert!(published.get(&coin(1)).is_none());
        memo.publish(&published);
        assert_eq!(published.get(&coin(1)).unwrap().cands, cands(2));
    }

    /// **The second tier is kept beside the coin, counted, and is no pool
    /// the coin derives**: put for a coin the memo holds, it is published
    /// with the coin, kept when the coin is put again with the same pools,
    /// counted at what it holds, and in no map from pools to coins; for a
    /// coin the memo does not hold, it is not put.
    #[test]
    fn the_second_tier_is_kept_beside_the_coin_and_counted() {
        let (mut memo, ledger) = bounded(10);
        memo.put(coin(1), cands(1), 0);
        let before = memo.bytes();
        let second = cands(2);
        memo.put_successors(coin(1), second.clone());
        assert_eq!(memo.bytes(), before + SUCCESSOR_BYTES);
        assert_eq!(ledger.report().parts[0].bytes, memo.bytes());
        assert!(!memo.derives(&second[0].pool));
        memo.put(coin(1), cands(1), USE_SLOTS);
        assert_eq!(
            memo.get(&coin(1)).unwrap().successors.as_deref(),
            Some(&second[..])
        );
        let published = Published::new();
        memo.publish(&published);
        assert_eq!(
            published.get(&coin(1)).unwrap().successors.as_deref(),
            Some(&second[..])
        );
        memo.put_successors(coin(3), cands(3));
        assert!(memo.get(&coin(3)).is_none());
        assert_eq!(ledger.report().parts[0].entries, 1);
    }
}
