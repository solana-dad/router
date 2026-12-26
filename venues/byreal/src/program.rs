//! **Byreal's program as the chain has it**: its address, and the
//! discriminators of the accounts this module reads. The seeds, the
//! instructions and every other account are those of the program it is
//! built from ([`dad_venue_raydium_clmm::program`]).
//!
//! A discriminator is written as its bytes and hashed again from its name
//! in the tests.

use dad_venue::Address;

pub use dad_venue_raydium_clmm::program::{seed, MEMO_PROGRAM};

/// The concentrated-liquidity program.
pub const PROGRAM: Address = Address::from_str_const("REALQqNEomY6cQGZJUGwywTBD2UmDT32rZcNnfxQ5N2");

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    pub use dad_venue_raydium_clmm::program::instruction::*;

    /// `swap_v3_dyn`: a swap of `swap_v2`'s accounts and arguments, which
    /// trades a pool whose dynamic fee is on. The decoder reads it; the
    /// module neither prices nor builds it.
    pub const SWAP_V3_DYN: [u8; 8] = [229, 46, 213, 132, 105, 40, 40, 228];
}

/// The first eight bytes of an account: `sha256("account:<Name>")`.
pub mod account {
    pub use dad_venue_raydium_clmm::program::account::*;

    /// A tick array that stores only the ticks it has allocated.
    pub const DYN_TICK_ARRAY_STATE: [u8; 8] = [106, 139, 152, 36, 117, 153, 184, 56];
}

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

    /// The two discriminators of its own are the hashes of their names.
    #[test]
    fn its_own_discriminators_are_the_hashes_of_their_names() {
        let digest = dad_wire::pda::sha256v(&[b"account", b":", b"DynTickArrayState"]);
        assert_eq!(account::DYN_TICK_ARRAY_STATE, digest[..8]);
        let digest = dad_wire::pda::sha256v(&[b"global", b":", b"swap_v3_dyn"]);
        assert_eq!(instruction::SWAP_V3_DYN, digest[..8]);
    }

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
