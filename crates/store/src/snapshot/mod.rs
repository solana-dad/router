//! **The snapshot**: what the store holds, saved to one file in the
//! background and loaded at the start, so that a router restarted is warm
//! before the feed has written everything again. The store's only I/O.
//!
//! ```text
//! header  "DADSNAP1" | version u16 | flags u16 | settled slot u64 | written unix s u64 | fingerprint [32]
//! block*  kind u8 | codec u8 | reserved u16 | records u32 | raw u32 | stored u32 | crc32c u32
//!         | freshest u64 | least fresh u64 | its records
//! kinds   1 account: key [32] | owner [32] | lamports u64 | slot u64 | flags u16 | len u32 | data
//!         2 open pool: address [32] | venue u16 | mint [32] | freshness u64
//!         3 stopped pool: address [32] | slot u64 | len u32 | bytes
//! footer  "END1" | blocks u32 | records u64 | bytes u64 | left out records u64, bytes u64
//!         | least slot kept u64 | sha256 [32]
//! ```
//!
//! Little-endian. A block holds records of one kind, up to [`BLOCK`] bytes
//! of them, or one account alone of more; its CRC-32C is of its header
//! but the CRC itself, then its bytes; codec 0 is the bytes as they are,
//! the only one. An account's flag 1 says a unit wanted it; an account
//! with no lamports and no bytes is its absence at its slot. The footer's
//! `bytes` are its blocks', headers with them, and its digest the SHA-256
//! of the header, every block's header in order and its own 48 bytes
//! before the digest: the file's headers as they were written, which a
//! load checks, the blocks' bytes held by each block's CRC-32C. The
//! header's fingerprint is of the router's registry of modules and of the
//! chain it follows ([`fingerprint`]).
//!
//! **Saving** ([`save`]): the pools the caller hands (the index's open
//! and stopped pools) first, then the accounts by bands of age (younger
//! than an hour, six hours, a day, then the rest: [`BANDS`]), an account as
//! fresh as the store forgets by (its write, or for a unit's own the later
//! of it and the unit's last quote, which is not saved), freshest
//! first, one pass over the shards a band, each account held through the
//! save taken once: a pass takes those of its band and those it finds
//! fresher and not taken yet, written since an earlier pass went by. A
//! place is taken for the key it held, so that one forgotten and admitted
//! again in another place is taken there, the file then holding it twice
//! where a pass had taken it before, the later copy fresher, which a load
//! keeps. Each shard is read [`HOLD`]
//! places a lock: the rows of the band are cloned, their bytes shared, and
//! the lock let go before they are written. The pinned rows (the watched
//! inputs), a balance's image, a row awaiting its bytes are not saved; nor
//! is the stream's order, which a record never needs, as it never replaces
//! anything. A save is not of one moment: each account is of its own. Its
//! bound (`snapshot.max_gb`) or a full disk ends it early: the rest is
//! counted, and the footer says how many records and bytes it left out;
//! a full disk cuts away the block it was writing first. The file is
//! written beside the snapshot and renamed over it, the one it replaced
//! kept as `.prev`, unless it is suspect: holding under a tenth of the
//! records of the snapshot it would replace ([`SUSPECT`]), from a store
//! holding under a tenth of its bound, it is `.suspect` and replaces
//! nothing; a snapshot it weighs itself against is one this router would
//! load, its headers checked by its digest.
//!
//! **Loading** ([`load`]), on the writer before the router listens: a
//! file missing, of another version, of another registry of modules or of
//! another chain is not read, and the router starts cold, saying why (the
//! one it replaced is tried first); a block that does
//! not read ends the load there and one cut short loads its whole blocks,
//! neither stopping the start. **Nothing is sized from what a file says**:
//! a block's header is believed only within what a block can be, its
//! bytes are read into one buffer and checked whole before a record of
//! them is used, and every account goes through the store's admission as
//! any write does ([`Origin::Snapshot`](crate::Origin::Snapshot)), while
//! what it adds leaves the store under 90 % of its bound. A loaded
//! account keeps its slot: it is as fresh as when it was saved, the first
//! to go when the feed brings what is fresher, and what the limit forgot
//! before the save is not in the file. **Nothing a load uses is
//! unchecked**: the store's head is never the file's; the store's coverage
//! begins after the freshest account of the blocks read, each checked, so
//! that everything loaded is unverified until a repair; what only the
//! header or the footer says (the head saved at, when, what was left out)
//! is told only where the file's digest checks. The pools are handed on
//! one by one, for the index to admit as it admits any.

mod format;
mod load;
mod save;
#[cfg(test)]
mod tests;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use dad_venue::Address;

pub use format::{MAX_BLOCK, MAX_DATA, VERSION};
pub use load::{load, Cold, Load, Loaded, Outcome, Source};
pub use save::{save, Ended, Kept, Save, Saved};

/// **The bytes of records a block holds**, but one account of more,
/// which a block holds alone.
pub const BLOCK: usize = 4 << 20;

/// **The bands of age a save writes in turn**, freshest first: an hour,
/// six and a day of slots of 400 ms, then the rest.
pub const BANDS: [u64; 3] = [9_000, 54_000, 216_000];

/// **How far below the slot a whole snapshot was settled at a restart
/// resumes from**, in slots: the delay after which the writer judges a
/// write missed (`dad-ingest`'s lost writes), so that one the store missed
/// and the writer had not judged yet is in a block the start reads. What
/// the feed wrote since is the start's hole; what the store holds above it
/// is read again, those of a fork the chain left since among them.
pub const RESUME_MARGIN: u64 = 64;

/// **The places of a shard a save looks at under one lock.**
pub const HOLD: u32 = 256;

/// **A save holding fewer than one in this many of the records of the
/// snapshot it would replace** is suspect, from a store holding under one
/// in this many of its bound's bytes.
pub const SUSPECT: u64 = 10;

/// **What was left out**: records, and their bytes in a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Left {
    pub records: u64,
    pub bytes: u64,
}

impl Left {
    fn add(&mut self, len: usize) {
        self.records += 1;
        self.bytes += len as u64;
    }
}

/// **A pool the index keeps beside the accounts**, which a save writes
/// and a load hands back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pool {
    /// A pool found from its mint by derivation, which was open, and how
    /// fresh it was.
    Open {
        address: Address,
        venue: u16,
        mint: Address,
        freshness: u64,
    },
    /// A pool that stopped, with the bytes it last traded on and their
    /// slot.
    Stopped {
        address: Address,
        slot: u64,
        bytes: Arc<[u8]>,
    },
}

/// **What a file is written with and loaded with**: the router's
/// registry of modules, as its caller says it, and the chain it follows,
/// its genesis hash; a file of another registry or another chain is
/// loaded by no router. The SHA-256 of the two.
pub fn fingerprint(registry: &[u8; 32], chain: &[u8; 32]) -> [u8; 32] {
    dad_wire::pda::sha256v(&[b"dad-router snapshot", registry, chain])
}

/// `path` with `suffix` after its name.
fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path.as_os_str());
    name.push(suffix);
    PathBuf::from(name)
}
