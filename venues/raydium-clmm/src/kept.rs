//! **The addresses of a pool's tick arrays, derived once and kept.**
//!
//! An array's address is derived from the pool's and the array's first
//! tick. A derivation costs tens of microseconds, twenty times a quote of
//! one turn: a pool that derived the same arrays at every quote would spend
//! nearly all of its time there. So the arrays around the pool's price are
//! a window of slots, filled the first time a walk comes to each, and the
//! window goes with the pool from one state of its account to the next
//! ([`Pool::reopen`](dad_venue::Pool::reopen)).
//!
//! A pool whose ranges lie far apart has its initialized arrays hundreds
//! of indices from one another, past the window: a walk comes to the same
//! few of them quote after quote. Those are kept in a few slots more,
//! each with its array's index ([`FAR`]), the first that walks come to.
//! An array neither reaches is derived by every walk that comes to it.
//!
//! A slot is written once, by whoever comes to it first, and read without
//! waiting: a reader that finds it being written derives the address
//! itself, which is the same address. Nothing a pool answers depends on
//! what is kept.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use dad_venue::Address;

use crate::pool::ARRAYS_MOST;

/// How far the price may move from the window's centre, in arrays, before
/// the window is laid again around it.
const DRIFT: i32 = 4;

/// How far the window reaches under its centre: the most arrays a leg
/// names and the drift, so that a walk of neighbouring arrays stays inside
/// wherever the price is between two layings. Over the centre it reaches
/// one array less, which is as far as such a walk goes.
const REACH: i32 = ARRAYS_MOST as i32 + DRIFT;

/// The slots of a window: a bit each in a word.
const SLOTS: usize = 2 * REACH as usize;
const _: () = assert!(SLOTS <= u64::BITS as usize);

/// The slots of arrays past the window's reach: as many as the arrays a
/// leg names each way and some more.
const FAR: usize = 48;
const _: () = assert!(FAR <= u64::BITS as usize);
/// The slots a far array may be kept in: from the one its index falls on,
/// so many on.
const PROBES: usize = 6;

/// The slot a far array's index falls on.
fn far_slot(index: i32) -> usize {
    // The index's bits spread by a multiplication by an odd number, the
    // high ones taken: neighbouring indices fall far apart.
    let spread = u64::from(index as u32).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    ((u128::from(spread) * FAR as u128) >> 64) as usize
}

/// An index as a slot keeps it.
fn index_bits(index: i32) -> u64 {
    u64::from(index as u32)
}

/// The addresses kept for one pool: those of the arrays within [`REACH`]
/// of `centre`, by the array's index (its first tick over `span`, the
/// ticks an array of the pool spans).
///
/// A slot is taken by the first call that sets its bit in `taken`; that
/// call alone writes its four words, and then sets its bit in `ready`. A
/// reader that finds the bit in `ready` reads words that were written
/// before the bit was: the bit is set with `Release` and read with
/// `Acquire`, and every write to `ready` is one read-modify-write that
/// sets a bit and clears none, so a reader that sees a bit is after the
/// call that set it, whichever call wrote the value it read.
///
/// The far slots are the same, each with the index of its array, written
/// with its four words before its bit is set in `far_ready`.
#[derive(Debug)]
pub(crate) struct Kept {
    centre: i32,
    span: i32,
    taken: AtomicU64,
    ready: AtomicU64,
    words: [[AtomicU64; 4]; SLOTS],
    far_taken: AtomicU64,
    far_ready: AtomicU64,
    far_index: [AtomicU64; FAR],
    far_words: [[AtomicU64; 4]; FAR],
}

/// The four words of an address.
fn read_words(words: &[AtomicU64; 4]) -> Address {
    let mut bytes = [0u8; 32];
    for (chunk, word) in bytes.as_chunks_mut::<8>().0.iter_mut().zip(words) {
        *chunk = word.load(Ordering::Relaxed).to_le_bytes();
    }
    Address::new_from_array(bytes)
}

