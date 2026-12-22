//! The program's address and the tag of its take.

use dad_venue::Address;

/// OpenBook V2.
pub const PROGRAM: Address = Address::from_str_const("opnb2LAfJYbRMAHHvqjCwQxanZn7ReEHp1k81EohpZb");

pub mod instruction {
    /// `place_take_order`: fills resting orders and settles the trader in
    /// the same call. It rests nothing.
    pub const PLACE_TAKE_ORDER: [u8; 8] = [3, 44, 71, 3, 26, 199, 203, 85];
}
