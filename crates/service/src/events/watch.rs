//! **What the router is, said as events**: its readiness, the holes of its
//! feed, its venues and their programs, and the series of its metrics. No
//! hook of the router's says these; one task reads them now and then, as a
//! scrape and `/ready` do, and says what changed.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::Arc;
use std::time::Duration;

use dad_api::Code;
use dad_metrics::{Histogram, Report};
use dad_router::Router;

use super::{rows_of, Events, Row};
use crate::ops::Ops;
use crate::signals::Halt;

/// How often the venues, their programs and the metrics are read.
pub const SERIES: Duration = Duration::from_secs(10);

/// **How often all of it is said again**, changed or not, for a reader that
/// came after an event that is no longer held.
pub const AGAIN: Duration = Duration::from_secs(300);

/// The most rows of one event of the metrics.
const ROWS: usize = 500;

/// What a series remembered costs: its name's hash and its value's bits.
const SERIES_BYTES: u64 = 32;

/// **What was said last**, so that a turn says what moved since.
#[derive(Default)]
struct Said {
    ready: Option<(bool, Vec<String>, Vec<String>)>,
    /// What the router was last not ready for.
    red: String,
    /// The requests refused with no record, by code.
    away: BTreeMap<&'static str, u64>,
    holes: u64,
    venues: Vec<String>,
    programs: Vec<String>,
    series: HashMap<u64, u64>,
}

/// **Says them until halted**: readiness and holes looked at as often as
/// the router keeps its verdict, the rest every [`SERIES`].
pub async fn watch(ops: Arc<Ops>, events: Events, halt: Halt) {
    let every = dad_router::ready::EVERY;
    let turns = |wait: Duration| wait.as_millis() / every.as_millis();
    let mut said = Said::default();
    let mut turn = 0u128;
    loop {
        if turn.is_multiple_of(turns(AGAIN)) {
            said = Said {
                holes: said.holes,
                red: said.red,
                away: said.away,
                ..Said::default()
            };
            events.run();
        }
        events.ready(&ops, &mut said);
        events.turned_away(&ops, &mut said);
        if let Some(router) = ops.router() {
            events.hole(&router, &mut said);
            // At once when it has started, then by the turn.
            if turn.is_multiple_of(turns(SERIES)) || said.venues.is_empty() {
                events.venues(&router, &mut said);
                events.programs(&router, &mut said);
                drop(router);
                events.series(&ops, &mut said);
            }
        }
        turn += 1;
        if halt.unless(tokio::time::sleep(every)).await.is_none() {
            return;
        }
    }
}

impl Events {
    /// Puts the rows of `now` that `before` had not, and keeps them.
    fn changed(&self, table: &str, now: Vec<String>, before: &mut Vec<String>) {
        let new: Vec<String> = now
            .iter()
            .filter(|r| !before.contains(r))
            .cloned()
            .collect();
        if !new.is_empty() {
            self.put(&rows_of(table, &new));
        }
        *before = now;
    }

    fn run(&self) {
        let mut row = Row::new();
        row.word("version", env!("CARGO_PKG_VERSION"));
        if let Some(build) = &self.0.build {
            row.word("build", build);
        }
        row.number("venues", self.0.venues.len() as u64);
        self.put(&rows_of("runs", &[row.end()]));
    }

    fn ready(&self, ops: &Ops, said: &mut Said) {
        let now = ops.codes();
        if said.ready.as_ref() == Some(&now) {
            return;
        }
        let mut row = Row::new();
        row.bool("ready", now.0);
        for (name, codes) in [("codes", &now.1), ("warnings", &now.2)] {
            if !codes.is_empty() {
                row.word(name, &codes.join(","));
            }
        }
        self.put(&rows_of("readiness", &[row.end()]));
        said.ready = Some(now);
    }

    /// What was refused with no record since the last look.
    fn turned_away(&self, ops: &Ops, said: &mut Said) {
        if let Some((false, codes, _)) = &said.ready {
            let red = codes
                .first()
                .map_or("", |c| c.split(':').next().unwrap_or(c));
            said.red = red.to_string();
        }
        let mut now: Vec<(&str, u64)> = Vec::new();
        for (code, requests) in ops.surface().unrecorded() {
            now.push((code.code(), requests));
        }
        let (not_ready, behind) = ops.router().map_or((0, 0), |r| r.unrecorded());
        now.extend([("not_ready", not_ready), (Code::LogBehind.code(), behind)]);
        let mut rows = Vec::new();
        for (code, requests) in now {
            let before = said.away.insert(code, requests).unwrap_or(0);
            if requests > before {
                let mut row = Row::new();
                let known = code != "not_ready" || said.red.is_empty();
                row.word("code", if known { code } else { &said.red });
                row.number("requests", requests - before);
                rows.push(row.end());
            }
        }
        if !rows.is_empty() {
            self.put(&rows_of("turned_away", &rows));
        }
    }

