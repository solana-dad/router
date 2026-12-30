//! The loop's face: its follower, what other threads post, and what the
//! loop reports.

use std::time::Duration;

use dad_source::{AccountWrite, GapCause, Read, TxSeen};
use dad_store::{Evicted, Freed, Put, Role, Store, Writer};

use crate::repair::Answer;

// The loop's parts, as the face's tests name them.
#[cfg(test)]
pub(crate) use crate::{inbox::inbox, inbox::Poster, queue::queue, queue::QUEUE_BYTES, run::run};

/// **The most rows one sweep lets go**, between two events.
pub const SWEEP_ROWS: u32 = 4_096;

/// **Who follows the store**: the index. The loop tells it, on the
/// writer's thread, of every change, in order.
pub trait Follower {
    /// **What an account is to the modules**: its role for the venue that
    /// claims it, `None` where none does. Asked before the account is put:
    /// the store needs a row already held for an account no venue claims,
    /// except a Token-2022 mint written by the feed.
    fn role(&self, write: &AccountWrite) -> Option<Role>;

    /// An account was put, and what the put did ([`Put::Unwanted`] and
    /// [`Put::Older`] included). A write of no lamports is the account's
    /// absence.
    fn written(&mut self, w: &mut Writer<'_>, put: &Put, write: &AccountWrite);

    /// A transaction, after its balances were put.
    fn transaction(&mut self, w: &mut Writer<'_>, tx: &TxSeen);

    /// **A boundary**: what was written since the last one is of one
    /// moment, and may be published.
    fn boundary(&mut self, w: &mut Writer<'_>);

    /// **The store is about to forget `victim`** to make room: what the
    /// follower freed of its own. It reads the store, and does not write
    /// it: the store is the writer's for the sweep's length.
    fn forget(&mut self, store: &Store, victim: Evicted) -> Freed;
}

/// **Work done on the writer's thread** ([`Ask::Opened`]), with the writer
/// and the follower.
pub type Work = Box<dyn FnOnce(&mut Writer<'_>, &mut dyn Follower) + Send>;

/// **What another thread posts to the loop**, applied between two events,
/// and at once when the queue is empty.
pub enum Ask {
    /// Accounts read from the node, each at the slot of its read; one that
    /// is not on chain is its absence, but below the end of the last hole
    /// in the feed as the read is applied, where it is not put.
    Read(Vec<Read>),
    /// Work done on the writer's thread, with the writer and the follower:
    /// a pool a request opened, installed once.
    Opened(Work),
    /// The answer to a job of the loop's repairs
    /// ([`crate::Job`]): posted by the job itself.
    Answer(Answer),
}

impl std::fmt::Debug for Ask {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Ask::Read(reads) => f.debug_tuple("Read").field(&reads.len()).finish(),
            Ask::Opened(_) => f.write_str("Opened"),
            Ask::Answer(a) => f.debug_tuple("Answer").field(a).finish(),
        }
    }
}

/// **How the loop ended.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stopped {
    /// Told to stop; else the feed's side of the queue closed and the
    /// loop took what it held. Either way, what the inbox held as it ended
    /// was applied.
    pub told: bool,
    /// The events it applied.
    pub events: u64,
    /// The asks it applied.
    pub asks: u64,
    /// The boundaries it told.
    pub boundaries: u64,
}

/// **How a hole is repaired.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum How {
    /// By its blocks: the keys the successful transactions of its slots
    /// wrote, those held read again.
    Blocks,
    /// By reading again what is held below its end.
    Reread,
}

/// **A hole repaired**: between which slots, how, and in how long.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Repaired {
    /// The last whole slot before it, and the first after it.
    pub last: u64,
    pub end: u64,
    pub how: How,
    /// From the hole to the end of its repair.
    pub took: Duration,
}

impl Repaired {
    /// How, as `repairs_total` says it.
    pub const fn word(&self) -> &'static str {
        match self.how {
            How::Blocks => "blocks",
            How::Reread => "reread",
        }
    }
}

