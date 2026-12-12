//! **The addresses of a pool's tick arrays, derived once and kept.**
//!
//! An array's address is derived from the pool's and the array's first
//! tick, written as text. A derivation costs tens of microseconds, many
//! times a quote: a pool that derived its three arrays at every quote
//! would spend nearly all of its time there. So the arrays around the
//! pool's price are a window of slots, filled the first time a walk comes
//! to each, and the window goes with the pool from one state of its
//! account to the next ([`Pool::reopen`](dad_venue::Pool::reopen)).
//!
//! A slot holds the address and its bump: the bump says how many
//! addresses the program tries when it derives the array itself, which is
//! what a leg's compute is declared on.
//!
//! A slot is written once, by whoever comes to it first, and read without
//! waiting: a reader that finds it being written derives the address
//! itself, which is the same address. Nothing a pool answers depends on
//! what is kept.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use dad_venue::Address;

/// How far the price may move from the window's centre, in arrays, before
/// the window is laid again around it.
const DRIFT: i32 = 4;

/// How far the window reaches under its centre: the two arrays a swap
/// walks under the one the price is in, and the drift.
const UNDER: i32 = 2 + DRIFT;

/// How far it reaches over its centre: the three arrays a swap walks over
/// the one the price is in, where the price is at the end of its array,
/// and the drift.
const OVER: i32 = 3 + DRIFT;

/// The slots of a window: a bit each in a word.
const SLOTS: usize = (UNDER + OVER + 1) as usize;
const _: () = assert!(SLOTS <= u64::BITS as usize);

/// The addresses kept for one pool: those of the arrays from [`UNDER`]
/// under `centre` to [`OVER`] over it, by the array's index (its first
/// tick over `span`, the ticks an array of the pool spans).
///
/// A slot is taken by the first call that sets its bit in `taken`; that
/// call alone writes its five words, and then sets its bit in `ready`. A
/// reader that finds the bit in `ready` reads words that were written
/// before the bit was: the bit is set with `Release` and read with
/// `Acquire`, and every write to `ready` is one read-modify-write that
/// sets a bit and clears none, so a reader that sees a bit is after the
/// call that set it, whichever call wrote the value it read.
#[derive(Debug)]
pub(crate) struct Kept {
    centre: i32,
    span: i32,
    taken: AtomicU64,
    ready: AtomicU64,
    /// The address in four words, and its bump.
    words: [[AtomicU64; 5]; SLOTS],
}

impl Kept {
    /// An empty window around the array of index `centre`, for arrays of
    /// `span` ticks.
    pub(crate) fn around(centre: i32, span: i32) -> Kept {
        Kept {
            centre,
            span,
            taken: AtomicU64::new(0),
            ready: AtomicU64::new(0),
            words: std::array::from_fn(|_| std::array::from_fn(|_| AtomicU64::new(0))),
        }
    }

    /// The array index of slot `at`.
    fn index_of(&self, at: usize) -> i64 {
        i64::from(self.centre) - i64::from(UNDER) + at as i64
    }

    /// The slot of the array of index `index`, where the window reaches
    /// it.
    fn slot(&self, index: i32) -> Option<usize> {
        let at = i64::from(index) - i64::from(self.centre) + i64::from(UNDER);
        usize::try_from(at).ok().filter(|at| *at < SLOTS)
    }

    fn get(&self, at: usize) -> Option<(Address, u8)> {
        if self.ready.load(Ordering::Acquire) & (1 << at) == 0 {
            return None;
        }
        let slot = &self.words[at];
        let mut bytes = [0u8; 32];
        for (chunk, word) in bytes.as_chunks_mut::<8>().0.iter_mut().zip(slot) {
            *chunk = word.load(Ordering::Relaxed).to_le_bytes();
        }
        // The fifth word is a bump: a byte.
        let bump = slot[4].load(Ordering::Relaxed) as u8;
        Some((Address::new_from_array(bytes), bump))
    }

