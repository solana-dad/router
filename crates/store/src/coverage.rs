//! **Coverage**: how far back the store follows the chain without a hole,
//! how far the repair of its holes went, and which accounts it holds may
//! have missed a write.
//!
//! Two slots, each moving forward only, and a third:
//!
//! - `covered_since`, the end of the latest hole ([`Writer::gap`]): an
//!   account last written before it may have missed a write in a hole;
//! - `reread_done_to`, the end of the latest hole whose repair is done
//!   ([`Writer::repaired`]): every account held below it was read again
//!   at or past it, or shown not written in the hole (by the keys its
//!   blocks wrote). Never past `covered_since`;
//! - `unread_below`, `covered_since` from each hole on, and back to the end
//!   of an earlier hole once those after it are repaired and that one is
//!   still read again ([`Writer::repaired_past`]): a hole of a few slots in
//!   the middle of a long repair does not undo what the repair read.
//!
//! **An account is unverified** ([`Store::unverified`]) while a repair
//! runs (`reread_done_to < covered_since`) and its slot is below
//! `unread_below`, or where its slot is one the chain left (a dead slot, or
//! one off the confirmed fork: [`Writer::dead`]), until it is read again
//! or written. Kept, not served: age alone never makes an account
//! unverified, and a repair that is done ends it for every account held,
//! those it did not need to read included. A read below the hole's end
//! leaves the account below it, unverified.
//!
//! A hole's end is a slot as the store takes a write of it: the writer
//! gives no end more than [`crate::AHEAD`] past the head. Before the slot
//! lane's first word there is no head, and nothing is clamped: a far slot
//! then moves `covered_since` there, as it is a write's slot.
//!
//! The dead slots are few: a slot's writes are marked so until the
//! writer has read them again ([`Writer::alive`]), at most [`DEAD`] at a
//! time; past that the writer makes a hole of them instead.

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use dad_cells::Cell;
use dad_source::Gap;
use dad_venue::Address;

use crate::api::{Coverage, RowId, Store, Writer};
use crate::row::State;

/// **The most slots marked dead at once** ([`Writer::dead`]): the slots
/// the writer's journal holds.
pub const DEAD: usize = 256;

/// **The holes told last that are remembered** ([`Store::lost_since`]).
pub const HOLES: usize = 256;

impl Coverage {
    /// Whether a repair runs: a hole's end the repair did not reach.
    pub fn repairing(&self) -> bool {
        self.reread_done_to < self.covered_since
    }

    /// **Whether an account written at `slot` may have missed a write in a
    /// hole**: a repair runs, and `slot` is below what it still reads.
    pub fn unverified(&self, slot: u64) -> bool {
        self.repairing() && slot < self.unread_below
    }

    /// **The slot from which a node's answer lacks nothing a hole lost**:
    /// the one after the last hole's end, 0 with no hole. A node may answer
    /// at a slot it is running still, and what the hole's last slot wrote
    /// after the answer the feed may have lost.
    pub fn read_from(&self) -> u64 {
        match self.covered_since {
            0 => 0,
            end => end.saturating_add(1),
        }
    }
}

/// The coverage as the store keeps it: the writer moves it, anyone reads.
#[derive(Debug, Default)]
pub(crate) struct Cover {
    covered_since: AtomicU64,
    reread_done_to: AtomicU64,
    unread_below: AtomicU64,
    /// The dead slots whose writes are not read again yet, in order.
    dead: Cell<Vec<u64>>,
    /// Whether one is: what the writer's hot path looks at, with no read
    /// of the cell (whose first read on a thread registers it).
    any_dead: AtomicBool,
    /// How many holes were told, and of each of the last [`HOLES`] the
    /// first slot it may have lost a write of and the slot the store follows
    /// the chain from after it.
    told: Mutex<(u64, VecDeque<(u64, u64)>)>,
}

