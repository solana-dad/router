//! **The program**: its address, the discriminator of its swap and the
//! sides a swap names.

use dad_venue::Address;

/// The program.
pub const PROGRAM: Address =
    Address::from_str_const("AMM55ShdkoGRB5jVYPjWziwk8m5MpwyDgsMWHaMSQWH6");

/// `swap`: `sha256("global:swap")[..8]`.
pub const SWAP: [u8; 8] = [248, 198, 158, 145, 225, 117, 135, 200];

/// The side of a swap that gives the quote mint for the base mint.
pub const BID: u8 = 0;
/// The side of a swap that gives the base mint for the quote mint.
pub const ASK: u8 = 1;
