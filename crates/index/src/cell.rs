//! **A pool's place** ([`PoolCell`]): the cell its state is published in,
//! found by the pool's number in a slab with no lock, the slot a quote
//! last used it at, what is kept of a pool whose state was let go
//! ([`Asleep`]), and how many pools the place held before.
//!
//! **A pool's number** is its place and its place's life: the low
//! [`POOL_PLACE_BITS`] bits the place, the rest how many pools the place
//! held before ([`number`]). The writer numbers the pools of its lists so;
//! a reader's number answers only while its place holds the pool of that
//! life ([`PoolCell::life`]), so a number copied from a list names one
//! pool for as long as the ask that read it runs: a place given again is
//! a number not given in that time. A place whose lives are spent
//! ([`LIVES`]) waits, counted in the part of the pools at what a pool's
//! place keeps, until no ask that began before its last pool left still
//! runs; then it is given back, its lives started again
//! ([`crate::grace`]). So the places are as many as the most pools held
//! at once and the places waiting, however many pools come and go. The
//! store's unit of a pool is its place: a pool at a place past the
//! store's units ([`dad_store::UNITS`]) is never forgotten whole, and is
//! counted. Past [`PLACES`] a new pool is not held, and the part of the
//! pools counts the refusal: readiness is red, and names the part.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

use dad_cells::{Cell, Lent};
use dad_search::market::{MintId, PoolId};

use crate::forget::Asleep;
use crate::state::PoolState;

/// **The bits of a pool's number that are its place**: the rest are how
/// many pools the place held before, so that a number a reader holds
/// names one pool for as long as the ask that read it runs.
pub const POOL_PLACE_BITS: u32 = 28;
/// The most places: a new pool past them is not held.
pub(crate) const PLACES: u32 = 1 << POOL_PLACE_BITS;
/// **The lives of a place**: the pools it holds, one after another, before
/// it waits for the asks that could hold a number of it to end.
pub(crate) const LIVES: u32 = 1 << (32 - POOL_PLACE_BITS);

/// **The number of the pool at `place`** in the place's `life` (fewer
/// than [`LIVES`]).
pub(crate) fn number(place: u32, life: u32) -> PoolId {
    PoolId(place | (life << POOL_PLACE_BITS))
}

/// The place a number names.
pub(crate) fn place(at: PoolId) -> u32 {
    at.0 & (PLACES - 1)
}

/// The place's life a number names.
pub(crate) fn life(at: PoolId) -> u32 {
    at.0 >> POOL_PLACE_BITS
}

/// How far apart, in slots, two stamps of a pool's use are written: a
/// serve thread writes a pool's place at most once in that many slots.
pub(crate) const USE_SLOTS: u64 = 64;

/// **One pool's place**: its state, replaced whole at each publish, and
/// the head at which a quote last used it.
#[derive(Default)]
pub(crate) struct PoolCell {
    pub(crate) state: Cell<PoolState>,
    pub(crate) used: AtomicU64,
    /// A pool listed with no state: one whose state was let go, or that
    /// was not opened for want of room ([`crate::forget`]).
    pub(crate) asleep: Cell<Asleep>,
    /// How many pools the place held before the one it holds: a place
    /// given again moves it ([`number`]).
    pub(crate) life: AtomicU32,
}

impl PoolCell {
    /// The state, lent for the length of a quote.
    #[inline]
    pub(crate) fn lend(&self) -> Option<Lent<PoolState>> {
        #[cfg(test)]
        tests::before_a_loan();
        self.state.lend()
    }

    /// The state, with a reference of its own.
    pub(crate) fn load(&self) -> Option<Arc<PoolState>> {
        self.state.load()
    }

    /// What the pool holds of `mint` as last published: its state's
    /// depth, else what was kept of it asleep; nothing where the place no
    /// longer holds the pool of `life`.
    pub(crate) fn depth_of(&self, mint: MintId, life: u32) -> u64 {
        let depth = self
            .state
            .with(|s| s.map(|s| s.depth_of(mint)))
            .or_else(|| self.asleep.with(|a| a.map(|a| a.depth_of(mint))))
            .unwrap_or(0);
        if self.holds(life) {
            depth
        } else {
            0
        }
    }

    /// What the pool pays with impact for `mint` in, as last published:
    /// its state's ladder; none asleep or where the place no longer
    /// holds the pool of `life`.
    pub(crate) fn ladder_of(&self, mint: MintId, life: u32) -> dad_search::market::Ladder {
        let ladder = self.state.with(|s| s.map(|s| s.ladder_of(mint)));
        match ladder {
            Some(ladder) if self.holds(life) => ladder,
            _ => dad_search::market::Ladder::NONE,
        }
    }

    /// What the pool pays at most for `mint` in, as last published: its
    /// state's spot, else what was kept of it asleep; none where the place
    /// no longer holds the pool of `life`.
    pub(crate) fn spot_of(&self, mint: MintId, life: u32) -> dad_search::market::Spot {
        let spot = self
            .state
            .with(|s| s.map(|s| s.spot_of(mint)))
            .or_else(|| self.asleep.with(|a| a.map(|a| a.spot_of(mint))))
            .unwrap_or(dad_search::market::Spot::NONE);
        if self.holds(life) {
            spot
        } else {
            dad_search::market::Spot::NONE
        }
    }

    /// **Whether the place holds the pool of `life`**, read after what was
    /// loaded of it: a state installed for a later life is published
    /// after the life moved, so a reader that loaded it reads the new life
    /// here and drops it.
    pub(crate) fn holds(&self, life: u32) -> bool {
        self.life.load(Ordering::Acquire) == life
    }

    /// A quote used the pool at `head`: written where the last stamp is
    /// [`USE_SLOTS`] or more behind, so that a pool quoted by every serve
    /// thread is one write in that many slots.
    pub(crate) fn use_at(&self, head: u64) {
        let last = self.used.load(Ordering::Relaxed);
        if head >= last.saturating_add(USE_SLOTS) || last == 0 {
            self.used.store(head, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::RefCell;

    type Hook = Box<dyn FnOnce()>;

    thread_local! {
        static BEFORE: RefCell<Option<Hook>> = const { RefCell::new(None) };
    }

    /// What a test does just before the next loan of this thread: what a
    /// writer may do between what a reader read and what it loads next.
    pub(crate) fn before_the_next_loan(hook: impl FnOnce() + 'static) {
        BEFORE.set(Some(Box::new(hook)));
    }

    pub(super) fn before_a_loan() {
        if let Some(hook) = BEFORE.take() {
            hook();
        }
    }
}
