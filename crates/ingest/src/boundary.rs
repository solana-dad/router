//! **The boundary**: the moment between two transactions at which what was
//! written is of one moment of the chain, and may be published.
//!
//! A boundary is told when the next event is of another transaction or
//! another slot, when the queue is empty, and after each write a provider
//! did not name the transaction of; and, though nothing was written, once
//! a hole moved the store's coverage or a slot moved its head with nothing
//! pending. Nothing splits a transaction: not the slot lane's news of any
//! slot, not a hole the stream says mid-flight (the transaction's own
//! boundary carries the coverage it moved), and not what another thread
//! posts, which waits for the transaction's boundary.
//!
//! **The feed first**: a boundary applies the inbox only while the feed of
//! record has nothing waiting, and then for [`INBOX_SLICE`] of the
//! writer's time at most (the ask under way finished), after which the
//! loop looks at the feed again. A node may answer faster than the writer
//! puts what it read (a repair after a snapshot's load reads every account
//! held, eight calls at a time, and each answer applied gives the next job
//! out): a boundary that applied the inbox until it was empty, while
//! answers kept coming, never came back to the feed, which cuts a session
//! that takes nothing for 2 s, nor to the stop; one that applied a share
//! after each of the feed's writes left the feed ever further behind. A
//! feed that never leaves its queue empty still lets the inbox have one
//! slice every [`FEED_FIRST_MOST`], so that a repair goes on (and says it
//! stalled only where it did).

use std::time::{Duration, Instant};

use dad_store::Writer;

use crate::api::Follower;
use crate::run::Loop;

/// **The most of the writer's time one boundary gives the inbox**,
/// while the feed has nothing waiting: about what a feed's busiest slot
/// takes, so that the feed's next event waits no more.
pub const INBOX_SLICE: Duration = Duration::from_millis(1);

/// **The longest the feed keeps the inbox waiting**: a feed whose queue
/// was never empty for this long gives it one slice all the same.
pub const FEED_FIRST_MOST: Duration = Duration::from_secs(1);

impl Loop {
    /// Whether an event of `slot` and `cause` is of another transaction
    /// than what is pending: another slot, another cause, or no cause on
    /// either side.
    pub(crate) fn splits(&self, slot: u64, cause: Option<[u8; 8]>) -> bool {
        self.pending
            .is_some_and(|(at, was)| at != slot || was.is_none() || was != cause)
    }

    /// Tells the follower the boundary of what is pending, if anything is.
    pub(crate) fn tell<F: Follower>(&mut self, w: &mut Writer<'_>, f: &mut F) {
        if self.pending.take().is_some() {
            f.boundary(w);
            self.stopped.boundaries += 1;
        }
    }

    /// **A boundary**: what is pending is told, then, where the feed has
    /// nothing waiting or kept the inbox waiting [`FEED_FIRST_MOST`], what
    /// the inbox holds is applied, each ask between boundaries of its own,
    /// for [`INBOX_SLICE`] at most. Nothing is pending after it.
    pub(crate) fn boundary<F: Follower>(&mut self, w: &mut Writer<'_>, f: &mut F) {
        self.tell(w, f);
        if self.feed_waits() && self.last_slice.elapsed() < FEED_FIRST_MOST {
            return;
        }
        let began = Instant::now();
        while began.elapsed() < INBOX_SLICE {
            let Ok(ask) = self.inbox.shared.take() else {
                break;
            };
            self.ask(w, f, ask);
            Loop::sweep(w, f);
        }
        self.last_slice = Instant::now();
    }

    /// **What the inbox holds as the loop ends** (told to stop, or every
    /// feed's side closed), applied before it returns, each ask between
    /// boundaries of its own: no feed waits any longer, and a read already
    /// received is not dropped. Only the asks there at that moment: those
    /// the repairs post meanwhile, of the jobs these give out, are not
    /// waited for.
    pub(crate) fn received<F: Follower>(&mut self, w: &mut Writer<'_>, f: &mut F) {
        self.tell(w, f);
        for _ in 0..self.inbox.shared.len() {
            let Ok(ask) = self.inbox.shared.take() else {
                break;
            };
            self.ask(w, f, ask);
            Loop::sweep(w, f);
        }
    }

    /// Whether the inbox holds what a boundary left for the next.
    pub(crate) fn inbox_waits(&self) -> bool {
        !self.inbox.shared.is_empty()
    }

    /// A moment to publish though nothing was written: the coverage or the
    /// head moved at `slot`.
    pub(crate) fn moment(&mut self, slot: u64) {
        if self.pending.is_none() {
            self.pending = Some((slot, None));
        }
    }
}
