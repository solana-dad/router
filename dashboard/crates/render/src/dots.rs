//! `scatter`: one number against another, a dot for each row.

use std::collections::BTreeMap;

use dash_visual::{Frame, Host, Kind, Opt, OptKind};
use wasm_bindgen::{Clamped, JsCast};
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement, ImageData};

use crate::chart::{Across, Chart, Drawing, Mark, Room, Series};

const fn scale(name: &'static str, label: &'static str) -> Opt {
    Opt {
        name,
        label,
        about: "log gives each ten times the same room.",
        kind: OptKind::Choice(&["linear", "log"]),
    }
}

/// The two scales of a visual with a number on both sides.
pub(crate) const UP: Opt = scale("scale", "Scale up");
pub(crate) const ACROSS: Opt = scale("across", "Scale across");

pub(crate) const KIND: Kind = Kind {
    name: "scatter",
    label: "Scatter",
    about: "One number against another, a dot for each row: what goes with what, and what \
            stands apart.",
    options: &[
        Opt {
            name: "x",
            label: "Across",
            about: "A number or a time: the first column of either unless said.",
            kind: OptKind::Column,
        },
        Opt {
            name: "y",
            label: "Up",
            about: "A number: the next one unless said.",
            kind: OptKind::Column,
        },
        Opt {
            name: "series",
            label: "Split by",
            about: "A column whose words each get a colour of their own.",
            kind: OptKind::Column,
        },
        UP,
        ACROSS,
    ],
    make: |host| Box::new(Chart::new(host, read)),
};

/// The least and the most of the numbers that are some.
pub(crate) fn ends(values: impl Iterator<Item = f64>) -> Option<(f64, f64)> {
    let ends = values
        .filter(|v| v.is_finite())
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| {
            (a.min(v), b.max(v))
        });
    (ends.0 <= ends.1).then_some(ends)
}

/// What is across for a number, `log` or not: from its least to its most,
/// `clear` of either side by a part of them.
pub(crate) fn numbers_across(values: &[f64], unit: &str, log: bool, clear: f64) -> Option<Across> {
    let unit = Some(unit.to_string());
    if log {
        let (least, most) = ends(values.iter().copied().filter(|v| *v > 0.0))?;
        let by = (most / least).powf(clear).max(1.0 + clear);
        return Some(Across {
            from: 0.0,
            ends: (least / by, most * by),
            unit,
            log,
        });
    }
    let (least, most) = ends(values.iter().copied())?;
    let mut by = (most - least) * clear;
    if by == 0.0 {
        by = least.abs().max(1.0) * clear;
    }
    // Counted from the least: a 32-bit number holds them to the dot.
    Some(Across {
        from: least,
        ends: (-by, most - least + by),
        unit,
        log,
    })
}

fn read(host: &Host, frame: &Frame) -> Option<Drawing> {
    let named = |name| host.word(name).and_then(|c| frame.find(c));
    let split = named("series");
    let drawn = |c: &usize| Some(*c) != split && (frame.is_number(*c) || frame.is_time(*c));
    let x = named("x").or_else(|| (0..frame.columns()).find(drawn))?;
    let y = named("y")
        .or_else(|| (0..frame.columns()).find(|c| drawn(c) && *c != x && frame.is_number(*c)))?;
    let (xs, ys) = (frame.numbers(x), frame.numbers(y));
    let across = if frame.is_time(x) {
        let range = (frame.range()).or_else(|| ends(xs.iter().copied()))?;
        Across {
            from: range.0,
            ends: (0.0, range.1 - range.0),
            unit: None,
            log: false,
        }
    } else {
        let log = host.word("across") == Some("log");
        numbers_across(&xs, frame.unit(x), log, 0.02)?
    };
    let words = split.map(|s| frame.words(s));
    let mut dots = BTreeMap::<&str, Vec<[f32; 2]>>::new();
    for (row, (at, value)) in xs.iter().zip(&ys).enumerate() {
        let under = across.log && *at <= 0.0;
        if at.is_nan() || value.is_nan() || under {
            continue;
        }
        let word = words.as_ref().map_or("", |w| w[row].as_str());
        let all = dots.entry(word).or_default();
        all.push([(at - across.from) as f32, *value as f32]);
    }
    let series = dots.into_iter().map(|(word, mut points)| {
        // By what is across, for the pointer to find the nearest.
        if !points.is_sorted_by(|a, b| a[0] <= b[0]) {
            points.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]));
        }
        Series {
            name: match split {
                Some(_) => word.to_string(),
                None => frame.name(y).to_string(),
            },
            unit: frame.unit(y).to_string(),
            points,
            mark: Mark::Dots,
        }
    });
    Some(Drawing {
        series: series.collect(),
        across,
        grid: None,
    })
}

