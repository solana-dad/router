//! **The journal of slots, and the holes the stream shows.**
//!
//! The journal holds the last [`SLOTS`] slots: of each, the rows the feed
//! wrote at it, its parent where the provider says, and whether its fate
//! is settled. A slot the chain left is one said dead, or one not an
//! ancestor of a confirmed slot (the confirmed slot's parents traced
//! through the journal): the rows it wrote that still hold it are
//! unverified, and read first. A dead slot the journal no longer holds is
//! read as a hole is, by a walk of what the store holds at it. Without
//! parents or dead slots from the provider, nothing is judged: a dead
//! fork's write stays until written over.
//!
//! **Holes** the stream shows, besides those a feed says:
//!
//! - a session that ended (not told to stop): from the last whole slot,
//!   the head, to the next session's first slot;
//! - a session's first slot, where no end came before it, unless the
//!   session replays from the slot after the last whole one;
//! - a slot whose parent was never seen, within the [`REMEMBERED`] slots
//!   of the session: from the slot seen last below the parent; a slot a
//!   leader skipped is the parent of none, and declares nothing;
//! - the standby made the feed of record ([`crate::standby()`]): from the
//!   head to the first write of the new feed.
//!
//! A session begins and a hole ends at an event "at the tip": a write, a
//! transaction, or a slot processed; a slot confirmed or finalized comes
//! slots after its writes. A hole said twice (by the feed and by the slot
//! lane) is noted once.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use dad_source::{Gap, GapCause, SessionOpened, SlotSeen, SlotStatus, Why};
use dad_store::RowId;

/// **The slots the journal holds**, behind the head.
pub const SLOTS: u64 = 256;

/// **The rows it holds at most**, at 8 bytes each (~2 MiB): past it the
/// oldest slots go first.
pub const ROWS: usize = 262_144;

/// **The slots of a session remembered** to tell a parent never seen.
pub const REMEMBERED: u64 = 512;

/// The holes remembered, to note one said twice once.
const RECENT: usize = 16;

#[derive(Debug, Default)]
struct Entry {
    parent: Option<u64>,
    rows: Vec<RowId>,
    /// Judged: an ancestor of a confirmed slot, or left by the chain.
    settled: bool,
}

/// A hole open, ended by the next event at the tip past `last`.
#[derive(Debug, Clone, Copy)]
struct Open {
    last: u64,
    cause: GapCause,
    /// Ended by a write only, not by a slot: the standby made the feed of
    /// record streams its slots before its writes.
    writes_only: bool,
}

/// What the journal of a dead slot holds.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Fate {
    /// The rows it wrote.
    Rows(Vec<RowId>),
    /// It no longer holds the slot: what the store holds at it is walked.
    Gone,
    /// It wrote nothing the journal saw.
    Nothing,
}

#[derive(Debug, Default)]
pub(crate) struct Journal {
    slots: BTreeMap<u64, Entry>,
    rows: usize,
    /// The highest slot let go; none held at or below it.
    let_go: Option<u64>,
    /// The session's slots seen, its first at the tip, its highest.
    seen: BTreeSet<u64>,
    first: Option<u64>,
    highest: u64,
    replays_from: Option<u64>,
    open: Option<Open>,
    recent: VecDeque<Gap>,
    /// The tip: the highest slot processed, and its ancestors traced
    /// through the journal. A slot processed off them was left by the
    /// fork the chain builds on, until a confirmation says otherwise.
    tip: Option<u64>,
    tip_chain: BTreeSet<u64>,
    /// The slots left at the tip, not settled yet: one the tip comes back
    /// to is alive again.
    early: BTreeSet<u64>,
    /// The slots settled as left (said dead, or off a confirmed slot's
    /// fork), written or not: what the feed writes at one after is a
    /// fork's write come late, never put.
    gone: BTreeSet<u64>,
}

/// **What a slot's news changes**: the hole of a parent never seen, the
/// slots the chain left, and those left at the tip that a later tip is
/// built on again.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct News {
    pub missing: Option<Gap>,
    pub left: Vec<u64>,
    pub alive: Vec<u64>,
}

