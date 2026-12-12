//! **The notes held in memory** (`cold.notes`): the directory of a router
//! with no folder to keep one in, and of the tests.
//!
//! It does what every [`Directory`] does, and holds its notes as one part
//! of the ledger of bytes ([`PART`]), a note counted at [`NOTE_BYTES`] and
//! [`READ_BYTES`] an address it lists. Past the part's bound it forgets
//! the notes seen least lately (the lowest `seen_slot`, ties by the pool's
//! address) until it is under it again, the note just written among them
//! where it is the least fresh: it never refuses one, and every note it
//! forgets is counted. What it forgot is found again only as a pool never
//! seen is: by a scan, a lookup or the pool's next trade.
//!
//! One lock, held for the length of a call and never across the caller's
//! code. Nothing here is a `static`: two directories share nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

use dad_budget::{Bound, Ledger, PartId, PartSpec, Tier};
use dad_source::PoolNote;
use dad_venue::Address;

use crate::api::{Directory, DirectoryError, DirectoryStats, BY_MINT};

/// **The part the notes held in memory are**: a memo of one percent of
/// the budget.
pub const PART: PartSpec = PartSpec {
    name: "cold.notes",
    tier: Tier::Memo,
    bound: Bound::Share {
        bps: 100,
        max: None,
    },
};

/// What a note is counted at, beside its reads.
pub const NOTE_BYTES: u64 = 72;
/// What each address a note lists is counted at.
pub const READ_BYTES: u64 = 32;

/// The bytes a note is counted at.
pub fn bytes_of(n: &PoolNote) -> u64 {
    NOTE_BYTES + READ_BYTES * n.reads.len() as u64
}

/// **A directory held in memory.** See the [module](self).
pub struct MemoryDirectory {
    ledger: Arc<Ledger>,
    part: PartId,
    notes: Mutex<Notes>,
}

/// The notes, by pool, by mint and by freshness.
#[derive(Default)]
struct Notes {
    pools: BTreeMap<Address, PoolNote>,
    mints: BTreeMap<Address, BTreeSet<Address>>,
    /// Least fresh first: what goes first.
    seen: BTreeSet<(u64, Address)>,
    bytes: u64,
    evicted: u64,
    cut: u64,
}

impl Notes {
    fn insert(&mut self, n: PoolNote) {
        for mint in n.mints {
            self.mints.entry(mint).or_default().insert(n.pool);
        }
        self.seen.insert((n.seen_slot, n.pool));
        self.bytes += bytes_of(&n);
        self.cut += u64::from(n.cut);
        self.pools.insert(n.pool, n);
    }

    fn remove(&mut self, pool: &Address) -> Option<PoolNote> {
        let n = self.pools.remove(pool)?;
        for mint in n.mints {
            if let Some(pools) = self.mints.get_mut(&mint) {
                pools.remove(pool);
                if pools.is_empty() {
                    self.mints.remove(&mint);
                }
            }
        }
        self.seen.remove(&(n.seen_slot, n.pool));
        self.bytes -= bytes_of(&n);
        self.cut -= u64::from(n.cut);
        Some(n)
    }
}

/// **A note seen again**: what was noted of the pool, and the reads of
/// the new note it did not list, in the order they were said, at most
/// [`PoolNote::MAX_READS`]; the latest slot.
pub(crate) fn merged(old: PoolNote, new: &PoolNote) -> PoolNote {
    let mut reads = old.reads;
    let mut cut = old.cut || new.cut;
    for key in &new.reads {
        if reads.contains(key) {
            continue;
        }
        if reads.len() == PoolNote::MAX_READS {
            cut = true;
            break;
        }
        reads.push(*key);
    }
    // What the heap holds of the reads is what they are.
    reads.shrink_to_fit();
    PoolNote {
        reads,
        cut,
        seen_slot: old.seen_slot.max(new.seen_slot),
        ..old
    }
}