    /// Keeps `key` and its bump in a slot nobody took. A slot somebody
    /// else took is left alone: what it holds, or is about to, is the same
    /// address.
    fn set(&self, at: usize, key: &Address, bump: u8) {
        let bit = 1 << at;
        if self.taken.fetch_or(bit, Ordering::Relaxed) & bit != 0 {
            return;
        }
        let slot = &self.words[at];
        for (chunk, word) in key.as_array().as_chunks::<8>().0.iter().zip(slot) {
            word.store(u64::from_le_bytes(*chunk), Ordering::Relaxed);
        }
        slot[4].store(u64::from(bump), Ordering::Relaxed);
        self.ready.fetch_or(bit, Ordering::Release);
    }

    /// The address kept for the array of index `index`, and its bump.
    pub(crate) fn array(&self, index: i32) -> Option<(Address, u8)> {
        self.get(self.slot(index)?)
    }

    /// Keeps the address of the array of index `index` and its bump,
    /// where the window reaches it.
    pub(crate) fn keep(&self, index: i32, key: &Address, bump: u8) {
        if let Some(at) = self.slot(index) {
            self.set(at, key, bump);
        }
    }

    /// Whether the window holds any address yet.
    pub(crate) fn holds_any(&self) -> bool {
        self.ready.load(Ordering::Acquire) != 0
    }