/// How much each of `count` dots hides, and how wide it is: many, on a
/// small plot, let one another through, and so show where they crowd.
pub(crate) fn weight(count: usize, room: &Room) -> (f32, f32) {
    let wide: f64 = if count > 20_000 { 2.0 } else { 4.0 };
    let covered = count as f64 * wide * wide / (room.x.length * room.y.length).max(1.0);
    let hides = (0.8 / (1.0 + covered * 2.0)).max(0.05);
    (wide as f32, hides as f32)
}

/// Draws dots with no graphics card: how many fall on each dot of the
/// canvas, then a colour for each that has some.
pub(crate) fn flat(
    c: &CanvasRenderingContext2d,
    room: &Room,
    series: &[(&Series, [f32; 3])],
    dots: f64,
) -> Option<()> {
    let count = series.iter().map(|(s, _)| s.points.len()).sum();
    let (wide, hides) = weight(count, room);
    let (w, h) = (
        (room.x.length * dots) as usize,
        (room.y.length * dots) as usize,
    );
    if w == 0 || h == 0 {
        return None;
    }
    let stamp = stamp(f64::from(wide) * dots / 2.0);
    let mut hits = vec![0u16; w * h];
    let mut out = vec![0u8; w * h * 4];
    for (s, hue) in series {
        hits.fill(0);
        for [x, y] in &s.points {
            let x = (room.x.at(f64::from(*x)) * dots) as i64;
            let y = ((room.y.length - room.y.at(f64::from(*y))) * dots) as i64;
            for (across, down) in &stamp {
                let (x, y) = (x + across, y + down);
                if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
                    let hit = &mut hits[y as usize * w + x as usize];
                    *hit = hit.saturating_add(1);
                }
            }
        }
        lay(&mut out, &hits, *hue, hides);
    }
    let image =
        ImageData::new_with_u8_clamped_array_and_sh(Clamped(&out), w as u32, h as u32).ok()?;
    // By way of a canvas of its own: a picture put straight on this one
    // would wipe what is under it.
    let page = web_sys::window()?.document()?;
    let sheet: HtmlCanvasElement = page.create_element("canvas").ok()?.dyn_into().ok()?;
    sheet.set_width(w as u32);
    sheet.set_height(h as u32);
    let on: CanvasRenderingContext2d = sheet.get_context("2d").ok()??.dyn_into().ok()?;
    on.put_image_data(&image, 0.0, 0.0).ok()?;
    c.draw_image_with_html_canvas_element_and_dw_and_dh(
        &sheet,
        room.left,
        room.above,
        w as f64 / dots,
        h as f64 / dots,
    )
    .ok()
}

/// The dots of the canvas a dot of `half` its width covers.
fn stamp(half: f64) -> Vec<(i64, i64)> {
    let reach = half.ceil() as i64;
    let all = (-reach..=reach).flat_map(|x| (-reach..=reach).map(move |y| (x, y)));
    all.filter(|(x, y)| ((x * x + y * y) as f64) <= half * half)
        .collect()
}

/// Lays `hue` on `out` where it was hit, each hit hiding a part of what is
/// under it.
fn lay(out: &mut [u8], hits: &[u16], hue: [f32; 3], hides: f32) {
    let through: Vec<f32> = (0..256).map(|n| (1.0 - hides).powi(n)).collect();
    for (dot, hit) in out.as_chunks_mut::<4>().0.iter_mut().zip(hits) {
        if *hit == 0 {
            continue;
        }
        let over = 1.0 - through[usize::from(*hit).min(255)];
        let under = f32::from(dot[3]) / 255.0 * (1.0 - over);
        let all = over + under;
        for (i, own) in hue.iter().enumerate() {
            let mixed = own * 255.0 * over + f32::from(dot[i]) * under;
            dot[i] = (mixed / all).round() as u8;
        }
        dot[3] = (all * 255.0).round() as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_across_is_clear_of_both_sides() {
        let a = numbers_across(&[10.0, 20.0, f64::NAN], "", false, 0.1).unwrap();
        assert_eq!((a.from, a.ends), (10.0, (-1.0, 11.0)));
        let log = numbers_across(&[0.0, 1.0, 100.0], "", true, 0.5).unwrap();
        assert_eq!((log.from, log.ends), (0.0, (0.1, 1_000.0)));
        assert!(numbers_across(&[f64::NAN], "", false, 0.1).is_none());
        let one = numbers_across(&[5.0], "", false, 0.1).unwrap();
        assert!(one.ends.0 < 0.0 && one.ends.1 > 0.0);
    }

    #[test]
    fn dots_on_dots_hide_more() {
        let mut out = vec![0u8; 12];
        lay(&mut out, &[0, 1, 9], [1.0, 0.0, 0.0], 0.5);
        assert_eq!(out[..4], [0; 4]);
        assert_eq!(out[4..8], [255, 0, 0, 128]);
        assert_eq!(out[8..], [255, 0, 0, 255]);
        lay(&mut out, &[0, 1, 0], [0.0, 1.0, 0.0], 0.5);
        assert_eq!(out[7], 192);
        assert_eq!(stamp(1.0).len(), 5);
    }
}