impl Cover {
    pub fn get(&self) -> Coverage {
        Coverage {
            covered_since: self.covered_since.load(Ordering::Acquire),
            reread_done_to: self.reread_done_to.load(Ordering::Acquire),
            unread_below: self.unread_below.load(Ordering::Acquire),
        }
    }

    pub fn gap(&self, g: &Gap) {
        // Raised before a reader can see the hole: it never finds the new
        // end with the slot of the repair before it.
        let end = g.resume.max(self.covered_since.load(Ordering::Acquire));
        self.unread_below.store(end, Ordering::Release);
        self.covered_since.store(end, Ordering::Release);
        let mut told = self.told.lock().unwrap_or_else(PoisonError::into_inner);
        if told.1.len() == HOLES {
            told.1.pop_front();
        }
        told.0 += 1;
        told.1.push_back((g.last.saturating_add(1), g.resume));
    }

    fn repaired(&self, to: u64) {
        let to = to.min(self.covered_since.load(Ordering::Acquire));
        self.reread_done_to.fetch_max(to, Ordering::AcqRel);
    }

    fn repaired_past(&self, end: u64) {
        let c = self.get();
        if c.reread_done_to < end && end < c.unread_below {
            self.unread_below.store(end, Ordering::Release);
        }
    }

    fn is_dead(&self, slot: u64) -> bool {
        self.dead
            .with(|dead| dead.is_some_and(|d| d.binary_search(&slot).is_ok()))
    }

    fn dead_slots(&self) -> Vec<u64> {
        self.dead.with(|dead| dead.cloned().unwrap_or_default())
    }

    /// Marks `slot` dead; `false` where [`DEAD`] are already.
    fn dead(&self, slot: u64) -> bool {
        let mut dead = self.dead_slots();
        match dead.binary_search(&slot) {
            Ok(_) => true,
            Err(_) if dead.len() >= DEAD => false,
            Err(at) => {
                dead.insert(at, slot);
                self.dead.replace(Some(Arc::new(dead)));
                self.any_dead.store(true, Ordering::Release);
                true
            }
        }
    }

    fn alive(&self, slot: u64) {
        let mut dead = self.dead_slots();
        if let Ok(at) = dead.binary_search(&slot) {
            dead.remove(at);
            self.any_dead.store(!dead.is_empty(), Ordering::Release);
            self.dead
                .replace((!dead.is_empty()).then(|| Arc::new(dead)));
        }
    }
}

impl Store {
    /// **Whether an account the store holds at `slot` is unverified**: it
    /// may have missed a write in a hole a repair has not finished
    /// ([`Coverage::unverified`]), or `slot` is one the chain left and its
    /// writes are not read again yet ([`Writer::dead`]). Such an account is
    /// kept and not served: what reads it reads it again first.
    pub fn unverified(&self, slot: u64) -> bool {
        self.cover.get().unverified(slot) || self.cover.is_dead(slot)
    }

    /// **How many holes in the feed were told**, ever.
    pub fn holes_told(&self) -> u64 {
        let told = self.cover.told.lock();
        told.unwrap_or_else(PoisonError::into_inner).0
    }

    /// **Whether a hole told after the first `told` of them
    /// ([`Store::holes_told`]) may have lost a write, of a slot up to `to`,
    /// of an account held as written at `from`**: what was read of the store
    /// at `told` may lack it. A hole is told once the feed resumes, after
    /// writes that came past it, and an account one of those wrote lacks
    /// nothing of it, as [`Store::unverified`] has it. `None` where more than
    /// [`HOLES`] were told since.
    pub fn lost_since(&self, told: u64, from: u64, to: u64) -> Option<bool> {
        let held = self.cover.told.lock();
        let held = held.unwrap_or_else(PoisonError::into_inner);
        let since = usize::try_from(held.0.saturating_sub(told)).ok()?;
        let first = held.1.len().checked_sub(since)?;
        let lost = |&(first, end): &(u64, u64)| first <= to && from < end;
        Some(held.1.range(first..).any(lost))
    }

