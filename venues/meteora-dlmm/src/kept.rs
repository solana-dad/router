//! **The addresses of a pair's bin arrays, derived once and kept.**
//!
//! An array's address is derived from the pair's and the array's index. A
//! derivation costs tens of microseconds, many times a quote: a pair that
//! derived its arrays at every quote would spend nearly all of its time
//! there. A swap goes from an array with liquidity to the next one with
//! liquidity, however far, so the arrays a pair's swaps come to are not a
//! window around its price: they are kept by their index, in a table of
//! slots filled the first time a walk comes to each, and the table goes
//! with the pair from one state of its account to the next
//! ([`Pool::reopen`](dad_venue::Pool::reopen)).
//!
//! A slot holds the index, the address and its bump: the bump says how
//! many addresses the program would try to derive it, which is not what a
//! swap does (it is handed the array), and is kept for the tests that
//! check the address.
//!
//! A slot is written once, by whoever takes it first, and read without
//! waiting: a reader that finds nothing derives the address itself, which
//! is the same address. Nothing a pair answers depends on what is kept.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

use dad_venue::Address;

/// The slots of a table: a bit each in a word.
const SLOTS: usize = 16;
/// Every slot taken.
const FULL: u32 = (1 << SLOTS) - 1;

/// The addresses kept for one pair, by the index of their array.
///
/// A slot is taken by the first call that sets its bit in `taken`; that
/// call alone writes its six words, and then sets its bit in `ready`. A
/// reader that finds the bit in `ready` reads words that were written
/// before the bit was: the bit is set with `Release` and read with
/// `Acquire`, and every write to `ready` is one read-modify-write that
/// sets a bit and clears none.
#[derive(Debug)]
pub(crate) struct Kept {
    taken: AtomicU32,
    ready: AtomicU32,
    /// The address in four words, the index, the bump.
    words: [[AtomicU64; 6]; SLOTS],
}

impl Kept {
    /// A table with nothing kept.
    pub(crate) fn empty() -> Kept {
        Kept {
            taken: AtomicU32::new(0),
            ready: AtomicU32::new(0),
            words: std::array::from_fn(|_| std::array::from_fn(|_| AtomicU64::new(0))),
        }
    }

    /// The index, the address and the bump of slot `at`, once it is ready.
    fn get(&self, ready: u32, at: usize) -> Option<(i32, Address, u8)> {
        if ready & (1 << at) == 0 {
            return None;
        }
        let slot = &self.words[at];
        let mut bytes = [0u8; 32];
        for (chunk, word) in bytes.as_chunks_mut::<8>().0.iter_mut().zip(slot) {
            *chunk = word.load(Ordering::Relaxed).to_le_bytes();
        }
        // The fifth word holds an i32, the sixth a byte.
        let index = slot[4].load(Ordering::Relaxed) as u32 as i32;
        let bump = slot[5].load(Ordering::Relaxed) as u8;
        Some((index, Address::new_from_array(bytes), bump))
    }

    /// The address kept for the array of index `index`, and its bump.
    pub(crate) fn array(&self, index: i32) -> Option<(Address, u8)> {
        let ready = self.ready.load(Ordering::Acquire);
        (0..SLOTS)
            .filter_map(|at| self.get(ready, at))
            .find(|(kept, _, _)| *kept == index)
            .map(|(_, key, bump)| (key, bump))
    }

    /// Keeps the address of the array of index `index` and its bump in a
    /// slot nobody took, where one is left.
    pub(crate) fn keep(&self, index: i32, key: &Address, bump: u8) {
        let mut taken = self.taken.load(Ordering::Relaxed);
        let bit = loop {
            let free = !taken & FULL;
            if free == 0 {
                return;
            }
            let bit = free.isolate_lowest_one();
            match self.taken.compare_exchange_weak(
                taken,
                taken | bit,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break bit,
                Err(now) => taken = now,
            }
        };
        let slot = &self.words[bit.trailing_zeros() as usize];
        for (chunk, word) in key.as_array().as_chunks::<8>().0.iter().zip(slot) {
            word.store(u64::from_le_bytes(*chunk), Ordering::Relaxed);
        }
        slot[4].store(u64::from(index as u32), Ordering::Relaxed);
        slot[5].store(u64::from(bump), Ordering::Relaxed);
        self.ready.fetch_or(bit, Ordering::Release);
    }

