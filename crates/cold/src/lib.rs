//! The pools the router does not hold in memory, remembered by address.
//!
//! The router keeps the pools it follows in memory. For the others it keeps a
//! [`PoolNote`]: the pool's address, venue, two mints and the accounts a quote
//! on it reads, never its bytes. A note is a hint: a wrong one costs a read,
//! never a wrong quote.
//!
//! - [`Directory`] stores notes and answers "which pools trade this mint?".
//!   [`memory::MemoryDirectory`] keeps them in memory; [`DiskDirectory`] keeps
//!   them in a folder across restarts (append-only logs folded into a sorted
//!   base file, see [`disk`]).
//! - [`ColdSource`] is an extra place to ask for the pools of a coin the
//!   router has never seen.
//! - [`discover`] runs that search: one discovery per mint at a time, at most
//!   two scans at once, and a mint found empty is remembered for ten minutes.
//! - [`fetch`], [`flight`] and [`absent`] plan on-demand reads: the rounds of
//!   a fetch, one flight of reads per mint, and the accounts found not on chain.
//!
//! # Guarantees
//!
//! - A pool noted again with fewer addresses keeps the ones it had.
//! - Every in-memory part is bounded through the `dad-budget` ledger and evicts
//!   the least recently seen entries; it never refuses one.
//! - The disk directory stays within its byte bound; a crash loses at most the
//!   record being written, and a record that fails its checksum is skipped and
//!   counted.
//!
//! # Limits
//!
//! - The only I/O is the disk directory's folder; reading accounts is the
//!   caller's job.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

mod api;
pub mod memory;

// The cold path, a module a part, each written by the change that gives
// it: the directory on disk, a fetch and its flights, the absences
// remembered, the discovery of a coin never seen.
pub mod absent;
pub mod discover;
pub mod disk;
pub mod fetch;
pub mod flight;

pub use absent::Absences;
pub use api::{ColdSource, Directory, DirectoryError, DirectoryStats, BY_MINT};
pub use dad_source::{PoolNote, Reading};
pub use discover::{Discoveries, Means, Round};
pub use disk::{DiskDirectory, DiskStats, MergeReport};
pub use flight::Flights;

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