    /// **Whether `slot` is one the chain left** whose writes are not read
    /// again yet.
    pub fn is_left(&self, slot: u64) -> bool {
        self.cover.any_dead.load(Ordering::Acquire) && self.cover.is_dead(slot)
    }

    /// **Whether a write of `slot` is taken over a row held at `held`**
    /// whatever their order: `held` is a slot the chain left and `slot`
    /// is not.
    pub(crate) fn left_over(&self, held: u64, slot: u64) -> bool {
        self.cover.any_dead.load(Ordering::Acquire)
            && self.cover.is_dead(held)
            && !self.cover.is_dead(slot)
    }

    /// The slots the chain left whose writes are not read again yet, in
    /// order.
    pub fn dead_slots(&self) -> Vec<u64> {
        self.cover.dead_slots()
    }

    /// **Whether any slot is marked dead**: one atomic load, so that a
    /// reader on a hot path looks at each account's slot
    /// ([`Store::unverified`]) only when one is.
    pub fn has_dead(&self) -> bool {
        self.cover.dead.with(|dead| dead.is_some())
    }

    /// **The key the row `at` holds, and its slot**, where it holds an
    /// account or an absence.
    pub fn row_of(&self, at: RowId) -> Option<(Address, u64)> {
        let shard = self.shards.get(at.shard() as usize)?.read();
        let row = shard.row(at.place())?;
        matches!(row.state(), State::Present | State::Absent).then_some((row.key, row.slot))
    }

    /// **The keys of one shard held at a slot in `slots`** (an account or
    /// an absence), into `out` in the shard's order: the walk of a repair,
    /// one shard a call from `shard` on. The next shard to walk; `None`
    /// once the last was.
    pub fn held_in(&self, shard: u32, slots: Range<u64>, out: &mut Vec<Address>) -> Option<u32> {
        let locked = self.shards.get(shard as usize)?;
        {
            let held = locked.read();
            out.extend(
                held.rows()
                    .filter(|(_, row)| {
                        matches!(row.state(), State::Present | State::Absent)
                            && slots.contains(&row.slot)
                    })
                    .map(|(_, row)| row.key),
            );
        }
        let next = shard + 1;
        ((next as usize) < self.shards.len()).then_some(next)
    }
}

impl Writer<'_> {
    /// **The repair of the holes up to `to` is done**: the accounts held
    /// below it were read again at or past it, or shown not written in
    /// them. [`Coverage::reread_done_to`] moves to `to`, never past the
    /// latest hole's end nor back.
    pub fn repaired(&mut self, to: u64) {
        self.store.cover.repaired(to);
    }

    /// **The holes past `end` are repaired, and the one that ends there is
    /// still read again**: what is held at or past `end` is verified, shown
    /// not written in them or read again past them, and what is held below
    /// it is not. Nothing where no repair up to `end` runs.
    pub fn repaired_past(&mut self, end: u64) {
        self.store.cover.repaired_past(end);
    }

    /// **The chain left `slot`** (dead, or off the confirmed fork): what the
    /// store holds of it is unverified until [`Writer::alive`]. `false`
    /// where [`DEAD`] slots are marked already: nothing is marked, and the
    /// caller makes a hole of it instead.
    pub fn dead(&mut self, slot: u64) -> bool {
        self.store.cover.dead(slot)
    }

    /// What the store held of the dead `slot` was read again, or is held no
    /// more: its accounts are as verified as any other.
    pub fn alive(&mut self, slot: u64) {
        self.store.cover.alive(slot);
    }
}

#[cfg(test)]
mod tests {
    use dad_source::{Gap, GapCause};
    use dad_venue::Role;

    use crate::api::kit::{key, store, write};
    use crate::{Coverage, Origin, Put, HOLES};

    fn gap(last: u64, resume: u64) -> Gap {
        Gap {
            last,
            resume,
            cause: GapCause::Detached,
        }
    }

