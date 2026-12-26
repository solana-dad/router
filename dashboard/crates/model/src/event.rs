//! **The router's events**: the lines of `GET /events`, one JSON object
//! each. What the router promises of them is in `CONTRACT.md`.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::table::Table;
use crate::Map;

/// The format this crate reads.
pub const FORMAT: u32 = 1;

/// The first line of a stream.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Hello {
    pub format: u32,
    /// The router's version, to be shown.
    #[serde(default)]
    pub version: String,
    /// A word that changes at every start of the router: its events are
    /// numbered from 1 again.
    pub run: String,
    pub tables: Vec<Table>,
}

/// An event: its number, when it was made, and the rows it adds. All of
/// them or none: an event is never cut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub n: u64,
    pub at: i64,
    pub rows: BTreeMap<String, Vec<Map>>,
}

/// Events `from` to `to`, both included, let go before they were read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Lost {
    pub from: u64,
    pub to: u64,
}

impl Lost {
    pub fn events(&self) -> u64 {
        (self.to + 1).saturating_sub(self.from)
    }
}

/// Nothing new: the last event's number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Beat {
    pub n: u64,
    pub at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    Hello(Hello),
    Event(Event),
    Lost(Lost),
    Beat(Beat),
    /// A line of a newer router: passed over.
    Other,
}

impl Line {
    pub fn read(text: &str) -> Result<Line, serde_json::Error> {
        #[derive(Deserialize)]
        struct Raw {
            hello: Option<Hello>,
            lost: Option<Lost>,
            beat: Option<Beat>,
            n: Option<u64>,
            at: Option<i64>,
            rows: Option<BTreeMap<String, Vec<Map>>>,
        }
        let raw: Raw = serde_json::from_str(text)?;
        Ok(match raw {
            Raw { hello: Some(h), .. } => Line::Hello(h),
            Raw { lost: Some(l), .. } => Line::Lost(l),
            Raw { beat: Some(b), .. } => Line::Beat(b),
            Raw {
                n: Some(n),
                at: Some(at),
                rows: Some(rows),
                ..
            } => Line::Event(Event { n, at, rows }),
            _ => Line::Other,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_line_reads_as_what_it_is() {
        let read = |t: &str| Line::read(t).expect("reads");
        let event = read(r#"{"n":7,"at":5,"rows":{"quotes":[{"amount":18446744073709551615}]}}"#);
        let Line::Event(event) = event else {
            panic!("an event");
        };
        assert_eq!((event.n, event.at), (7, 5));
        assert_eq!(event.rows["quotes"][0]["amount"], u64::MAX, "to the atom");
        let Line::Lost(lost) = read(r#"{"lost":{"from":3,"to":11}}"#) else {
            panic!("a loss");
        };
        assert_eq!(lost.events(), 9);
        assert_eq!(
            read(r#"{"beat":{"n":7,"at":6}}"#),
            Line::Beat(Beat { n: 7, at: 6 })
        );
        assert!(matches!(
            read(r#"{"hello":{"format":1,"run":"a","tables":[]}}"#),
            Line::Hello(_)
        ));
        assert_eq!(read(r#"{"news":1}"#), Line::Other);
        assert!(Line::read("{").is_err());
    }
}
