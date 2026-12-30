//! **The queue from a feed to the loop**, bounded in bytes, and the bell
//! every lane into the loop rings.
//!
//! A feed pushes into a [`QueueSink`]; the loop takes from the [`Queue`].
//! Full, the sink answers [`Pushed::Full`] and the feed waits, its socket
//! with it. **Full for [`CUT_AFTER`]**, the sink cuts: it takes what the
//! feed pushes and drops it, accounts, transactions, slots and blocks
//! alike (a session's opening and end, a hole a feed says and a slot said
//! dead still go in), until the queue is down to half its bound; it then
//! puts in the
//! hole it made ([`GapCause::Overflow`]), before the first event it takes
//! again: from below the lowest slot it dropped a write of (an account, a
//! transaction, or a slot processed: what comes at the stream's tip, an
//! account as it was when the session began left out) to
//! the slot of that event, and never below the slot after the highest it
//! dropped a write of: the first event taken again may be an older slot's
//! news, a slot confirmed or finalized slots after its writes. A
//! feed that cuts its session itself when the router takes nothing does
//! so before or after; either way the router knows the hole.
//!
//! Every lane into the loop (each feed's queue, the inbox) rings one
//! [`Bell`]: the loop sleeps on it while all are empty, and wakes at the
//! first thing any of them is given.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use dad_source::{Abilities, Event, Gap, GapCause, Pushed, Sink, SlotStatus};

/// **What the queue from a feed holds at most**, in bytes: past it the
/// feed waits, and its socket with it.
pub const QUEUE_BYTES: u64 = 64 << 20;

/// **How long a queue stays full before it cuts**: what the feed pushes
/// then is dropped, and the hole it makes is put in the queue.
pub const CUT_AFTER: Duration = Duration::from_secs(2);

/// **The bell**: rung by every lane into the loop, slept on by the loop.
#[derive(Debug, Default)]
pub(crate) struct Bell {
    rung: Mutex<u64>,
    wake: Condvar,
}

impl Bell {
    fn rung(&self) -> MutexGuard<'_, u64> {
        self.rung.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Something was put in a lane.
    pub fn ring(&self) {
        *self.rung() += 1;
        self.wake.notify_all();
    }

    /// How many times it was rung: what [`Bell::wait`] compares.
    pub fn count(&self) -> u64 {
        *self.rung()
    }

    /// Sleeps until it is rung past `seen`, `wait` at most.
    pub fn wait(&self, seen: u64, wait: Duration) {
        let rung = self.rung();
        if *rung != seen || wait.is_zero() {
            return;
        }
        drop(
            self.wake
                .wait_timeout_while(rung, wait, |rung| *rung == seen)
                .unwrap_or_else(PoisonError::into_inner),
        );
    }
}

/// **The share of its bound a queue holds once the writer is behind the
/// feed**: an eighth. A repair gives way there ([`crate::boundary`]), long
/// before the queue is full and the feed, waiting, is cut.
pub(crate) const BEHIND_AT: u64 = 8;

/// **The share of its bound a queue holds once the writer is late**: a
/// 256th, a few hundredths of a second of a busy feed. The writer passes over
/// boundaries there ([`crate::boundary`]) until the queue holds less, long
/// before a repair gives way.
pub(crate) const LATE_AT: u64 = 256;

/// A cut under way: the lowest and highest slots it dropped a write of,
/// an event at the stream's tip ([`tip_of`]).
#[derive(Debug, Clone, Copy)]
struct Cut {
    lost: Option<(u64, u64)>,
}

impl Cut {
    /// The writes of `low..=high` dropped.
    fn with(self, low: u64, high: u64) -> Cut {
        Cut {
            lost: Some(
                self.lost
                    .map_or((low, high), |(l, h)| (l.min(low), h.max(high))),
            ),
        }
    }
}

/// What a lane holds, and whether its sending side is gone.
#[derive(Debug)]
pub(crate) struct Lane<T> {
    items: VecDeque<(T, u64)>,
    bytes: u64,
    closed: bool,
    /// Since when it answered full, with nothing taken since.
    full_since: Option<Instant>,
    cut: Option<Cut>,
    /// The highest slot of the accounts a session began with that a cut
    /// dropped, until the next event at the stream's tip.
    began: Option<u64>,
}

/// **A lane between threads**: a lock, and the bell it rings.
#[derive(Debug)]
pub(crate) struct Shared<T> {
    lane: Mutex<Lane<T>>,
    bell: Mutex<Arc<Bell>>,
    /// Events a cut dropped.
    pub cut: AtomicU64,
}

