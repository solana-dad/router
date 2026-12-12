//! Counters, gauges, histograms, and families of them.

use std::fmt;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};

use crate::text::{label_key_is_valid, Report};

/// Something a [`Report`] can be told: a counter, a gauge, a histogram.
pub trait Metric {
    /// Tells `out` this one series, `name` with `labels`.
    fn series(&self, out: &mut dyn Report, name: &str, help: &str, labels: &[(&str, &str)]);

    /// Tells `out` this metric, with no label.
    fn report(&self, out: &mut dyn Report, name: &str, help: &str) {
        self.series(out, name, help, &[]);
    }
}

/// A count that only goes up.
#[derive(Debug, Default)]
pub struct Counter(AtomicU64);

impl Counter {
    pub const fn new() -> Counter {
        Counter(AtomicU64::new(0))
    }

    pub fn inc(&self) {
        self.add(1);
    }

    pub fn add(&self, n: u64) {
        self.0.fetch_add(n, Ordering::Relaxed);
    }

    pub fn get(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

impl Metric for Counter {
    fn series(&self, out: &mut dyn Report, name: &str, help: &str, labels: &[(&str, &str)]) {
        out.counter(name, help, labels, self.get());
    }
}

/// A figure that goes up and down.
#[derive(Debug, Default)]
pub struct Gauge(AtomicI64);

impl Gauge {
    pub const fn new() -> Gauge {
        Gauge(AtomicI64::new(0))
    }

    pub fn set(&self, v: i64) {
        self.0.store(v, Ordering::Relaxed);
    }

    pub fn add(&self, n: i64) {
        self.0.fetch_add(n, Ordering::Relaxed);
    }

    pub fn get(&self) -> i64 {
        self.0.load(Ordering::Relaxed)
    }
}

impl Metric for Gauge {
    fn series(&self, out: &mut dyn Report, name: &str, help: &str, labels: &[(&str, &str)]) {
        out.gauge(name, help, labels, self.get());
    }
}

/// How many values fell at or under each of a list of bounds, and their sum.
#[derive(Debug)]
pub struct Histogram {
    bounds: Box<[u64]>,
    /// One more than the bounds: the last counts what is past them all.
    counts: Box<[AtomicU64]>,
    sum: AtomicU64,
}

impl Histogram {
    /// A histogram on `bounds`, which go strictly up.
    pub fn new(bounds: &[u64]) -> Result<Histogram, MetricsError> {
        if bounds.is_empty() || bounds.windows(2).any(|w| w[0] >= w[1]) {
            return Err(MetricsError::Bounds);
        }
        Ok(Histogram {
            bounds: bounds.into(),
            counts: (0..=bounds.len()).map(|_| AtomicU64::new(0)).collect(),
            sum: AtomicU64::new(0),
        })
    }

    /// Counts `v` under the first bound it is at or under.
    pub fn observe(&self, v: u64) {
        let at = self.bounds.partition_point(|&b| b < v);
        self.counts[at].fetch_add(1, Ordering::Relaxed);
        self.sum.fetch_add(v, Ordering::Relaxed);
    }

    pub fn bounds(&self) -> &[u64] {
        &self.bounds
    }

    /// The values counted at or under each bound, then the count of all,
    /// each read once: `out` holds one more than the bounds.
    pub fn cumulative(&self, out: &mut Vec<u64>) {
        out.clear();
        let mut total = 0u64;
        for count in self.counts.iter() {
            total += count.load(Ordering::Relaxed);
            out.push(total);
        }
    }

    pub fn sum(&self) -> u64 {
        self.sum.load(Ordering::Relaxed)
    }
}

impl Metric for Histogram {
    fn series(&self, out: &mut dyn Report, name: &str, help: &str, labels: &[(&str, &str)]) {
        out.histogram(name, help, labels, self);
    }
}

/// One metric for each value of a label, the values fixed when it is made.
#[derive(Debug)]
pub struct Family<M> {
    key: &'static str,
    values: Box<[&'static str]>,
    members: Box<[M]>,
}

impl<M> Family<M> {
    /// A family on label `key`, one member for each of `values`, made by
    /// `make`. The key is a label's name; the values are each given once.
    pub fn new(
        key: &'static str,
        values: &[&'static str],
        make: impl FnMut() -> M,
    ) -> Result<Family<M>, MetricsError> {
        if !label_key_is_valid(key) {
            return Err(MetricsError::Key(key));
        }
        if let Some(twice) = values
            .iter()
            .enumerate()
            .find(|(i, v)| values[..*i].contains(v))
        {
            return Err(MetricsError::Twice(twice.1));
        }
        let mut make = make;
        Ok(Family {
            key,
            values: values.into(),
            members: values.iter().map(|_| make()).collect(),
        })
    }

    /// The member at `i`, in the order of the values.
    pub fn at(&self, i: usize) -> Option<&M> {
        self.members.get(i)
    }

    /// The member of label value `value`.
    pub fn get(&self, value: &str) -> Option<&M> {
        self.values
            .iter()
            .position(|v| *v == value)
            .and_then(|i| self.members.get(i))
    }

    pub fn key(&self) -> &'static str {
        self.key
    }

    /// Each value and its member, in order.
    pub fn iter(&self) -> impl Iterator<Item = (&'static str, &M)> {
        self.values.iter().copied().zip(self.members.iter())
    }
}

impl<M: Metric> Family<M> {
    /// Tells `out` every member, one series a value.
    pub fn report(&self, out: &mut dyn Report, name: &str, help: &str) {
        for (value, member) in self.iter() {
            member.series(out, name, help, &[(self.key, value)]);
        }
    }
}

/// What makes no metric, or no text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MetricsError {
    /// A histogram's bounds are empty or do not go strictly up.
    Bounds,
    /// Not a label's name.
    Key(&'static str),
    /// A label value given twice in one family.
    Twice(&'static str),
    /// Not a metric's name.
    Name(String),
    /// Not a label's name, in a series.
    Label(String),
    /// A family reported as two kinds, or with two helps.
    Conflict(String),
    /// One series reported twice.
    Duplicate(String),
}

impl fmt::Display for MetricsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MetricsError::Bounds => write!(f, "a histogram's bounds go strictly up"),
            MetricsError::Key(key) => write!(f, "{key:?} is not a label's name"),
            MetricsError::Twice(value) => write!(f, "the label value {value:?} is given twice"),
            MetricsError::Name(name) => write!(f, "{name:?} is not a metric's name"),
            MetricsError::Label(key) => write!(f, "{key:?} is not a label's name"),
            MetricsError::Conflict(name) => {
                write!(f, "{name} is reported as two kinds or with two helps")
            }
            MetricsError::Duplicate(series) => write!(f, "{series} is reported twice"),
        }
    }
}

impl std::error::Error for MetricsError {}
