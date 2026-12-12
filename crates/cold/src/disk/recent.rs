//! **What the logs say since the base**: an operation a pool, folded in
//! the order the logs said them, and the part of it held in memory
//! (`cold.recent`), one part a log.
//!
//! Each log's operations are held apart ([`Part`]): what a log's run
//! holds once it is made is let go as a whole part, one entry of a map
//! with no walk of what it held, and a lookup folds the parts over the
//! base and the runs in the order of their logs. Past the part's bound the
//! least fresh operation of any log goes; a log one of whose operations
//! went makes every lookup not whole ([`Recent::whole`]) until its run is
//! made.

use std::collections::{BTreeMap, BTreeSet};

use dad_source::PoolNote;
use dad_venue::Address;

use super::record::Said;
use crate::memory::{fresh, merged};

/// **What the logs say of one pool**, over what the base holds of it.
/// The note is boxed: a pool forgotten takes no more than the pointer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Op {
    /// Noted, seen again or not: merged with the base's note of it.
    Merge(Box<PoolNote>),
    /// Forgotten, then noted: this note, whatever the base holds.
    Replace(Box<PoolNote>),
    /// Forgotten.
    Gone,
}

impl Op {
    /// The operation after `was`, once `n` is noted.
    pub fn noted(was: Option<Op>, n: &PoolNote) -> Op {
        match was {
            None => Op::Merge(Box::new(fresh(n))),
            Some(Op::Merge(old)) => Op::Merge(Box::new(merged(*old, n))),
            Some(Op::Replace(old)) => Op::Replace(Box::new(merged(*old, n))),
            Some(Op::Gone) => Op::Replace(Box::new(fresh(n))),
        }
    }

    /// **The note of the pool**, this over what the base holds of it.
    pub fn over(&self, base: Option<PoolNote>) -> Option<PoolNote> {
        match (self, base) {
            (Op::Merge(n), Some(base)) => Some(merged(base, n)),
            (Op::Merge(n) | Op::Replace(n), _) => Some((**n).clone()),
            (Op::Gone, _) => None,
        }
    }

    pub fn note(&self) -> Option<&PoolNote> {
        match self {
            Op::Merge(n) | Op::Replace(n) => Some(n),
            Op::Gone => None,
        }
    }

    /// The reads its note holds, which the heap holds apart.
    pub fn reads(&self) -> u64 {
        self.note().map_or(0, |n| n.reads.capacity() as u64)
    }
}

/// **What an operation held in memory is charged at**: its entry in the
/// map of pools, its age, and each of its note's two mints in the map by
/// mint, each twice (what a node of a tree holds of an entry at most, half
/// full); its note, boxed; 32 bytes a read.
pub const ENTRY_BYTES: u64 = 2
    * (std::mem::size_of::<(Address, Entry)>()
        + std::mem::size_of::<(u64, Address)>()
        + 2 * std::mem::size_of::<(Address, Address)>()) as u64;
/// What a note's box holds beside its reads.
pub const NOTE_BOX: u64 = std::mem::size_of::<PoolNote>() as u64;

/// The bytes an operation held is charged at.
pub fn bytes_of(op: &Op) -> u64 {
    match op {
        Op::Gone => ENTRY_BYTES,
        _ => ENTRY_BYTES + NOTE_BOX + 32 * op.reads(),
    }
}

/// **The logs folded**, with no bound: what a merge reads from the files.
#[derive(Default)]
pub(crate) struct Fold {
    pub pools: BTreeMap<Address, Op>,
}

impl Fold {
    pub fn apply(&mut self, said: Said) {
        match said {
            Said::Note(_, n) => {
                let was = self.pools.remove(&n.pool);
                self.pools.insert(n.pool, Op::noted(was, &n));
            }
            Said::Forget(pool) => {
                self.pools.insert(pool, Op::Gone);
            }
        }
    }
}

pub(crate) struct Entry {
    op: Op,
    /// How fresh it is: its note's slot, or for a pool forgotten the
    /// freshest slot seen when it was.
    fresh: u64,
}

