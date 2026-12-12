//! The text a scrape reads, byte for byte, and what makes none.

use dad_metrics::{Alias, Counter, Family, Gauge, Histogram, Metric, MetricsError, Report, Text};

/// Why a quote was declined, as a closed label set.
#[derive(Clone, Copy)]
enum Decline {
    Stale,
    Impact,
}

impl Decline {
    const ALL: [Decline; 2] = [Decline::Stale, Decline::Impact];

    fn word(self) -> &'static str {
        match self {
            Decline::Stale => "stale",
            Decline::Impact => "impact",
        }
    }
}

const GOLDEN: &str = r#"# HELP dad_router_declines_total Quotes declined, by reason.
# TYPE dad_router_declines_total counter
dad_router_declines_total{reason="stale"} 3
dad_router_declines_total{reason="impact"} 0
# HELP dad_router_memory_resident_bytes What the kernel says the process holds.
# TYPE dad_router_memory_resident_bytes gauge
dad_router_memory_resident_bytes -1
# HELP dad_router_part_bytes Bytes a part holds.
# TYPE dad_router_part_bytes gauge
dad_router_part_bytes{part="store.rows"} 4096
dad_router_part_bytes{part="odd \"part\"\\one\nline"} 7
# HELP dad_router_quote_us The time of a quote, in microseconds.
# TYPE dad_router_quote_us histogram
dad_router_quote_us_bucket{le="10"} 2
dad_router_quote_us_bucket{le="100"} 2
dad_router_quote_us_bucket{le="1000"} 3
dad_router_quote_us_bucket{le="+Inf"} 4
dad_router_quote_us_sum 5115
dad_router_quote_us_count 4
# HELP dad_router_quotes_total Quotes served.
# TYPE dad_router_quotes_total counter
dad_router_quotes_total 42
# HELP dad_router_write_to_quote_us From a write to the quote that sees it\nin microseconds, by venue.
# TYPE dad_router_write_to_quote_us histogram
dad_router_write_to_quote_us_bucket{venue="one",le="50"} 1
dad_router_write_to_quote_us_bucket{venue="one",le="+Inf"} 1
dad_router_write_to_quote_us_sum{venue="one"} 50
dad_router_write_to_quote_us_count{venue="one"} 1
dad_router_write_to_quote_us_bucket{venue="two",le="50"} 0
dad_router_write_to_quote_us_bucket{venue="two",le="+Inf"} 1
dad_router_write_to_quote_us_sum{venue="two"} 51
dad_router_write_to_quote_us_count{venue="two"} 1
"#;

#[test]
fn the_text_a_scrape_reads_is_the_same_bytes_for_the_same_figures() {
    let quotes = Counter::new();
    quotes.add(41);
    quotes.inc();
    let words: Vec<_> = Decline::ALL.iter().map(|d| d.word()).collect();
    let declines = Family::new("reason", &words, Counter::new).expect("a family");
    declines.at(Decline::Stale as usize).expect("stale").add(3);
    assert_eq!(declines.get("impact").map(Counter::get), Some(0));
    assert!(
        declines.get("unknown").is_none(),
        "a closed set has no other value"
    );
    let resident = Gauge::new();
    resident.set(5);
    resident.add(-6);
    let parts = Family::new(
        "part",
        &["store.rows", "odd \"part\"\\one\nline"],
        Gauge::new,
    )
    .expect("a family");
    parts.at(0).expect("rows").set(4096);
    parts.at(1).expect("odd").set(7);
    let quote = Histogram::new(&[10, 100, 1000]).expect("bounds");
    for us in [3, 10, 102, 5000] {
        quote.observe(us);
    }
    let lag = Family::new("venue", &["one", "two"], || {
        Histogram::new(&[50]).expect("bounds")
    })
    .expect("a family");
    lag.at(0).expect("one").observe(50);
    lag.at(1).expect("two").observe(51);

    // Reported in any order: the text orders the families by name.
    let mut text = Text::new("dad_router_");
    lag.report(
        &mut text,
        "write_to_quote_us",
        "From a write to the quote that sees it\nin microseconds, by venue.",
    );
    quotes.report(&mut text, "quotes_total", "Quotes served.");
    parts.report(&mut text, "part_bytes", "Bytes a part holds.");
    quote.report(
        &mut text,
        "quote_us",
        "The time of a quote, in microseconds.",
    );
    resident.report(
        &mut text,
        "memory_resident_bytes",
        "What the kernel says the process holds.",
    );
    declines.report(&mut text, "declines_total", "Quotes declined, by reason.");
    let text = text.finish().expect("the text");
    if text != GOLDEN {
        for (i, (got, want)) in text.lines().zip(GOLDEN.lines()).enumerate() {
            assert_eq!(got, want, "line {}", i + 1);
        }
    }
    assert_eq!(text, GOLDEN);
    // The lines a consumer reads by line, exactly.
    assert!(text.contains("\ndad_router_quotes_total 42\n"));
    assert!(text.contains("\ndad_router_declines_total{reason=\"stale\"} 3\n"));
}

