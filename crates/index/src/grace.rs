//! **When a place is given back**: the asks that may still hold a
//! number of it, counted with no lock.
//!
//! A place whose lives are spent ([`crate::cell::LIVES`]) would name with
//! its next pool's numbers the pools it held before: it is given back,
//! its lives started again, only once no ask that began before its last
//! pool left still runs. The asks are counted by era: the index keeps an
//! era, and two counts, one for the asks that began in an era of each
//! parity ([`Grace::begin`]). The writer moves the era on only where no
//! ask of the era before the present one still runs ([`Grace::advance`]),
//! so that the count it then gives the new era is empty; a place spent in
//! an era is given back when the era moves on twice: every ask that began
//! before it was spent began in that era or an earlier one, and has ended.
//!
//! What this rests on: a place is given back only after the writer read
//! both counts empty, one after the other, since the place was spent, and
//! an ask that could hold a number of it has been in one of them since
//! before. The second read of the era in [`Grace::begin`] is what makes
//! "since before" hold on any machine: an ask counted only after a move
//! of the era has read that move, and with it the lists published before
//! it, which no longer hold the number.
//!
//! An ask begins with a load, an add and a load, and ends with a
//! subtraction: no lock, no allocation, no wait on either side. An ask
//! that never ends keeps the places spent since it began waiting, counted
//! as they are ([`crate::cell`]); the writer never waits for it.
//!
//! **An ask that never ends is seen** ([`Index::asks`]): the asks that
//! run, the era, the places that wait, and for how many slots the era has
//! stood still with a place waiting. A stuck ask reads as one ask
//! running, an era that does not move, and places and slots that grow
//! until the store refuses for the room the places take. What is said is
//! read from what the asks and the writer keep already: an ask pays
//! nothing more for it.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::api::Index;

/// **The asks that run, by the parity of the era they began in**, and
/// the era.
#[derive(Debug, Default)]
pub(crate) struct Grace {
    era: AtomicU64,
    inside: [AtomicU64; 2],
    /// The head's slot when the era last moved, and whether an ask held
    /// it back when the writer last tried to move it: the writer's.
    moved_at: AtomicU64,
    held_back: AtomicBool,
}

/// **The asks that run, and what waits for them** ([`Index::asks`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Asks {
    /// The asks running now: searches, pinned builds and the ranker's
    /// pass, each from its first read to its answer.
    pub running: u64,
    /// The era: it moves on, twice for a spent place to be given back,
    /// only once every ask that began before its last move has ended.
    pub era: u64,
    /// The places whose lives are spent, waiting to be given back.
    pub waiting: u64,
    /// For how many slots the era has stood still while a place waits
    /// for an ask that began before it last moved: a lower bound, the ask
    /// is at least that old. It is not how long the place has waited: a
    /// place spent after a quiet time in which the era did not move reads
    /// all of that time at once. 0 where no place waits for an ask.
    pub waited_slots: u64,
}

impl Index {
    /// **The asks that run and the places that wait for them**, as read
    /// now: what tells an ask that never ends from a tier that is too
    /// small, where the store refuses for the places spent.
    pub fn asks(&self) -> Asks {
        let grace = &self.grace;
        let held_back = grace.held_back.load(Ordering::Relaxed);
        let since = grace.moved_at.load(Ordering::Relaxed);
        Asks {
            running: grace.running(),
            era: grace.era.load(Ordering::Relaxed),
            waiting: self.spent.load(Ordering::Relaxed),
            waited_slots: if held_back {
                self.head.load(Ordering::Relaxed).saturating_sub(since)
            } else {
                0
            },
        }
    }
}

