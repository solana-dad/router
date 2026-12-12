//! **The program's address, the seed of its pools' authority, and the
//! discriminators of its swaps.**
//!
//! Template: every constant here is the venue's, read from its program
//! (its IDL, its source, or its instructions on chain), each with a test
//! that says where it comes from.

use dad_token::pda;
use dad_venue::Address;

/// The program. Template: the venue's, as
/// `Address::from_str_const("<base58>")`. This one is made up: no program
/// is at it.
pub const PROGRAM: Address = Address::new_from_array([0xd0; 32]);

/// The seeds of the program's addresses.
pub mod seed {
    /// The authority of a pool's vaults: this seed, the pool's address
    /// and the pool's bump.
    pub const AUTHORITY: &[u8] = b"authority";
}

/// **The authority of the pool at `pool`, made with `bump`**: the address
/// the program signs for the pool's vaults as. `None` where the bump gives
/// no address.
pub fn authority(pool: &Address, bump: u8) -> Option<Address> {
    pda::create(&[seed::AUTHORITY, pool.as_ref(), &[bump]], &PROGRAM)
}

/// The first bytes of an instruction's data: the program's tag for it.
pub mod instruction {
    /// `swap`: an exact input and the least output accepted. Template:
    /// an Anchor program's discriminator is the first eight bytes of
    /// `sha256("global:<name>")`.
    pub const SWAP: [u8; 8] = [0x74, 0x65, 0x6d, 0x70, 0x6c, 0x61, 0x74, 0x65];
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The authority is the address of its seed, the pool and the bump
    /// the program found for them.
    #[test]
    fn the_authority_is_derived_from_its_seed_the_pool_and_the_bump() {
        let pool = Address::new_from_array([7; 32]);
        let (found, bump) = pda::find(&[seed::AUTHORITY, pool.as_ref()], &PROGRAM).unwrap();
        assert_eq!(authority(&pool, bump), Some(found));
    }
}