#[test]
fn what_the_format_cannot_carry_is_an_error_and_no_text() {
    let one = Counter::new();
    let failed = |report: &dyn Fn(&mut Text)| {
        let mut text = Text::new("dad_router_");
        report(&mut text);
        text.finish().err()
    };
    assert_eq!(
        failed(&|t| one.report(t, "has space", "h")),
        Some(MetricsError::Name("dad_router_has space".into()))
    );
    assert_eq!(
        failed(&|t| one.series(t, "x", "h", &[("le", "1")])),
        Some(MetricsError::Label("le".into()))
    );
    assert_eq!(
        failed(&|t| one.series(t, "x", "h", &[("__x", "1")])),
        Some(MetricsError::Label("__x".into()))
    );
    assert_eq!(
        failed(&|t| one.series(t, "x", "h", &[("9x", "1")])),
        Some(MetricsError::Label("9x".into()))
    );
    assert_eq!(
        failed(&|t| {
            one.report(t, "x", "h");
            Gauge::new().report(t, "x", "h");
        }),
        Some(MetricsError::Conflict("dad_router_x".into()))
    );
    assert_eq!(
        failed(&|t| {
            one.report(t, "x", "h");
            one.report(t, "x", "other");
        }),
        Some(MetricsError::Conflict("dad_router_x".into()))
    );
    assert_eq!(
        failed(&|t| {
            one.series(t, "x", "h", &[("k", "v")]);
            one.series(t, "x", "h", &[("k", "v")]);
        }),
        Some(MetricsError::Duplicate("dad_router_x{k=\"v\"}".into()))
    );
    assert_eq!(
        Family::new("k", &["a", "a"], Counter::new).err(),
        Some(MetricsError::Twice("a"))
    );
    assert_eq!(
        Family::new("1k", &["a"], Counter::new).err(),
        Some(MetricsError::Key("1k"))
    );
    assert_eq!(Histogram::new(&[]).err(), Some(MetricsError::Bounds));
    assert_eq!(Histogram::new(&[2, 2]).err(), Some(MetricsError::Bounds));
    assert_eq!(Histogram::new(&[3, 2]).err(), Some(MetricsError::Bounds));
    let mut text = Text::new("");
    one.report(&mut text, "plain_total", "h");
    assert_eq!(
        text.finish().as_deref(),
        Ok("# HELP plain_total h\n# TYPE plain_total counter\nplain_total 0\n")
    );
}

/// A report other than the text: anything can read the series.
#[test]
fn any_report_reads_the_same_series() {
    #[derive(Default)]
    struct Lines(Vec<String>);
    impl Report for Lines {
        fn counter(&mut self, name: &str, _: &str, labels: &[(&str, &str)], value: u64) {
            self.0.push(format!("{name} {labels:?} {value}"));
        }
        fn gauge(&mut self, name: &str, _: &str, labels: &[(&str, &str)], value: i64) {
            self.0.push(format!("{name} {labels:?} {value}"));
        }
        fn histogram(&mut self, name: &str, _: &str, labels: &[(&str, &str)], h: &Histogram) {
            let mut counts = Vec::new();
            h.cumulative(&mut counts);
            self.0
                .push(format!("{name} {labels:?} {counts:?} {}", h.sum()));
        }
    }
    let family = Family::new("cause", &["started", "overflow"], Counter::new).expect("a family");
    family.at(1).expect("overflow").inc();
    let h = Histogram::new(&[1]).expect("bounds");
    h.observe(1);
    h.observe(2);
    let mut lines = Lines::default();
    family.report(&mut lines, "gaps_total", "h");
    h.report(&mut lines, "ms", "h");
    assert_eq!(
        lines.0,
        [
            "gaps_total [(\"cause\", \"started\")] 0",
            "gaps_total [(\"cause\", \"overflow\")] 1",
            "ms [] [1, 2] 3"
        ]
    );
    assert_eq!(family.key(), "cause");
}

/// **A build's alias is the series again, under the other name**, the
/// same value and the same labels, and the repository's name stays.
#[test]
fn an_alias_is_written_beside_its_series() {
    let quotes = Counter::new();
    quotes.add(7);
    let us = Histogram::new(&[10]).expect("bounds");
    us.observe(4);
    let mut text = Text::new("dad_router_");
    let aliases = [
        Alias {
            from: "quotes_total",
            to: "quotes_total_also",
        },
        Alias {
            from: "quote_us",
            to: "quote_us_also",
        },
    ];
    text.counter(
        "quotes_total",
        "Quotes served.",
        &[("kind", "swap")],
        quotes.get(),
    );
    us.report(&mut text, "quote_us", "The time of a quote.");
    let got = text.finish_with_aliases(&aliases).expect("the text");
    for line in [
        "dad_router_quotes_total{kind=\"swap\"} 7\n",
        "dad_router_quotes_total_also{kind=\"swap\"} 7\n",
        "dad_router_quote_us_also_bucket{le=\"10\"} 1\n",
        "dad_router_quote_us_count 1\n",
        "dad_router_quote_us_also_count 1\n",
        "dad_router_quote_us_also_sum 4\n",
    ] {
        assert!(got.contains(line), "{line} not in {got}");
    }
}

/// An alias must not shadow a family or a histogram sample name.
#[test]
fn an_alias_cannot_take_a_name_that_is_already_written() {
    for to in ["quotes_total", "quote_us_count"] {
        let mut text = Text::new("dad_router_");
        text.counter("quotes_total", "Quotes served.", &[], 1);
        text.histogram(
            "quote_us",
            "The time of a quote.",
            &[],
            &Histogram::new(&[10]).unwrap(),
        );
        assert_eq!(
            text.finish_with_aliases(&[Alias {
                from: "quotes_total",
                to
            }]),
            Err(MetricsError::Conflict(format!("dad_router_{to}")))
        );
    }
}