    /// **Coverage moves forward only**: a hole's end, and the repair's; an
    /// earlier hole moves neither, a repair never passes the hole's end.
    #[test]
    fn coverage_moves_forward_only() {
        let (store, _) = store();
        let mut w = store.writer().unwrap();
        let seen = |store: &crate::Store| {
            let c = store.coverage();
            (c.covered_since, c.reread_done_to)
        };
        w.gap(&gap(10, 20));
        assert_eq!(seen(&store), (20, 0));
        w.gap(&gap(3, 5));
        assert_eq!(seen(&store), (20, 0), "an earlier hole moves nothing");
        w.repaired(25);
        assert_eq!(seen(&store), (20, 20), "never past the hole's end");
        w.repaired(10);
        assert_eq!(seen(&store), (20, 20), "never back");
        w.gap(&gap(30, 40));
        assert_eq!(seen(&store), (40, 20));
        w.repaired(40);
        assert_eq!(seen(&store), (40, 40));
    }

    /// **What a hole told late may have lost**: a write of an account held
    /// from before its end, not of one written since; none past the slot
    /// asked to; none of a hole known already; not known past [`HOLES`].
    #[test]
    fn a_hole_told_late_may_have_lost_a_write_of_what_is_older_than_its_end() {
        let (store, _) = store();
        let mut w = store.writer().unwrap();
        w.gap(&gap(10, 20));
        let told = store.holes_told();
        assert_eq!(store.lost_since(told, 5, 40), Some(false), "known then");
        w.gap(&gap(29, 32));
        let lost = |from, to| store.lost_since(told, from, to);
        assert_eq!((lost(5, 33), lost(31, 33)), (Some(true), Some(true)));
        assert_eq!(lost(32, 33), Some(false), "written since");
        assert_eq!((lost(5, 30), lost(5, 29)), (Some(true), Some(false)));
        for n in 0..HOLES as u64 {
            w.gap(&gap(40 + n, 41 + n));
        }
        assert_eq!(lost(32, 33), None);
    }

    /// **Unverified while the repair runs, below the hole's end**; once it
    /// is done, every account held is as it was: those it never read
    /// included, as age alone never makes one unverified.
    #[test]
    fn an_account_below_the_hole_is_unverified_until_the_repair_is_done() {
        let (store, _) = store();
        let mut w = store.writer().unwrap();
        assert!(!store.unverified(5), "no hole: nothing unverified");
        w.gap(&gap(10, 20));
        assert!(store.unverified(5) && store.unverified(19));
        assert!(!store.unverified(20), "written at the hole's end");
        w.repaired(20);
        assert!(!store.unverified(5), "the repair is done");
        assert_eq!(
            Coverage {
                covered_since: 20,
                reread_done_to: 20,
                unread_below: 20,
            },
            store.coverage()
        );
    }

    /// **A hole repaired in the middle of a longer repair leaves it where it
    /// was**: what is held from the first hole's end on is verified again,
    /// what is below it is not; the next hole takes it all back.
    #[test]
    fn a_hole_repaired_within_a_repair_does_not_undo_it() {
        let (store, _) = store();
        let mut w = store.writer().unwrap();
        w.gap(&gap(10, 20));
        w.gap(&gap(30, 40));
        assert!(store.unverified(19) && store.unverified(25) && store.unverified(39));
        w.repaired_past(20);
        assert!(store.unverified(19));
        assert!(!store.unverified(20) && !store.unverified(39));
        assert!(store.coverage().repairing(), "the first is not repaired");
        assert_eq!(store.coverage().read_from(), 41, "nor an absence proved");
        w.repaired_past(30);
        assert!(!store.unverified(20), "never forward");
        w.gap(&gap(50, 60));
        assert!(store.unverified(20) && store.unverified(59));
        w.repaired_past(20);
        w.repaired(60);
        assert!(!store.unverified(5));
        w.gap(&gap(70, 80));
        w.repaired_past(60);
        assert!(store.unverified(79), "nothing below 60 is read again");
    }

