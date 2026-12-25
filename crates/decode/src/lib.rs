//! Reads a transaction, as the chain ran it, into exact trade records.
//!
//! Each protocol folder decodes its own program's calls. This crate holds the
//! contract they decode through, and everything about a transaction that
//! belongs to no protocol:
//!
//! - the transaction ([`Tx`], borrowed; [`TxBuf`], owned, with a file format
//!   of its own);
//! - the calls as a tree ([`mod@walk`]): who called whom, from the heights the
//!   transaction or its logs give, or, marked as a guess ([`Heights`]), from
//!   the last program before each call;
//! - what moved ([`mod@transfer`]) and what each account ended with
//!   ([`mod@balance`]), including closed accounts and Token-2022 withheld fees;
//! - events and `Program data:` log lines ([`Cx::events`], [`Cx::log_data`]);
//! - the decoder contract ([`Decode`], [`Records`]) and the registry of the
//!   decoders a build lists ([`Decoders`]);
//! - the trades ([`mod@trade`]): aggregators over the venues they call, swaps
//!   of programs no decoder knows ([`mod@generic`]), the wallet behind each
//!   leg, and each wallet's [`Trade`], the main one first.
//!
//! # Guarantees
//!
//! - Pure: no network, files, clock, threads or global state. Prices, times
//!   and decimals the transaction does not carry come in as arguments.
//! - Exact: amounts are atoms, no floats. A value the transaction does not say
//!   is `None`, never a default.
//! - Bytes that do not parse give no record ([`Undecoded::Layout`]).
//! - No panic on any input: an inconsistent transaction is [`Malformed`], a
//!   file that does not read is a [`BufError`].
//! - No allocation once warm: one [`Scratch`] reads transaction after
//!   transaction.
//!
//! # Limits
//!
//! - Names no venue: only the chain's own programs ([`walk::LEAVES`]). Its
//!   tests use made-up programs.
//!
//! See [the decoder's page](https://github.com/solana-dad/router/blob/main/docs/decode.md).

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod attribution;
pub mod balance;
pub mod base64;
pub mod buf;
pub mod decode;
pub mod emptied;
pub mod generic;
pub mod layer;
pub mod record;
pub mod registry;
pub mod route;
pub mod trade;
pub mod transfer;
pub mod tx;
pub mod walk;

pub use balance::{Closed, OwnerChange, SolChange, TokenChange, Withheld};
pub use buf::{BufError, CallBuf, TxBuf, View};
pub use decode::{Cx, Decode, Identity, Kind, Needs, Payload, Undecoded};
pub use emptied::{Emptied, Emptying};
pub use record::{
    Agent, Change, Complete, Create, CurveTrade, Fee, FeeKind, FeeList, Launch, Leg, Liquidity,
    Migrate, Records, Reserves, Side, Span,
};
pub use registry::{Decoded, Decoders, RegistryError, Scratch};
pub use solana_address::Address;
pub use trade::{
    Attribution, Direction, Part, PoolReserves, Role, Source, Trade, TradeLeg, Unread,
};
pub use transfer::{Move, Transfer};
pub use tx::{Call, CallAt, Header, Lamports, Malformed, TokenBalance, Tx};
pub use walk::{Heights, EVENT_TAG};

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
