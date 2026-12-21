//! **The program's address and its discriminators.** Nothing here is
//! derived of a mint: a DAO's address is its creator's and a number's, and
//! its account names its mints and its vaults.

use dad_venue::Address;

/// MetaDAO's futarchy program, which holds a DAO's pool in the DAO's own
/// account.
pub const PROGRAM: Address =
    Address::from_str_const("FUTARELBfJfQ8RDGhg1wdhddq1odMAJUePHFuBYfUxKq");

/// The program's own event authority, which its self-calls sign with.
pub const EVENT_AUTHORITY: Address =
    Address::from_str_const("DGEympSS4qLvdr9r3uGHTfACdN8snShk4iGdJtZPxuBC");

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    /// `spot_swap`: an exact input, for at least so much.
    pub const SPOT_SWAP: [u8; 8] = [167, 97, 12, 231, 237, 78, 166, 251];
}

/// The first eight bytes of an account: `sha256("account:<Name>")`.
pub mod account {
    pub const DAO: [u8; 8] = [163, 9, 47, 31, 52, 85, 197, 49];
}