impl<T> Shared<T> {
    pub fn new(bell: Arc<Bell>) -> Arc<Shared<T>> {
        Arc::new(Shared {
            lane: Mutex::new(Lane {
                items: VecDeque::new(),
                bytes: 0,
                closed: false,
                full_since: None,
                cut: None,
                began: None,
            }),
            bell: Mutex::new(bell),
            cut: AtomicU64::new(0),
        })
    }

    pub fn lane(&self) -> MutexGuard<'_, Lane<T>> {
        self.lane.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn bell(&self) -> Arc<Bell> {
        self.bell
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Rings `bell` from now on.
    pub fn ring_on(&self, bell: Arc<Bell>) {
        *self.bell.lock().unwrap_or_else(PoisonError::into_inner) = bell;
    }

    /// Whether its sending side is gone.
    pub fn closed(&self) -> bool {
        self.lane().closed
    }

    pub fn close(&self) {
        self.lane().closed = true;
        self.bell().ring();
    }

    /// Puts `item`, counted at `bytes`, and rings.
    pub fn put(&self, item: T, bytes: u64) {
        let mut lane = self.lane();
        lane.items.push_back((item, bytes));
        lane.bytes += bytes;
        drop(lane);
        self.bell().ring();
    }

    /// The first item: `Err(true)` where none is left and none will come.
    pub fn take(&self) -> Result<T, bool> {
        let mut lane = self.lane();
        match lane.items.pop_front() {
            Some((item, bytes)) => {
                lane.bytes -= bytes;
                Ok(item)
            }
            None => Err(lane.closed),
        }
    }

    /// The bytes it holds; `None` where it holds nothing.
    pub fn held(&self) -> Option<u64> {
        let lane = self.lane();
        (!lane.items.is_empty()).then_some(lane.bytes)
    }

    /// Whether it holds nothing.
    pub fn is_empty(&self) -> bool {
        self.lane().items.is_empty()
    }

    /// How many items it holds.
    pub fn len(&self) -> usize {
        self.lane().items.len()
    }

    /// Every item held, dropped: how many.
    pub fn clear(&self) -> u64 {
        let mut lane = self.lane();
        let n = lane.items.len() as u64;
        lane.items.clear();
        lane.bytes = 0;
        n
    }
}

/// **The loop's side of the queue from a feed** ([`queue`]), or of the two
/// queues of a feed of record and its standby ([`crate::standby()`]).
pub struct Queue {
    pub(crate) lanes: Vec<Arc<Shared<Event>>>,
    pub(crate) bell: Arc<Bell>,
    pub(crate) abilities: Abilities,
    pub(crate) standby: Option<crate::standby::Standby>,
    pub(crate) mints: bool,
    /// The bytes a lane holds once the writer is behind ([`BEHIND_AT`]).
    pub(crate) behind: u64,
    /// The bytes a lane holds once the writer is late ([`LATE_AT`]).
    pub(crate) late: u64,
}

impl Queue {
    /// **What the feed can do**, as it said at start: whether a hole is
    /// repaired by its blocks' keys ([`Abilities::blocks`]). The baseline
    /// where it is not said: a hole is repaired by reading again what is
    /// held.
    pub fn abilities(mut self, abilities: Abilities) -> Queue {
        self.abilities = abilities;
        self
    }

    /// **The feed streams every mint** ([`crate::lost::mint_filters`]):
    /// a mint held long is not read again where a transaction moves its
    /// tokens, as the feed brings each write of it. Not by default.
    pub fn mints(mut self, streamed: bool) -> Queue {
        self.mints = streamed;
        self
    }

