//! The router's HTTP interface as plain data and pure functions, with no I/O.
//!
//! A program can speak the router's wire with this crate alone; the service in
//! `dad-service` is a thin shell around it.
//!
//! - [`shapes`]: every request and answer, field by field.
//! - [`lenient`]: how requests are read: a number as a number or as text, a
//!   list as an array or as comma-separated text, a switch in any spelling.
//! - [`codes`]: every error code an answer can carry ([`Code`]) with its HTTP
//!   status and wording, and what `/ready` warns about ([`Warning`]).
//! - [`dialect`]: the sentences answers are written in ([`Dialect`]); a build
//!   can replace the default [`English`].
//! - [`paths`]: every path the service answers, with its methods and ports.
//! - [`Plan`] is what a build is asked to build; [`ReadyView`] is `/ready` as codes.
//!
//! # Guarantees
//!
//! - Answers are written byte for byte as clients have always received them;
//!   the golden tests hold that, and new fields are added beside the old ones.
//! - `crates/api/openapi.yaml` describes every path and is held to the code by
//!   `tests/openapi.rs`, which also generates `docs/reference/http.md`.
//!
//! # Limits
//!
//! - No sockets, threads or clock: serving the paths is `dad-service`'s job.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod codes;
pub mod dialect;
pub mod lenient;
pub mod shapes;

// The paths, a module each: a quote and a build read and answered, the
// labels of venues, a plan from a request, an answer's costs and its
// instructions' buckets, the priority fee, tickets, flags, `/tx/v1`,
// `/venues`, `/ready` and the stream's protocol.
pub mod buckets;
pub mod build;
pub mod costs;
pub mod flags;
pub mod labels;
pub mod parse;
pub mod paths;
pub mod plan;
pub mod priority;
pub mod quote;
pub mod ready;
pub mod stream;
pub mod ticket;
pub mod txv1;
pub mod venues;

pub use codes::{Code, Warning};
pub use dialect::{Dialect, English};

use dad_search::guard::Measured;
use dad_search::route::{Ask, Flags};
use dad_venue::{Address, Mode, VenueId};

/// **What a build is asked to build**: the routes a client pins, or the
/// pair to quote now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// A `quoteResponse` sent back, read and checked as a chain.
    Pinned(PinnedRoutes),
    /// A route ticket, verified: its routes, and the flags it was signed
    /// with.
    Ticket(Ticket),
    /// A pair, quoted now with the request's limits.
    Pair(Ask),
}

/// **Routes a client pins**: one, or the routes of a split, at the amounts it
/// was quoted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedRoutes {
    pub input: Address,
    pub output: Address,
    pub mode: Mode,
    /// What the wallet gives and receives, as quoted.
    pub amount_in: u64,
    pub amount_out: u64,
    pub slippage_bps: u32,
    pub min_profit: Option<u64>,
    pub routes: Vec<PinnedRoute>,
    /// The integrator's fee the quote priced: its amounts have it in them.
    pub fee: Option<PricedFee>,
    /// The amount asked, where the route fills only part of it.
    pub requested: Option<u64>,
    /// The quote's id, which the build answers with.
    pub quote_id: Option<String>,
}

impl PinnedRoutes {
    /// The profit an exact-in cycle was asked to pay, if one was named
    /// (zero included): a plan without it is built as it is sent.
    pub fn cycle_profit(&self) -> Option<u64> {
        self.min_profit
            .filter(|_| self.input == self.output && self.mode == Mode::ExactIn)
    }
}

/// One route of a plan, and the share of the input it takes (10,000
/// alone).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedRoute {
    pub steps: Vec<PinnedStep>,
    pub share_bps: u16,
}

/// One step of a pinned route: the pool, its venue by its identity, and
/// the amounts it was quoted at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PinnedStep {
    pub pool: Address,
    pub venue: VenueId,
    pub input: Address,
    pub output: Address,
    pub amount_in: u64,
    pub amount_out: u64,
    pub walk_steps: Option<u16>,
}

/// A fee a quote priced: its measure and its side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PricedFee {
    pub bps: u16,
    pub on_input: bool,
}

/// **A verified route ticket**: what its body signed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ticket {
    /// 2 one route, 3 a split, 4 either with flags.
    pub version: u8,
    pub routes: PinnedRoutes,
    /// The flags the route was served with: a build acknowledges each.
    pub flags: Flags,
    /// What a flagged route measured when it was served.
    pub measured: Option<Measured>,
    pub expires_at_unix: u64,
}

/// **One thing said**: a code, what it names (a part, a venue) where it
/// names one, and the detail its sentence is written with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said<C> {
    pub code: C,
    pub name: Option<String>,
    pub detail: String,
}

/// **What `/ready` says**: every red, every warning, and what is beside
/// them. Ready when nothing is red: then every quote and build is
/// answered; else each is answered 503 with the reds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReadyView {
    pub reds: Vec<Said<Code>>,
    pub warnings: Vec<Said<Warning>>,
    pub warming: Option<shapes::Warming>,
    /// Venues held out of routes, and venues let back in not yet proved.
    pub red_pass: Vec<String>,
    pub probation: Vec<String>,
    pub memory: Option<shapes::Memory>,
}

impl ReadyView {
    pub fn ready(&self) -> bool {
        self.reds.is_empty()
    }

    /// 200 ready, 503 not: what every reader of `/ready` reads.
    pub fn status(&self) -> u16 {
        if self.ready() {
            200
        } else {
            503
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_is_nothing_red_whatever_is_warned() {
        let mut view = ReadyView {
            warnings: vec![Said {
                code: Warning::SelfcheckOff,
                name: None,
                detail: String::new(),
            }],
            red_pass: vec!["Kit Walk".into()],
            ..ReadyView::default()
        };
        assert!(view.ready());
        assert_eq!(view.status(), 200);
        view.reds.push(Said {
            code: Code::CannotAdmit,
            name: Some("store".into()),
            detail: String::new(),
        });
        assert!(!view.ready());
        assert_eq!(view.status(), Code::CannotAdmit.status());
    }
}

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
