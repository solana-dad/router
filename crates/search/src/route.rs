//! **The search**: what it is asked ([`Ask`]), and a route served
//! ([`Answer`]) or why there is none ([`NoAnswer`]).
//!
//! One search answers every caller: it reads a
//! [`Market`](crate::market::Market) and nothing else, prices every
//! candidate with its pool's module on the state the market holds, holds
//! the route it serves to the [`guard`](crate::guard), and asks the
//! assembler whether it builds ([`Buildable`]). The same pools and the same
//! ask give the same answer: nothing depends on a hash, an iteration
//! order, a thread or the time.

mod types;
pub use types::*;

// The engine, a module each part. A part's own items are its module's;
// what a caller names is re-exported from `quote`.
mod ahead;
mod candidates;
mod cycle;
mod deep;
mod every;
mod exact_out;
mod fees;
mod gate;
mod guarded;
mod invert;
mod kept;
mod next;
mod outlier;
mod pinned;
mod price;
mod quote;
mod rank;
mod reach;
mod references;
mod refusals;
mod split_use;
mod tiers;
mod work;
pub use ahead::{Ahead, AheadCounts, AHEAD_FROM, AHEAD_PRICES, AHEAD_ROUNDS};
pub use next::{next, Unchained};
pub use pinned::{judge, Judged, Unjudged};
pub use quote::*;
pub use tiers::CORE_HUBS;