    /// Events a cut dropped so far, of every lane.
    pub fn cut(&self) -> u64 {
        self.lanes
            .iter()
            .map(|lane| lane.cut.load(Ordering::Relaxed))
            .sum()
    }
}

/// **The feed's side of the queue** ([`queue`]): a [`Sink`]. Dropped, it
/// closes the queue: the loop ends once it took what is left.
pub struct QueueSink {
    pub(crate) shared: Arc<Shared<Event>>,
    pub(crate) bound: u64,
}

/// **A queue from a feed to the loop** of `bound` bytes ([`QUEUE_BYTES`]):
/// an event is counted at its account's or transaction's bytes and 128
/// more. Full, it answers [`Pushed::Full`] and the feed waits; an event
/// alone over the bound is taken into an empty queue. Full for
/// [`CUT_AFTER`], it cuts: it drops what the feed pushes until it is down
/// to half its bound, then puts in the hole it made, before the first
/// event it takes again.
pub fn queue(bound: u64) -> (Queue, QueueSink) {
    let bell = Arc::new(Bell::default());
    let shared = Shared::new(bell.clone());
    (
        Queue {
            lanes: vec![shared.clone()],
            bell,
            abilities: Abilities::baseline(),
            standby: None,
            mints: false,
            behind: bound / BEHIND_AT,
            late: bound / LATE_AT,
        },
        QueueSink { shared, bound },
    )
}

/// What an event is counted at in the queue.
pub(crate) fn bytes_of(e: &Event) -> u64 {
    128 + match e {
        Event::Account(w) => w.data.len() as u64,
        Event::Transaction(tx) => {
            tx.keys.len() as u64 * 33
                + tx.instructions
                    .iter()
                    .map(|ix| (ix.accounts.len() + ix.data.len()) as u64 + 32)
                    .sum::<u64>()
                + tx.balances.len() as u64 * 160
        }
        _ => 0,
    }
}

/// The slot an event is of, where it has one.
pub(crate) fn slot_of(e: &Event) -> Option<u64> {
    match e {
        Event::Account(w) => Some(w.slot),
        Event::Transaction(tx) => Some(tx.slot),
        Event::Slot(s) => Some(s.slot),
        Event::Block(b) => Some(b.slot),
        Event::Opened(_) | Event::Gap(_) | Event::Closed(_) => None,
    }
}

/// The slot of an event at the stream's tip: a write, a transaction, a
/// slot processed. A slot confirmed, finalized or dead, and a block's
/// meta, come slots after the writes of their slot.
pub(crate) fn tip_of(e: &Event) -> Option<u64> {
    match e {
        Event::Account(w) => Some(w.slot),
        Event::Transaction(tx) => Some(tx.slot),
        Event::Slot(s) if s.status == SlotStatus::Processed => Some(s.slot),
        _ => None,
    }
}

impl Sink for QueueSink {
    fn push(&mut self, e: Event) -> Pushed {
        self.give(e, false)
    }

