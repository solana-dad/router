//! The `swap` event (SPEC §11.2): one `sol_log_data` field on every
//! success, `27 + 18·n_steps` bytes.
//!
//! | off | type | field |
//! |--:|---|---|
//! | 0 | `[u8; 8]` | `b"SWAPEV01"` |
//! | 8 | u8 | `n_steps` |
//! | 9 | u64 | `amount_in` (header) |
//! | 17 | u64 | fee charged |
//! | 25 | u16 | slack budget used, `slack_budget_bps − slack_left` |
//! | 27 | 18 B per step | `tag u16`, `actual_in u64`, `actual_out u64` |
//!
//! The program writes it with [`EventWriter`] into a buffer of its own (no
//! allocator); whoever reads the logs decodes it with [`EventView::parse`].

use crate::bytes::{put, u16_at, u64_at, u8_at};
use crate::consts::MAX_STEPS;
use crate::wire::BuiltinKind;

pub const EVENT_MAGIC: [u8; 8] = *b"SWAPEV01";
pub const EVENT_HEADER_LEN: usize = 27;
pub const EVENT_STEP_LEN: usize = 18;
/// The longest: 32 steps.
pub const EVENT_MAX_LEN: usize = EVENT_HEADER_LEN + MAX_STEPS * EVENT_STEP_LEN;
/// `tag` of a builtin step: `0xFF00 | kind`.
pub const BUILTIN_TAG_BASE: u16 = 0xFF00;

/// The `tag` of a builtin step in the event.
pub const fn builtin_tag(kind: BuiltinKind) -> u16 {
    BUILTIN_TAG_BASE | kind.as_u8() as u16
}

pub const fn event_len(n_steps: usize) -> usize {
    EVENT_HEADER_LEN + n_steps * EVENT_STEP_LEN
}

/// One row per step: `tag` is the `venue_id` of the config row (or
/// [`builtin_tag`]), and the two measured amounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StepRecord {
    pub tag: u16,
    pub actual_in: u64,
    pub actual_out: u64,
}

/// Writes the event into a buffer of the caller, one field at a time.
#[derive(Debug)]
pub struct EventWriter<'a> {
    buf: &'a mut [u8],
    n_steps: u8,
}

impl<'a> EventWriter<'a> {
    /// Prepares the event in `buf` (magic, `n_steps`, the rest zeroed). `None`
    /// if `n_steps > 32` or if the buffer is shorter than [`event_len`].
    pub fn new(buf: &'a mut [u8], n_steps: u8) -> Option<Self> {
        if n_steps as usize > MAX_STEPS {
            return None;
        }
        let buf = buf.get_mut(..event_len(n_steps as usize))?;
        buf.fill(0);
        put(buf, 0, &EVENT_MAGIC);
        put(buf, 8, &[n_steps]);
        Some(EventWriter { buf, n_steps })
    }
    pub fn set_amount_in(&mut self, v: u64) {
        put(self.buf, 9, &v.to_le_bytes());
    }
    pub fn set_fee(&mut self, v: u64) {
        put(self.buf, 17, &v.to_le_bytes());
    }
    pub fn set_slack_used(&mut self, bps: u16) {
        put(self.buf, 25, &bps.to_le_bytes());
    }
    /// `false` if `i ≥ n_steps`.
    pub fn set_step(&mut self, i: u8, r: StepRecord) -> bool {
        if i >= self.n_steps {
            return false;
        }
        let at = EVENT_HEADER_LEN + i as usize * EVENT_STEP_LEN;
        put(self.buf, at, &r.tag.to_le_bytes())
            && put(self.buf, at + 2, &r.actual_in.to_le_bytes())
            && put(self.buf, at + 10, &r.actual_out.to_le_bytes())
    }
    /// The field to pass to `sol_log_data`.
    pub fn as_bytes(&self) -> &[u8] {
        self.buf
    }
}

/// An event that has been read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventView<'a> {
    d: &'a [u8],
}

impl<'a> EventView<'a> {
    /// `None` if the magic is missing, if `n_steps > 32` or if the length is
    /// not exactly `27 + 18·n_steps`.
    pub fn parse(d: &'a [u8]) -> Option<Self> {
        if d.get(..8)? != EVENT_MAGIC {
            return None;
        }
        let n = u8_at(d, 8)? as usize;
        if n > MAX_STEPS || d.len() != event_len(n) {
            return None;
        }
        Some(EventView { d })
    }
    pub fn n_steps(&self) -> u8 {
        u8_at(self.d, 8).unwrap_or(0)
    }
    pub fn amount_in(&self) -> u64 {
        u64_at(self.d, 9).unwrap_or(0)
    }
    pub fn fee(&self) -> u64 {
        u64_at(self.d, 17).unwrap_or(0)
    }
    pub fn slack_used(&self) -> u16 {
        u16_at(self.d, 25).unwrap_or(0)
    }
    pub fn step(&self, i: u8) -> Option<StepRecord> {
        if i >= self.n_steps() {
            return None;
        }
        let at = EVENT_HEADER_LEN + i as usize * EVENT_STEP_LEN;
        Some(StepRecord {
            tag: u16_at(self.d, at)?,
            actual_in: u64_at(self.d, at + 2)?,
            actual_out: u64_at(self.d, at + 10)?,
        })
    }
    pub fn steps(&self) -> impl Iterator<Item = StepRecord> + 'a {
        let v = *self;
        (0..self.n_steps()).filter_map(move |i| v.step(i))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_event_round_trips_at_the_spec_offsets() {
        let mut buf = [0xAAu8; EVENT_MAX_LEN];
        let mut w = EventWriter::new(&mut buf, 2).unwrap();
        w.set_amount_in(1_000);
        w.set_fee(7);
        w.set_slack_used(12);
        let r0 = StepRecord {
            tag: 4,
            actual_in: 1_000,
            actual_out: 555,
        };
        let r1 = StepRecord {
            tag: builtin_tag(BuiltinKind::UnwrapWsol),
            actual_in: 555,
            actual_out: 555,
        };
        assert!(w.set_step(0, r0));
        assert!(w.set_step(1, r1));
        assert!(!w.set_step(2, r1));
        let bytes = w.as_bytes();
        assert_eq!(bytes.len(), 27 + 36);
        assert_eq!(&bytes[..8], b"SWAPEV01");
        assert_eq!(bytes[8], 2);
        assert_eq!(bytes[9..17], 1_000u64.to_le_bytes());
        assert_eq!(bytes[17..25], 7u64.to_le_bytes());
        assert_eq!(bytes[25..27], 12u16.to_le_bytes());
        assert_eq!(bytes[27..29], 4u16.to_le_bytes());
        assert_eq!(bytes[45..47], 0xFF00u16.to_le_bytes());
        let v = EventView::parse(bytes).unwrap();
        assert_eq!(
            (v.n_steps(), v.amount_in(), v.fee(), v.slack_used()),
            (2, 1_000, 7, 12)
        );
        let steps: std::vec::Vec<_> = v.steps().collect();
        assert_eq!(steps, [r0, r1]);
        assert!(EventView::parse(&bytes[..bytes.len() - 1]).is_none());
        assert!(EventView::parse(&buf[..26]).is_none());
        assert!(EventView::parse(b"SWAPEV02").is_none());
        let mut small = [0u8; 45];
        assert!(EventWriter::new(&mut small, 1).is_some());
        assert!(EventWriter::new(&mut small, 2).is_none());
        assert!(EventWriter::new(&mut buf, 33).is_none());
    }
}