    /// **A dead slot's writes are unverified until read again**, alone:
    /// the slots beside it are not; [`super::DEAD`] at most at once.
    #[test]
    fn a_dead_slots_writes_are_unverified_until_read_again() {
        let (store, _) = store();
        let mut w = store.writer().unwrap();
        assert!(!store.has_dead());
        assert!(w.dead(101));
        assert!(w.dead(100));
        assert!(store.has_dead());
        assert_eq!(store.dead_slots(), [100, 101]);
        assert!(store.unverified(101) && !store.unverified(102) && !store.unverified(99));
        w.alive(101);
        assert!(!store.unverified(101) && store.unverified(100));
        w.alive(100);
        assert!(store.dead_slots().is_empty() && !store.has_dead());
        for slot in 0..super::DEAD as u64 {
            assert!(w.dead(slot));
        }
        assert!(!w.dead(10_000), "full: the caller makes a hole of it");
        assert!(!store.unverified(10_000));
    }

    /// **A write of a slot the chain left gives way to the fork it took**,
    /// whatever their slots: an account written at 20, a slot later left,
    /// is replaced by the feed's write of 15, then by a balance or a read
    /// of a lower slot again; a write of the left slot itself does not
    /// replace, and with no slot left the order of slots holds (red: the
    /// fork taken, numbered below the one left, was refused until a read
    /// past slot 20).
    #[test]
    fn a_write_of_a_left_slot_gives_way_to_the_fork_taken() {
        let (store, _) = store();
        let mut w = store.writer().unwrap();
        let k = key(9);
        w.put(write(k, 20, &[1]), Some(Role::Pool), Origin::Feed);
        let put = w.put(write(k, 15, &[2]), Some(Role::Pool), Origin::Feed);
        assert!(matches!(put, Put::Older(_)), "no slot left: {put:?}");
        assert!(w.dead(20));
        assert!(w.dead(18));
        let put = w.put(write(k, 18, &[3]), Some(Role::Pool), Origin::Feed);
        assert!(matches!(put, Put::Older(_)), "a left slot over a left slot");
        let put = w.put(write(k, 15, &[2]), Some(Role::Pool), Origin::Feed);
        assert!(matches!(put, Put::Replaced(_)), "{put:?}");
        assert!(matches!(store.get(&k), crate::Got::Present(_, 15, _)));
        let put = w.put(write(k, 12, &[4]), Some(Role::Pool), Origin::Read);
        assert!(matches!(put, Put::Older(_)), "15 is no left slot");
        w.put(write(key(8), 20, &[1]), Some(Role::Pool), Origin::Feed);
        let put = w.put(write(key(8), 12, &[4]), Some(Role::Pool), Origin::Read);
        assert!(matches!(put, Put::Replaced(_)), "a read over a left slot");
    }

    /// **A row's key and slot**, and a repair's walk: the keys held at the
    /// slots asked, an absence among them, shard by shard to the last.
    #[test]
    fn a_walk_gives_the_keys_held_at_the_slots_asked() {
        let (store, _) = store();
        let mut w = store.writer().unwrap();
        for n in 1..=40u8 {
            let put = w.put(
                write(key(n), u64::from(n), &[n]),
                Some(Role::Pool),
                Origin::Feed,
            );
            if n == 7 {
                let Put::New(at) = put else { panic!("{put:?}") };
                assert_eq!(store.row_of(at), Some((key(7), 7)));
            }
        }
        w.absent(&key(3), 30);
        let mut out = Vec::new();
        let mut next = Some(0);
        let mut calls = 0;
        while let Some(shard) = next {
            next = store.held_in(shard, 10..31, &mut out);
            calls += 1;
        }
        assert_eq!(calls, 16, "one shard a call");
        out.sort();
        let mut want: Vec<_> = (10..=30u8).map(key).collect();
        want.push(key(3));
        want.sort();
        assert_eq!(out, want);
    }
}
