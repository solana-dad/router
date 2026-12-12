//! The directory's face, and a cold source's.

use std::fmt;

use dad_source::{PoolNote, Reading};
use dad_venue::Address;

/// **A mint with more notes than this is read by pair only**: a list of
/// every pool of a hub would be read whole by every request that names
/// it ([`Directory::pools_of`]).
pub const BY_MINT: usize = 256;

/// **Where the notes of the pools the router does not hold are kept.**
///
/// What every directory does, whatever holds its notes:
///
/// - a note is **new or seen again**: a pool noted again is merged with
///   what was noted of it. Its reads are those of every note of it, in
///   the order they were first said, at most
///   [`PoolNote::MAX_READS`] (`cut` past them); its slot the latest seen;
///   its venue and mints as first noted. A note with fewer reads, or none,
///   removes nothing: no pool leaves a mint's list, and no address a
///   pool's, because a later note said less;
/// - a pool leaves only when it is forgotten, by name, or when the
///   directory makes room: it forgets the pools seen least lately first,
///   and never refuses a note;
/// - every answer is in one fixed order, the pools' addresses.
///
/// Calls take `&self`: the router's threads share one directory. None runs
/// a caller's code, and none is made on a thread that answers a quote.
pub trait Directory: Send + Sync {
    /// **The notes of the pools of `mint`**, and of `pair` too where it is
    /// given, written into `out`, cleared first, in the order of the pools'
    /// addresses. A mint of more than [`BY_MINT`] notes asked with no pair
    /// is [`DirectoryError::ByPair`], with nothing written.
    fn pools_of(
        &self,
        mint: &Address,
        pair: Option<&Address>,
        out: &mut Vec<PoolNote>,
    ) -> Result<(), DirectoryError>;

    /// **The notes of the pools of `mint`**, as [`Directory::pools_of`]
    /// with no pair, and whether they are **whole**: every note given to
    /// this directory since it was made and not forgotten by name is
    /// among them, none let go for room, lost to a write that failed or
    /// not readable now. A router lists a coin again, after a pool of it
    /// was forgotten, only on a whole answer. By default never whole: a
    /// directory that cannot say is held to know nothing for sure.
    fn pools_of_whole(
        &self,
        mint: &Address,
        out: &mut Vec<PoolNote>,
    ) -> Result<bool, DirectoryError> {
        self.pools_of(mint, None, out).map(|()| false)
    }

    /// **Notes a pool**, new or seen again (see the trait).
    fn note(&self, n: &PoolNote) -> Result<(), DirectoryError>;

    /// **Forgets the pool at `pool`**: no list holds it any more. A pool
    /// not noted is no error.
    fn forget(&self, pool: &Address) -> Result<(), DirectoryError>;

    /// What the directory holds, and what it let go.
    fn stats(&self) -> DirectoryStats;
}

/// **One more place the pools of a coin never seen are asked of**, beside
/// the provider's own lookup: what a build adds. Its notes are hypotheses
/// like any other.
pub trait ColdSource: Send + Sync {
    /// The pools of `mint` this source knows of.
    fn pools_of<'a>(&'a self, mint: &'a Address) -> Reading<'a, Vec<PoolNote>>;
}

/// Why a directory gave no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectoryError {
    /// The mint has more notes than a list by mint holds
    /// ([`BY_MINT`]): it is read by pair.
    ByPair { notes: u64 },
    /// What holds the notes failed: a file that does not read or cannot
    /// be written.
    Failed(String),
}

impl fmt::Display for DirectoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DirectoryError::ByPair { notes } => write!(
                f,
                "the mint has {notes} pools noted, more than {BY_MINT}: it is read by pair"
            ),
            DirectoryError::Failed(why) => write!(f, "the directory failed: {why}"),
        }
    }
}

impl std::error::Error for DirectoryError {}

/// **What a directory holds, and what it let go.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DirectoryStats {
    /// The pools noted.
    pub notes: u64,
    /// The bytes their notes are counted at.
    pub bytes: u64,
    /// The most bytes it holds; `u64::MAX` for no bound.
    pub bound: u64,
    /// The notes it forgot to make room.
    pub evicted: u64,
    /// The notes held whose reads were cut at [`PoolNote::MAX_READS`].
    pub cut: u64,
}
