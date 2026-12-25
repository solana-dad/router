//! The contract a protocol module implements.
//!
//! One protocol is one module: one crate in one folder, the only place the
//! protocol is named. A new protocol is a new folder (see
//! `docs/add-a-protocol.md`). A module is a [`Venue`] and declares:
//!
//! - **identity** ([`Info`]): its number, names, programs and their builds,
//!   how it prices, on which side its program pins a swap's output, and
//!   whether it pays only the signer;
//! - **discovery** ([`Info::watch`], [`Venue::derive`], [`Venue::pool_of`],
//!   [`Venue::names`], [`Venue::trading`], [`Venue::scan`]): which accounts
//!   are its own, the pools it derives from a mint, and how to find the pools
//!   of a mint it does not derive;
//! - **decode** ([`Venue::open`]): a pool from its account, as a [`Pool`];
//! - **quote** ([`Pool::quote`]): what a swap pays, exact-in and exact-out,
//!   in integers rounded as the program rounds;
//! - **spot** ([`Pool::at_spot`]): what an amount is worth at the pool's price
//!   before a swap, which price impact is measured against ([`spot`]);
//! - **work out** ([`Pool::work_out`]): what a pool's quotes read of its
//!   accounts, computed once per state ([`Worked`]);
//! - **build** ([`Pool::leg`]): the venue's own swap instruction, for the
//!   trader or another wallet, with everything the code around it needs
//!   ([`Leg`]);
//! - **row** ([`Venue::row`]): what the venue needs in the `swap` program's
//!   config;
//! - **proof** ([`Info::proved`]): the program builds the module was proved
//!   against by a conformance test that runs the real program.
//!
//! Decoding trades is the other half of a protocol folder and has its own
//! contract in `dad-decode`. A protocol that is only decoded has no [`Venue`].
//!
//! # Rules
//!
//! - **Pure.** No network, files, clock, threads, async or global state. The
//!   chain comes in through [`Accounts`], time through [`Clock`].
//! - **Never a guess.** A number is what the program pays on the state held;
//!   otherwise there is no number and the reason is one of a closed list
//!   ([`Refusal`]), for example an account not held.
//! - **The trader's boundary.** Every amount is what leaves or reaches the
//!   trader's accounts (see [`quote`]).
//! - **Check the owner.** A pool opens only from an account its program owns
//!   ([`Accounts::owned`]).
//! - **No panic on any input**; checked integer arithmetic.
//! - **Explicit registration** by the binary ([`Registry`]); modules outside
//!   this repository register the same way.
//!
//! # Guarantees
//!
//! - [`check::descriptor`] holds a module's declarations to what its quotes
//!   and legs actually do, on any pool; [`check::spot`] holds its spot price
//!   to its quotes.
//!
//! # Limits
//!
//! - Route search, transaction assembly, account storage and providers are
//!   not here: they are written once, on top of this contract, and name no
//!   venue.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod account;
pub mod check;
pub mod info;
pub mod leg;
pub mod pool;
pub mod quote;
pub mod registry;
pub mod row;
pub mod spot;
pub mod venue;
pub mod worked;

pub use account::{Account, Accounts, Clock, Held};
/// The modes of a `JIT` curve ([`JitCurve`]).
pub use dad_wire::consts::JIT_WALK_TICKS;
pub use dad_wire::jit::{CURVE_BUY, CURVE_BUY_WHOLE, CURVE_IN_PPM, CURVE_OUT_PPM, CURVE_SELL};
pub use info::{
    Image, Info, Inverse, Kind, PinsOutput, ProgramBuild, Role, SignerBound, VenueId, Watch, Words,
};
pub use leg::{max_in, min_out, Decline, Leg, LegReq, TokenAccount};
pub use pool::{
    cl_range, cl_walk, After, Called, Direction, JitBins, JitCl, JitCross, JitCurve, JitRead,
    JitReads, Kept, Pair, Pool, Side,
};
pub use quote::{Mode, Query, Quoted, Refusal, Walk};
pub use registry::{Registry, RegistryError};
pub use row::{FloorRule, Row, RowError, VenueRow};
pub use venue::{Candidate, Named, Scan, Venue};
pub use worked::{Reading, Worked};

/// The types of the contract's signatures, re-exported so a module names
/// them without declaring the solana-* crates itself.
pub use solana_address::Address;
pub use solana_instruction::{AccountMeta, Instruction};

/// The page of the contract, with its example compiled as a test.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/module-contract.md")]
struct ModuleContractPage;

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
