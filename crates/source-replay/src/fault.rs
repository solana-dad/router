//! **Faults**: what a test asks the played provider to do wrong, and the
//! hole each one makes.
//!
//! The stream's faults are named by slots, and the hole each makes is
//! known before the play: [`Script::gaps`]. The reader's are named by the
//! calls it answers, numbered from 0 in the order they are made, every
//! method alike.

use std::time::Duration;

use dad_source::{Gap, GapCause};

/// One fault of a played provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// The stream breaks at the first event of a slot past `after`, and
    /// comes back in a new session at the first event of `resume` or
    /// later: what came between is lost.
    Cut { after: u64, resume: u64 },
    /// The slots `first..=last` never come; where `notice`, the stream
    /// says so, as a provider with the ability does, before the first
    /// event past them.
    Withhold { first: u64, last: u64, notice: bool },
    /// The provider restarts, during the warm-up where `after` is early:
    /// the stream ends at the first event of a slot past `after`, the
    /// reader refuses the next `refused` calls as a provider that is down,
    /// and the stream comes back at `resume`, in a new session, once they
    /// were refused.
    Restart {
        after: u64,
        resume: u64,
        refused: u32,
    },
    /// The calls `from..from + calls` answer after `delay`.
    Slow {
        from: u32,
        calls: u32,
        delay: Duration,
    },
    /// The calls `from..from + calls` answer that the provider is limited
    /// and to wait `wait_ms`: a 429 with a wait.
    Limited { from: u32, calls: u32, wait_ms: u64 },
}

impl Fault {
    /// The slots of the stream it touches, where it is one of the stream.
    fn span(&self) -> Option<(u64, u64)> {
        match *self {
            Fault::Cut { after, resume } | Fault::Restart { after, resume, .. } => {
                Some((after.saturating_add(1), resume))
            }
            Fault::Withhold { first, last, .. } => Some((first, last.saturating_add(1))),
            Fault::Slow { .. } | Fault::Limited { .. } => None,
        }
    }

    /// The hole it makes in the stream.
    pub fn gap(&self) -> Option<Gap> {
        match *self {
            Fault::Cut { after, resume } | Fault::Restart { after, resume, .. } => Some(Gap {
                last: after,
                resume,
                cause: GapCause::Detached,
            }),
            Fault::Withhold {
                first,
                last,
                notice,
            } => Some(Gap {
                last: first.saturating_sub(1),
                resume: last.saturating_add(1),
                cause: if notice {
                    GapCause::Announced
                } else {
                    GapCause::ParentMissing
                },
            }),
            Fault::Slow { .. } | Fault::Limited { .. } => None,
        }
    }

    /// Whether it is the reader's, over call `n`.
    pub(crate) fn covers_call(&self, n: u32) -> bool {
        match *self {
            Fault::Slow { from, calls, .. } | Fault::Limited { from, calls, .. } => {
                n >= from && n - from < calls
            }
            _ => false,
        }
    }
}

/// The faults of one play.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Script {
    faults: Vec<Fault>,
}

impl Script {
    /// No fault: the provider as it was recorded.
    pub fn new() -> Script {
        Script::default()
    }

    /// With `f` too.
    ///
    /// # Panics
    ///
    /// Where it cannot be played: a stream that resumes at or before the
    /// slot it broke after, slots withheld from a later one to an earlier,
    /// or two faults of the stream over one slot.
    pub fn with(mut self, f: Fault) -> Script {
        match f {
            Fault::Cut { after, resume } | Fault::Restart { after, resume, .. } => assert!(
                resume > after,
                "a stream resumes after the slot it broke after: {f:?}"
            ),
            Fault::Withhold { first, last, .. } => {
                assert!(
                    first <= last,
                    "slots are withheld from one to a later: {f:?}"
                )
            }
            Fault::Slow { .. } | Fault::Limited { .. } => {}
        }
        if let Some((start, end)) = f.span() {
            for other in &self.faults {
                if let Some((s, e)) = other.span() {
                    assert!(
                        end < s || e < start,
                        "two faults of the stream over one slot: {other:?} and {f:?}"
                    );
                }
            }
        }
        self.faults.push(f);
        self
    }

    pub fn faults(&self) -> &[Fault] {
        &self.faults
    }

    /// The faults of the stream, by their first slot.
    pub(crate) fn stream(&self) -> Vec<Fault> {
        let mut stream: Vec<Fault> = self
            .faults
            .iter()
            .filter(|f| f.span().is_some())
            .cloned()
            .collect();
        stream.sort_by_key(|f| f.span().map(|(start, _)| start));
        stream
    }

    /// The hole each fault of the stream makes, by slot: what the play
    /// makes of them, exactly, where the recording's slots come in order.
    pub fn gaps(&self) -> Vec<Gap> {
        self.stream().iter().filter_map(Fault::gap).collect()
    }
}
