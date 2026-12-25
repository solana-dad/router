//! Proves a protocol module against its venue's real program.
//!
//! This crate loads the venue's own executable and accounts recorded from the
//! chain at one slot into an SVM, lets the module open the pool, quote and
//! build on that state, runs what it built, and holds the module to what the
//! program did:
//!
//! 1. what reached the recipient is what the quote said, to the atom;
//! 2. nothing else of the trader's moved: only the leg's source and
//!    destination token accounts changed, no delegate was approved, no
//!    account changed hands, and only the payer and the trader signed;
//! 3. the compute burnt is within what the assembler declares from the leg's
//!    number and each token-account creation, and the leg declares nothing
//!    twice.
//!
//! Modules:
//!
//! - [`case`]: the chain at one slot, as a folder of this repository;
//! - [`mod@bench`]: the SVM holding a case, and what a transaction did on it;
//! - [`proof`]: quote, build, run, check; [`spot`]: the same for spot answers;
//! - [`route`]: a whole route through the `swap` program, held to what its
//!   build declared;
//! - [`mod@decode`]: a bench transaction as the trade decoder reads it;
//! - [`prove`]: a new program build proved against the one the module was
//!   proved on (the `prove` tool);
//! - [`mod@record`], [`mod@fetch`], [`rpc`]: recording cases and fetching
//!   programs from a node; no proof reads the network;
//! - [`local`]: what the `dad` tool computes on one's own machine;
//! - [`pairs`]: which pool an address or a case means;
//! - [`mod@simulate`]: a built transaction sent to a node's
//!   `simulateTransaction`, for what the bench cannot count.
//!
//! Program executables are not in the repository: a case names each by its
//! SHA-256, and `cargo run --bin fetch` reads it from the chain. See
//! `conformance/README.md` for what the bench does not prove.

#![doc(test(attr(forbid(unsafe_code))))]

pub mod bench;
pub mod case;
pub mod decode;
pub mod fetch;
pub mod local;
pub mod pairs;
pub mod proof;
pub mod prove;
pub mod record;
pub mod route;
pub mod rpc;
pub mod simulate;
pub mod spot;

pub use bench::{trader_is_safe, Bench, Chain, Outcome, TokenState};
pub use case::{cases, Case, Program, Recorded};

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}

/// See [`Nowhere`].
pub fn defect() {}
