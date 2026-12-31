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
//! **While the writer is late**, the feed's queue holding a 256th of its
//! bound or more ([`crate::QUEUE_BYTES`]), the boundary between two named
//! transactions of one slot is passed over: the next one told is of them
//! all. A follower publishes at a boundary
//! what was written since the last, each pool once however many
//! transactions wrote it, so that a writer late catches up, where one
//! publishing every transaction's states fell further behind the more
//! there were. What is published is still of one moment of the chain,
//! between two transactions, and sooner than it would have been. A slot's
//! last transaction always has its boundary, and with the queue under that
//! share every transaction has its own.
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
//!
//! **While a hole is read again** (a start's, which reads every account a
//! snapshot held, or a later one's), the inbox has [`REREAD_SLICE`] every
//! [`REREAD_EVERY`] at least, whatever the feed: a sixth of the writer's
//! time. With one millisecond a second, a writer the feed keeps busy read
//! a start's store again at a thousand accounts a second, and never ended
//! it: the router stayed not ready.
//!
//! **Unless the writer is behind the feed**: where the queue holds an
//! eighth of its bound ([`crate::QUEUE_BYTES`]), the inbox is back to
//! [`INBOX_SLICE`] until it holds less. A feed that takes five sixths of
//! the writer or more left no sixth to give: the queue filled, the feed was
//! cut, and the hole of the cut had everything read again from the start,
//! which filled it again. So a repair takes what the feed leaves, and all
//! of it: the queue stays about that eighth, not empty, until it is done.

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

/// **The inbox's slice while a hole is read again**, and the longest the
/// feed keeps it waiting then.
pub const REREAD_SLICE: Duration = Duration::from_millis(20);
pub const REREAD_EVERY: Duration = Duration::from_millis(100);

/// **The inbox's slice, and the longest the feed keeps it waiting**:
/// those of a hole read again while one is and the writer is not `behind`
/// the feed.
pub(crate) fn share(rereading: bool, behind: bool) -> (Duration, Duration) {
    if rereading && !behind {
        (REREAD_SLICE, REREAD_EVERY)
    } else {
        (INBOX_SLICE, FEED_FIRST_MOST)
    }
}

impl Loop {
    /// Whether an event of `slot` and `cause` is of another transaction
    /// than what is pending: another slot, another cause, or no cause on
    /// either side.
    pub(crate) fn splits(&self, slot: u64, cause: Option<[u8; 8]>) -> bool {
        self.pending
            .is_some_and(|(at, was)| at != slot || was.is_none() || was != cause)
    }

    /// **Before an event of `slot` and `cause`**: the boundary of what is
    /// pending, where the event is of another transaction; passed over
    /// between two named transactions of one slot while the writer is late.
    pub(crate) fn part<F: Follower>(
        &mut self,
        w: &mut Writer<'_>,
        f: &mut F,
        slot: u64,
        cause: Option<[u8; 8]>,
    ) {
        let named = self
            .pending
            .is_some_and(|(at, was)| at == slot && was.is_some() && cause.is_some());
        if self.splits(slot, cause) && !(named && self.late()) {
            self.boundary(w, f);
        }
    }

    /// Tells the follower the boundary of what is pending, if anything is.
    pub(crate) fn tell<F: Follower>(&mut self, w: &mut Writer<'_>, f: &mut F) {
        if self.pending.take().is_some() {
            f.boundary(w);
            self.stopped.boundaries += 1;
        }
    }

    /// **A boundary**: what is pending is told, then, where the feed has
    /// nothing waiting or kept the inbox waiting [`FEED_FIRST_MOST`]
    /// ([`REREAD_EVERY`] while a hole is read again and the writer is not
    /// behind), what the inbox holds is applied, each ask between boundaries
    /// of its own, for [`INBOX_SLICE`] at most ([`REREAD_SLICE`]). Nothing
    /// is pending after it.
    pub(crate) fn boundary<F: Follower>(&mut self, w: &mut Writer<'_>, f: &mut F) {
        self.tell(w, f);
        let c = w.store().coverage();
        let (waits, behind) = self.feed_waits();
        let (slice, most) = share(c.reread_done_to < c.covered_since, behind);
        if waits && self.last_slice.elapsed() < most {
            return;
        }
        let began = Instant::now();
        while began.elapsed() < slice {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// **While a hole is read again the inbox has a sixth of the writer's
    /// time at least**, a feed that always waits or not; else, and where the
    /// writer is behind the feed, one millisecond a second (red: one
    /// millisecond a second, and a start's reread of two million accounts
    /// under a busy feed never ended).
    #[test]
    fn a_hole_read_again_has_a_sixth_of_the_writer_at_least() {
        let (slice, most) = share(true, false);
        assert!(slice.as_secs_f64() / (slice + most).as_secs_f64() >= 1.0 / 6.0);
        for (rereading, behind) in [(false, false), (false, true), (true, true)] {
            assert_eq!(share(rereading, behind), (INBOX_SLICE, FEED_FIRST_MOST));
        }
    }
}
