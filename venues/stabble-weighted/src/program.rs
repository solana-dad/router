//! **The program's address**; the vault program, its accounts and the
//! instruction are stabble's stable-swap program's
//! ([`dad_venue_stabble_stable::program`]).

use dad_venue::Address;

pub use dad_venue_stabble_stable::program::{instruction, vault_authority, VAULT_PROGRAM};

/// The program: stabble's Weighted Swap.
pub const PROGRAM: Address = Address::from_str_const("swapFpHZwjELNnjvThjajtiVmkz3yPQEHjLtka2fwHW");
