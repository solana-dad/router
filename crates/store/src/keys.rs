//! **Where a key's row is**: a hash keyed by a secret, and per shard a
//! table of open addressing on `u64` slots.
//!
//! A slot is a 32-bit tag of the key's hash in its high half and the
//! row's place + 1 in its low half; 0 is an empty slot. A key is looked
//! for from the slot its tag names, one slot on at a time, and a row is
//! read only where a tag is equal. A key let go moves the keys after it
//! back (no tombstone). The table doubles when it would be over 7/8 full,
//! each key placed again from its tag alone: growing reads no row.
//!
//! The hash is keyed by a secret the store draws when it is made, from
//! the standard library's own (`RandomState`): an address can be ground
//! to a chosen prefix, so that one taken from the key's bytes would let
//! anyone pile keys onto one shard and one run of a table. The secret
//! decides where a row is, never an order anything sees: what lists keys
//! sorts them.

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;

use dad_venue::Address;

/// **A hash of an address keyed by a secret.**
#[derive(Debug, Clone, Copy)]
pub(crate) struct Hasher {
    secret: [u64; 5],
}

/// The product of two words, its halves folded.
fn fold(a: u64, b: u64) -> u64 {
    let p = u128::from(a) * u128::from(b);
    p as u64 ^ (p >> 64) as u64
}

impl Hasher {
    /// A hasher with a secret of its own.
    pub fn new() -> Hasher {
        let state = RandomState::new();
        Hasher {
            secret: std::array::from_fn(|i| state.hash_one(i as u64)),
        }
    }

    /// A hasher with a secret of the caller's: a test's, to lay keys
    /// where it means them.
    #[cfg(test)]
    pub fn with_secret(secret: [u64; 5]) -> Hasher {
        Hasher { secret }
    }

    /// The key's hash: its four words, each with a word of the secret.
    pub fn hash(&self, key: &Address) -> u64 {
        let k = key.as_array();
        let word = |i: usize| {
            let mut w = [0u8; 8];
            w.copy_from_slice(&k[i * 8..i * 8 + 8]);
            u64::from_le_bytes(w)
        };
        let s = &self.secret;
        let h = fold(word(0) ^ s[0], word(1) ^ s[1]) ^ fold(word(2) ^ s[2], word(3) ^ s[3]);
        fold(h ^ s[4], 0x9e37_79b9_7f4a_7c15)
    }

    /// The shard of a hash, of `shards`: from its high half.
    pub fn shard(hash: u64, shards: u32) -> u32 {
        (((hash >> 32) * u64::from(shards)) >> 32) as u32
    }

    /// The tag of a hash: its low half.
    pub fn tag(hash: u64) -> u32 {
        hash as u32
    }
}

/// The slots a table starts with.
pub(crate) const FIRST: usize = 64;

/// **A shard's table of keys.**
#[derive(Debug)]
pub(crate) struct Table {
    slots: Vec<u64>,
    len: u32,
}

/// Where a key was found: its slot in the table and its row's place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Found {
    pub slot: usize,
    pub place: u32,
}

impl Table {
    pub fn new() -> Table {
        Table {
            slots: vec![0; FIRST],
            len: 0,
        }
    }

    /// The keys it holds.
    pub fn len(&self) -> u32 {
        self.len
    }

    /// The slots it has: what it allocated, over 8 bytes.
    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    fn mask(&self) -> usize {
        self.slots.len() - 1
    }

    /// **The place of the key whose tag is `tag`**, a row read only where
    /// a slot has the tag: `is(place)` says whether the row at `place` is
    /// the key's.
    pub fn find(&self, tag: u32, mut is: impl FnMut(u32) -> bool) -> Option<Found> {
        let mask = self.mask();
        let mut at = tag as usize & mask;
        loop {
            let slot = self.slots[at];
            if slot == 0 {
                return None;
            }
            if (slot >> 32) as u32 == tag {
                let place = (slot as u32).wrapping_sub(1);
                if is(place) {
                    return Some(Found { slot: at, place });
                }
            }
            at = (at + 1) & mask;
        }
    }