/// **One log's operations** held in memory.
#[derive(Default)]
pub(crate) struct Part {
    pools: BTreeMap<Address, Entry>,
    /// The notes held, by mint.
    mints: BTreeSet<(Address, Address)>,
    seen: BTreeSet<(u64, Address)>,
    bytes: u64,
    notes: u64,
    cut: u64,
    /// Operations of this log let go for room: what it says is in its file
    /// alone until the merge that folds it.
    evicted: u64,
}

impl Part {
    fn take(&mut self, pool: &Address) -> Option<Entry> {
        let entry = self.pools.remove(pool)?;
        self.seen.remove(&(entry.fresh, *pool));
        if let Some(n) = entry.op.note() {
            for mint in n.mints {
                self.mints.remove(&(mint, *pool));
            }
            self.notes -= 1;
            self.cut -= u64::from(n.cut);
        }
        self.bytes -= bytes_of(&entry.op);
        Some(entry)
    }

    fn put(&mut self, pool: Address, op: Op, fresh: u64) -> u64 {
        if let Some(n) = op.note() {
            for mint in n.mints {
                self.mints.insert((mint, pool));
            }
            self.notes += 1;
            self.cut += u64::from(n.cut);
        }
        let bytes = bytes_of(&op);
        self.bytes += bytes;
        self.seen.insert((fresh, pool));
        self.pools.insert(pool, Entry { op, fresh });
        bytes
    }

    /// Its entries and bytes.
    pub fn held(&self) -> (u32, u64) {
        (self.pools.len() as u32, self.bytes)
    }
}

/// **The logs' operations held in memory**, a part a log, least fresh
/// first to go.
#[derive(Default)]
pub(crate) struct Recent {
    parts: BTreeMap<u64, Part>,
    latest: u64,
    pub bytes: u64,
    pub notes: u64,
    pub cut: u64,
    entries: u64,
}

/// A change of what [`Recent`] holds: bytes let go, and bytes taken.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Moved {
    pub freed: (u32, u64),
    pub taken: (u32, u64),
}

impl Recent {
    /// **What log `log` says**, folded over what that log said of the pool
    /// before.
    pub fn apply(&mut self, said: &Said, log: u64) -> Moved {
        let pool = match said {
            Said::Note(_, n) => n.pool,
            Said::Forget(pool) => *pool,
        };
        let part = self.parts.entry(log).or_default();
        let mut moved = Moved::default();
        let (notes, cut) = (part.notes, part.cut);
        let was = part.take(&pool).map(|e| {
            moved.freed = (1, bytes_of(&e.op));
            e.op
        });
        let op = match said {
            Said::Note(_, n) => Op::noted(was, n),
            Said::Forget(_) => Op::Gone,
        };
        let fresh = op.note().map_or(self.latest, |n| n.seen_slot);
        self.latest = self.latest.max(fresh);
        moved.taken = (1, part.put(pool, op, fresh));
        self.notes = self.notes + part.notes - notes;
        self.cut = self.cut + part.cut - cut;
        self.bytes = self.bytes + moved.taken.1 - moved.freed.1;
        self.entries = self.entries + 1 - u64::from(moved.freed.0);
        moved
    }

    /// **The least fresh let go**, of any log, until it holds at most
    /// `bound` bytes: each let go, its bytes.
    pub fn evict_to(&mut self, bound: u64) -> Vec<u64> {
        let mut gone = Vec::new();
        while self.bytes > bound {
            let least = self
                .parts
                .iter()
                .filter_map(|(log, part)| part.seen.first().map(|s| (*s, *log)))
                .min();
            let Some(((_, pool), log)) = least else {
                break;
            };
            let Some(part) = self.parts.get_mut(&log) else {
                break;
            };
            let (notes, cut) = (part.notes, part.cut);
            if let Some(e) = part.take(&pool) {
                let bytes = bytes_of(&e.op);
                part.evicted += 1;
                self.notes = self.notes + part.notes - notes;
                self.cut = self.cut + part.cut - cut;
                self.bytes -= bytes;
                self.entries -= 1;
                gone.push(bytes);
            }
        }
        gone
    }

