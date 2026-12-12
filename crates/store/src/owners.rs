//! **The owners' table**: a row names its owner by a number of 16 bits.
//!
//! The numbers are given in the order owners are first met: those the
//! store is made with first (the registry's programs and what they load,
//! the token and system programs, the loaders, the sysvars' owner), then
//! any other, once, as a row of it is kept or a write of it dropped. Every
//! thread reads a number's owner with no lock; the writer alone gives
//! numbers. Past [`OVERFLOW`] numbers an owner is kept beside its row,
//! in its shard.
//!
//! Each owner counts the writes the store dropped, being of an account no
//! venue claims and nothing wanted: a trader's own state, under the
//! program it trades on.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::OnceLock;

use dad_cells::Slab;
use dad_venue::Address;

/// The number of an owner kept beside its row: the table is full.
pub(crate) const OVERFLOW: u16 = u16::MAX;

#[derive(Default)]
struct Owner {
    key: OnceLock<Address>,
    dropped: AtomicU64,
}

/// **The owners every thread reads.**
pub(crate) struct Owners {
    table: Slab<Owner>,
    len: AtomicU32,
    known: u32,
    /// Drops of owners past the table: none below 65,535 owners.
    dropped_beyond: AtomicU64,
}

impl Owners {
    pub fn new() -> Owners {
        Owners {
            table: Slab::new(),
            len: AtomicU32::new(0),
            known: 0,
            dropped_beyond: AtomicU64::new(0),
        }
    }

    /// The owner numbered `n`.
    pub fn get(&self, n: u16) -> Option<Address> {
        self.table.get(u32::from(n))?.key.get().copied()
    }

    /// How many are numbered.
    pub fn len(&self) -> u32 {
        self.len.load(Ordering::Acquire)
    }

    /// Drops of the owners the store started with, without walking the
    /// numbers it has since given to arbitrary owners.
    pub fn known_drops(&self) -> impl Iterator<Item = (Address, u64)> + '_ {
        (0..self.known).filter_map(|n| {
            let owner = self.table.get(n)?;
            let dropped = owner.dropped.load(Ordering::Relaxed);
            let key = *owner.key.get()?;
            (dropped > 0).then_some((key, dropped))
        })
    }

    /// The writes dropped, by owner, and those of owners past the table.
    pub fn dropped(&self) -> (BTreeMap<Address, u64>, u64) {
        let mut by = BTreeMap::new();
        for n in 0..self.len() {
            let Some(owner) = self.table.get(n) else {
                continue;
            };
            let dropped = owner.dropped.load(Ordering::Relaxed);
            if let (Some(key), true) = (owner.key.get(), dropped > 0) {
                by.insert(*key, dropped);
            }
        }
        (by, self.dropped_beyond.load(Ordering::Relaxed))
    }
}

/// **The writer's side**: an owner's number from its address.
pub(crate) struct Numbers {
    of: BTreeMap<Address, u16>,
    /// The last owner looked up, its number: most writes in a row are of
    /// one program's.
    last: Option<(Address, u16)>,
}

impl Numbers {
    /// The numbers of the owners `owners` holds.
    pub fn new(owners: &Owners) -> Numbers {
        let mut of = BTreeMap::new();
        for n in 0..owners.len().min(u32::from(OVERFLOW)) {
            if let Some(key) = owners.get(n as u16) {
                of.entry(key).or_insert(n as u16);
            }
        }
        Numbers { of, last: None }
    }

    /// **The number of `owner`**, given now where it has none;
    /// [`OVERFLOW`] where the table is full.
    pub fn number(&mut self, owners: &Owners, owner: &Address) -> u16 {
        if let Some((key, n)) = self.last {
            if key == *owner {
                return n;
            }
        }
        let n = match self.of.get(owner) {
            Some(&n) => n,
            None => {
                let next = owners.len();
                if next >= u32::from(OVERFLOW) {
                    return OVERFLOW;
                }
                owners.table.reserve(next + 1);
                let set = owners
                    .table
                    .get(next)
                    .is_some_and(|place| place.key.set(*owner).is_ok());
                if !set {
                    return OVERFLOW;
                }
                owners.len.store(next + 1, Ordering::Release);
                self.of.insert(*owner, next as u16);
                next as u16
            }
        };
        self.last = Some((*owner, n));
        n
    }

    /// A write of `owner` dropped.
    pub fn dropped(&mut self, owners: &Owners, owner: &Address) {
        let n = self.number(owners, owner);
        match owners.table.get(u32::from(n)) {
            Some(place) if n != OVERFLOW => {
                place.dropped.fetch_add(1, Ordering::Relaxed);
            }
            _ => {
                owners.dropped_beyond.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

/// The table made with `owners`, in their order, each once.
pub(crate) fn table(owners: &[Address]) -> (Owners, Numbers) {
    let mut table = Owners::new();
    let mut numbers = Numbers {
        of: BTreeMap::new(),
        last: None,
    };
    for owner in owners {
        numbers.number(&table, owner);
    }
    table.known = table.len();
    (table, numbers)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u32) -> Address {
        let mut k = [0u8; 32];
        k[..4].copy_from_slice(&n.to_le_bytes());
        Address::new_from_array(k)
    }

    #[test]
    fn owners_are_numbered_once_in_the_order_met_and_count_their_drops() {
        let (owners, mut numbers) = table(&[key(1), key(2), key(1)]);
        assert_eq!(owners.len(), 2);
        assert_eq!((owners.get(0), owners.get(1)), (Some(key(1)), Some(key(2))));
        assert_eq!(numbers.number(&owners, &key(9)), 2);
        assert_eq!(numbers.number(&owners, &key(2)), 1);
        numbers.dropped(&owners, &key(2));
        numbers.dropped(&owners, &key(2));
        numbers.dropped(&owners, &key(7));
        let (by, beyond) = owners.dropped();
        assert_eq!(
            by.into_iter().collect::<Vec<_>>(),
            [(key(2), 2), (key(7), 1)]
        );
        assert_eq!(beyond, 0);
        // The writer's numbers again, from what every thread reads.
        let mut again = Numbers::new(&owners);
        assert_eq!(again.number(&owners, &key(7)), 3);
        assert_eq!(owners.get(OVERFLOW), None);
    }

    /// Past the table's numbers an owner is numbered [`OVERFLOW`], and its
    /// drops are counted apart.
    #[test]
    fn past_the_table_an_owner_overflows() {
        let (owners, mut numbers) = table(&[]);
        for n in 0..u32::from(OVERFLOW) {
            assert_eq!(numbers.number(&owners, &key(n)), n as u16);
        }
        assert_eq!(numbers.number(&owners, &key(1 << 20)), OVERFLOW);
        numbers.dropped(&owners, &key(1 << 20));
        assert_eq!(owners.dropped().1, 1);
        assert_eq!(numbers.number(&owners, &key(5)), 5);
    }
}