impl Journal {
    /// **A session opened**: where none ended before it, its first slot
    /// is a hole from the head.
    pub fn opened(&mut self, o: &SessionOpened, head: Option<u64>) {
        self.seen.clear();
        self.first = None;
        self.highest = 0;
        self.replays_from = o.replays_from;
        if self.open.is_none() {
            self.open = Some(Open {
                last: head.unwrap_or(0),
                cause: GapCause::Started,
                writes_only: false,
            });
        }
    }

    /// **A session ended**: unless told to stop, a hole from the head, or
    /// where no slot came the slot before the highest written.
    pub fn closed(&mut self, why: Why, head: Option<u64>, written: Option<u64>) {
        if why == Why::Stopped {
            return;
        }
        let Some(last) = head.or(written.map(|w| w.saturating_sub(1))) else {
            return;
        };
        let cause = if why == Why::Cut {
            GapCause::Overflow
        } else {
            GapCause::Detached
        };
        self.open = Some(match self.open {
            Some(open) if open.last <= last => open,
            _ => Open {
                last,
                cause,
                writes_only: false,
            },
        });
    }

    /// **The standby became the feed of record** at `head`: a hole to the
    /// new feed's first write. A hole still open (a switch back before the
    /// feed it switched to wrote anything) stays the one it was, from its
    /// lower end, as at a session's end.
    pub fn switched(&mut self, head: Option<u64>) {
        self.seen.clear();
        self.first = None;
        self.highest = 0;
        self.replays_from = None;
        let last = head.unwrap_or(0);
        self.open = Some(match self.open {
            Some(open) if open.last <= last => Open {
                writes_only: true,
                ..open
            },
            _ => Open {
                last,
                cause: GapCause::Detached,
                writes_only: true,
            },
        });
    }

    /// **An event at the tip**, of `slot` (`write`: an account or a
    /// transaction): the session's first, and the end of a hole open.
    pub fn tip(&mut self, slot: u64, write: bool) -> Option<Gap> {
        let Some(open) = self.open else {
            self.first.get_or_insert(slot);
            return None;
        };
        if slot <= open.last || (open.writes_only && !write) {
            return None;
        }
        self.first.get_or_insert(slot);
        self.open = None;
        if self
            .replays_from
            .is_some_and(|from| from <= open.last.saturating_add(1))
        {
            return None;
        }
        self.noted(Gap {
            last: open.last,
            resume: slot,
            cause: open.cause,
        })
    }

    /// **A hole the feed said**: it ends a hole open, from the lower of
    /// the two; `None` where it was noted already.
    pub fn said(&mut self, g: &Gap) -> Option<Gap> {
        let mut g = *g;
        if let Some(open) = self.open {
            if g.resume > open.last {
                g.last = g.last.min(open.last);
                self.open = None;
                self.first.get_or_insert(g.resume);
            }
        }
        self.noted(g)
    }

    /// `g`, unless a hole noted lately covers it.
    fn noted(&mut self, g: Gap) -> Option<Gap> {
        if self
            .recent
            .iter()
            .any(|r| r.last <= g.last && g.resume <= r.resume)
        {
            return None;
        }
        if self.recent.len() >= RECENT {
            self.recent.pop_front();
        }
        self.recent.push_back(g);
        Some(g)
    }

    /// **A slot's news**: the hole of a parent never seen, and the slots
    /// the chain left that it shows (said dead; off the fork a confirmed
    /// slot is on; off the fork of the tip, the highest slot processed,
    /// as soon as it is processed).
    pub fn slot(&mut self, s: &SlotSeen) -> News {
        if let Some(parent) = s.parent {
            if parent < s.slot {
                self.slots.entry(s.slot).or_default().parent = Some(parent);
            }
        }
        if s.status == SlotStatus::Dead {
            return News {
                left: self.left(s.slot),
                ..News::default()
            };
        }
        let missing = self.parent_missing(s);
        self.highest = self.highest.max(s.slot);
        self.seen.insert(s.slot);
        let floor = self.highest.saturating_sub(REMEMBERED - 1);
        while self.seen.first().is_some_and(|low| *low < floor) {
            self.seen.pop_first();
        }
        let (left, alive) = match s.status {
            SlotStatus::Confirmed | SlotStatus::Finalized => self.confirmed(s.slot),
            SlotStatus::Processed if s.parent.is_some() => self.processed(s.slot),
            _ => (Vec::new(), Vec::new()),
        };
        News {
            missing,
            left,
            alive,
        }
    }