/// Writes `key` into four words.
fn write_words(words: &[AtomicU64; 4], key: &Address) {
    for (chunk, word) in key.as_array().as_chunks::<8>().0.iter().zip(words) {
        word.store(u64::from_le_bytes(*chunk), Ordering::Relaxed);
    }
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
            far_taken: AtomicU64::new(0),
            far_ready: AtomicU64::new(0),
            far_index: std::array::from_fn(|_| AtomicU64::new(0)),
            far_words: std::array::from_fn(|_| std::array::from_fn(|_| AtomicU64::new(0))),
        }
    }

    /// The array index of slot `at`.
    fn index_of(&self, at: usize) -> i64 {
        i64::from(self.centre) - i64::from(REACH) + at as i64
    }

    /// The slot of the array of index `index`, where the window reaches
    /// it.
    fn slot(&self, index: i32) -> Option<usize> {
        let at = i64::from(index) - i64::from(self.centre) + i64::from(REACH);
        usize::try_from(at).ok().filter(|at| *at < SLOTS)
    }

    fn get(&self, at: usize) -> Option<Address> {
        if self.ready.load(Ordering::Acquire) & (1 << at) == 0 {
            return None;
        }
        Some(read_words(&self.words[at]))
    }

    /// Keeps `key` in a slot nobody took. A slot somebody else took is
    /// left alone: what it holds, or is about to, is the same address.
    fn set(&self, at: usize, key: &Address) {
        let bit = 1 << at;
        if self.taken.fetch_or(bit, Ordering::Relaxed) & bit != 0 {
            return;
        }
        write_words(&self.words[at], key);
        self.ready.fetch_or(bit, Ordering::Release);
    }

    /// The far slots that may hold the array of index `index`, in the
    /// order they are taken.
    fn far_slots(index: i32) -> impl Iterator<Item = usize> {
        let first = far_slot(index);
        (0..PROBES).map(move |n| (first + n) % FAR)
    }

    /// The address kept in a far slot for the array of index `index`.
    fn far_get(&self, index: i32) -> Option<Address> {
        let ready = self.far_ready.load(Ordering::Acquire);
        Self::far_slots(index)
            .find(|at| {
                ready & (1 << at) != 0
                    && self.far_index[*at].load(Ordering::Relaxed) == index_bits(index)
            })
            .map(|at| read_words(&self.far_words[at]))
    }

    /// Keeps `key` for the array of index `index` in the first far slot
    /// nobody took of those it may be in, unless one holds it already;
    /// where all are taken, nowhere. Two walks that keep the same array at
    /// once may keep it twice: the same address.
    fn far_set(&self, index: i32, key: &Address) {
        if self.far_get(index).is_some() {
            return;
        }
        for at in Self::far_slots(index) {
            let bit = 1 << at;
            if self.far_taken.fetch_or(bit, Ordering::Relaxed) & bit != 0 {
                continue;
            }
            self.far_index[at].store(index_bits(index), Ordering::Relaxed);
            write_words(&self.far_words[at], key);
            self.far_ready.fetch_or(bit, Ordering::Release);
            return;
        }
    }

    /// The address kept for the array of index `index`.
    pub(crate) fn array(&self, index: i32) -> Option<Address> {
        match self.slot(index) {
            Some(at) => self.get(at),
            None => self.far_get(index),
        }
    }

    /// Keeps the address of the array of index `index`: in the window
    /// where it reaches it, and otherwise in a far slot where one is
    /// free.
    pub(crate) fn keep(&self, index: i32, key: &Address) {
        match self.slot(index) {
            Some(at) => self.set(at, key),
            None => self.far_set(index, key),
        }
    }

    /// Whether the window holds any address yet.
    pub(crate) fn holds_any(&self) -> bool {
        self.ready.load(Ordering::Acquire) | self.far_ready.load(Ordering::Acquire) != 0
    }

    /// **The window for the pool priced in the array of index `centre`,
    /// its arrays `span` ticks each**: this one while the price is within
    /// [`DRIFT`] arrays of where it was laid, and otherwise a new one
    /// around the price, with every address this one holds: in the window
    /// where the new one reaches it, in a far slot otherwise, as far as
    /// the far slots have room. An index names another array under
    /// another span: a window for another span starts empty.
    pub(crate) fn at(self: &Arc<Kept>, centre: i32, span: i32) -> Arc<Kept> {
        if span != self.span {
            return Arc::new(Kept::around(centre, span));
        }
        if (i64::from(centre) - i64::from(self.centre)).abs() <= i64::from(DRIFT) {
            return Arc::clone(self);
        }
        let laid = Kept::around(centre, span);
        for at in 0..SLOTS {
            let (Some(key), Ok(index)) = (self.get(at), i32::try_from(self.index_of(at))) else {
                continue;
            };
            laid.keep(index, &key);
        }
        let far_ready = self.far_ready.load(Ordering::Acquire);
        for at in (0..FAR).filter(|at| far_ready & (1 << at) != 0) {
            let index = self.far_index[at].load(Ordering::Relaxed) as u32 as i32;
            laid.keep(index, &read_words(&self.far_words[at]));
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

    /// **A window holds the arrays within its reach of the centre in its
    /// own slots**, twenty-four under it, the centre, twenty-three over
    /// it, **and those past it in its far slots**, each with its index.
    #[test]
    fn a_window_holds_the_arrays_within_its_reach() {
        assert_eq!((DRIFT, REACH, SLOTS, FAR, PROBES), (4, 24, 48, 48, 6));
        assert_eq!(
            std::mem::size_of::<Kept>(),
            8 + 16 + 48 * 32 + 16 + 48 * 8 + 48 * 32
        );
        for centre in [
            0,
            -7,
            1_000,
            i32::MIN,
            i32::MAX,
            i32::MIN + 24,
            i32::MAX - 23,
        ] {
            let kept = Kept::around(centre, 60);
            let reached = |index: i64| (-24..24).contains(&(index - i64::from(centre)));
            let mut given = 0;
            for offset in -30i64..=30 {
                let Ok(index) = i32::try_from(i64::from(centre) + offset) else {
                    continue;
                };
                given += 1;
                assert_eq!(kept.array(index), None, "{centre} {offset}: empty");
                kept.keep(index, &key(index));
                assert_eq!(kept.array(index), Some(key(index)), "{centre} {offset}");
                let ready = if reached(i64::from(index)) {
                    &kept.ready
                } else {
                    &kept.far_ready
                };
                assert_ne!(ready.load(Ordering::Relaxed), 0, "{centre} {offset}");
            }
            // Those past the reach, each in a far slot of its own.
            let far = kept.far_ready.load(Ordering::Relaxed).count_ones();
            let near = kept.ready.load(Ordering::Relaxed).count_ones();
            assert_eq!(near + far, given, "{centre}");
        }
    }

    /// **The far slots keep the first arrays they are given, as many as
    /// there is room for, and never one for another**: arrays hundreds of
    /// indices apart, given one by one; each is kept where one of its
    /// slots is free, read back as its own, and the others are not kept.
    /// Indices that fall on one slot are kept on the next ones.
    #[test]
    fn the_far_slots_keep_what_they_have_room_for() {
        let kept = Kept::around(0, 60);
        let indices: Vec<i32> = (1..=200).map(|n| n * 137 + 1_000).collect();
        let mut held = 0;
        for index in &indices {
            kept.keep(*index, &key(*index));
            if kept.array(*index).is_some() {
                held += 1;
            }
        }
        assert!((FAR * 3 / 4..=FAR).contains(&held), "{held}");
        for index in &indices {
            let got = kept.array(*index);
            assert!(got.is_none() || got == Some(key(*index)), "{index}");
        }
        assert_eq!(
            kept.far_ready.load(Ordering::Relaxed).count_ones() as usize,
            held
        );
        // Two indices that fall on one slot: both kept, on two slots.
        let kept = Kept::around(0, 60);
        let first = 1_000;
        let second = (1_001..).find(|i| far_slot(*i) == far_slot(first)).unwrap();
        kept.keep(first, &key(first));
        kept.keep(second, &key(second));
        assert_eq!(kept.array(first), Some(key(first)));
        assert_eq!(kept.array(second), Some(key(second)));
        assert_eq!(kept.far_ready.load(Ordering::Relaxed).count_ones(), 2);
        // Kept again: nothing more is taken.
        kept.keep(second, &key(second));
        assert_eq!(kept.far_taken.load(Ordering::Relaxed).count_ones(), 2);
    }

    /// **A slot keeps the first address it is given**, whole, and its
    /// neighbours nothing of it.
    #[test]
    fn a_slot_keeps_the_first_address_it_is_given() {
        let kept = Kept::around(5, 60);
        let first = Address::new_from_array(std::array::from_fn(|i| 0xa0 + i as u8));
        kept.keep(5, &first);
        kept.keep(5, &key(9));
        assert_eq!(kept.array(5), Some(first));
        assert_eq!(kept.array(4), None);
        assert_eq!(kept.array(6), None);
        // Every slot its own words: the last one, and the first.
        kept.keep(28, &key(28));
        kept.keep(-19, &key(-19));
        assert_eq!(kept.array(28), Some(key(28)));
        assert_eq!(kept.array(-19), Some(key(-19)));
        assert_eq!(kept.array(5), Some(first));
    }

    /// **The window goes with the price**: the same one while the price is
    /// within four arrays of where it was laid, and past that a new one
    /// around the price, holding what the old one had: of the arrays it
    /// reaches in its own slots, of the others in its far slots. Under
    /// another span it starts empty, wherever the price is.
    #[test]
    fn the_window_goes_with_the_price() {
        let kept = Arc::new(Kept::around(100, 60));
        for index in 76..124 {
            kept.keep(index, &key(index));
        }
        // Two far ones besides.
        kept.keep(400, &key(400));
        kept.keep(-300, &key(-300));
        for centre in 96..=104 {
            assert!(Arc::ptr_eq(&kept.at(centre, 60), &kept), "{centre}");
        }
        for (centre, shared) in [(105, 81..124), (95, 76..119), (130, 106..124), (70, 76..94)] {
            let laid = kept.at(centre, 60);
            assert!(!Arc::ptr_eq(&laid, &kept), "{centre}");
            for index in centre - 30..centre + 30 {
                let held = (76..124).contains(&index).then(|| key(index));
                assert_eq!(laid.array(index), held, "{centre}: {index}");
            }
            assert_eq!(laid.array(400), Some(key(400)), "{centre}");
            assert_eq!(laid.array(-300), Some(key(-300)), "{centre}");
            // Those it reaches in its own slots, the others in far ones.
            let near = laid.ready.load(Ordering::Relaxed).count_ones() as usize;
            let far = laid.far_ready.load(Ordering::Relaxed).count_ones() as usize;
            assert_eq!((near, far), (shared.len(), 50 - shared.len()), "{centre}");
            // The old window is as it was.
            assert_eq!(kept.array(76), Some(key(76)));
        }
        // Another span: the same indices are other arrays.
        for (centre, span) in [(100, 120), (100, 0), (105, 1)] {
            let other = kept.at(centre, span);
            assert!(!Arc::ptr_eq(&other, &kept));
            assert!((centre - 30..centre + 30).all(|index| other.array(index).is_none()));
            assert!(Arc::ptr_eq(&other.at(centre, span), &other));
        }
        // Far enough, nothing is shared; at the ends of the scale nothing
        // overflows.
        assert_eq!(kept.at(1_000, 60).array(1_000), None);
        let low = Arc::new(Kept::around(i32::MIN + 30, 60));
        low.keep(i32::MIN + 10, &key(1));
        assert_eq!(low.at(i32::MIN, 60).array(i32::MIN + 10), Some(key(1)));
        let high = Arc::new(Kept::around(i32::MAX - 30, 60));
        high.keep(i32::MAX - 10, &key(2));
        assert_eq!(high.at(i32::MAX, 60).array(i32::MAX - 10), Some(key(2)));
    }

    /// **Many threads on one window agree**: each reads either nothing or
    /// the address, never a part of one, and what a thread kept or found
    /// kept is there for all when they are done. Six hundred fresh
    /// windows, four threads let go together on each, every thread
    /// reading and keeping the same few slots in an order of its own: the
    /// first write of a slot is where a part of an address could be read.
    #[test]
    fn many_threads_on_one_window_agree() {
        const THREADS: usize = 4;
        for round in 0..600i32 {
            let kept = Kept::around(round, 60);
            let start = std::sync::Barrier::new(THREADS);
            // Two in the window's own slots at its ends, the centre, and
            // two far ones.
            let slots = [
                round - 24,
                round - 1,
                round,
                round + 23,
                round + 500,
                round - 9_000,
            ];
            std::thread::scope(|scope| {
                for thread in 0..THREADS {
                    let (kept, start) = (&kept, &start);
                    scope.spawn(move || {
                        start.wait();
                        for turn in 0..slots.len() {
                            let index = slots[(turn + thread) % slots.len()];
                            for other in slots {
                                if let Some(read) = kept.array(other) {
                                    assert_eq!(read, key(other));
                                }
                            }
                            kept.keep(index, &key(index));
                        }
                    });
                }
            });
            for index in slots {
                assert_eq!(kept.array(index), Some(key(index)));
            }
        }
    }
}
