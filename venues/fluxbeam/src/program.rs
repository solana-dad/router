//! **The program's address, the address its pools sign as, and the tag of
//! its swap.**
//!
//! FluxBeam runs the SPL token-swap program, the version that takes
//! Token-2022 mints, at its own address. Its instructions are tagged by
//! their first byte (`SwapInstruction`), not by an Anchor discriminator.

use dad_token::pda;
use dad_venue::Address;

/// The program: FluxBeam's deploy of token-swap.
pub const PROGRAM: Address =
    Address::from_str_const("FLUXubRmkEi2q6K3Y9kBPg9248ggaZVsoSFhtJHSrm1X");

/// **The authority of the pool at `pool`, made with `bump`** under
/// `program`: the address the program signs for the pool's vaults and its
/// pool mint as. Its only seed is the pool's address, with the bump the
/// pool's account states.
/// `None` where the bump gives no address.
pub fn authority(pool: &Address, bump: u8, program: &Address) -> Option<Address> {
    pda::create(&[pool.as_ref(), &[bump]], program)
}

/// The first byte of an instruction's data: the program's tag for it.
pub mod instruction {
    /// `Swap`: an exact input and the least output accepted (tag 1 of
    /// `SwapInstruction`; 0 initializes a pool, 2 to 5 deposit and
    /// withdraw).
    pub const SWAP: [u8; 1] = [1];
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The authority is the address of the pool alone and the bump the
    /// program found for it.
    #[test]
    fn the_authority_is_derived_from_the_pool_and_its_bump() {
        let pool = Address::new_from_array([7; 32]);
        let (found, bump) = pda::find(&[pool.as_ref()], &PROGRAM).unwrap();
        assert_eq!(authority(&pool, bump, &PROGRAM), Some(found));
    }

    /// The address is the program's, as the chain names it.
    #[test]
    fn the_program_is_fluxbeams() {
        assert_eq!(
            PROGRAM.to_string(),
            "FLUXubRmkEi2q6K3Y9kBPg9248ggaZVsoSFhtJHSrm1X"
        );
    }
}