    /// The ancestors of `slot`, itself included, traced through the
    /// journal's parents down to a settled one or one it does not hold.
    fn ancestors(&self, slot: u64) -> BTreeSet<u64> {
        let mut chain = BTreeSet::new();
        let mut at = slot;
        loop {
            chain.insert(at);
            let Some(e) = self.slots.get(&at) else { break };
            if e.settled && at != slot {
                break;
            }
            match e.parent {
                Some(parent) if self.slots.contains_key(&parent) => at = parent,
                _ => break,
            }
        }
        chain
    }

    /// **`slot` processed**: a new tip, whose fork leaves every slot above
    /// its lowest traced ancestor that is not on it and wrote something;
    /// or a slot below the tip off its fork, left. Those left at an
    /// earlier tip that the new one is built on are alive again.
    fn processed(&mut self, slot: u64) -> (Vec<u64>, Vec<u64>) {
        let mut left = Vec::new();
        let mut alive = Vec::new();
        if self.tip.is_none_or(|tip| slot > tip) {
            let chain = self.ancestors(slot);
            let low = chain.first().copied().unwrap_or(slot);
            let off: Vec<(u64, bool)> = self
                .slots
                .range(low..slot)
                .filter(|(_, e)| !e.settled)
                .map(|(s, e)| (*s, !e.rows.is_empty()))
                .collect();
            for (s, wrote) in off {
                let on = chain.contains(&s);
                if !on && self.early.insert(s) && wrote {
                    left.push(s);
                }
                if on && self.early.remove(&s) {
                    alive.push(s);
                }
            }
            self.tip = Some(slot);
            self.tip_chain = chain;
        } else if !self.tip_chain.contains(&slot) {
            // Off the tip's fork, written or not: what it writes after is
            // held back ([`Journal::is_off`]).
            let wrote = self
                .slots
                .get(&slot)
                .is_some_and(|e| !e.settled && !e.rows.is_empty());
            if self.early.insert(slot) && wrote {
                left.push(slot);
            }
        }
        (left, alive)
    }

    /// **Whether `slot` is off the tip's fork**, left at the tip and not
    /// settled: what the feed writes at it is held back.
    pub fn is_off(&self, slot: u64) -> bool {
        self.early.contains(&slot)
    }

    /// **Whether `slot` was settled as left**: what the feed writes at it
    /// is a fork's write come late, never put.
    pub fn is_gone(&self, slot: u64) -> bool {
        self.gone.contains(&slot)
    }

    fn parent_missing(&mut self, s: &SlotSeen) -> Option<Gap> {
        let first = self.first?;
        let parent = s.parent?;
        let low = first.max(self.highest.saturating_sub(REMEMBERED - 1));
        if parent <= low || parent >= s.slot || self.seen.contains(&parent) {
            return None;
        }
        // Known lost now: said once.
        self.seen.insert(parent);
        let last = self
            .seen
            .range(low..parent)
            .next_back()
            .copied()
            .unwrap_or(first);
        self.noted(Gap {
            last,
            resume: s.slot,
            cause: GapCause::ParentMissing,
        })
    }

    /// The slot `dead` was said dead: settled, and left by the chain where
    /// it wrote something.
    fn left(&mut self, dead: u64) -> Vec<u64> {
        self.gone.insert(dead);
        // Left at the tip already: settled, read again then.
        if self.early.remove(&dead) {
            if let Some(e) = self.slots.get_mut(&dead) {
                e.settled = true;
            }
            return Vec::new();
        }
        match self.slots.get_mut(&dead) {
            Some(e) if !e.settled => {
                e.settled = true;
                vec![dead]
            }
            Some(_) => Vec::new(),
            // Not held: what it wrote is walked, or it wrote nothing.
            None => vec![dead],
        }
    }