/// **What the loop counted**, for the router's series and readiness
/// ([`crate::Repairs::report`]). Counts only grow.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// Holes, by cause, in the order of [`GapCause::ALL`]; a hole said
    /// twice (by the feed and by the slot lane) is counted once.
    pub gaps: [u64; 5],
    /// Repairs done, by blocks and by reading again.
    pub repaired_by_blocks: u64,
    pub repaired_by_reread: u64,
    /// The last of them. Holes met during a repair are repaired with it,
    /// and are one here.
    pub last_repaired: Option<Repaired>,
    /// Repairs by blocks that read again instead: a block the node failed
    /// to give [`crate::repair::BLOCK_TRIES`] times, or a second hole that
    /// made the whole too long.
    pub blocks_given_up: u64,
    /// The slots whose blocks were read for a repair.
    pub blocks_read: u64,
    /// Accounts a start from a snapshot held above the slot it resumes
    /// from, queued to be read again beside the hole's blocks.
    pub start_above: u64,
    /// Starts from a snapshot whose hole was read again whole, its blocks
    /// weighing more than everything the store held.
    pub start_reread: u64,
    /// Accounts read for a repair at or past the hole's end, and below
    /// it (asked again).
    pub reads: u64,
    pub reads_below: u64,
    /// Jobs that failed, and jobs dropped unanswered: both asked again.
    pub failed: u64,
    pub returned: u64,
    /// What waits to be read for a repair (keys, and blocks), now.
    pub backlog: u64,
    /// Whether the hole being repaired is so by reading again everything
    /// held below its end ([`crate::repair::How::Reread`]), now.
    pub rereading: bool,
    /// How long a repair with a backlog has made no progress, now: past
    /// [`crate::repair::STALLED`], the repair is stalled.
    pub stalled: Duration,
    /// Slots the chain left (said dead, or off the confirmed fork), their
    /// writes read again; those the journal no longer held, read again by
    /// a walk of the store.
    pub dead_slots: u64,
    pub forks: u64,
    pub dead_unjournaled: u64,
    /// Slots left as soon as a slot processed showed it off the tip's
    /// fork; slots left at the tip that a later tip was built on again;
    /// writes and balances held back (refused, or of a slot left) put
    /// once the fork was seen; those let go as the hold was full.
    pub forks_at_tip: u64,
    pub forks_alive: u64,
    pub fork_writes_taken: u64,
    pub held_back_lost: u64,
    /// Writes and balances of a slot settled as left that came after it
    /// was: a fork's writes come late, never put.
    pub fork_writes_late: u64,
    /// Lost writes: writes expected, expectations forgotten as the queue
    /// was full, judged present, judged missing (read alone), not judged
    /// (the account not held), reads of them asked, and of those found
    /// at or past the write; and the mints a transaction named that the
    /// store held older than [`MINT_AGE`](crate::lost::MINT_AGE), read
    /// again.
    pub lost_expected: u64,
    pub lost_forgotten: u64,
    pub lost_covered: u64,
    pub lost_missed: u64,
    pub lost_unjudged: u64,
    pub lost_asked: u64,
    pub lost_read: u64,
    pub lost_aged_mints: u64,
    /// Of the lost writes read, those the store held as read: an account
    /// the transaction passed writable and left as it was, which no feed
    /// streams, not a write the feed lost.
    pub lost_unchanged: u64,
    /// Events the loop dropped: a standby's, never merged; those left in
    /// a feed's queue when it stopped being of record; and how many times
    /// the standby became the feed of record.
    pub dropped_standby: u64,
    pub dropped_switched: u64,
    pub switches: u64,
}

impl Report {
    /// The holes of `cause` counted.
    pub fn gaps_of(&self, cause: GapCause) -> u64 {
        GapCause::ALL
            .iter()
            .position(|c| *c == cause)
            .map_or(0, |at| self.gaps[at])
    }
}