    fn hole(&self, router: &Router, said: &mut Said) {
        let Some((done, hole)) = router.last_repaired() else {
            return;
        };
        if done == said.holes {
            return;
        }
        said.holes = done;
        let mut row = Row::new();
        row.number("from_slot", hole.last);
        row.number("to_slot", hole.end);
        row.word("repair", hole.word());
        row.number(
            "ms",
            u64::try_from(hole.took.as_millis()).unwrap_or(u64::MAX),
        );
        self.put(&rows_of("holes", &[row.end()]));
    }

    fn venues(&self, router: &Router, said: &mut Said) {
        let dialect = router.dialect();
        let now = router.venues().into_iter().map(|v| {
            let mut row = Row::new();
            row.word("venue", v.info.name);
            row.word("label", dialect.venue_label(v.info));
            row.word("state", if v.held_out { "held_out" } else { "served" });
            row.word("fills", &v.oracle.verdict);
            row.number("pools", v.pools.awake + v.pools.asleep);
            row.end()
        });
        self.changed("venues", now.collect(), &mut said.venues);
    }

    fn programs(&self, router: &Router, said: &mut Said) {
        let now = router.programs().into_iter().map(|p| {
            let mut row = Row::new();
            row.word("venue", p.venue);
            row.word("program", &p.program.to_string());
            if let Some(build) = p.build {
                let hex = build.iter().fold(String::new(), |mut hex, byte| {
                    let _ = write!(hex, "{byte:02x}");
                    hex
                });
                row.word("build", &hex);
            }
            row.known("slot", p.slot);
            row.word("state", p.state);
            row.end()
        });
        self.changed("programs", now.collect(), &mut said.programs);
    }

    fn series(&self, ops: &Ops, said: &mut Said) {
        let mut moved = Moved {
            said: &mut said.series,
            rows: Vec::new(),
        };
        ops.report(&mut moved);
        for rows in moved.rows.chunks(ROWS) {
            self.put(&rows_of("metrics", rows));
        }
        let words = said.venues.iter().chain(&said.programs);
        let words: usize = words.map(String::len).sum();
        self.beside(said.series.len() as u64 * SERIES_BYTES + words as u64);
    }
}

/// **The series that moved** since `said`, each a row.
struct Moved<'a> {
    said: &'a mut HashMap<u64, u64>,
    rows: Vec<String>,
}

impl Moved<'_> {
    /// A series' value: `bits` tells one from another.
    fn tell(
        &mut self,
        (name, end): (&str, &str),
        (labels, le): (&[(&str, &str)], Option<&str>),
        kind: &str,
        (value, bits): (&str, u64),
    ) {
        let mut hash = DefaultHasher::new();
        (name, end, labels, le).hash(&mut hash);
        if self.said.insert(hash.finish(), bits) == Some(bits) {
            return;
        }
        let mut row = Row::new();
        row.word("name", &format!("{name}{end}"));
        let le = le.map(|le| ("le", le));
        let labels: Vec<String> = labels
            .iter()
            .copied()
            .chain(le)
            .map(|(key, value)| format!("{key}={value}"))
            .collect();
        if !labels.is_empty() {
            row.word("labels", &labels.join(","));
        }
        row.word("kind", kind);
        row.written("value", value);
        self.rows.push(row.end());
    }

    fn whole(
        &mut self,
        name: (&str, &str),
        labels: (&[(&str, &str)], Option<&str>),
        kind: &str,
        value: u64,
    ) {
        self.tell(name, labels, kind, (&value.to_string(), value));
    }
}

impl Report for Moved<'_> {
    fn counter(&mut self, name: &str, _help: &str, labels: &[(&str, &str)], value: u64) {
        self.whole((name, ""), (labels, None), "counter", value);
    }

    fn gauge(&mut self, name: &str, _help: &str, labels: &[(&str, &str)], value: i64) {
        let bits = value.cast_unsigned();
        let value = (&*value.to_string(), bits);
        self.tell((name, ""), (labels, None), "gauge", value);
    }

    fn histogram(&mut self, name: &str, _help: &str, labels: &[(&str, &str)], h: &Histogram) {
        let mut buckets = Vec::new();
        h.cumulative(&mut buckets);
        for (i, count) in buckets.iter().enumerate() {
            let le = h.bounds().get(i).map_or("+Inf".into(), u64::to_string);
            let at = (labels, Some(&*le));
            self.whole((name, "_bucket"), at, "histogram", *count);
        }
        let count = buckets.last().copied().unwrap_or(0);
        self.whole((name, "_sum"), (labels, None), "histogram", h.sum());
        self.whole((name, "_count"), (labels, None), "histogram", count);
    }
}