    /// **Holds `place` under `tag`**, for a key [`Table::find`] did not
    /// find; the table doubles first if it would be over 7/8 full.
    pub fn insert(&mut self, tag: u32, place: u32) {
        if (self.len as usize + 1) * 8 > self.slots.len() * 7 {
            self.grow();
        }
        let slot = (u64::from(tag) << 32) | (u64::from(place) + 1);
        Table::lay(&mut self.slots, slot);
        self.len += 1;
    }

    /// Puts `slot` at the first empty slot from its tag's own.
    fn lay(slots: &mut [u64], slot: u64) {
        let mask = slots.len() - 1;
        let mut at = (slot >> 32) as usize & mask;
        while slots[at] != 0 {
            at = (at + 1) & mask;
        }
        slots[at] = slot;
    }

    /// **Twice the slots**, each key laid again from its tag alone: no row
    /// is read.
    fn grow(&mut self) {
        let mut slots = vec![0u64; self.slots.len() * 2];
        for &slot in &self.slots {
            if slot != 0 {
                Table::lay(&mut slots, slot);
            }
        }
        self.slots = slots;
    }

    /// **Half the slots while it would be under 1/8 full**, down to
    /// [`FIRST`], each key laid again from its tag alone: no row is read.
    /// Under 1/8 halved is under 1/4, and it doubles over 7/8: a table
    /// whose keys come and go does not halve to double again.
    pub fn shrink(&mut self) {
        let mut slots = self.slots.len();
        while slots > FIRST && (self.len as usize) * 8 < slots {
            slots /= 2;
        }
        if slots == self.slots.len() {
            return;
        }
        let mut fewer = vec![0u64; slots];
        for &slot in &self.slots {
            if slot != 0 {
                Table::lay(&mut fewer, slot);
            }
        }
        self.slots = fewer;
    }

