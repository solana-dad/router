//! A report, and the text a scrape reads.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use crate::metric::{Histogram, MetricsError};

/// What a metric is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Counter,
    Gauge,
    Histogram,
}

impl Kind {
    /// Its name in the text format.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Counter => "counter",
            Kind::Gauge => "gauge",
            Kind::Histogram => "histogram",
        }
    }
}

/// Where metrics are reported, one series at a time.
pub trait Report {
    fn counter(&mut self, name: &str, help: &str, labels: &[(&str, &str)], value: u64);
    fn gauge(&mut self, name: &str, help: &str, labels: &[(&str, &str)], value: i64);
    fn histogram(&mut self, name: &str, help: &str, labels: &[(&str, &str)], h: &Histogram);
}

/// One family's text so far.
struct Lines {
    help: String,
    kind: Kind,
    text: String,
    series: BTreeSet<String>,
}

/// The text exposition format a scrape reads.
///
/// Every name is the prefix and the name reported. Each family is written
/// once, with its help and its type, families in the order of their names
/// and a family's series in the order they were reported. A name or a label
/// that the format cannot carry, a family reported as two kinds or with two
/// helps, and one series reported twice are errors [`Text::finish`] gives.
pub struct Text {
    prefix: String,
    families: BTreeMap<String, Lines>,
    error: Option<MetricsError>,
    buckets: Vec<u64>,
}

impl Text {
    /// A text whose every name starts with `prefix` (`dad_router_`).
    pub fn new(prefix: &str) -> Text {
        Text {
            prefix: prefix.to_string(),
            families: BTreeMap::new(),
            error: None,
            buckets: Vec::new(),
        }
    }

    /// The text, or the first error met.
    pub fn finish(self) -> Result<String, MetricsError> {
        self.finish_with_aliases(&[])
    }

    /// The text with the selected families also written under their
    /// aliases. Both names use the same samples, even while metrics are
    /// changing. An alias of a family not reported adds nothing.
    pub fn finish_with_aliases(mut self, aliases: &[Alias]) -> Result<String, MetricsError> {
        if let Some(error) = self.error {
            return Err(error);
        }
        let mut names = BTreeSet::new();
        if !aliases.is_empty() {
            names.extend(
                self.families
                    .iter()
                    .flat_map(|(name, family)| names_of(name, family.kind)),
            );
        }
        let mut extra = BTreeMap::new();
        for alias in aliases {
            let from = format!("{}{name}", self.prefix, name = alias.from);
            let Some(family) = self.families.get(&from) else {
                continue;
            };
            let to = format!("{}{name}", self.prefix, name = alias.to);
            if !name_is_valid(&to) {
                return Err(MetricsError::Name(to));
            }
            for name in names_of(&to, family.kind) {
                if !names.insert(name.clone()) {
                    return Err(MetricsError::Conflict(name));
                }
            }
            let mut text = String::new();
            for line in family.text.split_inclusive('\n') {
                // Each sample starts with the family name, including the
                // bucket, count and sum samples of a histogram.
                text.push_str(&to);
                text.push_str(&line[from.len()..]);
            }
            extra.insert(
                to,
                Lines {
                    help: family.help.clone(),
                    kind: family.kind,
                    text,
                    series: BTreeSet::new(),
                },
            );
        }
        self.families.extend(extra);
        let mut out = String::new();
        for (name, family) in &self.families {
            out.push_str("# HELP ");
            out.push_str(name);
            out.push(' ');
            escape(&mut out, &family.help, false);
            out.push('\n');
            let _ = writeln!(out, "# TYPE {name} {}", family.kind.name());
            out.push_str(&family.text);
        }
        Ok(out)
    }

    /// The family `name` is in, made if new; `None` after an error.
    fn family(
        &mut self,
        name: &str,
        help: &str,
        kind: Kind,
        labels: &[(&str, &str)],
    ) -> Option<(String, &mut Lines)> {
        if self.error.is_some() {
            return None;
        }
        let full = format!("{}{name}", self.prefix);
        if !name_is_valid(&full) {
            self.error = Some(MetricsError::Name(full));
            return None;
        }
        if let Some((key, _)) = labels
            .iter()
            .find(|(key, _)| !label_key_is_valid(key) || *key == "le")
        {
            self.error = Some(MetricsError::Label(key.to_string()));
            return None;
        }
        let mut set = String::new();
        labelled(&mut set, labels);
        let lines = self.families.entry(full.clone()).or_insert_with(|| Lines {
            help: help.to_string(),
            kind,
            text: String::new(),
            series: BTreeSet::new(),
        });
        if lines.kind != kind || lines.help != help {
            self.error = Some(MetricsError::Conflict(full));
            return None;
        }
        if !lines.series.insert(set.clone()) {
            self.error = Some(MetricsError::Duplicate(format!("{full}{{{set}}}")));
            return None;
        }
        Some((full, lines))
    }
}

