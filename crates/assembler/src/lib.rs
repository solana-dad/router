//! Turns a priced route into one unsigned transaction. No I/O, no signing.
//!
//! A search answers a route: steps, each a swap on one pool at the amounts its
//! module priced. The assembler writes it as instructions (and as transaction
//! bytes when given a blockhash) for a wallet whose accounts it is told about.
//! It reads only the pool states it is handed: no store, no chain, no clock.
//!
//! The instructions, in the order they run:
//!
//! 1. the tip, only when asked;
//! 2. the token accounts the legs need, created unless known to exist, and
//!    whatever each venue asks to run first;
//! 3. the wrap of native SOL;
//! 4. the route: one `swap` program instruction, or, for a single step on a
//!    venue the deploy's config has no row for, that venue's own instruction;
//! 5. the unwrap and the closes of the accounts the route opened.
//!
//! Two routes served together (a split) become one transaction with one `swap`
//! instruction each.
//!
//! Entry points: [`build`] takes a [`Request`] and returns [`Built`] or a
//! labelled [`Declined`]. [`shape`] takes a [`ShapeRequest`] and returns a
//! route's [`Shape`] (keys, compute, loaded bytes, wire length) without
//! writing bytes. [`encode_swap`] writes the one `swap` instruction of a
//! route whose legs, and the transaction around it, the caller builds
//! itself ([`SwapLeg`], [`SwapRoute`]), with the code [`build`] writes its
//! own with, from the deploy's config as the program reads it
//! ([`SwapConfig`]).
//!
//! # Guarantees
//!
//! - [`shape`] runs the same code as [`build`], for made-up wallets. The search
//!   calls it ([`Buildability`]) before serving a route, so a served route
//!   builds.
//! - A route has at most [`MAX_STEPS`] (4) steps.
//! - The two routes of a split write no account in common except the wallet's.
//!
//! # Limits
//!
//! - Versioned transactions are written as version 1, with no address lookup
//!   table.
//! - It reads nothing from the chain: what it knows of the wallet's accounts
//!   is what the caller tells it ([`WalletFacts`]).

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

mod api;
pub use api::*;
pub mod jit;
pub use leg_shape::{LegShape, LegShapes, NoneKept, RECIPIENT, TIP, WALLET};
pub use route::{build, MAX_STEPS, PAYER_RENT_CAP};
pub use shape::{made_up, shape, shape_with, Buildability};
pub use swap_ix::{
    encode_swap, encode_swap_in, envelope_units, End, Intermediate, Spend, SwapConfig, SwapFee,
    SwapLeg, SwapRoute, ENVELOPE_RESERVE,
};

// The build, a module each part, each in a file of its own: the legs and
// the `swap` instruction around them, what goes before and after, a step
// alone, the exact-out rule, the integrator's fee, the tip, another
// recipient, two routes in one transaction, the budgets, the rent, and
// what a route costs before it is written, by leg.
mod after;
mod before;
mod budget;
mod claims;
mod direct;
mod exact_out;
mod fee;
mod leg_shape;
mod recipient;
mod rent;
mod route;
mod shape;
mod split;
mod swap_ix;
mod tip;

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
