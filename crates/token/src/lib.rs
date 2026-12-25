//! The token-program rules every module shares: addresses, mints, token
//! accounts, transfer fees, compute and rent.
//!
//! Every protocol hands the movement of tokens to the same two token programs
//! (Token and Token-2022). Their rules are written once here, for every module
//! and for the assembler:
//!
//! - [`address`]: the programs and sysvars that belong to no venue;
//! - [`pda`]: program-derived addresses and associated token accounts
//!   ([`ata`]);
//! - [`mint`]: a mint's bytes, with the Token-2022 extensions that change
//!   what a transfer delivers ([`fee`]), block it, or enlarge token accounts;
//! - [`account`]: a token account's mint, owner, balance and state;
//! - [`compute`]: the compute a token program burns to move a mint's tokens,
//!   and [`ceiling`] the costliest mints a leg declares at without their
//!   bytes;
//! - [`rent`]: what an account costs to keep.
//!
//! # Guarantees
//!
//! - Pure functions of bytes the caller holds.
//! - Bytes that do not parse are an error, never a default: an unreadable mint
//!   has no known fee, rather than "no fee".

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod account;
pub mod address;
pub mod ceiling;
pub mod compute;
pub mod fee;
pub mod mint;
pub mod pda;
pub mod rent;

pub use fee::{TransferFee, TransferFeeConfig};
pub use mint::{MintError, TransferGuards};
pub use pda::ata;

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
