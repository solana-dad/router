//! Archer's program, its swap tag, and the seeds of the accounts a market
//! names.

use dad_venue::Address;

/// `Archer8kgiavM61GyusMzaaS2ft5sALtNsD1HxkUPMhy`, Archer's program.
pub const PROGRAM: Address =
    Address::from_str_const("Archer8kgiavM61GyusMzaaS2ft5sALtNsD1HxkUPMhy");

/// The maker-registry account of a market: `["maker_registry", market]`.
pub const REGISTRY_SEED: &[u8] = b"maker_registry";

/// The `LastRestartSlot` sysvar. A book quoted at or before it does not
/// trade until its maker posts again.
pub const LAST_RESTART: Address =
    Address::from_str_const("SysvarLastRestartS1ot1111111111111111111111");

/// The swap the leg sends. One byte, then the amounts.
pub mod instruction {
    /// `Swap`.
    pub const SWAP: [u8; 1] = [15];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_is_the_one_on_mainnet() {
        assert_eq!(
            PROGRAM.to_string(),
            "Archer8kgiavM61GyusMzaaS2ft5sALtNsD1HxkUPMhy"
        );
    }
}