impl Report for Text {
    fn counter(&mut self, name: &str, help: &str, labels: &[(&str, &str)], value: u64) {
        if let Some((full, lines)) = self.family(name, help, Kind::Counter, labels) {
            sample(&mut lines.text, &full, labels, None, value);
        }
    }

    fn gauge(&mut self, name: &str, help: &str, labels: &[(&str, &str)], value: i64) {
        if let Some((full, lines)) = self.family(name, help, Kind::Gauge, labels) {
            sample(&mut lines.text, &full, labels, None, value);
        }
    }

    fn histogram(&mut self, name: &str, help: &str, labels: &[(&str, &str)], h: &Histogram) {
        let mut buckets = std::mem::take(&mut self.buckets);
        h.cumulative(&mut buckets);
        if let Some((full, lines)) = self.family(name, help, Kind::Histogram, labels) {
            let bucket = format!("{full}_bucket");
            let mut le = String::new();
            for (i, count) in buckets.iter().enumerate() {
                le.clear();
                match h.bounds().get(i) {
                    Some(bound) => {
                        let _ = write!(le, "{bound}");
                    }
                    None => le.push_str("+Inf"),
                }
                sample(&mut lines.text, &bucket, labels, Some(&le), *count);
            }
            sample(
                &mut lines.text,
                &format!("{full}_sum"),
                labels,
                None,
                h.sum(),
            );
            let count = buckets.last().copied().unwrap_or(0);
            sample(
                &mut lines.text,
                &format!("{full}_count"),
                labels,
                None,
                count,
            );
        }
        self.buckets = buckets;
    }
}

/// **A series written again under another name**: the same value and the
/// same labels, the name a report uses beside the build's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Alias {
    /// The name a report uses, without the scrape's prefix.
    pub from: &'static str,
    /// The other name, without the prefix. The repository's name is
    /// written too. A name that is `from`, or another series', makes the
    /// scrape fail rather than write one series twice.
    pub to: &'static str,
}

/// A family's name and, for a histogram, the names it writes samples under.
fn names_of(name: &str, kind: Kind) -> impl Iterator<Item = String> + '_ {
    let suffixes: &[&str] = if kind == Kind::Histogram {
        &["", "_bucket", "_sum", "_count"]
    } else {
        &[""]
    };
    suffixes.iter().map(move |suffix| format!("{name}{suffix}"))
}

/// One line: `name{labels} value`, with no braces for no label.
fn sample(
    out: &mut String,
    name: &str,
    labels: &[(&str, &str)],
    le: Option<&str>,
    value: impl std::fmt::Display,
) {
    out.push_str(name);
    if !labels.is_empty() || le.is_some() {
        out.push('{');
        labelled(out, labels);
        if let Some(le) = le {
            if !labels.is_empty() {
                out.push(',');
            }
            out.push_str("le=\"");
            out.push_str(le);
            out.push('"');
        }
        out.push('}');
    }
    let _ = writeln!(out, " {value}");
}

/// `key="value",...`, each value escaped.
fn labelled(out: &mut String, labels: &[(&str, &str)]) {
    for (i, (key, value)) in labels.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(key);
        out.push_str("=\"");
        escape(out, value, true);
        out.push('"');
    }
}

/// A backslash and a line feed escaped, and a quote too in a label value.
fn escape(out: &mut String, text: &str, quote: bool) {
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '"' if quote => out.push_str("\\\""),
            c => out.push(c),
        }
    }
}

/// `[a-zA-Z_:][a-zA-Z0-9_:]*`.
fn name_is_valid(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_' || b == b':')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b':')
}

/// `[a-zA-Z_][a-zA-Z0-9_]*`, not starting with `__`, which is reserved.
pub(crate) fn label_key_is_valid(key: &str) -> bool {
    let mut bytes = key.bytes();
    !key.starts_with("__")
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}
