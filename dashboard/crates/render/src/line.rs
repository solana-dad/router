//! `line`: numbers over time, a line each.

use std::collections::BTreeMap;

use dash_visual::{Frame, Host, Kind, Opt, OptKind};

use crate::chart::{Across, Chart, Drawing, Mark, Series};

pub(crate) const KIND: Kind = Kind {
    name: "line",
    label: "Lines over time",
    about: "One or more numbers over time. Drag across it to look closer; press a name to hide it.",
    options: &[
        Opt {
            name: "x",
            label: "Time",
            about: "The column of the time: the first time of the result unless said.",
            kind: OptKind::Column,
        },
        Opt {
            name: "y",
            label: "Numbers",
            about: "The columns drawn: every number of the result unless said.",
            kind: OptKind::Columns,
        },
        Opt {
            name: "series",
            label: "Split by",
            about: "A column whose words each get a line of their own.",
            kind: OptKind::Column,
        },
        Opt {
            name: "scale",
            label: "Scale",
            about: "log gives each ten times the same room: for lines far apart.",
            kind: OptKind::Choice(&["linear", "log"]),
        },
        Opt {
            name: "missing",
            label: "Where a step has no row",
            about:
                "join: the line crosses it; break: it stops there; zero: it is 0, as for a count; \
                 hold: it is what it was, as for a value said when it changes.",
            kind: OptKind::Choice(&["join", "break", "zero", "hold"]),
        },
        Opt {
            name: "fill",
            label: "Fill under the line",
            about: "",
            kind: OptKind::Switch,
        },
    ],
    make: |host| Box::new(Chart::new(host, read)),
};

/// What a step that has no row is.
#[derive(Clone, Copy)]
enum Missing {
    Is(f32),
    /// What the last one was: nothing before the first.
    Hold,
}

/// `points`, with what is `missing` at each step from one end to the other
/// that has none: at most as many as a chart has room for.
fn steps(points: &[[f32; 2]], ends: (f64, f64), step: f64, missing: Missing) -> Vec<[f32; 2]> {
    let count = ((ends.1 - ends.0) / step).round();
    if !(0.0..100_000.0).contains(&count) {
        return points.to_vec();
    }
    let mut out = Vec::with_capacity(points.len());
    let mut rest = points.iter().peekable();
    for i in 0..=count as usize {
        let at = ends.0 + i as f64 * step;
        let mut any = false;
        while let Some(p) = rest.next_if(|p| f64::from(p[0]) < at + step / 2.0) {
            out.push(*p);
            any = true;
        }
        let value = match missing {
            Missing::Is(value) => Some(value),
            Missing::Hold => out.last().map(|p| p[1]),
        };
        if let Some(value) = value.filter(|_| !any) {
            out.push([at as f32, value]);
        }
    }
    out
}

/// The lines of `frame`, by the options.
fn read(host: &Host, frame: &Frame) -> Option<Drawing> {
    let named = |name| host.word(name).and_then(|c| frame.find(c));
    let x = named("x").or_else(|| (0..frame.columns()).find(|c| frame.is_time(*c)))?;
    let split = named("series");
    let asked = host.options.get("y").and_then(|y| y.as_array());
    let numbers: Vec<usize> = match asked {
        Some(names) => (names.iter().filter_map(|n| n.as_str()))
            .filter_map(|n| frame.find(n))
            .collect(),
        None => (0..frame.columns())
            .filter(|c| *c != x && Some(*c) != split && frame.is_number(*c))
            .collect(),
    };
    let times = frame.numbers(x);
    let ends = (times.iter().filter(|t| !t.is_nan()))
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), t| {
            (a.min(*t), b.max(*t))
        });
    let range = frame.range().unwrap_or(ends);

    // By the word that splits them, then by column: a line keeps its colour
    // whichever of them the result names first, or not at all.
    let mut lines = BTreeMap::<(String, usize), Vec<[f32; 2]>>::new();
    if split.is_none() {
        lines.extend((0..numbers.len()).map(|n| ((String::new(), n), Vec::new())));
    }
    let words = split.map(|s| frame.words(s));
    for (n, y) in numbers.iter().enumerate() {
        let points = times.iter().zip(frame.numbers(*y)).enumerate();
        let points = points.filter(|(_, (at, v))| !at.is_nan() && !v.is_nan());
        let point = |at: f64, v: f64| [(at - range.0) as f32, v as f32];
        match &words {
            None => {
                let line = lines.entry((String::new(), n)).or_default();
                line.extend(points.map(|(_, (at, v))| point(*at, v)));
            }
            Some(words) => {
                for (row, (at, v)) in points {
                    let line = lines.entry((words[row].clone(), n)).or_default();
                    line.push(point(*at, v));
                }
            }
        }
    }
    let missing = match host.word("missing") {
        Some("zero") => Some(Missing::Is(0.0)),
        Some("break") => Some(Missing::Is(f32::NAN)),
        Some("hold") => Some(Missing::Hold),
        _ => None,
    };
    let ends = (ends.0 - range.0, ends.1 - range.0);
    let series = lines.into_iter().map(|((word, n), mut points)| {
        if !points.is_sorted_by(|a, b| a[0] <= b[0]) {
            points.sort_by(|a, b| a[0].total_cmp(&b[0]));
        }
        if let (Some(missing), Some(step)) = (missing, frame.step()) {
            points = steps(&points, ends, step, missing);
        }
        let column = frame.name(numbers[n]);
        Series {
            name: match split {
                Some(_) if numbers.len() > 1 => format!("{word} {column}"),
                Some(_) => word,
                None => column.to_string(),
            },
            unit: frame.unit(numbers[n]).to_string(),
            points,
            mark: if host.options.get("fill") == Some(&true.into()) {
                Mark::Area
            } else {
                Mark::Line
            },
        }
    });
    Some(Drawing {
        series: series.collect(),
        across: Across {
            from: range.0,
            ends: (0.0, range.1 - range.0),
            unit: None,
            log: false,
        },
        grid: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_with_no_row_takes_the_value_said() {
        let points = [[0.0, 5.0], [10.0, 6.0], [30.0, 7.0]];
        let zero = steps(&points, (0.0, 40.0), 10.0, Missing::Is(0.0));
        let told = [
            [0.0, 5.0],
            [10.0, 6.0],
            [20.0, 0.0],
            [30.0, 7.0],
            [40.0, 0.0],
        ];
        assert_eq!(zero, told);
        let hold = steps(&points[1..], (0.0, 40.0), 10.0, Missing::Hold);
        assert_eq!(hold, [[10.0, 6.0], [20.0, 6.0], [30.0, 7.0], [40.0, 7.0]]);
    }
}