/// **A note seen for the first time**: its own reads, once each and at
/// most as many as a note holds.
pub(crate) fn fresh(n: &PoolNote) -> PoolNote {
    merged(
        PoolNote {
            reads: Vec::new(),
            cut: false,
            ..n.clone()
        },
        n,
    )
}

impl MemoryDirectory {
    /// A directory whose notes are the part `part` of `ledger`: [`PART`],
    /// or another memo the caller declared.
    pub fn new(ledger: Arc<Ledger>, part: PartId) -> MemoryDirectory {
        MemoryDirectory {
            ledger,
            part,
            notes: Mutex::new(Notes::default()),
        }
    }

    fn notes(&self) -> std::sync::MutexGuard<'_, Notes> {
        self.notes.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Directory for MemoryDirectory {
    fn pools_of(
        &self,
        mint: &Address,
        pair: Option<&Address>,
        out: &mut Vec<PoolNote>,
    ) -> Result<(), DirectoryError> {
        out.clear();
        let notes = self.notes();
        let Some(pools) = notes.mints.get(mint) else {
            return Ok(());
        };
        if pair.is_none() && pools.len() > BY_MINT {
            return Err(DirectoryError::ByPair {
                notes: pools.len() as u64,
            });
        }
        out.extend(
            pools
                .iter()
                .filter_map(|pool| notes.pools.get(pool))
                .filter(|n| pair.is_none_or(|other| n.mints.contains(other)))
                .cloned(),
        );
        Ok(())
    }

    /// Whole until it let a note go for room: what it let go is lost.
    fn pools_of_whole(
        &self,
        mint: &Address,
        out: &mut Vec<PoolNote>,
    ) -> Result<bool, DirectoryError> {
        self.pools_of(mint, None, out)?;
        Ok(self.notes().evicted == 0)
    }

    fn note(&self, n: &PoolNote) -> Result<(), DirectoryError> {
        let mut notes = self.notes();
        let new = match notes.remove(&n.pool) {
            Some(old) => {
                self.ledger.credit(self.part, 1, bytes_of(&old));
                merged(old, n)
            }
            None => fresh(n),
        };
        self.ledger.charge(self.part, 1, bytes_of(&new));
        notes.insert(new);
        let bound = self.ledger.bound(self.part);
        while notes.bytes > bound {
            let Some(&(_, pool)) = notes.seen.first() else {
                break;
            };
            if let Some(gone) = notes.remove(&pool) {
                self.ledger.evicted(self.part, 1, bytes_of(&gone));
                notes.evicted += 1;
            }
        }
        Ok(())
    }

    fn forget(&self, pool: &Address) -> Result<(), DirectoryError> {
        let mut notes = self.notes();
        if let Some(gone) = notes.remove(pool) {
            self.ledger.credit(self.part, 1, bytes_of(&gone));
        }
        Ok(())
    }

    fn stats(&self) -> DirectoryStats {
        let notes = self.notes();
        DirectoryStats {
            notes: notes.pools.len() as u64,
            bytes: notes.bytes,
            bound: self.ledger.bound(self.part),
            evicted: notes.evicted,
            cut: notes.cut,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use dad_venue::info::VenueId;

    fn key(label: &str) -> Address {
        let mut bytes = [0u8; 32];
        for (at, b) in label.bytes().take(32).enumerate() {
            bytes[at] = b;
        }
        Address::new_from_array(bytes)
    }

    fn note(pool: &str, mints: [&str; 2], reads: &[&str], seen_slot: u64) -> PoolNote {
        PoolNote::new(
            key(pool),
            VenueId(254),
            mints.map(key),
            reads.iter().map(|r| key(r)),
            seen_slot,
        )
    }

    /// A directory whose notes may take `bound` bytes.
    fn directory(bound: Option<u64>) -> (MemoryDirectory, Arc<Ledger>) {
        let spec = PartSpec {
            bound: Bound::Share {
                bps: 100,
                max: bound,
            },
            ..PART
        };
        let (ledger, parts) = Ledger::new(None, &[spec]).unwrap();
        let ledger = Arc::new(ledger);
        (MemoryDirectory::new(ledger.clone(), parts[0]), ledger)
    }

    fn pools(dir: &MemoryDirectory, mint: &str, pair: Option<&str>) -> Vec<PoolNote> {
        let mut out = vec![note("left over", ["x", "y"], &[], 0)];
        dir.pools_of(&key(mint), pair.map(key).as_ref(), &mut out)
            .unwrap();
        out
    }

    /// **A later row with an empty column loses no pool.** A pool seen again with fewer reads, or none, keeps every
    /// address it had and stays in its mints' lists, beside the mint's
    /// other pools.
    #[test]
    fn a_pool_seen_again_with_fewer_reads_loses_nothing() {
        let (dir, _) = directory(None);
        dir.note(&note(
            "pool one",
            ["coin", "sol"],
            &["vault a", "vault b"],
            10,
        ))
        .unwrap();
        dir.note(&note("pool two", ["coin", "usd"], &["vault c"], 11))
            .unwrap();
        // Seen again with an empty column.
        dir.note(&note("pool one", ["coin", "sol"], &[], 12))
            .unwrap();
        let listed = pools(&dir, "coin", None);
        assert_eq!(
            listed.iter().map(|n| n.pool).collect::<Vec<_>>(),
            [key("pool one"), key("pool two")]
        );
        assert_eq!(listed[0].reads, [key("vault a"), key("vault b")]);
        assert_eq!(listed[0].seen_slot, 12);
        // Seen again with one of its reads and one more: the union, in the
        // order said.
        dir.note(&note("pool one", ["coin", "sol"], &["vault b", "array"], 9))
            .unwrap();
        let listed = pools(&dir, "coin", Some("sol"));
        assert_eq!(listed.len(), 1);
        assert_eq!(
            listed[0].reads,
            [key("vault a"), key("vault b"), key("array")]
        );
        assert_eq!(listed[0].seen_slot, 12, "the latest slot it was seen at");
        assert_eq!(pools(&dir, "usd", None).len(), 1);
        // Seen again naming another mint: its venue and mints are as first
        // noted, and it stays in their lists.
        let mut other = note("pool one", ["coin", "usd"], &[], 13);
        other.venue = VenueId(253);
        dir.note(&other).unwrap();
        let listed = pools(&dir, "coin", Some("sol"));
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].mints, [key("coin"), key("sol")]);
        assert_eq!(listed[0].venue, VenueId(254));
        assert_eq!(listed[0].seen_slot, 13);
        assert_eq!(pools(&dir, "usd", None).len(), 1, "pool two alone");
        let stats = dir.stats();
        assert_eq!((stats.notes, stats.evicted, stats.cut), (2, 0, 0));
        assert_eq!(stats.bytes, 2 * NOTE_BYTES + 4 * READ_BYTES);
    }

    /// **Past its bound it keeps the freshest**: a hundred notes seen at
    /// slots in no order of their arrival, in room for ten. The ten seen
    /// latest stay, ninety are counted evicted, none refused, and the part
    /// holds what it says.
    #[test]
    fn past_its_bound_the_notes_keep_the_freshest() {
        let one = NOTE_BYTES + READ_BYTES;
        let (dir, ledger) = directory(Some(10 * one));
        for n in 0..100u64 {
            // Slots 0 to 99, each once, in no order of `n`.
            let slot = (n * 37) % 100;
            dir.note(&note(
                &format!("pool {n}"),
                ["coin", &format!("mint {n}")],
                &[&format!("vault {n}")],
                slot,
            ))
            .unwrap();
        }
        let mut out = Vec::new();
        dir.pools_of(&key("coin"), None, &mut out).unwrap();
        let mut slots: Vec<u64> = out.iter().map(|n| n.seen_slot).collect();
        slots.sort_unstable();
        assert_eq!(slots, (90..100).collect::<Vec<_>>());
        let stats = dir.stats();
        assert_eq!(
            (stats.notes, stats.bytes, stats.bound, stats.evicted),
            (10, 10 * one, 10 * one, 90)
        );
        let report = ledger.report();
        let part = report.part("cold.notes").unwrap();
        assert_eq!((part.entries, part.bytes), (10, 10 * one));
        assert_eq!((part.evicted, part.evicted_bytes), (90, 90 * one));
        assert_eq!(part.refused, 0);

        // A pool seen again at a fresh slot is kept; the least fresh goes.
        dir.note(&note("pool 1", ["coin", "mint 1"], &["vault 1"], 100))
            .unwrap();
        dir.pools_of(&key("coin"), None, &mut out).unwrap();
        assert!(out.iter().any(|n| n.pool == key("pool 1")));
        assert_eq!(out.iter().map(|n| n.seen_slot).min(), Some(91));
        // A note less fresh than all the others is the one that goes.
        dir.note(&note("late", ["coin", "old"], &["vault"], 5))
            .unwrap();
        assert!(pools(&dir, "old", None).is_empty());
        assert_eq!(dir.stats().evicted, 92);
    }

    #[test]
    fn a_hub_is_read_by_pair_and_a_pool_forgotten_leaves_every_list() {
        let (dir, _) = directory(None);
        for n in 0..=BY_MINT {
            dir.note(&note(
                &format!("pool {n}"),
                ["hub", &format!("coin {n}")],
                &[],
                1,
            ))
            .unwrap();
        }
        let mut out = vec![note("left over", ["x", "y"], &[], 0)];
        assert_eq!(
            dir.pools_of(&key("hub"), None, &mut out),
            Err(DirectoryError::ByPair {
                notes: BY_MINT as u64 + 1
            })
        );
        assert!(out.is_empty(), "nothing written");
        let listed = pools(&dir, "hub", Some("coin 7"));
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].pool, key("pool 7"));
        assert_eq!(pools(&dir, "coin 7", None).len(), 1);
        // In the order of the pools' addresses.
        dir.note(&note("pool 0b", ["coin 7", "z"], &[], 1)).unwrap();
        let listed = pools(&dir, "coin 7", None);
        assert_eq!(
            listed.iter().map(|n| n.pool).collect::<Vec<_>>(),
            [key("pool 0b"), key("pool 7")]
        );

