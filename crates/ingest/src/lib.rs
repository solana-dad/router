//! The writer's loop: the one thread that writes the store.
//!
//! The loop takes, in order, what the feed pushed into a bounded [`Queue`],
//! and at each boundary what other threads posted to its [`Inbox`] (accounts
//! read from the node, a pool a request opened). Each account goes into the
//! store through its single writer, and the [`Follower`] (the index) is told
//! of every account, every transaction and every **boundary**: a point between
//! two transactions where what was written is one consistent moment of the
//! chain and may be published.
//!
//! [`run`] is the loop; [`spawn`] starts it on its own thread.
//!
//! # Holes and repairs
//!
//! The loop notes every hole in what the feed delivered (a session that ended
//! or restarted, a slot whose parent never came, a gap the feed reports, a
//! queue that overflowed, a switch to the standby feed) and plans its repair,
//! cheapest first ([`mod@repair`]). It keeps a journal of recent slots so the
//! writes of a slot the chain abandoned are read again first
//! ([`mod@journal`]), and checks that each write a transaction made reached
//! the store ([`mod@lost`]).
//!
//! **A fork is left as soon as a slot processed shows it**, not at the
//! confirmation: the highest slot processed (the tip) and its ancestors are
//! the fork; a slot off it that wrote something is left at once, its
//! accounts unverified (their pools behind the gate) and read again. What
//! the feed wrote that the store refused (a write of the fork taken, below
//! a fork's slot it held) or held back (a write of a slot left) is put
//! again then, and the store takes it over what the fork left. A slot left
//! at the tip that a later tip is built on is alive again; one settled as
//! left never takes a write after. Background workers do the reads; the loop applies
//! the answers. Until a repair is done, accounts below the hole's end are
//! unverified ([`dad_store::Coverage`]).
//!
//! # Guarantees
//!
//! - Nothing splits a transaction: slot news, a gap reported mid-transaction
//!   and posts from other threads all wait for the transaction's boundary.
//! - The store stays within its bound: the loop makes room before each write
//!   ([`dad_store::Writer::put_room`]) and sweeps while over
//!   ([`dad_store::Writer::sweep`]), telling the follower before anything goes.
//! - Two feeds may run, one of record and one standby; they are never merged
//!   ([`standby()`]).
//!
//! [`model::Recorder`] is a follower that writes down what it is told: the
//! reference for what every follower sees.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

mod api;
pub mod model;

// The loop, a module a part: the queue and the inbox, the boundary, what
// is dropped, the standby feed, repairs, the journal of slots, lost
// writes.
mod boundary;
mod drop;
mod inbox;
pub mod journal;
pub mod lost;
mod queue;
pub mod repair;
mod run;
mod standby;
mod supply;

pub use api::{Ask, Follower, How, Report, Stopped, Work, SWEEP_ROWS};
pub use boundary::{FEED_FIRST_MOST, INBOX_SLICE, REREAD_EVERY, REREAD_SLICE};
pub use inbox::{inbox, Inbox, Poster};
pub use queue::{queue, Queue, QueueSink, CUT_AFTER, QUEUE_BYTES};
pub use repair::{Answer, Asked, Job, Repair, Repairs};
pub use run::{run, spawn, NotStarted, THREAD};
pub use standby::{standby, Pair, Switch, SILENT};
// What the loop's face speaks, for a follower and a feed to name with this
// crate alone.
pub use dad_source::{
    AccountWrite, BalanceWrite, Event, Gap, GapCause, IxSeen, Pushed, Read, SessionOpened, Sink,
    SlotSeen, SlotStatus, Stop, TxSeen, Why, WriteOrder,
};
pub use dad_store::{Evicted, Freed, Put, Role, Store, Writer};

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
