//! What is drawn on a canvas of the browser's own, with no graphics card.

use std::borrow::Cow;

use web_sys::CanvasRenderingContext2d;

use crate::chart::{Mark, Room, Series};

/// No more points than the pixels across show apart: of those in one
/// pixel, the first, the least, the most and the last, in their order.
fn thin<'a>(points: &'a [[f32; 2]], room: &Room) -> Cow<'a, [[f32; 2]]> {
    if points.len() as f64 <= room.x.length * 4.0 {
        return points.into();
    }
    let pixel = |p: &[f32; 2]| room.x.at(f64::from(p[0])).floor();
    let mut out = Vec::with_capacity(room.x.length as usize * 4);
    for of in points.chunk_by(|a, b| pixel(a) == pixel(b) && a[1].is_nan() == b[1].is_nan()) {
        let (mut least, mut most) = (0, 0);
        for (i, p) in of.iter().enumerate() {
            if p[1] < of[least][1] {
                least = i;
            }
            if p[1] > of[most][1] {
                most = i;
            }
        }
        let mut kept = [0, least.min(most), least.max(most), of.len() - 1].to_vec();
        kept.dedup();
        out.extend(kept.into_iter().map(|i| of[i]));
    }
    out.into()
}

/// A line through the points, broken where there is none; a point with
/// none beside it is a dot.
pub(crate) fn line(c: &CanvasRenderingContext2d, room: &Room, series: &Series, hue: &str) {
    let points = thin(&series.points, room);
    c.set_stroke_style_str(hue);
    c.set_fill_style_str(hue);
    c.set_line_width(1.5);
    c.set_line_join("round");
    let floor = room.down(0.0);
    let mut alone = Vec::new();
    c.begin_path();
    for run in points.chunk_by(|a, b| a[1].is_nan() == b[1].is_nan()) {
        if run[0][1].is_nan() {
            continue;
        }
        if let [only] = run {
            alone.push(*only);
            continue;
        }
        for (i, [x, y]) in run.iter().enumerate() {
            match i {
                0 => c.move_to(room.across(*x), room.down(*y)),
                _ => c.line_to(room.across(*x), room.down(*y)),
            }
        }
    }
    c.stroke();
    if series.mark == Mark::Area {
        c.set_global_alpha(0.14);
        for run in points.chunk_by(|a, b| a[1].is_nan() == b[1].is_nan()) {
            let (first, last) = (run[0], run[run.len() - 1]);
            if first[1].is_nan() {
                continue;
            }
            c.begin_path();
            c.move_to(room.across(first[0]), floor);
            for [x, y] in run {
                c.line_to(room.across(*x), room.down(*y));
            }
            c.line_to(room.across(last[0]), floor);
            c.fill();
        }
        c.set_global_alpha(1.0);
    }
    for [x, y] in alone {
        c.begin_path();
        let full = std::f64::consts::TAU;
        let _ = c.arc(room.across(x), room.down(y), 1.75, 0.0, full);
        c.fill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scale::Scale;

    #[test]
    fn a_pixel_keeps_the_least_and_the_most_of_its_points() {
        let scale = Scale {
            least: 0.0,
            most: 1_000.0,
            length: 10.0,
            log: false,
        };
        let room = Room {
            x: scale,
            y: scale,
            left: 0.0,
            above: 0.0,
        };
        let mut points: Vec<[f32; 2]> = (0..1_000).map(|i| [i as f32, 5.0]).collect();
        (points[333][1], points[777][1]) = (90.0, -90.0);
        let thin = thin(&points, &room);
        assert!(thin.len() <= 40, "{}", thin.len());
        assert!(thin.contains(&[333.0, 90.0]) && thin.contains(&[777.0, -90.0]));
        assert!(thin.is_sorted_by(|a, b| a[0] < b[0]));
        assert_eq!(super::thin(&points[..40], &room).len(), 40, "few stay");
    }
}