    /// `slot` confirmed: its ancestors, traced through the journal, are
    /// settled; a slot between the lowest of them and it that is not one
    /// of them, and wrote something, was left by the chain, unless it was
    /// at the tip already; one left at the tip that is one of them is
    /// alive again.
    fn confirmed(&mut self, slot: u64) -> (Vec<u64>, Vec<u64>) {
        let mut ancestors = BTreeSet::new();
        let mut at = slot;
        loop {
            ancestors.insert(at);
            let Some(e) = self.slots.get(&at) else { break };
            // An ancestor settled before: what is below it was judged then.
            if e.settled && at != slot {
                break;
            }
            match e.parent {
                Some(parent) if self.slots.contains_key(&parent) => at = parent,
                _ => break,
            }
        }
        let low = at;
        let mut left = Vec::new();
        let mut alive = Vec::new();
        for (s, e) in self.slots.range_mut(low..=slot) {
            if e.settled {
                continue;
            }
            e.settled = true;
            let early = self.early.remove(s);
            if !ancestors.contains(s) {
                self.gone.insert(*s);
            }
            if !ancestors.contains(s) && !e.rows.is_empty() && !early {
                left.push(*s);
            }
            // Left at a tip the chain did not keep: alive again.
            if ancestors.contains(s) && early {
                alive.push(*s);
            }
        }
        (left, alive)
    }

    /// **What the journal holds of the dead slot `slot`.**
    pub fn fate(&self, slot: u64) -> Fate {
        match self.slots.get(&slot) {
            Some(e) if !e.rows.is_empty() => Fate::Rows(e.rows.clone()),
            Some(_) => Fate::Nothing,
            None if self.let_go.is_some_and(|gone| slot <= gone) => Fate::Gone,
            None => Fate::Nothing,
        }
    }

    /// The feed wrote the row `at` at `slot`.
    pub fn wrote(&mut self, slot: u64, at: RowId) {
        if self.let_go.is_some_and(|gone| slot <= gone) {
            return;
        }
        self.slots.entry(slot).or_default().rows.push(at);
        self.rows += 1;
        while self.rows > ROWS {
            if !self.let_go_oldest() {
                break;
            }
        }
    }

    /// Lets go the slots more than [`SLOTS`] behind `head`.
    pub fn trim(&mut self, head: u64) {
        let floor = head.saturating_sub(SLOTS);
        while self.gone.first().is_some_and(|s| *s < floor) {
            self.gone.pop_first();
        }
        while self.early.first().is_some_and(|s| *s < floor) {
            self.early.pop_first();
        }
        while self
            .slots
            .first_key_value()
            .is_some_and(|(s, _)| *s < floor)
        {
            self.let_go_oldest();
        }
    }

    fn let_go_oldest(&mut self) -> bool {
        match self.slots.pop_first() {
            Some((slot, e)) => {
                self.rows -= e.rows.len();
                self.early.remove(&slot);
                self.let_go = Some(self.let_go.map_or(slot, |gone| gone.max(slot)));
                true
            }
            None => false,
        }
    }