impl Grace {
    /// **An ask begins**: it is counted in its era, which it answers. Read
    /// again after the count, the era is the one counted in, or it begins
    /// again in the new one: a count the writer read empty before moving
    /// the era on is never one an ask of the era before joins after.
    pub(crate) fn begin(&self) -> u64 {
        loop {
            let era = self.era.load(Ordering::SeqCst);
            let count = &self.inside[(era & 1) as usize];
            count.fetch_add(1, Ordering::SeqCst);
            if self.era.load(Ordering::SeqCst) == era {
                return era;
            }
            count.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// The asks that run now.
    pub(crate) fn running(&self) -> u64 {
        self.inside[0].load(Ordering::Relaxed) + self.inside[1].load(Ordering::Relaxed)
    }

    /// **The ask that began in `era` ends**: one end for each begin, as
    /// [`dad_search::market::Reading`] pairs them.
    pub(crate) fn end(&self, era: u64) {
        self.inside[(era & 1) as usize].fetch_sub(1, Ordering::Release);
    }

    /// **The era moves on**, where no ask of the one before the present
    /// one still runs: whether it moved. The writer's alone, for a place
    /// that waits, the head at `slot`: where it does not move, the place
    /// waits for an ask since the slot it last moved at.
    pub(crate) fn advance(&self, slot: u64) -> bool {
        let era = self.era.load(Ordering::Relaxed);
        if self.inside[((era + 1) & 1) as usize].load(Ordering::SeqCst) != 0 {
            self.held_back.store(true, Ordering::Relaxed);
            return false;
        }
        self.era.store(era + 1, Ordering::SeqCst);
        self.moved_at.store(slot, Ordering::Relaxed);
        self.held_back.store(false, Ordering::Relaxed);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::Grace;

    /// The era moves on while the asks of the era before it have ended,
    /// and an ask of the present era holds the era after it back once.
    #[test]
    fn the_era_moves_on_once_the_asks_before_it_end() {
        let grace = Grace::default();
        let first = grace.begin();
        assert_eq!(first, 0);
        // The era before 0 has no ask: 0 moves to 1.
        assert!(grace.advance(0));
        // 1 to 2 waits for the ask of 0.
        assert!(!grace.advance(0));
        let second = grace.begin();
        assert_eq!(second, 1);
        grace.end(first);
        assert!(grace.advance(0));
        // 2 to 3 waits for the ask of 1.
        assert!(!grace.advance(0));
        grace.end(second);
        assert!(grace.advance(0) && grace.advance(0));
    }

    /// **No place spent after an ask began is given back while it runs**,
    /// on threads: a writer spends a place a step and gives back, as the
    /// index does, those spent in the era before the one that just ended;
    /// readers begin and end asks, and while each runs no place spent
    /// since it began is given back (red: the era moved on whatever the
    /// counts).
    #[test]
    fn no_place_spent_since_an_ask_began_is_given_back_while_it_runs() {
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
        let grace = Grace::default();
        let (spent, given, done) = (AtomicU64::new(0), AtomicU64::new(0), AtomicBool::new(false));
        let wrong = AtomicU64::new(0);
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    while !done.load(Ordering::Relaxed) {
                        // What was spent once it began: what is spent
                        // after is not given back before it ends.
                        let era = grace.begin();
                        let before = spent.load(Ordering::SeqCst);
                        for _ in 0..64 {
                            if given.load(Ordering::SeqCst) > before {
                                wrong.fetch_add(1, Ordering::Relaxed);
                            }
                            std::hint::spin_loop();
                        }
                        grace.end(era);
                    }
                });
            }
            let (mut now, mut before) = (Vec::new(), Vec::new());
            for step in 1..=200_000u64 {
                spent.store(step, Ordering::SeqCst);
                now.push(step);
                for _ in 0..2 {
                    if !grace.advance(0) {
                        break;
                    }
                    if let Some(&last) = before.last() {
                        given.store(last, Ordering::SeqCst);
                    }
                    before.clear();
                    std::mem::swap(&mut now, &mut before);
                }
            }
            done.store(true, Ordering::Relaxed);
        });
        assert_eq!(wrong.load(Ordering::Relaxed), 0);
        assert!(given.load(Ordering::Relaxed) > 0, "nothing given back");
    }
}