    /// **The window for the pool priced in the array of index `centre`,
    /// its arrays `span` ticks each**: this one while the price is within
    /// [`DRIFT`] arrays of where it was laid, and otherwise a new one
    /// around the price, with every address this one holds that the new
    /// one reaches. An index names another array under another span: a
    /// window for another span starts empty.
    pub(crate) fn at(self: &Arc<Kept>, centre: i32, span: i32) -> Arc<Kept> {
        if span != self.span {
            return Arc::new(Kept::around(centre, span));
        }
        if (i64::from(centre) - i64::from(self.centre)).abs() <= i64::from(DRIFT) {
            return Arc::clone(self);
        }
        let laid = Kept::around(centre, span);
        for at in 0..SLOTS {
            let (Some((key, bump)), Ok(index)) = (self.get(at), i32::try_from(self.index_of(at)))
            else {
                continue;
            };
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

    /// **A window holds the arrays within its reach of the centre, and no
    /// other**: six under it, the centre, seven over it.
    #[test]
    fn a_window_holds_the_arrays_within_its_reach() {
        assert_eq!((DRIFT, UNDER, OVER, SLOTS), (4, 6, 7, 14));
        assert_eq!(std::mem::size_of::<Kept>(), 8 + 16 + 14 * 40);
        for centre in [0, -7, 1_000, i32::MIN, i32::MAX, i32::MIN + 6, i32::MAX - 7] {
            let kept = Kept::around(centre, 88);
            let reached = |index: i64| (-6..=7).contains(&(index - i64::from(centre)));
            for offset in -12i64..=12 {
                let Ok(index) = i32::try_from(i64::from(centre) + offset) else {
                    continue;
                };
                assert_eq!(kept.array(index), None, "{centre} {offset}: empty");
                kept.keep(index, &key(index), bump(index));
                let held = reached(i64::from(index)).then(|| (key(index), bump(index)));
                assert_eq!(kept.array(index), held, "{centre} {offset}");
            }
        }
    }

    /// **A slot keeps the first address it is given**, whole and with its
    /// bump, and its neighbours nothing of it.
    #[test]
    fn a_slot_keeps_the_first_address_it_is_given() {
        let kept = Kept::around(5, 88);
        let first = Address::new_from_array(std::array::from_fn(|i| 0xa0 + i as u8));
        kept.keep(5, &first, 251);
        kept.keep(5, &key(9), 7);
        assert_eq!(kept.array(5), Some((first, 251)));
        assert_eq!(kept.array(4), None);
        assert_eq!(kept.array(6), None);
        // Every slot its own words: the last one, and the first; a bump of
        // every byte's width.
        kept.keep(12, &key(12), 255);
        kept.keep(-1, &key(-1), 0);
        assert_eq!(kept.array(12), Some((key(12), 255)));
        assert_eq!(kept.array(-1), Some((key(-1), 0)));
        assert_eq!(kept.array(5), Some((first, 251)));
    }

    /// **The window goes with the price**: the same one while the price is
    /// within four arrays of where it was laid, and past that a new one
    /// around the price, holding what the old one had of the arrays it
    /// reaches and nothing of the others. Under another span it starts
    /// empty, wherever the price is.
    #[test]
    fn the_window_goes_with_the_price() {
        let kept = Arc::new(Kept::around(100, 88));
        for index in 94..=107 {
            kept.keep(index, &key(index), bump(index));
        }
        for centre in 96..=104 {
            assert!(Arc::ptr_eq(&kept.at(centre, 88), &kept), "{centre}");
        }
        for (centre, shared) in [
            (105, 99..=107),
            (95, 94..=102),
            (112, 106..=107),
            (88, 94..=95),
        ] {
            let laid = kept.at(centre, 88);
            assert!(!Arc::ptr_eq(&laid, &kept), "{centre}");
            for index in centre - 12..centre + 12 {
                let held = shared.contains(&index).then(|| (key(index), bump(index)));
                assert_eq!(laid.array(index), held, "{centre}: {index}");
            }
            // The old window is as it was.
            assert_eq!(kept.array(94), Some((key(94), bump(94))));
        }
        // Another span: the same indices are other arrays.
        for (centre, span) in [(100, 176), (100, 0), (105, 5_632)] {
            let other = kept.at(centre, span);
            assert!(!Arc::ptr_eq(&other, &kept));
            assert!((centre - 12..centre + 12).all(|index| other.array(index).is_none()));
            assert!(Arc::ptr_eq(&other.at(centre, span), &other));
        }
        // Far enough, nothing is shared; at the ends of the scale nothing
        // overflows.
        assert_eq!(kept.at(1_000, 88).array(1_000), None);
        let low = Arc::new(Kept::around(i32::MIN + 9, 88));
        low.keep(i32::MIN + 4, &key(1), 9);
        assert_eq!(low.at(i32::MIN, 88).array(i32::MIN + 4), Some((key(1), 9)));
        let high = Arc::new(Kept::around(i32::MAX - 9, 88));
        high.keep(i32::MAX - 3, &key(2), 8);
        assert_eq!(high.at(i32::MAX, 88).array(i32::MAX - 3), Some((key(2), 8)));
    }

    /// **Many threads on one window agree**: each reads either nothing or
    /// the address with its bump, never a part of one, and what a thread
    /// kept or found kept is there for all when they are done. Six hundred
    /// fresh windows, four threads let go together on each, every thread
    /// reading and keeping the same few slots in an order of its own: the
    /// first write of a slot is where a part of an address could be read.
    #[test]
    fn many_threads_on_one_window_agree() {
        const THREADS: usize = 4;
        for round in 0..600i32 {
            let kept = Kept::around(round, 88);
            let start = std::sync::Barrier::new(THREADS);
            let slots = [round - 6, round - 1, round, round + 7];
            std::thread::scope(|scope| {
                for thread in 0..THREADS {
                    let (kept, start) = (&kept, &start);
                    scope.spawn(move || {
                        start.wait();
                        for turn in 0..slots.len() {
                            let index = slots[(turn + thread) % slots.len()];
                            for other in slots {
                                if let Some(read) = kept.array(other) {
                                    assert_eq!(read, (key(other), bump(other)));
                                }
                            }
                            kept.keep(index, &key(index), bump(index));
                        }
                    });
                }
            });
            for index in slots {
                assert_eq!(kept.array(index), Some((key(index), bump(index))));
            }
        }
    }
}
