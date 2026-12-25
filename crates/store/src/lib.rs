//! The accounts the router holds, by address, each with the slot the chain
//! wrote it at.
//!
//! One thread writes, through the single [`Writer`] a [`Store`] hands out;
//! any thread reads ([`Store::get`], or the store as [`dad_venue::Accounts`]),
//! and reads return owned values.
//!
//! # Write order ([`Writer::put`])
//!
//! - A higher slot replaces; a lower one is refused.
//! - At the same slot, a write whose transaction's place in the slot was told
//!   ([`Writer::place`]) and what the row holds of a balance, or of a write
//!   placed so, are applied in the order of their places (at one place, the
//!   write); two writes from one session that carry the stream's order are
//!   applied in that order; otherwise the last to arrive wins.
//! - A read from the node replaces only at a strictly higher slot.
//! - A token balance left by a transaction never replaces account bytes of a
//!   higher slot, nor of the same slot but those of a write placed before it
//!   ([`Writer::put_balance`]).
//! - A snapshot record replaces nothing the chain wrote.
//! - What a row holds of a slot the chain left ([`Writer::dead`]) is
//!   replaced by a write, a balance or a read of a slot it did not leave,
//!   whatever their slots: a fork's slot can be above the slots of the fork
//!   the chain took.
//!
//! The store knows no venue: the caller says what an account is to the
//! modules (a [`Role`]) and what it wants held ([`Writer::want`]). An account
//! that is not on chain is held as an absence at its slot; one the store does
//! not hold is [`Got::NotHeld`], never a stale copy.
//!
//! # Guarantees
//!
//! - One lock at a time: a call holds one shard's lock and calls nothing else
//!   while holding it, so a module reading the store while it quotes never
//!   deadlocks. Debug builds panic on a nested lock.
//! - Bounded memory. Entries are filed by freshness in buckets of
//!   [`BUCKET_SLOTS`] (64) slots; over the bound the oldest are forgotten down
//!   to 90% ([`Writer::sweep`]), and an admission makes room first
//!   ([`Writer::put_room`]). A pool is as fresh as its latest write or the
//!   latest quote served through it ([`Store::used`]); its opened state ages
//!   twice as fast and goes first. Memory is charged as the allocator holds
//!   it: a row costs about 103 bytes ([`Store::row_bytes`]).
//! - [`Store::clock`] is `None` when the `Clock` sysvar is more than
//!   [`CLOCK_BEHIND`] (256) slots behind the head. `Clock` and `Rent` are
//!   filled by the chain only and never forgotten.
//! - [`model`] is a plain map under one lock; the store is tested equal to it,
//!   call by call, on ten million random writes, sweeps included.
//!
//! # Limits
//!
//! - If the cutoff ([`Store::cutoff`]) falls under [`CUTOFF_LEAST`] (150)
//!   slots, the memory limit is too small for the market followed.
//! - The only I/O is the [`snapshot`]: written in the background, freshest
//!   first, within a bound; loaded at start through normal admission while
//!   there is room. A loaded account is as old as when it was saved.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

mod api;
pub mod model;

// The store, a module a part, each written by the change that gives it:
// rows and their keys, the order, admission and balances, the watched
// inputs, the parts of the ledger and what is forgotten, coverage, the
// snapshot.
mod admit;
mod balance;
mod clock;
mod coverage;
mod fresh;
mod head;
mod histogram;
mod keys;
mod order;
mod owners;
mod parts;
mod resident;
mod ring;
mod row;
mod slab;
pub mod snapshot;
mod sweep;
mod watched;

pub use api::{
    Class, Counts, Coverage, Evicted, Freed, Got, Origin, Put, RowId, SlotVerdict, Store, Swept,
    UnitId, Writer, AHEAD, BALANCES, CLOCK_BEHIND, DATA, DATA_BYTES, FAR_AGES, PARTS, ROWS, SHARDS,
    STATE_AGES, STATE_LEAST, WAITING, WAIT_SLOTS,
};
pub use coverage::DEAD;
pub use dad_token::rent::NoRate;
pub use dad_venue::{Account, Address, Clock, Role};
pub use fresh::{STAMPED, UNITS};
pub use histogram::{BUCKET_SLOTS, WINDOW};
pub use parts::{data_bytes, PLACE};
pub use resident::resident_bytes;
pub use sweep::CUTOFF_LEAST;

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
