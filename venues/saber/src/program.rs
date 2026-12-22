//! **The program's address, the address its pools sign as, and the tag of
//! its swap.**
//!
//! Saber's StableSwap program (`saber-hq/stable-swap`, Apache-2.0) tags its
//! instructions by their first byte (`SwapInstruction`), not by an Anchor
//! discriminator.

use dad_token::pda;
use dad_venue::Address;

/// The program: Saber's StableSwap.
pub const PROGRAM: Address = Address::from_str_const("SSwpkEEcbUqx4vtoEByFjSkhKdCT862DNVb52nZg1UZ");

/// **The authority of the pool at `pool`, made with `nonce`**: the address
/// the program signs for the pool's vaults as (`utils::authority_id`). Its
/// only seed is the pool's address, with the nonce the pool's account
/// states. `None` where the nonce gives no address.
pub fn authority(pool: &Address, nonce: u8) -> Option<Address> {
    pda::create(&[pool.as_ref(), &[nonce]], &PROGRAM)
}

/// The first byte of an instruction's data: the program's tag for it.
pub mod instruction {
    /// `Swap`: an exact input and the least output accepted (tag 1 of
    /// `SwapInstruction`; 0 initializes a pool, 2 deposits, 3 and 4
    /// withdraw, 100 and up are the admin's).
    pub const SWAP: [u8; 1] = [1];
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The authority is the address of the pool alone and the nonce the
    /// program found for it.
    #[test]
    fn the_authority_is_derived_from_the_pool_and_its_nonce() {
        let pool = Address::new_from_array([7; 32]);
        let (found, nonce) = pda::find(&[pool.as_ref()], &PROGRAM).unwrap();
        assert_eq!(authority(&pool, nonce), Some(found));
    }

    /// The address is the program's, as the chain names it.
    #[test]
    fn the_program_is_sabers() {
        assert_eq!(
            PROGRAM.to_string(),
            "SSwpkEEcbUqx4vtoEByFjSkhKdCT862DNVb52nZg1UZ"
        );
    }
}