        dir.forget(&key("pool 7")).unwrap();
        dir.forget(&key("never noted")).unwrap();
        assert!(pools(&dir, "hub", Some("coin 7")).is_empty());
        assert_eq!(pools(&dir, "coin 7", None).len(), 1);
        let mut out = Vec::new();
        dir.pools_of(&key("hub"), None, &mut out).unwrap();
        assert_eq!(out.len(), BY_MINT);
        assert!(pools(&dir, "nobody's", None).is_empty());
        assert_eq!(dir.stats().notes, BY_MINT as u64 + 1);
    }

    #[test]
    fn reads_merged_past_the_most_a_note_holds_are_cut() {
        let (dir, _) = directory(None);
        let first: Vec<String> = (0..200).map(|n| format!("first {n}")).collect();
        let more: Vec<String> = (0..100).map(|n| format!("more {n}")).collect();
        let reads = |list: &[String]| list.iter().map(|s| key(s)).collect::<Vec<_>>();
        dir.note(&PoolNote::new(
            key("pool"),
            VenueId(254),
            [key("a"), key("b")],
            reads(&first),
            1,
        ))
        .unwrap();
        assert_eq!(dir.stats().cut, 0);
        dir.note(&PoolNote::new(
            key("pool"),
            VenueId(254),
            [key("a"), key("b")],
            reads(&more),
            2,
        ))
        .unwrap();
        let held = pools(&dir, "a", None);
        assert_eq!(held[0].reads.len(), PoolNote::MAX_READS);
        assert!(held[0].cut);
        assert_eq!(&held[0].reads[..200], &reads(&first)[..]);
        assert_eq!(&held[0].reads[200..], &reads(&more)[..56]);
        assert_eq!(dir.stats().cut, 1);
    }
}
