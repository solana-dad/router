//! Manifest's program and the one swap it prices.

use dad_venue::Address;

/// `MNFSTqtC93rEfYHB6hF82sKdZpUDFWkViLByLd1k1Ms`.
pub const PROGRAM: Address = Address::from_str_const("MNFSTqtC93rEfYHB6hF82sKdZpUDFWkViLByLd1k1Ms");

pub mod instruction {
    /// `Swap`. The data is this byte, then the input, the least output,
    /// whether the input is the base, and whether the input is exact.
    pub const SWAP: [u8; 1] = [4];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_is_the_one_on_mainnet() {
        assert_eq!(
            PROGRAM.to_string(),
            "MNFSTqtC93rEfYHB6hF82sKdZpUDFWkViLByLd1k1Ms"
        );
    }
}
