//! A provider played back from a recording, for tests and benches.
//!
//! A recording of what a provider streamed and answered is played through the
//! same traits as the live sources ([`dad_source::Feed`] and
//! [`dad_source::Reader`]): the same events in the same order every time, plus
//! the faults a test asks for.
//!
//! - [`mod@format`]: the recording file, named by the hash of its bytes
//!   ([`Writer`], [`Recording`]);
//! - [`Replay`]: a recording and a [`Script`] of [`Fault`]s, started as a
//!   [`ReplayFeed`] and a [`ReplayReader`] sharing one position, so the reader
//!   answers what the provider held at that point;
//! - [`Replay::truth`]: the exact holes the play makes, from the faults and
//!   from the recording itself ([`Recording::holes`]);
//! - [`Tape`]: a sink that keeps what a feed pushes, to compare or to write
//!   as a recording.
//!
//! # Guarantees
//!
//! - A truncated file, a record that does not parse, or a file whose name is
//!   not its hash is refused.
//!
//! # Limits
//!
//! - No network. Recording a live provider, and loopback servers that serve
//!   recordings back, live in the separate `replay/` workspace.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

mod codec;
pub mod fault;
pub mod format;
mod play;

pub use fault::{Fault, Script};
pub use format::{
    Defect, Ending, Exchange, Frame, Header, Record, Recording, Records, Refused, SessionMark,
    Stats, Writer,
};
pub use play::{Pace, Replay, ReplayFeed, ReplayReader, Tape, BLOCKHASH_LIFE};

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
