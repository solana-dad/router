//! **The program**: its address, the address of its state and the
//! discriminator of its swap.

use dad_token::pda;
use dad_venue::Address;

/// The program.
pub const PROGRAM: Address =
    Address::from_str_const("BSwp6bEBihVLdqJRKGgzjcGLHkcTuzmSo1TQkHepzH8p");

/// The seed of the program's state account.
pub const STATE_SEED: &[u8] = b"bonkswapstatev1";

/// The address of `program`'s state account, from its seed.
pub fn state(seed: &[u8], program: &Address) -> Option<Address> {
    pda::find(&[seed], program).map(|(address, _)| address)
}

/// Its instructions.
pub mod instruction {
    /// `swap`: `sha256("global:swap")[..8]`.
    pub const SWAP: [u8; 8] = [248, 198, 158, 145, 225, 117, 135, 200];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_state_is_the_address_of_its_seed() {
        assert_eq!(state(STATE_SEED, &PROGRAM), Some(crate::MODULE.state));
    }
}
