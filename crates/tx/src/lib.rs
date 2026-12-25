//! The parts of a swap transaction that are the same for every venue.
//!
//! A venue's module provides one instruction and what it needs
//! ([`dad_venue::Leg`]). This crate is the rest:
//!
//! - [`ix`]: the token, associated-token, system and compute-budget
//!   instructions around the swap;
//! - [`message`]: a compiled message, its accounts in the chain's order;
//! - [`wire`]: the unsigned transaction as a validator reads it, version 0
//!   (1,232 bytes at most) or version 1 (4,096);
//! - [`cost`]: the base fee and the rent of the token accounts it creates;
//! - [`budget`]: the compute limit and the loaded-accounts bytes;
//! - [`exact_out`]: how a multi-step exact-out route is built, and what the
//!   wallet spends on it;
//! - [`quote`]: a client's quote, checked before anything is built on it.
//!
//! # Limits
//!
//! - Nothing here reads the chain, signs or sends.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod budget;
pub mod cost;
pub mod exact_out;
pub mod ix;
pub mod message;
pub mod quote;
pub mod wire;

// The types of this crate's signatures, so that a caller needs no other
// crate to name them.
pub use solana_address::Address;
pub use solana_instruction::{AccountMeta, Instruction};

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
