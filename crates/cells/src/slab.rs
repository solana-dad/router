//! A slab: places addressed by a 32-bit number, that never move.

use std::sync::OnceLock;

/// Places in the first segment; segment `k` holds `FIRST << k`.
const FIRST: u32 = 4096;
/// Segments: with twenty, a number reaches all but the last 4,096 of what
/// 32 bits count.
const SEGMENTS: usize = 20;

/// A growing array of `T`, addressed by a 32-bit number.
///
/// It grows by whole segments, segment `k` holding `4096 << k` places, each
/// a `T::default()` until its owner writes it through what `T` allows (an
/// atomic, a [`Cell`](crate::Cell)). A segment, once made, is never moved
/// or freed before the slab: a reference to a place stays good while the
/// slab grows, and any thread finds a place by its number with no lock.
/// One thread grows it ([`Slab::reserve`]); a reader of a place that is not
/// there yet is told so.
pub struct Slab<T> {
    segments: [OnceLock<Box<[T]>>; SEGMENTS],
}

impl<T> Slab<T> {
    /// The places a slab can hold: numbers `0..Slab::MAX`.
    pub const MAX: u32 = FIRST * ((1 << SEGMENTS) - 1);

    /// A slab with no place.
    pub const fn new() -> Slab<T> {
        Slab {
            segments: [const { OnceLock::new() }; SEGMENTS],
        }
    }

    /// The place `at`, if its segment was made.
    pub fn get(&self, at: u32) -> Option<&T> {
        if at >= Self::MAX {
            return None;
        }
        let (segment, offset) = place(at);
        self.segments[segment].get()?.get(offset)
    }

    /// How many places the slab holds: numbers `0..capacity()`.
    pub fn capacity(&self) -> u32 {
        let mut places = 0;
        for (segment, made) in self.segments.iter().enumerate() {
            if made.get().is_none() {
                break;
            }
            places += size(segment);
        }
        places
    }
}

impl<T: Default> Slab<T> {
    /// Makes the segments that hold numbers `0..len`, each place
    /// `T::default()`. Numbers at or past [`Slab::MAX`] are never held.
    /// What exists stays where it is.
    pub fn reserve(&self, len: u32) {
        let len = len.min(Self::MAX);
        if len == 0 {
            return;
        }
        let (last, _) = place(len - 1);
        for (segment, made) in self.segments.iter().enumerate().take(last + 1) {
            made.get_or_init(|| (0..size(segment)).map(|_| T::default()).collect());
        }
    }
}

impl<T> Default for Slab<T> {
    fn default() -> Slab<T> {
        Slab::new()
    }
}

/// The places of segment `k`.
fn size(segment: usize) -> u32 {
    FIRST << segment
}

/// The segment of `at` and its place in it: segment `k` starts at
/// `4096 · (2^k − 1)`, so `at + 4096` lies in `[4096 · 2^k, 4096 · 2^(k+1))`.
fn place(at: u32) -> (usize, usize) {
    let x = u64::from(at) + u64::from(FIRST);
    let segment = x.ilog2() - FIRST.ilog2();
    (
        segment as usize,
        (x - (u64::from(FIRST) << segment)) as usize,
    )
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    #[test]
    fn a_number_lies_in_its_segment() {
        assert_eq!(place(0), (0, 0));
        assert_eq!(place(4095), (0, 4095));
        assert_eq!(place(4096), (1, 0));
        assert_eq!(place(4096 + 8191), (1, 8191));
        assert_eq!(place(4096 + 8192), (2, 0));
        assert_eq!(place(Slab::<u8>::MAX - 1), (19, (4096 << 19) - 1));
        assert_eq!(Slab::<u8>::MAX, u32::MAX - 4095);
        let slab = Slab::<u8>::new();
        assert!(slab.get(Slab::<u8>::MAX).is_none());
        assert!(slab.get(u32::MAX).is_none());
    }

    /// A reader holds a place while the writer grows the slab: the borrow
    /// checker allows it only because nothing a reserve does moves it.
    #[test]
    fn a_reader_holds_its_place_while_the_writer_grows_the_slab() {
        let slab = Slab::<AtomicU64>::new();
        slab.reserve(4096);
        std::thread::scope(|s| {
            let place = slab.get(4000).expect("reserved");
            let reader = s.spawn(move || {
                for n in 1..=100_000 {
                    place.store(n, Ordering::Relaxed);
                }
            });
            for len in (8192..=4096 * 255).step_by(4096) {
                slab.reserve(len);
            }
            reader.join().expect("the reader ran");
        });
        assert_eq!(
            slab.get(4000).map(|p| p.load(Ordering::Relaxed)),
            Some(100_000)
        );
        assert_eq!(slab.capacity(), 4096 * 255);
    }
}
