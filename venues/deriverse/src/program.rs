//! Deriverse's program and the one swap it prices.

use dad_venue::Address;

/// `DRVSpZ2YUYYKgZP8XtLhAGtT1zYSCKzeHfb4DgRnrgqD`.
pub const PROGRAM: Address =
    Address::from_str_const("DRVSpZ2YUYYKgZP8XtLhAGtT1zYSCKzeHfb4DgRnrgqD");

pub mod instruction {
    /// `Swap`. The data is the tag, whether the input is the currency, the
    /// instrument id, a limit price of zero, the input and the least output.
    pub const SWAP: [u8; 1] = [26];
}

/// The account-address version the program derives with.
pub const VERSION: u32 = 1;

pub mod tag {
    pub const CLIENTS: u32 = 12;
    pub const BIDS_TREE: u32 = 14;
    pub const ASKS_TREE: u32 = 15;
    pub const BID_ORDERS: u32 = 16;
    pub const ASK_ORDERS: u32 = 17;
    pub const LINES: u32 = 18;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_is_the_one_on_mainnet() {
        assert_eq!(
            PROGRAM.to_string(),
            "DRVSpZ2YUYYKgZP8XtLhAGtT1zYSCKzeHfb4DgRnrgqD"
        );
    }
}