    /// The rows it holds, and the slots.
    #[cfg(test)]
    pub fn held(&self) -> (usize, usize) {
        (self.rows, self.slots.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(slot: u64, parent: Option<u64>, status: SlotStatus) -> SlotSeen {
        SlotSeen {
            slot,
            parent,
            status,
        }
    }

    fn opened(replays_from: Option<u64>) -> SessionOpened {
        SessionOpened {
            session: 1,
            replays_from,
        }
    }

    fn row(n: u32) -> RowId {
        RowId::new(0, n).unwrap()
    }

    /// **A withheld slot is a hole, a
    /// skipped one is not.** A slot whose parent never came is a hole
    /// from the slot seen below it; a slot whose parent skipped slots it
    /// saw declares nothing (red: the parent not read).
    #[test]
    fn a_withheld_slot_is_a_hole_and_a_skipped_one_is_not() {
        let mut j = Journal::default();
        j.opened(&opened(None), None);
        assert_eq!(j.tip(100, false).map(|g| g.cause), Some(GapCause::Started));
        let processed = SlotStatus::Processed;
        assert_eq!(j.slot(&slot(100, Some(99), processed)).missing, None);
        // 101 skipped by its leader: 102's parent is 100, seen.
        assert_eq!(j.slot(&slot(102, Some(100), processed)).missing, None);
        // 103 withheld: 104's parent never came.
        assert_eq!(
            j.slot(&slot(104, Some(103), processed)).missing,
            Some(Gap {
                last: 102,
                resume: 104,
                cause: GapCause::ParentMissing
            })
        );
        // Said once.
        assert_eq!(
            j.slot(&slot(104, Some(103), SlotStatus::Confirmed)).missing,
            None
        );
    }

    /// A session's end is a hole from the head to the next session's
    /// first event at the tip; a replay from no later than the slot after
    /// the head is none; a first session with no end before it is a hole
    /// from the head.
    #[test]
    fn a_session_ended_is_a_hole_to_the_next_ones_first_slot() {
        let mut j = Journal::default();
        j.opened(&opened(None), Some(50));
        let started = j.tip(60, true).unwrap();
        assert_eq!(
            (started.last, started.resume, started.cause),
            (50, 60, GapCause::Started)
        );
        j.closed(Why::Broken, Some(70), Some(71));
        j.opened(&opened(None), Some(70));
        // A slot confirmed of before the hole does not end it.
        assert_eq!(j.tip(70, false), None);
        let detached = j.tip(80, false).unwrap();
        assert_eq!(
            (detached.last, detached.resume, detached.cause),
            (70, 80, GapCause::Detached)
        );
        // A replay from the slot after the head: no hole.
        j.closed(Why::Ended, Some(90), None);
        j.opened(&opened(Some(91)), Some(90));
        assert_eq!(j.tip(95, true), None);
        // Told to stop: no hole.
        j.closed(Why::Stopped, Some(100), None);
        j.opened(&opened(None), Some(100));
        assert_eq!(j.tip(110, true).map(|g| g.cause), Some(GapCause::Started));
    }

    /// **A hole said twice is noted once**, and one inside a hole noted
    /// lately too (red: every hole noted as said).
    #[test]
    fn a_hole_said_twice_is_noted_once() {
        let mut j = Journal::default();
        let g = Gap {
            last: 100,
            resume: 140,
            cause: GapCause::Announced,
        };
        assert_eq!(j.said(&g), Some(g));
        assert_eq!(j.said(&g), None);
        let inside = Gap {
            last: 110,
            resume: 130,
            cause: GapCause::ParentMissing,
        };
        assert_eq!(j.said(&inside), None);
        let wider = Gap { last: 90, ..g };
        assert_eq!(j.said(&wider), Some(wider));
    }

    /// **A replay that starts one slot late is a hole**: from the slot
    /// after the head, none; from the one after that, the slot between
    /// was lost (red: a replay one slot late taken as whole).
    #[test]
    fn a_replay_one_slot_late_is_a_hole() {
        let mut j = Journal::default();
        j.closed(Why::Broken, Some(90), None);
        j.opened(&opened(Some(91)), Some(90));
        assert_eq!(j.tip(95, true), None);
        j.closed(Why::Broken, Some(100), None);
        j.opened(&opened(Some(102)), Some(100));
        let late = j.tip(105, true).unwrap();
        assert_eq!((late.last, late.resume), (100, 105));
    }

    /// **A switch back before the new feed wrote keeps the first switch's
    /// hole from its lower end**: switched at head 10, the new feed gave
    /// slots to 35 and no write, switched back at 35: the hole is from 10
    /// (red: from 35, the slots 11 to 35 in no hole).
    #[test]
    fn a_switch_back_keeps_the_open_hole_from_its_lower_end() {
        let mut j = Journal::default();
        j.switched(Some(10));
        for s in 11..=35 {
            assert_eq!(j.tip(s, false), None, "a slot does not end it");
        }
        j.switched(Some(35));
        let g = j.tip(40, true).unwrap();
        assert_eq!((g.last, g.resume, g.cause), (10, 40, GapCause::Detached));
    }

    /// **A slot the chain left**: one said dead, and one off the fork a
    /// confirmed slot is on, each once; its rows are held while the
    /// journal holds the slot, and a dead slot it let go is walked.
    #[test]
    fn a_slot_off_the_confirmed_fork_is_left_by_the_chain() {
        let mut j = Journal::default();
        let processed = SlotStatus::Processed;
        // 100 -> 101 (a fork, written), 100 -> 102 -> 103: the slots seen
        // without their parents, as a feed that names none.
        for s in [100, 101, 102, 103] {
            j.slot(&slot(s, None, processed));
            j.wrote(s, row(s as u32));
        }
        for (s, p) in [(100, 99), (101, 100), (102, 100), (103, 102)] {
            j.slots.entry(s).or_default().parent = Some(p);
        }
        assert_eq!(
            j.slot(&slot(103, Some(102), SlotStatus::Confirmed)).left,
            [101]
        );
        assert_eq!(
            j.slot(&slot(103, Some(102), SlotStatus::Finalized)).left,
            Vec::<u64>::new()
        );
        assert_eq!(j.fate(101), Fate::Rows(vec![row(101)]));
        // Said dead after it was settled: nothing more.
        assert!(j.slot(&slot(101, None, SlotStatus::Dead)).left.is_empty());
        // 104 written, then said dead.
        j.wrote(104, row(104));
        assert_eq!(j.slot(&slot(104, Some(103), SlotStatus::Dead)).left, [104]);
        // Let go: a dead slot it held no more is walked.
        j.trim(104 + SLOTS + 1);
        assert_eq!(j.held(), (0, 0));
        assert_eq!(j.fate(104), Fate::Gone);
        assert_eq!(j.slot(&slot(104, None, SlotStatus::Dead)).left, [104]);
        assert_eq!(j.fate(10_000), Fate::Nothing);
    }

    /// **A fork is left as soon as a slot processed shows it**, not at the
    /// confirmation: 100 -> 104 (written) is the tip; 102 and 103, built on
    /// 100 and processed below it, are off its fork and left; 105, built on
    /// 103, is the new tip: 104 is left, and 102 and 103 are alive again.
    /// The confirmation of 105 leaves nothing more, and one of 104's fork
    /// would bring it back (red: every fork left only at the confirmation).
    #[test]
    fn a_fork_is_left_as_soon_as_a_slot_processed_shows_it() {
        let mut j = Journal::default();
        let processed = SlotStatus::Processed;
        let tell = |j: &mut Journal, s: u64, p: u64| {
            j.wrote(s, row(s as u32));
            j.slot(&slot(s, Some(p), processed))
        };
        assert_eq!(tell(&mut j, 100, 99), News::default());
        assert_eq!(tell(&mut j, 104, 100), News::default());
        assert_eq!(tell(&mut j, 102, 100).left, [102]);
        assert_eq!(tell(&mut j, 103, 102).left, [103]);
        let news = tell(&mut j, 105, 103);
        assert_eq!((news.left, news.alive), (vec![104], vec![102, 103]));
        let confirmed = j.slot(&slot(105, Some(103), SlotStatus::Confirmed));
        assert_eq!((confirmed.left, confirmed.alive), (vec![], vec![]));
        assert!(j.slot(&slot(104, None, SlotStatus::Dead)).left.is_empty());
    }

    /// The journal holds [`ROWS`] rows at most: past them the oldest
    /// slots go.
    #[test]
    fn the_journal_lets_its_oldest_slots_go_past_its_rows() {
        let mut j = Journal::default();
        for n in 0..ROWS as u32 {
            j.wrote(1, row(n % 1_000));
        }
        j.wrote(2, row(1));
        assert_eq!(j.held(), (1, 1));
        assert_eq!(j.fate(1), Fate::Gone);
        j.wrote(1, row(2));
        assert_eq!(j.held(), (1, 1), "a slot let go takes no row");
    }
}
