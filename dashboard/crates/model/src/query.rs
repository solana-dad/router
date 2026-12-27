//! **What the browser asks the server.** One query is one [`Ask`], sent to
//! `POST /api/query`, or kept open on the WebSocket `/api/live` ([`Say`]),
//! where the server runs it again as its tables change.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::board::Range;

/// A query: read-only SQL, and what its `$` words are. A value is given to
/// the query engine as a value, never written into the text.
///
/// - `$from`, `$to`: the range's two ends, times;
/// - `$step`: an interval that cuts the range in about `points`, to be
///   given to `date_bin($step, at)`;
/// - `$<name>`: a variable, a number, a word, a switch, or a list of words
///   (`array_has($venues, venue)`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ask {
    pub sql: String,
    #[serde(default)]
    pub range: Range,
    #[serde(default = "points")]
    pub points: u32,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub variables: BTreeMap<String, Value>,
    /// The most rows answered: past them the answer is cut, and says so.
    #[serde(default = "rows")]
    pub rows: u32,
}

fn points() -> u32 {
    300
}

/// The rows of an answer, unless it is asked for more.
pub fn rows() -> u32 {
    100_000
}

/// The steps a range is cut in, in milliseconds.
const STEPS_MS: [u64; 21] = [
    100, 200, 500, 1_000, 2_000, 5_000, 10_000, 15_000, 30_000, 60_000, 120_000, 300_000, 600_000,
    900_000, 1_800_000, 3_600_000, 7_200_000, 14_400_000, 21_600_000, 43_200_000, 86_400_000,
];

impl Ask {
    /// The range's ends and its step at the moment `now_ms`, in Unix
    /// milliseconds. The range begins where a step does, so that the first
    /// step holds all of its rows.
    pub fn times(&self, now_ms: i64) -> (i64, i64, u64) {
        let (from, to) = match self.range {
            Range::Last { last_ms } => {
                let last = i64::try_from(last_ms).unwrap_or(i64::MAX);
                (now_ms.saturating_sub(last), now_ms)
            }
            Range::Between { from_ms, to_ms } => (from_ms, to_ms),
        };
        let least = to.abs_diff(from) / u64::from(self.points.max(1));
        let step = STEPS_MS.into_iter().find(|s| *s >= least);
        let step = step.unwrap_or(STEPS_MS[STEPS_MS.len() - 1]);
        (from - from.rem_euclid(step as i64), to, step)
    }

    /// The step of its `$step` in milliseconds, where it says one.
    pub fn step_ms(&self, now_ms: i64) -> Option<u64> {
        let says = self.sql.contains("$step");
        says.then(|| self.times(now_ms).2)
    }
}

/// What the browser says on `/api/live`, as text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Say {
    /// Runs `ask` now, and again when its tables have something new, no
    /// sooner than `every_ms` after the last. An `id` already open is
    /// replaced.
    Open {
        id: u32,
        ask: Ask,
        every_ms: u32,
    },
    Close {
        id: u32,
    },
}

/// What the server answers there, as text, where a query fails. A result is
/// a binary message: the `id` (four bytes, the least first), then an Arrow
/// IPC stream whose schema has the metadata `from_ms`, `to_ms`, `step_ms`
/// (what `$step` was; 0 where the query has it not) and `cut` (`true` where rows are missing).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failed {
    pub id: u32,
    pub error: String,
}

/// One router, as `GET /api/status` lists them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub router: String,
    pub connected: bool,
    /// Why it is not, or empty.
    pub why: String,
    pub version: String,
    pub events: u64,
    pub lost: u64,
    /// When its last line came, Unix milliseconds; 0 for none yet.
    pub heard_ms: i64,
}

/// What the store keeps and what that takes, as `GET /api/storage` says it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Storage {
    /// Where the files are; none when rows are in memory alone.
    pub folder: Option<String>,
    /// Why some rows are not in files, or some files are not read; empty
    /// when all is well.
    pub why: String,
    /// The rows that left the memory before they could be in a file.
    pub dropped: u64,
    /// The memory of the newest rows, and its ceiling.
    pub memory_bytes: u64,
    pub memory_most: u64,
    /// The files, and their ceiling: past it the oldest rows go.
    pub disk_bytes: u64,
    pub disk_most: u64,
    /// The tables that have rows.
    pub tables: Vec<Stored>,
}

/// What is kept of a table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stored {
    pub table: String,
    pub rows: u64,
    /// The first and the last `at`, Unix milliseconds.
    pub from_ms: i64,
    pub to_ms: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(range: Range) -> Ask {
        Ask {
            sql: String::new(),
            range,
            points: 300,
            variables: BTreeMap::new(),
            rows: rows(),
        }
    }

    #[test]
    fn a_step_cuts_the_range_in_no_more_than_the_points() {
        let hour = ask(Range::Last { last_ms: 3_600_000 });
        assert_eq!(hour.times(10_000_000), (6_390_000, 10_000_000, 15_000));
        let year = ask(Range::Between {
            from_ms: 0,
            to_ms: 31_536_000_000_000,
        });
        assert_eq!(year.times(0).2, 86_400_000);
    }

    #[test]
    fn what_is_said_reads_as_written_in_the_contract() {
        let say = r#"{"open":{"id":1,"ask":{"sql":"select 1"},"every_ms":500}}"#;
        let Say::Open { id, ask, every_ms } = serde_json::from_str(say).expect("reads") else {
            panic!("an open");
        };
        assert_eq!((id, every_ms, ask.points), (1, 500, 300));
        assert_eq!(ask.range, Range::default());
    }
}
