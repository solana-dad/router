//! **The rules of a session**, as functions of time and of what came:
//! when a session is dead, when to ping, when to ask again, how long to
//! wait before the next session, and which slots a hole spans. No I/O:
//! the feed's driver asks them, and the tests ask them with the time they
//! choose.

use std::time::{Duration, Instant};

use dad_source::{Gap, GapCause, SlotSeen, SlotStatus};

use crate::update::{SlotUpdate, Status};

/// The times of a feed. [`Timing::default`] is what the router runs
/// with; a test may run them shorter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    /// To reach the endpoint: the socket, TLS and HTTP/2's own greeting.
    pub connect: Duration,
    /// For the endpoint to take a subscription, or answer a call.
    pub subscribe: Duration,
    /// An HTTP/2 ping this often, also while no stream is open...
    pub keepalive: Duration,
    /// ...and the connection is dead when its answer takes longer.
    pub keepalive_timeout: Duration,
    /// A session with no slot this long is dead: a ping does not count.
    pub silent: Duration,
    /// The wait before the next session: the first...
    pub backoff_first: Duration,
    /// ...doubling to this...
    pub backoff_most: Duration,
    /// ...and back to the first once a session gave slots this long.
    pub backoff_kept: Duration,
    /// A changed want is asked on the same stream this long after it
    /// first changed.
    pub resubscribe: Duration,
    /// A client's ping when nothing came for this long.
    pub quiet: Duration,
    /// A router that takes nothing this long cuts the session.
    pub full: Duration,
}

/// Slots of a session remembered, to tell a missing parent from a
/// skipped slot.
pub const REMEMBERED: u64 = 512;

impl Default for Timing {
    fn default() -> Timing {
        Timing {
            connect: Duration::from_secs(10),
            subscribe: Duration::from_secs(10),
            keepalive: Duration::from_secs(10),
            keepalive_timeout: Duration::from_secs(10),
            silent: Duration::from_secs(15),
            backoff_first: Duration::from_secs(1),
            backoff_most: Duration::from_secs(30),
            backoff_kept: Duration::from_secs(10),
            resubscribe: Duration::from_secs(2),
            quiet: Duration::from_secs(10),
            full: Duration::from_secs(2),
        }
    }
}

/// The wait before each new session.
#[derive(Debug, Clone)]
pub struct Backoff {
    next: Duration,
    timing: Timing,
}

impl Backoff {
    pub fn new(timing: Timing) -> Backoff {
        Backoff {
            next: timing.backoff_first,
            timing,
        }
    }

    /// The wait before the next try, which doubles the one after, to the
    /// most.
    pub fn wait(&mut self) -> Duration {
        let wait = self.next;
        self.next = (self.next * 2).min(self.timing.backoff_most);
        wait
    }

    /// A session gave slots long enough: the next wait is the first.
    pub fn kept(&mut self) {
        self.next = self.timing.backoff_first;
    }
}

/// What is due in a session at a moment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Due {
    /// No slot came for too long: the session is dead.
    pub silent: bool,
    /// Nothing came for a while: the client pings.
    pub ping: bool,
    /// The want changed a while ago: it is asked again.
    pub resubscribe: bool,
}

/// The clocks of one session.
#[derive(Debug, Clone)]
pub struct Clocks {
    timing: Timing,
    opened: Instant,
    first_slot: Option<Instant>,
    last_slot: Option<Instant>,
    /// The last message of any kind, or the last ping sent.
    last_heard: Instant,
    changed: Option<Instant>,
}

impl Clocks {
    pub fn new(timing: Timing, now: Instant) -> Clocks {
        Clocks {
            timing,
            opened: now,
            first_slot: None,
            last_slot: None,
            last_heard: now,
            changed: None,
        }
    }

    /// A message came: a slot or not.
    pub fn heard(&mut self, now: Instant, slot: bool) {
        self.last_heard = now;
        if slot {
            self.first_slot.get_or_insert(now);
            self.last_slot = Some(now);
        }
    }

