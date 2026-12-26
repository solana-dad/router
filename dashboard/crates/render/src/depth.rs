//! `depth`: a number that holds from one number to the next, as steps: the
//! depth of a book, what a size receives.

use std::collections::BTreeMap;

use dash_visual::{Frame, Host, Kind, Opt, OptKind};

use crate::chart::{Chart, Drawing, Mark, Series};
use crate::dots::{numbers_across, ACROSS, UP};

pub(crate) const KIND: Kind = Kind {
    name: "depth",
    label: "Depth",
    about: "Steps over a number: how much is there up to a price, on each side of a book. A \
            side that falls, as bids do, holds each amount down to the price before.",
    options: &[
        Opt {
            name: "x",
            label: "Across",
            about: "A number, the price of a book: the first of the result unless said.",
            kind: OptKind::Column,
        },
        Opt {
            name: "y",
            label: "Up",
            about: "A number, the amount up to there: the next one unless said.",
            kind: OptKind::Column,
        },
        Opt {
            name: "series",
            label: "Split by",
            about: "A column whose words each get a line of their own, as the side.",
            kind: OptKind::Column,
        },
        UP,
        ACROSS,
    ],
    make: |host| Box::new(Chart::new(host, read)),
};

/// `points`, by what is across, with the corners of its steps.
fn steps(points: &[[f32; 2]]) -> Vec<[f32; 2]> {
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return Vec::new();
    };
    let falls = last[1] < first[1];
    let mut out = Vec::with_capacity(points.len() * 2);
    for pair in points.windows(2) {
        let [a, b] = [pair[0], pair[1]];
        out.push(a);
        out.push(if falls { [a[0], b[1]] } else { [b[0], a[1]] });
    }
    out.push(*last);
    out
}

fn read(host: &Host, frame: &Frame) -> Option<Drawing> {
    let named = |name| host.word(name).and_then(|c| frame.find(c));
    let split = named("series");
    let mut free = (0..frame.columns()).filter(|c| Some(*c) != split && frame.is_number(*c));
    let x = named("x").or_else(|| free.next())?;
    let y = named("y").or_else(|| free.find(|c| *c != x))?;
    let (xs, ys) = (frame.numbers(x), frame.numbers(y));
    let across = numbers_across(&xs, frame.unit(x), host.word("across") == Some("log"), 0.0)?;
    let words = split.map(|s| frame.words(s));
    let mut sides = BTreeMap::<&str, Vec<[f32; 2]>>::new();
    for (row, (at, value)) in xs.iter().zip(&ys).enumerate() {
        if at.is_nan() || value.is_nan() || (across.log && *at <= 0.0) {
            continue;
        }
        let word = words.as_ref().map_or("", |w| w[row].as_str());
        let side = sides.entry(word).or_default();
        side.push([(at - across.from) as f32, *value as f32]);
    }
    let series = sides.into_iter().map(|(word, mut points)| {
        points.sort_by(|a, b| a[0].total_cmp(&b[0]));
        Series {
            name: match split {
                Some(_) => word.to_string(),
                None => frame.name(y).to_string(),
            },
            unit: frame.unit(y).to_string(),
            points: steps(&points),
            mark: Mark::Area,
        }
    });
    Some(Drawing {
        series: series.collect(),
        across,
        grid: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ask_holds_on_and_a_bid_holds_back() {
        let asks = steps(&[[1.0, 5.0], [2.0, 9.0]]);
        assert_eq!(asks, [[1.0, 5.0], [2.0, 5.0], [2.0, 9.0]]);
        let bids = steps(&[[1.0, 9.0], [2.0, 5.0]]);
        assert_eq!(bids, [[1.0, 9.0], [1.0, 5.0], [2.0, 5.0]]);
        assert!(steps(&[]).is_empty());
    }
}
