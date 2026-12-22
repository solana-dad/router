//! The shared SPL Token Swap `SwapV1` account layout.

use dad_token::address::TOKEN_PROGRAM;
pub use dad_venue_fluxbeam::accounts::{Fees, Fraction, PoolState, PREFIX};

pub(crate) fn decode(data: &[u8]) -> Option<PoolState> {
    PoolState::decode(data).filter(|pool| {
        pool.pool_token_program == TOKEN_PROGRAM
            && pool.mint_a != pool.mint_b
            && pool.vault_a != pool.vault_b
    })
}