    /// **Takes what log `n` said**, now in its run: one entry of the map
    /// of parts, nothing walked. The caller drops what it takes where no
    /// lock is held.
    pub fn take(&mut self, n: u64) -> Option<Part> {
        let part = self.parts.remove(&n)?;
        self.bytes -= part.bytes;
        self.notes -= part.notes;
        self.cut -= part.cut;
        self.entries -= part.pools.len() as u64;
        Some(part)
    }

    /// Whether log `n`'s part let an operation go for room.
    pub fn evicted_in(&self, n: u64) -> bool {
        self.parts.get(&n).is_some_and(|part| part.evicted > 0)
    }

    /// **What the logs say of `pool`**, in the order of the logs.
    pub fn ops<'a>(&'a self, pool: &'a Address) -> impl Iterator<Item = &'a Op> + 'a {
        self.parts
            .values()
            .filter_map(move |part| part.pools.get(pool).map(|e| &e.op))
    }

    /// **`base` with what the logs say of `pool` over it**, in order.
    pub fn over(&self, pool: &Address, base: Option<PoolNote>) -> Option<PoolNote> {
        let mut now = base;
        for op in self.ops(pool) {
            now = op.over(now);
        }
        now
    }

    /// Whether a log says anything of `pool`.
    pub fn says(&self, pool: &Address) -> bool {
        self.ops(pool).next().is_some()
    }

    /// The pools a log holds a note of under `mint`, once each, in their
    /// order.
    pub fn pools_of(&self, mint: &Address) -> BTreeSet<Address> {
        let from = (*mint, Address::new_from_array([0; 32]));
        let mut out = BTreeSet::new();
        for part in self.parts.values() {
            out.extend(
                part.mints
                    .range(from..)
                    .take_while(|(m, _)| m == mint)
                    .map(|(_, pool)| *pool),
            );
        }
        out
    }

    /// **Whether it holds every operation of every log not merged**: no
    /// log's was let go for room.
    pub fn whole(&self) -> bool {
        self.parts.values().all(|part| part.evicted == 0)
    }

    /// How many operations it holds, of every log.
    pub fn len(&self) -> u64 {
        self.entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use dad_venue::info::VenueId;

    fn note(pool: u8, slot: u64) -> PoolNote {
        PoolNote::new(
            Address::new_from_array([pool; 32]),
            VenueId(1),
            [
                Address::new_from_array([200; 32]),
                Address::new_from_array([201; 32]),
            ],
            [Address::new_from_array([pool ^ 0x80; 32])],
            slot,
        )
    }

    /// **The least fresh goes first, of any log**: notes at slots in no
    /// order of their logs, in room for four; the four freshest stay,
    /// whichever log said them, and every lookup is not whole until the
    /// logs that lost one are merged.
    ///
    /// Red (the freshest let go first): the freshest are gone.
    #[test]
    fn past_its_bound_the_least_fresh_of_any_log_goes() {
        let mut recent = Recent::default();
        let slots = [7u64, 2, 9, 4, 1, 8, 3, 6, 5, 0];
        for (at, slot) in slots.iter().enumerate() {
            recent.apply(&Said::Note(1, note(at as u8, *slot)), 1 + at as u64 / 5);
        }
        assert!(recent.whole());
        let one = bytes_of(&Op::Merge(Box::new(fresh(&note(0, 0)))));
        let gone = recent.evict_to(4 * one);
        assert_eq!(gone.len(), 6);
        let mut kept: Vec<u64> = recent
            .pools_of(&Address::new_from_array([200; 32]))
            .iter()
            .filter_map(|p| recent.over(p, None))
            .map(|n| n.seen_slot)
            .collect();
        kept.sort_unstable();
        assert_eq!(kept, [6, 7, 8, 9]);
        assert!(!recent.whole());
        // The logs made runs, their parts go whole, and what is held is
        // whole.
        assert!(recent.evicted_in(1));
        assert!(recent.take(1).is_some() && recent.take(2).is_some());
        assert_eq!((recent.len(), recent.bytes, recent.notes), (0, 0, 0));
        assert!(recent.whole());
    }
}