    /// **The table for the pair at its next state, its price in the array
    /// of index `centre`**: this one while it has a slot left, and once it
    /// is full a new one with the half of its addresses nearest the price.
    pub(crate) fn at(self: &Arc<Kept>, centre: i32) -> Arc<Kept> {
        if self.taken.load(Ordering::Relaxed) != FULL {
            return Arc::clone(self);
        }
        let ready = self.ready.load(Ordering::Acquire);
        let mut held: [Option<(i32, Address, u8)>; SLOTS] =
            std::array::from_fn(|at| self.get(ready, at));
        held.sort_unstable_by_key(|slot| {
            slot.map_or(u64::MAX, |(index, _, _)| {
                (i64::from(index) - i64::from(centre)).unsigned_abs()
            })
        });
        let laid = Kept::empty();
        for (index, key, bump) in held.into_iter().take(SLOTS / 2).flatten() {
            laid.keep(index, &key, bump);
        }
        Arc::new(laid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: i32) -> Address {
        let mut bytes = [0u8; 32];
        bytes[..4].copy_from_slice(&n.to_le_bytes());
        bytes[28..].copy_from_slice(&n.to_be_bytes());
        Address::new_from_array(bytes)
    }

    fn bump(n: i32) -> u8 {
        (n as u8).wrapping_mul(7).wrapping_add(3)
    }

    /// **A table keeps what it is given, by index, while it has room**:
    /// sixteen arrays of any index, negative ones and the ends of an i32
    /// included, and nothing past them.
    #[test]
    fn a_table_keeps_sixteen_arrays_by_index() {
        assert_eq!(std::mem::size_of::<Kept>(), 8 + 16 * 48);
        let kept = Kept::empty();
        let indices = [
            0,
            -1,
            1,
            -94,
            6_337,
            -6_338,
            i32::MIN,
            i32::MAX,
            5,
            6,
            7,
            8,
            9,
            10,
            11,
            12,
        ];
        for &i in &indices {
            assert_eq!(kept.array(i), None);
            kept.keep(i, &key(i), bump(i));
            assert_eq!(kept.array(i), Some((key(i), bump(i))), "{i}");
        }
        kept.keep(13, &key(13), 1);
        assert_eq!(kept.array(13), None);
        for &i in &indices {
            assert_eq!(kept.array(i), Some((key(i), bump(i))), "{i}");
        }
    }

    /// **The table goes with the pair**: the same one while it has room,
    /// and once full a new one with the eight arrays nearest the price.
    #[test]
    fn the_table_goes_with_the_pair() {
        let kept = Arc::new(Kept::empty());
        for i in 0..15 {
            kept.keep(i * 10, &key(i * 10), bump(i));
        }
        assert!(Arc::ptr_eq(&kept.at(0), &kept));
        kept.keep(1_000, &key(1_000), 9);
        let laid = kept.at(72);
        assert!(!Arc::ptr_eq(&laid, &kept));
        // Nearest 72: 70, 80, 60, 90, 50, 100, 40, 110.
        for i in [40, 50, 60, 70, 80, 90, 100, 110] {
            assert!(laid.array(i).is_some(), "{i}");
        }
        for i in [0, 10, 20, 30, 120, 130, 140, 1_000] {
            assert_eq!(laid.array(i), None, "{i}");
        }
        assert_eq!(laid.array(70), Some((key(70), bump(7))));
        // The old table is as it was.
        assert_eq!(kept.array(1_000), Some((key(1_000), 9)));
        assert!(Arc::ptr_eq(&laid.at(0), &laid));
    }

    /// **Many threads on one table agree**: each reads either nothing or
    /// the address with its bump, never a part of one, and what a thread
    /// kept or found kept is there for all when they are done.
    #[test]
    fn many_threads_on_one_table_agree() {
        const THREADS: usize = 4;
        for round in 0..600i32 {
            let kept = Kept::empty();
            let start = std::sync::Barrier::new(THREADS);
            let indices = [round - 6, round - 1, round, round + 7];
            std::thread::scope(|scope| {
                for thread in 0..THREADS {
                    let (kept, start) = (&kept, &start);
                    scope.spawn(move || {
                        start.wait();
                        for turn in 0..indices.len() {
                            let index = indices[(turn + thread) % indices.len()];
                            for other in indices {
                                if let Some(read) = kept.array(other) {
                                    assert_eq!(read, (key(other), bump(other)));
                                }
                            }
                            if kept.array(index).is_none() {
                                kept.keep(index, &key(index), bump(index));
                            }
                        }
                    });
                }
            });
            for index in indices {
                assert_eq!(kept.array(index), Some((key(index), bump(index))));
            }
        }
    }
}
