//! A pool, as addresses: what a provider or the directory says of one.

use dad_venue::info::VenueId;
use dad_venue::Address;

/// A pool by its addresses, never its bytes: its venue, its two mints and
/// the accounts a quote on it reads, at most [`PoolNote::MAX_READS`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PoolNote {
    pub pool: Address,
    pub venue: VenueId,
    pub mints: [Address; 2],
    pub reads: Vec<Address>,
    /// Whether `reads` was cut at [`PoolNote::MAX_READS`].
    pub cut: bool,
    /// The slot it was last seen at.
    pub seen_slot: u64,
}

impl PoolNote {
    /// The most reads a note keeps.
    pub const MAX_READS: usize = 256;

    /// A note of `reads` kept to [`PoolNote::MAX_READS`], `cut` where more
    /// were given.
    pub fn new(
        pool: Address,
        venue: VenueId,
        mints: [Address; 2],
        reads: impl IntoIterator<Item = Address>,
        seen_slot: u64,
    ) -> PoolNote {
        let mut all = reads.into_iter();
        let reads: Vec<Address> = all.by_ref().take(Self::MAX_READS).collect();
        let cut = all.next().is_some();
        PoolNote {
            pool,
            venue,
            mints,
            reads,
            cut,
            seen_slot,
        }
    }
}