    /// **Lets go of the key found at `found`**: each key after it in its
    /// run that may move back moves back, so that no slot is left marked.
    pub fn remove(&mut self, found: Found) {
        let mask = self.mask();
        let mut hole = found.slot;
        let mut at = (hole + 1) & mask;
        loop {
            let slot = self.slots[at];
            if slot == 0 {
                break;
            }
            let home = (slot >> 32) as usize & mask;
            // The key at `at` may fill the hole if its own slot is not in
            // the run between the hole and it.
            let stays = if hole <= at {
                hole < home && home <= at
            } else {
                hole < home || home <= at
            };
            if !stays {
                self.slots[hole] = slot;
                hole = at;
            }
            at = (at + 1) & mask;
        }
        self.slots[hole] = 0;
        self.len -= 1;
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn key(n: u32) -> Address {
        let mut k = [0u8; 32];
        k[..4].copy_from_slice(&n.to_le_bytes());
        k[31] = 0x5a;
        Address::new_from_array(k)
    }

    /// **The table is a map**: on keys whose tags collide by design (a
    /// secret of zeros and keys that differ in one word), after inserts
    /// and removals in any order every key held is found at its place and
    /// none let go is.
    #[test]
    fn the_table_finds_what_it_holds_through_growth_and_removal() {
        let hasher = Hasher::with_secret([1, 2, 3, 4, 5]);
        let mut table = Table::new();
        let mut held: BTreeMap<u32, u32> = BTreeMap::new();
        let mut keys: Vec<Address> = Vec::new();
        let mut state = 7u64;
        let mut next = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 33) as u32
        };
        for _ in 0..20_000 {
            let n = next() % 3_000;
            let k = key(n);
            let tag = Hasher::tag(hasher.hash(&k));
            let found = table.find(tag, |place| keys[place as usize] == k);
            match (found, held.get(&n)) {
                (Some(f), Some(&place)) => {
                    assert_eq!(f.place, place);
                    if next() % 2 == 0 {
                        table.remove(f);
                        held.remove(&n);
                    }
                }
                (None, None) => {
                    let place = keys.len() as u32;
                    keys.push(k);
                    table.insert(tag, place);
                    held.insert(n, place);
                }
                other => panic!("key {n}: {other:?}"),
            }
            assert_eq!(table.len() as usize, held.len());
        }
        for (n, place) in &held {
            let k = key(*n);
            let tag = Hasher::tag(hasher.hash(&k));
            let found = table.find(tag, |p| keys[p as usize] == k);
            assert_eq!(found.map(|f| f.place), Some(*place));
        }
        assert!(table.capacity() * 7 >= table.len() as usize * 8);
    }

    /// **The table halves only while under 1/8 full**, so that keys that
    /// come and go do not halve it to double it again: 800 keys grew it
    /// to 1,024 slots; at 128 keys (1/8) it keeps them, at 127 it halves
    /// to 512, a quarter full, which 300 more keys do not double, and every
    /// key held is found through it.
    ///
    /// Red (halved under 1/2 full): halved at 128 keys.
    #[test]
    fn the_table_halves_only_under_an_eighth_full() {
        let hasher = Hasher::with_secret([1, 2, 3, 4, 5]);
        let tag = |n: u32| Hasher::tag(hasher.hash(&key(n)));
        let mut table = Table::new();
        for n in 0..800 {
            table.insert(tag(n), n);
        }
        assert_eq!(table.capacity(), 1_024);
        let remove = |table: &mut Table, n: u32| {
            let found = table.find(tag(n), |place| place == n).unwrap();
            table.remove(found);
        };
        for n in 128..800 {
            remove(&mut table, n);
        }
        table.shrink();
        assert_eq!((table.len(), table.capacity()), (128, 1_024), "1/8 full");
        remove(&mut table, 127);
        table.shrink();
        assert_eq!((table.len(), table.capacity()), (127, 512), "under 1/8");
        for n in 1_000..1_300 {
            table.insert(tag(n), n);
        }
        assert_eq!(table.capacity(), 512, "427 keys of 512 slots: no doubling");
        for n in (0..127).chain(1_000..1_300) {
            assert_eq!(
                table.find(tag(n), |place| place == n).map(|f| f.place),
                Some(n)
            );
        }
    }

    /// **Many keys of one tag**: every one is found past the others, and
    /// removing any leaves the rest found.
    #[test]
    fn keys_of_one_tag_are_told_apart_by_their_rows() {
        let mut table = Table::new();
        let keys: Vec<Address> = (0..200).map(key).collect();
        for place in 0..200u32 {
            table.insert(77, place);
        }
        for (place, k) in keys.iter().enumerate() {
            let found = table.find(77, |p| keys[p as usize] == *k);
            assert_eq!(found.map(|f| f.place), Some(place as u32));
        }
        for gone in (0..200).step_by(3) {
            let k = keys[gone];
            let found = table.find(77, |p| keys[p as usize] == k).unwrap();
            table.remove(found);
        }
        for (place, k) in keys.iter().enumerate() {
            let found = table.find(77, |p| p as usize != usize::MAX && keys[p as usize] == *k);
            assert_eq!(found.is_some(), place % 3 != 0, "{place}");
        }
    }

    #[test]
    fn a_shard_is_drawn_evenly_from_the_hash() {
        let hasher = Hasher::new();
        let mut counts = [0u32; 7];
        for n in 0..70_000 {
            counts[Hasher::shard(hasher.hash(&key(n)), 7) as usize] += 1;
        }
        assert!(
            counts.iter().all(|&c| (9_000..11_000).contains(&c)),
            "{counts:?}"
        );
        assert_eq!(Hasher::shard(u64::MAX, 1024), 1023);
        assert_eq!(Hasher::shard(0, 1024), 0);
    }
}
