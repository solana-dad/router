//! What every deploy of the program shares: the authority of a pool's
//! vaults and the swap's tag.

use dad_venue::Address;

/// The authority of `pool`'s vaults under `program`: its address and the
/// pool's bump.
pub fn authority(pool: &Address, bump: u8, program: &Address) -> Option<Address> {
    dad_token::pda::create(&[pool.as_ref(), &[bump]], program)
}

/// The `SwapInstruction::Swap` tag.
pub const SWAP: [u8; 1] = [1];

/// SPL Token Swap's own deploy on mainnet.
pub const PROGRAM: Address = Address::from_str_const("SwaPpA9LAaLfeLi3a68M4DjnLqgtticKg6CnyNwgAC8");

#[cfg(test)]
mod tests {
    use super::*;

    /// The tag is the second variant of `SwapInstruction` (after
    /// `Initialize`), in the program's `instruction.rs`.
    #[test]
    fn the_swap_is_the_second_instruction() {
        assert_eq!(SWAP, [1]);
    }
}
