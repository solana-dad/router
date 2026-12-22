//! **Stabble's concentrated-liquidity program as the chain has it**: its address, and the
//! addresses a pool derives under it. The seeds, the discriminators, the
//! instructions and every account are those of the program it is built from
//! ([`dad_venue_raydium_clmm::program`]).

use dad_venue::Address;

pub use dad_venue_raydium_clmm::program::{account, instruction, seed, MEMO_PROGRAM};

/// The concentrated-liquidity program.
pub const PROGRAM: Address =
    Address::from_str_const("6dMXqGZ3ga2dikrYS9ovDXgHGh5RUsb2RTUj6hrQXhk6");

/// The tick array of `pool` whose first tick is `start_tick`. `None` only
/// where the derivation has no answer.
pub fn tick_array(pool: &Address, start_tick: i32) -> Option<Address> {
    dad_venue_raydium_clmm::program::tick_array_of(&PROGRAM, pool, start_tick)
}

/// The bitmap extension of `pool`: which tick arrays are initialized past
/// the ones the pool's own bitmap covers. Every swap names it.
pub fn bitmap_extension(pool: &Address) -> Option<Address> {
    dad_venue_raydium_clmm::program::bitmap_extension_of(&PROGRAM, pool)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Its pools derive their addresses under its own program.
    #[test]
    fn a_pools_addresses_are_its_programs() {
        let pool = Address::new_from_array([1; 32]);
        assert_ne!(
            tick_array(&pool, 60),
            dad_venue_raydium_clmm::program::tick_array(&pool, 60)
        );
        assert_ne!(
            bitmap_extension(&pool),
            dad_venue_raydium_clmm::program::bitmap_extension(&pool)
        );
        assert!(tick_array(&pool, 60).is_some() && bitmap_extension(&pool).is_some());
    }
}
