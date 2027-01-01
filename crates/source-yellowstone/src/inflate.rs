//! **A message compressed with zstd**, read whole up to a limit: what a
//! subscription asked for compressed brings
//! ([`Settings::zstd`](crate::Settings)).
//!
//! The limit holds on the bytes a message opens into, not on those that
//! came: a few of them may open into many. What the message says of its
//! own length is believed only to refuse it, or to take room under the
//! limit.

use zstd::stream::raw::{Decoder, InBuffer, Operation, OutBuffer};
use zstd::zstd_safe::get_frame_content_size;

use crate::net::{GATHER_KEPT, OVER_KEPT};

/// The most room taken for a message on its own word: an account's largest,
/// and what goes with it. One that is longer takes more as it opens.
const ROOM_FIRST: usize = 11 << 20;

/// What a compressed message opens into.
#[derive(Debug, PartialEq, Eq)]
pub enum Inflated<'a> {
    Whole(&'a [u8]),
    /// Over the limit: its first bytes.
    Over(&'a [u8]),
    /// It does not open.
    Bad,
}

/// One stream's decompressor, and the room it opens messages into.
pub struct Inflate {
    decoder: Decoder<'static>,
    out: Vec<u8>,
}

impl Inflate {
    /// `None` where the library gives no decompressor.
    pub fn new() -> Option<Inflate> {
        Some(Inflate {
            decoder: Decoder::new().ok()?,
            out: Vec::new(),
        })
    }

    /// Opens `bytes`, a message as it came, into `most` bytes at most.
    pub fn open(&mut self, bytes: &[u8], most: usize) -> Inflated<'_> {
        // A large message's room is not kept for the small ones after it.
        if self.out.capacity() > GATHER_KEPT {
            self.out = Vec::new();
        }
        let said = match get_frame_content_size(bytes) {
            Ok(said) => said.map(|n| usize::try_from(n).unwrap_or(usize::MAX)),
            Err(_) => return Inflated::Bad,
        };
        if said.is_some_and(|n| n > most) {
            return self.start(bytes);
        }
        let room = said
            .unwrap_or(bytes.len().saturating_mul(4))
            .min(most)
            .min(ROOM_FIRST);
        match self.run(bytes, room, most) {
            Some(true) => Inflated::Whole(&self.out),
            Some(false) => Inflated::Over(&self.out[..self.out.len().min(OVER_KEPT)]),
            None => Inflated::Bad,
        }
    }

    /// The first bytes of a message over the limit, as far as `bytes`,
    /// the message or its start, give them.
    pub fn start(&mut self, bytes: &[u8]) -> Inflated<'_> {
        let _ = self.run(bytes, OVER_KEPT, OVER_KEPT);
        Inflated::Over(&self.out[..self.out.len().min(OVER_KEPT)])
    }

    /// Opens `bytes` into `out`, which starts with room for `room`:
    /// whether all of it went in, `false` once it is over `most`. `None`
    /// where it does not open, stops before its end or goes on past it;
    /// `out` then holds what did.
    fn run(&mut self, bytes: &[u8], room: usize, most: usize) -> Option<bool> {
        self.out.clear();
        self.decoder.reinit().ok()?;
        // A byte more than it may take: full, it is over.
        self.out.reserve(room.saturating_add(1));
        let mut input = InBuffer::around(bytes);
        loop {
            let at = self.out.len();
            if at == self.out.capacity() {
                self.out.reserve(at.max(OVER_KEPT));
            }
            let read = input.pos();
            let left = {
                let mut out = OutBuffer::around_pos(&mut self.out, at);
                self.decoder.run(&mut input, &mut out).ok()?
            };
            if self.out.len() > most {
                return Some(false);
            }
            // One frame and nothing after it: another would open into the
            // same message.
            if left == 0 {
                return (input.pos() == bytes.len()).then_some(true);
            }
            if input.pos() == read && self.out.len() == at {
                return None;
            }
        }
    }
}

impl std::fmt::Debug for Inflate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Inflate")
            .field("room", &self.out.capacity())
            .finish()
    }
}
