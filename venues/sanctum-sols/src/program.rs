//! **The program's address, the address it wraps SOL at, and the first byte
//! of its two swaps**, from the types Sanctum published
//! (`igneous-labs/inf-1.5`, `vendor/sols`).

use dad_token::pda;
use dad_venue::Address;

/// The program.
pub const PROGRAM: Address = Address::from_str_const("so1f7APRw5pJ5iNJrM9g5X9tQgXzk8kMUnXxDNdt99b");

/// The sysvar a claim names.
pub const RENT: Address = Address::from_str_const("SysvarRent111111111111111111111111111111111");

/// The first byte of each instruction's data.
pub mod instruction {
    /// `TransferWrappedThenMint`: wrapped SOL in, the pool's token out.
    pub const DEPOSIT: [u8; 1] = [2];
    /// `BurnThenClaimWrapped`: the pool's token in, wrapped SOL out.
    pub const WITHDRAW: [u8; 1] = [6];
}

/// The token account a deposit's wrapped SOL passes through, which the
/// program opens and closes in the swap.
pub fn bridge(mint: &Address) -> Option<Address> {
    pda::find(&[b"x", mint.as_ref()], &PROGRAM).map(|(address, _)| address)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The account mainnet's deposits of swSOL name.
    #[test]
    fn a_bridge_is_at_the_address_of_its_mint() {
        let key = Address::from_str_const;
        assert_eq!(
            bridge(&key("swso1x7A8Dy36znxtcstSVLNseeCQzNV3wVAfa5GGLu")),
            Some(key("FjstPxZo2GJRUPYQHVqj5XirVE1SC5UAvY8F9sJW7fXn"))
        );
    }
}
