//! **The two programs' addresses**: the one that redeems, and the one that
//! moves the treasury and caps what leaves it in a window of time.

use dad_venue::Address;

/// Helium's treasury management.
pub const PROGRAM: Address = Address::from_str_const("treaf4wWBBty3fHdyBpo35Mz84M8k3heKXmjmi9vFt5");

/// Helium's circuit breaker, which every redemption pays through.
pub const BREAKER_PROGRAM: Address =
    Address::from_str_const("circAbx64bbsscPbQzZAUvuXpHqrCe6fLMzc2uKXz9g");

/// The first seed of a treasury's breaker, its token account the second.
pub const BREAKER_SEED: &[u8] = b"account_windowed_breaker";

/// The first eight bytes of the program's instructions.
pub mod instruction {
    /// `redeem_v0`: the subnetwork's token burnt, the treasury's paid.
    pub const REDEEM: [u8; 8] = [235, 127, 171, 139, 119, 77, 235, 118];
}