    /// The client pinged: the next ping is a quiet while later.
    pub fn pinged(&mut self, now: Instant) {
        self.last_heard = now;
    }

    /// The want changed; only its first change since it was last asked
    /// sets the time it is asked again.
    pub fn changed(&mut self, now: Instant) {
        self.changed.get_or_insert(now);
    }

    /// The want was asked again.
    pub fn asked(&mut self) {
        self.changed = None;
    }

    /// Whether the session has given slots long enough to reset the
    /// backoff.
    pub fn kept(&self) -> bool {
        match (self.first_slot, self.last_slot) {
            (Some(first), Some(last)) => last.duration_since(first) >= self.timing.backoff_kept,
            _ => false,
        }
    }

    fn silent_at(&self) -> Instant {
        self.last_slot.unwrap_or(self.opened) + self.timing.silent
    }

    fn ping_at(&self) -> Instant {
        self.last_heard + self.timing.quiet
    }

    fn resubscribe_at(&self) -> Option<Instant> {
        self.changed.map(|c| c + self.timing.resubscribe)
    }

    /// What is due at `now`.
    pub fn due(&self, now: Instant) -> Due {
        Due {
            silent: now >= self.silent_at(),
            ping: now >= self.ping_at(),
            resubscribe: self.resubscribe_at().is_some_and(|at| now >= at),
        }
    }

    /// The first moment something is due.
    pub fn next(&self) -> Instant {
        let mut at = self.silent_at().min(self.ping_at());
        if let Some(r) = self.resubscribe_at() {
            at = at.min(r);
        }
        at
    }
}

/// The slot lane across sessions: the head, and the holes it shows.
///
/// The stream's news does not all come at its tip: a slot is confirmed
/// and finalized, and its block's meta sent, slots after its writes. So
/// only an event at the tip (an account written, a transaction, a slot
/// processed or one of the statuses between) is where a session begins,
/// and only such an event past a hole ends it ([`Slots::is_tip`]).
#[derive(Debug, Clone)]
pub struct Slots {
    /// The highest slot seen processed or later, in any session: the
    /// last whose writes all came.
    head: Option<u64>,
    /// The highest slot of an event at the tip, in any session.
    tip: Option<u64>,
    /// The cause and the last whole slot of a hole the first event at
    /// the tip past it ends.
    open: Option<(u64, GapCause)>,
    /// The session's first slot at the tip, and its highest slot.
    first: Option<u64>,
    highest: u64,
    /// The slots the session saw, each at its place modulo
    /// [`REMEMBERED`].
    seen: Vec<u64>,
}

impl Default for Slots {
    fn default() -> Slots {
        Slots::new()
    }
}

/// What a slot's update is for the router: its news, where it has a
/// status the router reads.
pub fn news(s: &SlotUpdate) -> Option<SlotSeen> {
    let status = match s.status {
        Status::Processed => SlotStatus::Processed,
        Status::Confirmed => SlotStatus::Confirmed,
        Status::Finalized => SlotStatus::Finalized,
        Status::Dead => SlotStatus::Dead,
        Status::FirstShredReceived
        | Status::Completed
        | Status::CreatedBank
        | Status::Unknown(_) => return None,
    };
    Some(SlotSeen {
        slot: s.slot,
        parent: s.parent,
        status,
    })
}

impl Slots {
    pub fn new() -> Slots {
        Slots {
            head: None,
            tip: None,
            open: None,
            first: None,
            highest: 0,
            seen: vec![u64::MAX; REMEMBERED as usize],
        }
    }

    pub fn head(&self) -> Option<u64> {
        self.head
    }

    /// Whether a slot's status comes at the tip of the stream: processed,
    /// or one of those before it. Confirmed, finalized and dead come
    /// slots later; a status the protocol's version does not define is
    /// not taken for one.
    pub fn is_tip(status: Status) -> bool {
        matches!(
            status,
            Status::Processed
                | Status::FirstShredReceived
                | Status::Completed
                | Status::CreatedBank
        )
    }

