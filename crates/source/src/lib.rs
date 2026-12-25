//! The traits a data provider implements. No I/O, no threads, no runtime.
//!
//! The router reads the chain from two kinds of source and knows nothing else
//! about who serves them:
//!
//! - a [`Feed`] streams what the chain writes, as [`Event`]s pushed into a
//!   [`Sink`] in stream order: account writes ([`AccountWrite`]),
//!   transactions ([`TxSeen`]), slots ([`SlotSeen`]), blocks ([`BlockSeen`])
//!   and known holes ([`Gap`]). It streams what the router asks for
//!   ([`Want`], in a [`WantCell`] that can change while it runs) and reports
//!   in the same cell what its provider accepted ([`Took`]);
//! - a [`Reader`] answers questions: accounts by address with the slot read
//!   ([`Read`]), the keys a block wrote, a program's accounts by filter
//!   ([`ScanFilter`]), a mint's pools ([`PoolNote`]), the latest blockhash
//!   ([`Blockhash`]) and priority fees. Each call is a [`Reading`] future on
//!   one of two [`Lane`]s.
//!
//! A provider declares at start what it can do beyond the baseline
//! ([`Abilities`]). [`pacer`] computes how fast a reader may call its provider.
//!
//! # Guarantees
//!
//! - A key asked for but not accepted by the provider is visible from the feed
//!   alone ([`Took`]).
//! - Every optional ability except streamed transactions has a fallback.
//!
//! The crates `dad-source-jsonrpc`, `dad-source-yellowstone` and
//! `dad-source-replay` implement these traits.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

mod abilities;
mod event;
mod feed;
mod note;
pub mod pacer;
mod reader;
mod want;

pub use abilities::Abilities;
pub use event::{
    AccountWrite, BalanceWrite, BlockSeen, Event, Gap, GapCause, IxSeen, SessionOpened, SlotSeen,
    SlotStatus, TxSeen, Why, WriteOrder,
};
pub use feed::{Feed, FeedError, Pushed, Sink, Stop};
pub use note::PoolNote;
pub use reader::{
    Blockhash, Head, Lane, Outcome, Read, ReadError, Reader, Reading, Simulated, Tally,
};
pub use want::{Heard, OwnerFilter, ScanFilter, Took, Want, WantCell};

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
