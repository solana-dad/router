//! A counting global allocator: every allocation of the process goes through
//! it, and it says how many a call made.
//!
//! This is the only crate in the repository with `unsafe` code (an allocator
//! is an `unsafe` trait). Each method passes the call to the system allocator
//! unchanged and only moves counters. It is a crate of its own so the rest of
//! the perf workspace can forbid `unsafe`; `dad-perf` re-exports it as
//! `count`. It has no dependencies, no build script and no other file, which
//! `checks/gate.sh` holds.
//!
//! # Guarantees
//!
//! - Calls and bytes requested are counted per thread, so a count is exact
//!   while other threads allocate.
//! - Live bytes are counted for the process and, per thread, as allocated
//!   minus freed ([`held`]), exact for code that frees only what it allocated.
//! - Nothing here can panic: counters wrap, and an unreachable counter is
//!   skipped.

#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

thread_local! {
    static CALLS: Cell<u64> = const { Cell::new(0) };
    static BYTES: Cell<u64> = const { Cell::new(0) };
    /// What this thread allocated less what it freed, wrapping.
    static HERE: Cell<u64> = const { Cell::new(0) };
}

static LIVE: AtomicU64 = AtomicU64::new(0);

/// The system allocator, counted.
pub struct Counting;

#[global_allocator]
static COUNTING: Counting = Counting;

/// One more call on this thread, for `bytes`.
///
/// The cells are initialized at compile time and have no destructor, so
/// they are there for as long as the thread allocates, to its last
/// moments. `try_with` is used all the same: it is the access that
/// cannot panic.
fn called(bytes: usize) {
    let _ = CALLS.try_with(|calls| calls.set(calls.get().wrapping_add(1)));
    let _ = BYTES.try_with(|asked| asked.set(asked.get().wrapping_add(bytes as u64)));
}

/// This thread's blocks: `more` bytes allocated, `fewer` freed.
fn here(more: usize, fewer: usize) {
    let _ = HERE.try_with(|here| {
        here.set(
            here.get()
                .wrapping_add(more as u64)
                .wrapping_sub(fewer as u64),
        )
    });
}

// SAFETY: every method passes its arguments to `System` as they are and
// returns what `System` returned. The counters are three thread-local
// cells without a destructor and one atomic, and no arithmetic on them
// panics.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let block = unsafe { System.alloc(layout) };
        if !block.is_null() {
            called(layout.size());
            here(layout.size(), 0);
            LIVE.fetch_add(layout.size() as u64, Relaxed);
        }
        block
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let block = unsafe { System.alloc_zeroed(layout) };
        if !block.is_null() {
            called(layout.size());
            here(layout.size(), 0);
            LIVE.fetch_add(layout.size() as u64, Relaxed);
        }
        block
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        unsafe { System.dealloc(block, layout) };
        here(0, layout.size());
        LIVE.fetch_sub(layout.size() as u64, Relaxed);
    }

    unsafe fn realloc(&self, block: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let moved = unsafe { System.realloc(block, layout, size) };
        if !moved.is_null() {
            called(size);
            here(size, layout.size());
            LIVE.fetch_add(size as u64, Relaxed);
            LIVE.fetch_sub(layout.size() as u64, Relaxed);
        }
        moved
    }
}

/// What a piece of code asked of the allocator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Counted {
    /// Calls that return memory: allocations and reallocations.
    pub allocations: u64,
    /// The bytes those calls asked for.
    pub bytes: u64,
}

/// **Runs `f` and says what it allocated on this thread.** What `f`
/// returns is handed back, so that freeing it is the caller's.
pub fn counted<T>(f: impl FnOnce() -> T) -> (T, Counted) {
    let before = (CALLS.get(), BYTES.get());
    let out = f();
    let counted = Counted {
        allocations: CALLS.get().wrapping_sub(before.0),
        bytes: BYTES.get().wrapping_sub(before.1),
    };
    (out, counted)
}

