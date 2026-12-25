//! The pools the router follows, as consistent snapshots, and the graph of
//! mints they connect.
//!
//! The [`Index`] has two faces:
//!
//! - to the writer's loop it is a follower ([`IndexFollower`]): told of each
//!   account written to the store, it marks the pools that changed and, at
//!   each boundary between two transactions, reopens each of them once and
//!   publishes its new state;
//! - to a search it is a market ([`dad_search::market::Market`]): each pool as
//!   one state of one moment, the pools of each mint, and what is known of the
//!   mints. Readers load the last published state with no lock and never wait
//!   for the writer.
//!
//! A pool's state holds the pool as its module opened it plus the accounts
//! its quotes read: the pool's own accounts are copied; shared ones (a mint, a
//! config, a sysvar) are read live.
//!
//! What the index says of a pool:
//!
//! - **trades**, when every account its quotes read is held and verified;
//! - **behind the gate**, while an account it reads is unverified (inside a
//!   hole being repaired, or at a slot the chain abandoned);
//! - **missing** an account it needs that the store does not hold;
//! - **stopped**, when its own account says it does not trade.
//!
//! A pool whose own account is gone is dropped.
//!
//! # Finding a coin's pools
//!
//! Launch-curve accounts do not name their coin, so the index keeps no table
//! of curves. For a request that names a coin, [`Index::look`] asks every
//! venue which pools it derives from the coin, opens those the store holds,
//! and asks for the rest to be read. A search says "no route" only once every
//! derived pool is published, refused or known absent
//! ([`Looked::Complete`](dad_search::market::Looked::Complete)).
//!
//! When a coin's curve completes, the state it last priced on is kept, and its
//! pair is reported as migrating until a successor pool prices or
//! [`IndexSettings::stopped_slots`] pass.
//!
//! # Guarantees
//!
//! - Within a boundary, pool states are published first, then mint lists, then
//!   mint epochs: a reader that sees a mint's new epoch sees its new list.
//! - A pool leaves the gate only once a state built from re-read accounts is
//!   published.
//! - [`model`] is a reference model that reopens every pool at every boundary;
//!   the index is tested equal to it ([`Census`]).
//!
//! # Limits
//!
//! - Memory is bounded: the store forgets the least fresh pools first (far
//!   tick arrays age eight times faster, states twice as fast). A pool whose
//!   state was forgotten is reopened by the next reader that needs it.
//! - A mint with very many pools (a busy mint, such as a hub) publishes no
//!   list of its own; its pools are listed under their other mint, or under
//!   the pair when both mints are busy.
//! - Shared accounts are read live, so within one boundary a reader can see a
//!   new mint or config next to a pool's previous state.
//! - Only the first 256 registered venues can be routed through; pools of
//!   later venues are listed but never crossed.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

mod api;
pub mod model;
mod moment;

// The index, a module a part, each written by the change that gives it:
// states and their accounts, write by write, the graph and its order,
// derivation and the mints, a curve that completes, forgetting, ranks,
// the state before a trade.
mod apply;
mod before;
mod bound;
mod cell;
mod census;
mod crew;
mod derive;
mod digest;
mod forget;
mod grace;
mod graph;
mod listed;
mod market;
mod memo;
mod migrate;
mod mints;
mod narrow;
mod near;
mod open;
mod order;
mod pairs;
mod publish;
mod ranker;
mod ranks;
#[cfg(test)]
mod several;
mod shared;
mod state;
mod stopped;

pub use api::{
    Index, IndexFollower, IndexPin, IndexSettings, BOUND_BYTES, PARTS, POOLS, POOL_BYTES, STATES,
    STATE_BYTES, STOPPED_SLOTS, WRITE_TO_QUOTE_US,
};
pub use apply::{FORGOT_BYTES, PAIR_BYTES, POOL_ID_BYTES, RANKED_BYTES};
pub use before::{Before, BeforeStats, NoBefore, BEFORE, BEFORE_SLOTS, BEFORE_WAITS};
pub use cell::POOL_PLACE_BITS;
pub use census::{fingerprint, Census, MintCensus, PoolCensus, VenuePools, AMOUNT};
pub use crew::{CrewCounts, Helper, AHEAD, HELPERS, HELPER_KEPT};
pub use derive::Look;
pub use digest::digest;
pub use forget::{ASLEEP_BYTES, LIVE_BYTES, WAKES};
pub use grace::Asks;
pub use listed::{Forgot, FORGOT, FORGOT_LEAST, FORGOT_SHARE};
pub use memo::{CAND_BYTES, COIN_BYTES, DERIVED};
pub use mints::{ReadAsk, ASKED};
pub use near::{RatesWork, NEAR_SLOTS};
pub use open::{Waiting, ALONE};
pub use ranker::Ranker;
pub use ranks::{RANKS, RANKS_BYTES, RANK_CHECK_SLOTS, RANK_EVERY};
pub use state::Read;
pub use stopped::{KEPT_BYTES, STOPPED};

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
