//! Any Yellowstone gRPC endpoint as the router's [`dad_source::Feed`].
//!
//! [`Yellowstone`] asks the endpoint what it can do (`GetVersion`, see
//! [`version`]), then follows one subscription, session after session, and
//! pushes what the chain writes in stream order. Frames are read and written
//! by this crate's own code ([`update`], [`request`]): no build script, no
//! generated code.
//!
//! # What it subscribes to
//!
//! One `Subscribe` at `processed`: accounts by owner (each filter with the
//! bytes and length its module reads) and by key; successful non-vote
//! transactions that name a followed program; slots of every status; block
//! meta. When the router's want changes, it resubscribes on the same stream
//! 2 s after the first change.
//!
//! If the want exceeds the provider's limits ([`request::fit`]), keys are
//! ranked (clock and rent sysvars, programs, then the router's order) and the
//! rest are reported in [`Report::left_out`] with the warning
//! `keys_left_out`, never dropped silently. What was actually subscribed is
//! reported back to the router ([`dad_source::Took`]). A refused subscription
//! is halved (`subscription_narrowed`); refused again before a session held
//! for 10 s, the feed stops with [`dad_source::FeedError::Refused`] instead
//! of retrying in a loop. An account larger than the message limit is skipped,
//! listed in [`Report::too_large`], and left to be read from the node.
//!
//! # Session timing ([`Timing`])
//!
//! - connect and subscribe within 10 s each; HTTP/2 pings every 10 s, the
//!   connection dead if a ping is not answered within 10 s;
//! - a session with no slot for 15 s is dead, whatever the pings say (a
//!   half-open connection can answer pings and stream nothing);
//! - between sessions, wait 1 s doubling to 30 s, back to 1 s after a session
//!   that delivered slots for 10 s;
//! - a router that takes nothing for 2 s cuts the session.
//!
//! # Compression ([`Settings::zstd`])
//!
//! Off by default. On, the subscription alone is asked for compressed
//! (`grpc-accept-encoding: zstd,identity`), never a call: less than half the
//! bytes come, for a little more of the feed's thread. An endpoint that does
//! not compress answers as before. The message limit is on what a message
//! opens into.
//!
//! # What it pushes
//!
//! `Opened` when a session starts; account writes (with the provider's write
//! order and signature prefix where given); transactions with keys,
//! instructions, inner instructions and token balances; slots (processed,
//! confirmed, finalized, dead) with parents; block meta. A detach is pushed
//! the moment it happens as `Closed`, with the reason.
//!
//! # Guarantees
//!
//! - Every hole is reported: from the highest slot seen to the first event at
//!   the tip after a reconnect, as a [`dad_source::Gap`]. A slot whose parent
//!   never came is a `ParentMissing` gap (the session remembers 512 slots).
//! - It reads what the published protobuf types read and refuses what they
//!   refuse; unknown fields are skipped up to 100 levels deep.
//! - It refuses frames no real transaction can produce: more than 256 keys,
//!   more than 1,024 instructions (top-level and inner), or more token
//!   balances than keys. A call's answer is read up to 1 MiB.
//! - Tested against hand-made bytes here, and, in `replay/`, against the
//!   published message types (random and mutated messages) and a gRPC double
//!   that serves a recording byte for byte.
//!
//! # Limits
//!
//! - It never replays from a slot: a reconnect is a hole the router repairs.
//! - Without a declared ability set, an endpoint gets the baseline: 1,000
//!   keys, one owner filter, 64 MiB messages (`extra.abilities` in the version
//!   text, or a setting, can raise them).
//! - No TCP keepalive: the 10 s HTTP/2 ping already detects a dead peer.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

mod feed;
mod inflate;
mod net;
pub mod proto;
pub mod request;
pub mod session;
pub mod update;
pub mod version;

pub use feed::{
    Report, Settings, Watch, Yellowstone, FEED_REFUSED, KEYS_LEFT_OUT, SUBSCRIBE,
    SUBSCRIPTION_NARROWED,
};
pub use net::{Frames, Piece};
pub use session::Timing;
