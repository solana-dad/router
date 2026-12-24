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

use std::sync::atomic::{fence, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

use dad_cells::{Cell, Lent};
use dad_search::market::{MintId, PoolId};

use crate::forget::Asleep;
use crate::state::{PoolState, Reads};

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
    /// Replaced by [`PoolCell::replace_state`] alone.
    pub(crate) state: Cell<PoolState>,
    pub(crate) used: AtomicU64,
    /// A pool listed with no state: one whose state was let go, or that
    /// was not opened for want of room ([`crate::forget`]). Replaced by
    /// [`PoolCell::replace_asleep`] alone.
    pub(crate) asleep: Cell<Asleep>,
    /// How many pools the place held before the one it holds: a place
    /// given again moves it ([`number`]).
    pub(crate) life: AtomicU32,
    /// The depths of what the cells hold, read by [`PoolCell::depth_of`].
    depths: Depths,
}

/// **The mints and depths of what a place's cells hold**, copied out of
/// the state, else the asleep record, each time the writer replaces one,
/// so that [`PoolCell::depth_of`], the read the look at every middle makes
/// most, reads the place itself and not the value its cell points to. One
/// writer, the cells' own, writes them under a number that is odd while it
/// writes; a reader reads them between two loads of the number, and again
/// where it moved. Nothing held: depths of nothing.
#[derive(Default)]
struct Depths {
    seq: AtomicU64,
    mints: [AtomicU32; 2],
    depth: [AtomicU64; 2],
}

impl Depths {
    /// The depth on the side of `mint`: none for a mint not its own.
    fn of(&self, mint: MintId) -> u64 {
        loop {
            let seq = self.seq.load(Ordering::Acquire);
            if seq & 1 == 0 {
                let mints = [
                    self.mints[0].load(Ordering::Relaxed),
                    self.mints[1].load(Ordering::Relaxed),
                ];
                let depth = [
                    self.depth[0].load(Ordering::Relaxed),
                    self.depth[1].load(Ordering::Relaxed),
                ];
                fence(Ordering::Acquire);
                if self.seq.load(Ordering::Relaxed) == seq {
                    return match mints {
                        [base, _] if base == mint.0 => depth[0],
                        [_, quote] if quote == mint.0 => depth[1],
                        _ => 0,
                    };
                }
            }
            std::hint::spin_loop();
        }
    }

    /// The writer's: `mints` and `depth` in.
    fn write(&self, mints: [MintId; 2], depth: [u64; 2]) {
        let seq = self.seq.load(Ordering::Relaxed);
        self.seq.store(seq.wrapping_add(1), Ordering::Relaxed);
        fence(Ordering::Release);
        for side in 0..2 {
            self.mints[side].store(mints[side].0, Ordering::Relaxed);
            self.depth[side].store(depth[side], Ordering::Relaxed);
        }
        self.seq.store(seq.wrapping_add(2), Ordering::Release);
    }
}

impl PoolCell {
    /// **The writer puts `state` in the place** and gives back the one it
    /// replaces; the depths follow.
    pub(crate) fn replace_state(&self, state: Option<Arc<PoolState>>) -> Option<Arc<PoolState>> {
        let old = self.state.replace(state);
        self.copy_depths();
        old
    }

    /// **The writer puts `asleep` in the place** and gives back the one
    /// it replaces; the depths follow.
    pub(crate) fn replace_asleep(&self, asleep: Option<Arc<Asleep>>) -> Option<Arc<Asleep>> {
        let old = self.asleep.replace(asleep);
        self.copy_depths();
        old
    }

    /// The depths of the state, else of the asleep record, into
    /// [`Depths`].
    fn copy_depths(&self) {
        let (mints, depth) = self
            .state
            .with(|s| s.map(|s| (s.mints, s.depth)))
            .or_else(|| self.asleep.with(|a| a.map(|a| (a.mints, a.depth))))
            .unwrap_or(([MintId(u32::MAX); 2], [0; 2]));
        self.depths.write(mints, depth);
    }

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
        let depth = self.depths.of(mint);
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
    pub(crate) fn spot_of(
        &self,
        mint: MintId,
        life: u32,
        reads: &Reads,
    ) -> dad_search::market::Spot {
        let spot = self
            .state
            .with(|s| s.map(|s| s.spot_of(mint)))
            .or_else(|| self.asleep.with(|a| a.map(|a| a.spot_of(mint, reads))))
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
