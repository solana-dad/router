//! **The wire of the `swap` program**, and everything the two sides must
//! read the same way: constants, errors, `Amt32`, the zero-copy view parser, the
//! config layout, the admin instructions, the event, the byte count.
//!
//! The normative specification is `program/SPEC.md`; every number here
//! is a number from that page, and the tests pin it.
//!
//! **Why a separate crate.** The program (SBF, rustc 1.89, pinocchio with
//! solana-address 2.7) and the router (solana-address ~2.6) cannot live
//! in the same graph; the wire can, if it depends on nothing. Hence:
//! `no_std`, zero dependencies, no `unsafe`, `rust-version = 1.89`.
//!
//! **Features.** Without features (the program): `consts`, `error`, `amt32`,
//! `wire`, `config`, `admin`, `event`, `budget`. With `alloc`: the encoder,
//! `describe` and `pda` (the config and the `programdata` of any deploy:
//! the program is multi-deploy, SPEC §2.1), which the router, the tools
//! and a wallet (wasm32) need. `std` only adds `std::error::Error`
//! for [`error::SwapError`].
#![cfg_attr(not(feature = "std"), no_std)]
#![forbid(unsafe_code)]

// In tests the encoder and `describe` are always present: so even the run
// without features exercises the parser on the wires the encoder builds.
#[cfg(any(feature = "alloc", test))]
extern crate alloc;
// The tests use `std` even in the run without features (the crate is `no_std`).
#[cfg(all(test, not(feature = "std")))]
extern crate std;

pub mod admin;
pub mod amt32;
pub mod budget;
pub mod config;
pub mod consts;
#[cfg(any(feature = "alloc", test))]
pub mod describe;
#[cfg(any(feature = "alloc", test))]
pub mod encode;
pub mod error;
pub mod event;
pub mod jit;
#[cfg(any(feature = "alloc", test))]
pub mod pda;
pub mod wire;

mod bytes;

pub use error::SwapError;
pub use wire::SwapView;

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
