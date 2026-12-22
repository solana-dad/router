//! **The program's address and the discriminators of its two swaps**, from
//! the IDL Solayer publishes.

use dad_venue::Address;

/// The program.
pub const PROGRAM: Address = Address::from_str_const("endoLNCKTqDn8gSVnN2hDdpgACUPWHZTwoYnnMybpAT");

/// The Anchor discriminators of the program's instructions.
pub mod instruction {
    /// `delegate`: the vault's asset in, its token out.
    pub const DELEGATE: [u8; 8] = [90, 147, 75, 178, 85, 88, 4, 137];
    /// `undelegate`: its token in, the asset out.
    pub const UNDELEGATE: [u8; 8] = [131, 148, 180, 198, 91, 104, 42, 238];
}
