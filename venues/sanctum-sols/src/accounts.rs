//! **A pool's account**, decoded without panicking: the layout Sanctum
//! published, every field at a fixed place, no discriminator.

use dad_venue::Address;

/// What a swap is priced on: the pool's token, and the lamports of its
/// account that are not there to be claimed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolState {
    pub mint: Address,
    /// The lamports that keep the account.
    pub rent_exempt: u64,
    /// The lamports the pool has out at stake.
    pub outstanding: u64,
}

impl PoolState {
    /// The one length of a pool's account among the program's.
    pub const LEN: usize = 200;
    pub const MINT_AT: usize = 0;
    const RENT_EXEMPT_AT: usize = 160;
    const OUTSTANDING_AT: usize = 168;
    /// The version of the layout, which the program holds to be one.
    pub const VERSION_AT: usize = 199;

    /// `None` for an account of another length or version.
    pub fn decode(data: &[u8]) -> Option<PoolState> {
        if data.len() != PoolState::LEN || data[PoolState::VERSION_AT] != 1 {
            return None;
        }
        let word = |at: usize| data[at..].first_chunk().copied().map(u64::from_le_bytes);
        Some(PoolState {
            mint: data.first_chunk().copied().map(Address::new_from_array)?,
            rent_exempt: word(PoolState::RENT_EXEMPT_AT)?,
            outstanding: word(PoolState::OUTSTANDING_AT)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An account of another length or version is no pool.
    #[test]
    fn another_shape_is_no_pool() {
        let mut pool = vec![0; PoolState::LEN];
        assert_eq!(PoolState::decode(&pool), None);
        pool[PoolState::VERSION_AT] = 1;
        assert!(PoolState::decode(&pool).is_some());
        assert_eq!(PoolState::decode(&pool[1..]), None);
    }
}