/// The bytes the process holds from the allocator now, as it asked for
/// them: without the allocator's own rounding and bookkeeping.
pub fn live_bytes() -> u64 {
    LIVE.load(Relaxed)
}

/// **Runs `f` and says how many bytes it left allocated, on this
/// thread**: what it allocated less what it freed, as asked for. Exact
/// while other threads allocate and free, for code that frees only what
/// this thread allocated; a block another thread allocated and `f`
/// frees counts against it.
pub fn held<T>(f: impl FnOnce() -> T) -> (T, i64) {
    let before = HERE.get();
    let out = f();
    (out, HERE.get().wrapping_sub(before) as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_allocation_is_counted_once_with_its_bytes() {
        let (held, made) = counted(|| vec![0u8; 100]);
        assert_eq!(
            made,
            Counted {
                allocations: 1,
                bytes: 100
            }
        );
        // Growing it is one more call, for the new length.
        let (_, grown) = counted(move || {
            let mut held = held;
            held.reserve_exact(100);
            held
        });
        assert_eq!(
            grown,
            Counted {
                allocations: 1,
                bytes: 200
            }
        );
    }

    #[test]
    fn code_that_allocates_nothing_counts_nothing() {
        let (sum, made) = counted(|| (0..100u64).sum::<u64>());
        assert_eq!(sum, 4_950);
        assert_eq!(made, Counted::default());
    }

    /// Another thread allocates ten thousand times while this one counts
    /// and allocates nothing: a counter of the process would say ten
    /// thousand. The other thread is started before the count and let go
    /// inside it, with nothing but two flags between the two.
    #[test]
    fn a_count_is_this_threads_own() {
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
        static GO: AtomicBool = AtomicBool::new(false);
        static DONE: AtomicBool = AtomicBool::new(false);
        let noisy = std::thread::spawn(|| {
            while !GO.load(SeqCst) {
                std::thread::yield_now();
            }
            let (_, made) = counted(|| {
                for _ in 0..10_000 {
                    std::hint::black_box(vec![0u8; 64]);
                }
            });
            DONE.store(true, SeqCst);
            made.allocations
        });
        let ((), made) = counted(|| {
            GO.store(true, SeqCst);
            while !DONE.load(SeqCst) {
                std::thread::yield_now();
            }
        });
        // The other thread did allocate, all of it inside this count.
        assert_eq!(noisy.join().unwrap(), 10_000);
        assert_eq!(made, Counted::default());
    }

    /// Another thread allocates a mebibyte and keeps it while this one
    /// leaves 100 bytes allocated and frees a block of its own: a figure
    /// of the process would say a mebibyte more, this thread's says 100.
    #[test]
    fn what_a_thread_leaves_allocated_is_its_own() {
        use std::sync::Barrier;
        let (inside, after) = (Barrier::new(2), Barrier::new(2));
        std::thread::scope(|s| {
            let noisy = s.spawn(|| {
                inside.wait();
                let kept = vec![1u8; 1 << 20];
                after.wait();
                kept.len()
            });
            let (kept, left) = held(|| {
                let freed = vec![0u8; 4_096];
                inside.wait();
                drop(freed);
                let mut kept = Vec::with_capacity(50);
                kept.extend_from_slice(&[7u8; 50]);
                kept.reserve_exact(100);
                kept
            });
            // The other thread is let go before anything is asserted: a
            // failure here fails, and never waits on it.
            after.wait();
            let noisy = noisy.join().unwrap();
            assert_eq!(left, 150, "the block grown to 150, the other freed");
            assert_eq!(noisy, 1 << 20);
            drop(kept);
        });
    }

    #[test]
    fn what_is_held_is_alive_until_it_is_freed() {
        // Other tests allocate on their own threads meanwhile: the block
        // is far larger than what they hold.
        const BLOCK: u64 = 64 << 20;
        let before = live_bytes();
        let held = vec![0u8; BLOCK as usize];
        assert!(live_bytes() >= before + BLOCK / 2);
        drop(held);
        assert!(live_bytes() < before + BLOCK / 2);
    }
}

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