    /// A session began.
    pub fn opened(&mut self) {
        self.first = None;
        self.highest = 0;
        self.seen.fill(u64::MAX);
    }

    /// The session ended, so that writes after `last` may be lost: the
    /// head, or where no slot's status came the slot before the highest
    /// written, or lower where an event of a lower slot was lost with it.
    /// The hole stays open until an event at the tip past it.
    pub fn closed(&mut self, cause: GapCause, lost_low: Option<u64>) {
        let Some(whole) = self.head.or(self.tip.map(|t| t.saturating_sub(1))) else {
            // Nothing of the chain ever came: no slot is covered to lose.
            return;
        };
        let last = lost_low.map_or(whole, |low| whole.min(low.saturating_sub(1)));
        // A hole not yet ended stays the one it was, from its lower end.
        self.open = Some(match self.open {
            Some((before, was)) if before <= last => (before, was),
            _ => (last, cause),
        });
    }

    fn was_seen(&self, slot: u64) -> bool {
        self.seen[(slot % REMEMBERED) as usize] == slot
    }

    /// **An event at the tip**, of `slot`: the session's first is where
    /// it begins; the first past an open hole ends it, from the hole's
    /// last whole slot to this one.
    pub fn tip(&mut self, slot: u64) -> Option<Gap> {
        // An account's last write, sent as a session opens at the slot it was
        // written at: older than the hole, it begins no session.
        if !matches!(self.open, Some((last, _)) if slot <= last) {
            self.first.get_or_insert(slot);
        }
        self.tip = Some(self.tip.map_or(slot, |t| t.max(slot)));
        match self.open {
            Some((last, cause)) if slot > last => {
                self.open = None;
                Some(Gap {
                    last,
                    resume: slot,
                    cause,
                })
            }
            _ => None,
        }
    }

    /// Whether `slot` is before the session's first slot at the tip, or no
    /// event came at it yet.
    pub fn before(&self, slot: u64) -> bool {
        self.first.is_none_or(|first| slot < first)
    }

    /// **An account written**, at `slot`: an event at the tip ([`Slots::tip`]),
    /// unless it is the account as it was when the session began (`startup`),
    /// which neither begins the session nor ends a hole.
    pub fn write(&mut self, slot: u64, startup: bool) -> Option<Gap> {
        if startup {
            return None;
        }
        self.tip(slot)
    }

    /// **A slot's update**: the hole it ends where it is at the tip
    /// ([`Slots::tip`]), and the hole it shows where its parent is a slot
    /// of this session, within the slots remembered, that never came. A
    /// slot a leader skipped is the parent of none: it declares nothing.
    pub fn slot(&mut self, s: &SlotUpdate) -> [Option<Gap>; 2] {
        let ended = if Self::is_tip(s.status) {
            self.tip(s.slot)
        } else {
            None
        };
        if matches!(
            s.status,
            Status::Processed | Status::Confirmed | Status::Finalized
        ) {
            self.head = Some(self.head.map_or(s.slot, |h| h.max(s.slot)));
        }
        self.highest = self.highest.max(s.slot);
        self.seen[(s.slot % REMEMBERED) as usize] = s.slot;
        [ended, self.parent_missing(s)]
    }

    fn parent_missing(&mut self, s: &SlotUpdate) -> Option<Gap> {
        // Before the session's first event at the tip nothing is judged:
        // what lags it says nothing of what the session streamed.
        let first = self.first?;
        let parent = s.parent?;
        let low = first.max(self.highest.saturating_sub(REMEMBERED - 1));
        if parent <= low || parent >= s.slot || self.was_seen(parent) {
            return None;
        }
        // The parent is now known lost: said once.
        self.seen[(parent % REMEMBERED) as usize] = parent;
        // From the last slot seen below it; where none is remembered,
        // from the session's first.
        let last = (low..parent)
            .rev()
            .find(|at| self.was_seen(*at))
            .unwrap_or(first);
        Some(Gap {
            last,
            resume: s.slot,
            cause: GapCause::ParentMissing,
        })
    }
}
