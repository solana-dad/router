//! Counters, gauges and histograms, and the Prometheus text a scrape reads.
//! No dependencies, no I/O.
//!
//! [`Counter`], [`Gauge`] and [`Histogram`] are atomics any thread updates
//! without locking or allocating. A [`Family`] is one metric per label value.
//! Whoever holds metrics writes them into a [`Report`], one series at a time;
//! [`Text`] is the report as the text exposition format, every name under one
//! prefix.
//!
//! # Guarantees
//!
//! - Label values are fixed when a family is made (from an enum or the
//!   registry), never taken from a request, so the set of series is known at
//!   start.
//! - The same figures always give the same bytes: families sorted by name,
//!   series in the order they were reported, each family's help and type once.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

mod metric;
mod text;

pub use metric::{Counter, Family, Gauge, Histogram, Metric, MetricsError};
pub use text::{Alias, Kind, Report, Text};

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