    fn push_startup(&mut self, e: Event) -> Pushed {
        self.give(e, true)
    }
}

impl<T> Lane<T> {
    /// `e` dropped by `cut`. An account as it was when the session began
    /// (`startup`) begins no hole: what the store holds of it is as new, or
    /// in the hole said as the session's first event at the tip comes. Only
    /// where it was written at that event's slot or later is it in none.
    fn dropped(&mut self, cut: Cut, e: &Event, startup: bool) {
        self.cut = Some(match tip_of(e) {
            Some(s) if startup => {
                self.began = self.began.max(Some(s));
                cut
            }
            Some(s) => cut.with(s, self.began.take().map_or(s, |b| b.max(s))),
            None => cut,
        });
    }
}

impl QueueSink {
    fn give(&mut self, e: Event, startup: bool) -> Pushed {
        let bytes = bytes_of(&e);
        let slot = slot_of(&e);
        let mut hole = Cut { lost: None };
        let mut lane = self.shared.lane();
        if let Some(cut) = lane.cut {
            // A slot said dead goes in as a session's end does: what the
            // loop holds of it is read again only if it hears of it.
            let dead = matches!(&e, Event::Slot(s) if s.status == SlotStatus::Dead);
            match slot.filter(|_| !dead) {
                // Still over half its bound: dropped.
                Some(_) if lane.bytes > self.bound / 2 => {
                    lane.dropped(cut, &e, startup);
                    drop(lane);
                    self.shared.cut.fetch_add(1, Ordering::Relaxed);
                    return Pushed::Taken;
                }
                // Room again: the hole it made, then the event.
                Some(_) => {
                    lane.cut = None;
                    hole = cut;
                }
                // A session's opening or end, a hole the feed says, a slot
                // said dead: in.
                None => {}
            }
        } else if !lane.items.is_empty() && lane.bytes.saturating_add(bytes) > self.bound {
            let now = Instant::now();
            let since = *lane.full_since.get_or_insert(now);
            if slot.is_none() || now.duration_since(since) < CUT_AFTER {
                return Pushed::Full(e);
            }
            // Full for as long as it may be: the cut begins with this one.
            lane.full_since = None;
            lane.dropped(Cut { lost: None }, &e, startup);
            drop(lane);
            self.shared.cut.fetch_add(1, Ordering::Relaxed);
            return Pushed::Taken;
        }
        lane.full_since = None;
        if let Some(s) = tip_of(&e).filter(|_| !startup) {
            if let Some(began) = lane.began.take().filter(|began| *began >= s) {
                hole = hole.with(s, began);
            }
        }
        if let (Some((low, high)), Some(s)) = (hole.lost, slot) {
            let gap = Event::Gap(Gap {
                last: low.saturating_sub(1),
                resume: s.max(high.saturating_add(1)),
                cause: GapCause::Overflow,
            });
            lane.items.push_back((gap, 128));
            lane.bytes += 128;
        }
        lane.items.push_back((e, bytes));
        lane.bytes += bytes;
        drop(lane);
        self.shared.bell().ring();
        Pushed::Taken
    }
}

impl Drop for QueueSink {
    fn drop(&mut self) {
        self.shared.close();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use dad_source::{AccountWrite, Event, GapCause, Pushed, Sink, WriteOrder};
    use dad_store::Address;

    use super::*;

    fn account(n: u8, slot: u64) -> Event {
        Event::Account(AccountWrite {
            key: Address::new_from_array([n; 32]),
            owner: Address::new_from_array([0xEE; 32]),
            lamports: 1,
            data: Arc::from(vec![n; 72]),
            slot,
            order: WriteOrder::UNKNOWN,
            cause: None,
        })
    }

    fn taken(queue: &Queue) -> Vec<Event> {
        let mut out = Vec::new();
        while let Ok(e) = queue.lanes[0].take() {
            out.push(e);
        }
        out
    }

    /// **Full for two seconds, the queue cuts**: what the feed pushes is
    /// dropped until the queue is down to half its bound, then the hole
    /// goes in, from the lowest slot dropped to the slot of the first event
    /// taken again, before it. Under two seconds the feed waits.
    #[test]
    fn a_queue_full_for_two_seconds_cuts_with_a_hole() {
        // 200 bytes an event: three fit.
        let (queue, mut sink) = queue(600);
        for n in 1..=3 {
            assert_eq!(sink.push(account(n, 10)), Pushed::Taken);
        }
        let third = account(3, 11);
        assert_eq!(sink.push(third.clone()), Pushed::Full(third.clone()));
        std::thread::sleep(CUT_AFTER / 2);
        assert_eq!(sink.push(third.clone()), Pushed::Full(third.clone()));
        std::thread::sleep(CUT_AFTER / 2 + Duration::from_millis(50));
        // Two seconds full: taken, and dropped.
        assert_eq!(sink.push(third), Pushed::Taken);
        assert_eq!(sink.push(account(4, 12)), Pushed::Taken);
        assert_eq!(queue.cut(), 2);
        // The loop takes one: half the bound, the cut goes on.
        assert!(queue.lanes[0].take().is_ok());
        assert_eq!(sink.push(account(5, 13)), Pushed::Taken);
        assert_eq!(queue.cut(), 3);
        // Down to half: the hole, then the event.
        assert!(queue.lanes[0].take().is_ok());
        assert_eq!(sink.push(account(6, 14)), Pushed::Taken);
        let rest = taken(&queue);
        assert_eq!(rest.len(), 3);
        assert_eq!(
            rest[1],
            Event::Gap(Gap {
                last: 10,
                resume: 14,
                cause: GapCause::Overflow
            })
        );
        assert_eq!(rest[2], account(6, 14));
        assert_eq!(queue.cut(), 3);
    }

    /// **A slot said dead is never dropped by a cut**: it goes in, not
    /// counted as dropped, while the writes around it are (red: dropped
    /// with the rest, the dead slot's writes then served as written).
    #[test]
    fn a_cut_keeps_a_slot_said_dead() {
        let dead = Event::Slot(dad_source::SlotSeen {
            slot: 1_002,
            parent: None,
            status: SlotStatus::Dead,
        });
        let (queue, mut sink) = queue(600);
        for n in 1..=3 {
            assert_eq!(sink.push(account(n, 1_000)), Pushed::Taken);
        }
        let first = account(4, 1_004);
        assert_eq!(sink.push(first.clone()), Pushed::Full(first.clone()));
        std::thread::sleep(CUT_AFTER + Duration::from_millis(50));
        assert_eq!(sink.push(first), Pushed::Taken);
        assert_eq!(sink.push(dead.clone()), Pushed::Taken);
        assert_eq!(sink.push(account(5, 1_005)), Pushed::Taken);
        assert_eq!(queue.cut(), 2);
        let rest = taken(&queue);
        assert_eq!(rest.len(), 4);
        assert_eq!(rest[3], dead);
    }

    /// **A cut's hole ends past every write it dropped**, though the first
    /// event taken again is an older slot's news (a slot finalized slots
    /// after its writes); and it starts below the lowest write dropped,
    /// not below an old slot's news it dropped (red: the hole ending at the
    /// slot of the first event taken again, 979, below the write at 1,005).
    #[test]
    fn a_cuts_hole_ends_past_every_write_it_dropped() {
        let finalized = |slot| {
            Event::Slot(dad_source::SlotSeen {
                slot,
                parent: None,
                status: SlotStatus::Finalized,
            })
        };
        let (queue, mut sink) = queue(600);
        for n in 1..=3 {
            assert_eq!(sink.push(account(n, 1_000)), Pushed::Taken);
        }
        let first = account(4, 1_004);
        assert_eq!(sink.push(first.clone()), Pushed::Full(first.clone()));
        std::thread::sleep(CUT_AFTER + Duration::from_millis(50));
        // Dropped: a write at 1,004, an old slot's news, a write at 1,005.
        assert_eq!(sink.push(first), Pushed::Taken);
        assert_eq!(sink.push(finalized(970)), Pushed::Taken);
        assert_eq!(sink.push(account(5, 1_005)), Pushed::Taken);
        assert_eq!(queue.cut(), 3);
        assert!(queue.lanes[0].take().is_ok());
        assert!(queue.lanes[0].take().is_ok());
        // Room again: the first event taken is an older slot's news.
        assert_eq!(sink.push(finalized(979)), Pushed::Taken);
        let rest = taken(&queue);
        assert_eq!(
            rest[1],
            Event::Gap(Gap {
                last: 1_003,
                resume: 1_006,
                cause: GapCause::Overflow
            })
        );
        assert_eq!(rest[2], finalized(979));
    }

    /// The queue filled, cut with `dropped` (each whether the session began
    /// with it), and with room again: what is taken once `then` came.
    fn cut_of(held: [u64; 3], dropped: &[(u64, bool)], then: u64) -> Vec<Event> {
        let (queue, mut sink) = queue(600);
        for slot in held {
            assert_eq!(sink.push(account(1, slot)), Pushed::Taken);
        }
        let mut give = |(slot, startup)| {
            if startup {
                sink.push_startup(account(2, slot))
            } else {
                sink.push(account(2, slot))
            }
        };
        assert!(matches!(give(dropped[0]), Pushed::Full(_)));
        std::thread::sleep(CUT_AFTER + Duration::from_millis(50));
        for d in dropped {
            assert_eq!(give(*d), Pushed::Taken);
        }
        assert_eq!(queue.cut(), dropped.len() as u64);
        assert!(queue.lanes[0].take().is_ok());
        assert!(queue.lanes[0].take().is_ok());
        assert_eq!(give((then, false)), Pushed::Taken);
        taken(&queue)
            .into_iter()
            .filter(|e| matches!(e, Event::Gap(_)))
            .collect()
    }

    fn overflow(last: u64, resume: u64) -> Vec<Event> {
        vec![Event::Gap(Gap {
            last,
            resume,
            cause: GapCause::Overflow,
        })]
    }

    /// **An account a session began with begins no hole** (red: the hole was
    /// said from 799, and everything held read again): it runs from the
    /// lowest live write dropped, and there is none where none was.
    #[test]
    fn an_account_a_session_began_with_begins_no_hole() {
        assert_eq!(
            cut_of(
                [5_000; 3],
                &[(5_001, false), (800, true), (4_998, false)],
                5_003
            ),
            overflow(4_997, 5_003)
        );
        assert_eq!(cut_of([5_000; 3], &[(800, true), (900, true)], 5_003), []);
    }

    /// **A state read once the session had begun is in the hole**: written at
    /// the slot of the first live event or later, it may be all that is told
    /// of that write.
    #[test]
    fn a_state_newer_than_the_first_live_event_is_in_the_hole() {
        assert_eq!(
            cut_of([700; 3], &[(800, true), (5_004, true)], 5_003),
            overflow(5_002, 5_005)
        );
        assert_eq!(
            cut_of([700; 3], &[(5_004, true), (5_003, false)], 5_010),
            overflow(5_002, 5_010)
        );
    }

    /// **A live write dropped is said however old it is**: the newest of its
    /// account, it may come long after its slot.
    #[test]
    fn a_live_write_dropped_is_said_however_late() {
        assert_eq!(
            cut_of([5_000; 3], &[(4_935, false)], 5_001),
            overflow(4_934, 5_001)
        );
    }

    /// **Slots a provider made up hide no hole**: two far past the tip leave
    /// those dropped at the tip said.
    #[test]
    fn slots_made_up_hide_no_hole() {
        assert_eq!(
            cut_of([9_000_000, 9_000_000, 5_000], &[(5_001, false)], 5_002),
            overflow(5_000, 5_002)
        );
    }
}
