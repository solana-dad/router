//! **The graph of the mints the pools join.**
//!
//! A mint is a [`MintId`], its row ([`MintRow`]) a place of a slab no
//! reader locks: what is known of the mint, its list of pools in the
//! fixed order ([`MintList`]), its epoch, and, for a busy mint, its
//! neighbours as the writer keeps them. A mint's number is found from its
//! address in one of [`SHARDS`] maps ([`Keys`]), each a cell the writer
//! replaces at a boundary where a mint of it came.
//!
//! A **busy** mint (more than [`BUSY`] pools, or a hub) publishes no list
//! a reader sees: its pool to a coin is in the coin's list, and its pools
//! with another busy mint are in that pair's list ([`crate::pairs`]).

use std::collections::BTreeMap;
use std::sync::atomic::AtomicU32;
use std::sync::{Arc, OnceLock};

use dad_cells::Cell;
use dad_search::market::{Edge, MintId, MintInfo, PoolId, BUSY};
use dad_venue::Address;

/// How many maps the mints' numbers are in.
pub(crate) const SHARDS: usize = 1_024;

/// **A mint's list as a reader sees it**: busy or not, its pools that
/// are listed, and their edges in the fixed order (none for a busy mint).
#[derive(Debug, Clone, Default)]
pub(crate) struct MintList {
    pub(crate) busy: bool,
    pub(crate) degree: u32,
    pub(crate) edges: Box<[Edge]>,
}

/// **A mint's row**, a place of the index's slab of mints.
#[derive(Default)]
pub(crate) struct MintRow {
    /// Its address, written once when the row is made.
    pub(crate) key: OnceLock<Address>,
    pub(crate) list: Cell<MintList>,
    pub(crate) info: Cell<MintInfo>,
    pub(crate) epoch: AtomicU32,
    /// A busy mint's neighbours, deepest first, as the writer last kept
    /// them ([`crate::near`]).
    pub(crate) near: Cell<Vec<MintId>>,
    /// What a busy mint's pools with each neighbour pay at most, each way,
    /// as the writer last kept them ([`crate::near`]).
    pub(crate) rates: Cell<dad_search::market::Rates>,
    /// How many of its pools the store forgot and the index has not
    /// published again or read off chain: while any, the mint is neither
    /// listed ([`crate::listed`]) nor looked at in full
    /// ([`Market::looked`](dad_search::market::Market::looked)).
    pub(crate) forgotten: AtomicU32,
    /// How many such pools the index let go past its bound
    /// ([`crate::listed::FORGOT`]) since a request last read the directory
    /// for the mint: while any, the mint is not listed either.
    pub(crate) left: AtomicU32,
}

/// **The mints' numbers by address**, in [`SHARDS`] cells.
pub(crate) struct Keys {
    shards: Box<[Cell<BTreeMap<Address, MintId>>]>,
}

/// The shard of `key`: a hash of its bytes, so that addresses that share
/// their first bytes spread.
pub(crate) fn shard(key: &Address) -> usize {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in key.as_ref() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    (h % SHARDS as u64) as usize
}

impl Keys {
    pub(crate) fn new() -> Keys {
        Keys {
            shards: (0..SHARDS).map(|_| Cell::default()).collect(),
        }
    }

    /// The number of the mint at `key`.
    pub(crate) fn get(&self, key: &Address) -> Option<MintId> {
        self.shards[shard(key)].with(|map| map.and_then(|map| map.get(key).copied()))
    }

    /// Publishes shard `at` as `map`.
    pub(crate) fn publish(&self, at: usize, map: BTreeMap<Address, MintId>) {
        if let Some(cell) = self.shards.get(at) {
            cell.replace(Some(Arc::new(map)));
        }
    }
}

/// **A mint, as the writer keeps it.**
#[derive(Debug)]
pub(crate) struct MintEntry {
    pub(crate) key: Address,
    /// The live cell of its account.
    pub(crate) live: u32,
    /// Its listed pools, in the fixed order.
    pub(crate) members: Vec<PoolId>,
    /// Whether it is busy as last published.
    pub(crate) busy: bool,
    pub(crate) hub: bool,
    pub(crate) epoch: u32,
    /// The head a busy mint's neighbours were last kept at.
    pub(crate) near_at: Option<u64>,
}

impl MintEntry {
    /// Whether it is busy with its members as they are.
    pub(crate) fn busy_now(&self) -> bool {
        self.hub || self.members.len() > BUSY
    }
}
