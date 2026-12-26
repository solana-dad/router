//! `heatmap`: how much of a number there is, over time and over another
//! number, as colours.

use dash_visual::{colour, text, Frame, Host, Kind, Opt, OptKind};
use wasm_bindgen::{Clamped, JsCast};
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement, ImageData};

use crate::chart::{Across, Chart, Drawing, Room};

pub(crate) const KIND: Kind = Kind {
    name: "heatmap",
    label: "Heatmap",
    about: "Time across, a number up, and in each cell a colour for how much there is: \
            how a time or a size is spread, and not its mean alone.",
    options: &[
        Opt {
            name: "x",
            label: "Time",
            about: "The column of the time: the first time of the result unless said.",
            kind: OptKind::Column,
        },
        Opt {
            name: "y",
            label: "Up",
            about: "Where each cell begins, up: the first number unless said. Steps that each \
                    multiply the last (1, 2, 4) are read as such.",
            kind: OptKind::Column,
        },
        Opt {
            name: "value",
            label: "Colour",
            about: "How much there is: the second number unless said. Rows of one cell add up.",
            kind: OptKind::Column,
        },
    ],
    make: |host| Box::new(Chart::new(host, read)),
};

/// No more cells than these on a side: past them they are wider.
const MOST: f64 = 4_096.0;

/// One side of a grid: cells of one step, or of one ratio.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Side {
    pub first: f64,
    pub step: f64,
    pub count: usize,
    pub log: bool,
}

impl Side {
    /// The side whose cells begin at `values`, `step` apart if it is said.
    fn of(values: &[f64], step: Option<f64>) -> Option<Side> {
        let mut all: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
        all.sort_by(f64::total_cmp);
        all.dedup();
        let (first, last) = (*all.first()?, *all.last()?);
        let least = |apart: fn(f64, f64) -> f64| {
            let apart = all.windows(2).map(|w| apart(w[1], w[0]));
            apart.fold(f64::INFINITY, f64::min)
        };
        let steps = |part: &dyn Fn(f64) -> f64| {
            let off = all.iter().map(|v| (part(*v) - part(*v).round()).abs());
            off.fold(0.0, f64::max) < 0.02
        };
        let step = step.unwrap_or_else(|| least(|b, a| b - a));
        let ratio = least(|b, a| b / a);
        // Two cells, or 1, 2 and 4, are a step apart as well as a ratio:
        // read as a ratio where steps would leave most cells empty.
        let ratios = (last / first).ln() / ratio.ln();
        let log = first > 0.0
            && all.len() > 2
            && steps(&|v| (v / first).ln() / ratio.ln())
            && (!steps(&|v| (v - first) / step) || (last - first) / step > 2.0 * ratios);
        let (step, spans) = if log {
            (ratio, ratios)
        } else if step.is_finite() {
            (step, (last - first) / step)
        } else {
            (if first == 0.0 { 1.0 } else { first.abs() }, 0.0)
        };
        let wider = (spans / (MOST - 1.0)).ceil().max(1.0);
        Some(Side {
            first,
            step: if log { step.powf(wider) } else { step * wider },
            count: (spans / wider).round() as usize + 1,
            log,
        })
    }

    /// Where cell `i` begins; `count` is where the last ends.
    pub fn bound(&self, i: usize) -> f64 {
        if self.log {
            self.first * self.step.powf(i as f64)
        } else {
            self.first + self.step * i as f64
        }
    }

    /// The cell that holds `v`.
    pub fn place(&self, v: f64) -> Option<usize> {
        let at = if self.log {
            (v / self.first).ln() / self.step.ln()
        } else {
            (v - self.first) / self.step
        };
        // A bound is in the cell it begins, whatever its last digit says.
        let at = (at + 1e-6).floor();
        (at >= 0.0 && at < self.count as f64).then_some(at as usize)
    }
}

/// Cells and how much there is in each.
pub(crate) struct Grid {
    pub across: Side,
    pub up: Side,
    /// By column, each from its lowest cell; 0 is nothing.
    pub values: Vec<f32>,
    /// The strongest.
    pub top: f32,
    /// The units of what is up, and of the values.
    pub up_unit: String,
    pub unit: String,
}

impl Grid {
    fn new(points: &[[f64; 3]], step: Option<f64>, units: (String, String)) -> Option<Grid> {
        let side = |of: usize, step| {
            let values: Vec<f64> = points.iter().map(|p| p[of]).collect();
            Side::of(&values, step)
        };
        let (across, up) = (side(0, step)?, side(1, None)?);
        let mut values = vec![0f32; across.count * up.count];
        for [x, y, value] in points {
            if let (Some(x), Some(y), false) = (across.place(*x), up.place(*y), value.is_nan()) {
                values[x * up.count + y] += *value as f32;
            }
        }
        Some(Grid {
            across,
            up,
            top: values.iter().copied().fold(0.0, f32::max),
            values,
            up_unit: units.0,
            unit: units.1,
        })
    }

    /// What the cell at a place of the axes says, for the pointer.
    pub fn say(&self, from: f64, x: f64, y: f64) -> Option<String> {
        let (x, y) = (self.across.place(x)?, self.up.place(y)?);
        let value = f64::from(self.values[x * self.up.count + y]);
        Some(format!(
            "{}  {} to {}: {}",
            text::time(from + self.across.bound(x), false),
            text::round(self.up.bound(y), &self.up_unit),
            text::round(self.up.bound(y + 1), &self.up_unit),
            text::round(value, &self.unit),
        ))
    }

    /// Where the grid stands on the canvas: left, above, wide, high.
    pub fn stands(&self, room: &Room) -> [f64; 4] {
        let left = room.across(self.across.bound(0) as f32);
        let right = room.across(self.across.bound(self.across.count) as f32);
        [left, room.above, right - left, room.y.length]
    }

    /// The cells as a picture of `wide` by `high` dots at most: where they
    /// are more, a dot is the strongest of its cells.
    fn picture(&self, wide: usize, high: usize, ramp: &[[u8; 3]; 256]) -> (Vec<u8>, usize, usize) {
        let (columns, rows) = (self.across.count, self.up.count);
        let (w, h) = (columns.min(wide.max(1)), rows.min(high.max(1)));
        let mut strongest = vec![0f32; w * h];
        for (x, column) in self.values.chunks_exact(rows).enumerate() {
            let x = x * w / columns;
            for (y, value) in column.iter().enumerate() {
                let dot = &mut strongest[(h - 1 - y * h / rows) * w + x];
                *dot = dot.max(*value);
            }
        }
        let mut out = vec![0u8; w * h * 4];
        for (dot, value) in out.as_chunks_mut::<4>().0.iter_mut().zip(strongest) {
            if value > 0.0 {
                let [r, g, b] = ramp[((value / self.top).sqrt() * 255.0) as usize & 255];
                dot.copy_from_slice(&[r, g, b, 255]);
            }
        }
        (out, w, h)
    }

    /// Draws the cells with no graphics card.
    pub fn flat(&self, c: &CanvasRenderingContext2d, room: &Room, dots: f64) -> Option<()> {
        let [left, above, wide, high] = self.stands(room);
        let size = ((wide * dots) as usize, (high * dots) as usize);
        let (mut picture, w, h) = self.picture(size.0, size.1, &ramp());
        let image = Clamped(picture.as_mut_slice());
        let image =
            ImageData::new_with_u8_clamped_array_and_sh(Clamped(image.0), w as u32, h as u32);
        let page = web_sys::window()?.document()?;
        let sheet = page.create_element("canvas").ok()?;
        let sheet: HtmlCanvasElement = sheet.dyn_into().ok()?;
        sheet.set_width(w as u32);
        sheet.set_height(h as u32);
        let on = sheet.get_context("2d").ok()??;
        let on: CanvasRenderingContext2d = on.dyn_into().ok()?;
        on.put_image_data(&image.ok()?, 0.0, 0.0).ok()?;
        c.set_image_smoothing_enabled(false);
        c.save();
        c.begin_path();
        c.rect(room.left, room.above, room.x.length, room.y.length);
        c.clip();
        let drawn =
            c.draw_image_with_html_canvas_element_and_dw_and_dh(&sheet, left, above, wide, high);
        c.restore();
        drawn.ok()
    }
}

/// The page's colour `name`, red, green and blue from 0 to 1. The pages
/// write theirs as `#rrggbb`.
pub(crate) fn rgb(name: &str) -> [f32; 3] {
    let word = colour(name);
    let all = u32::from_str_radix(word.trim_start_matches('#'), 16).unwrap_or(0x80_80_80);
    [16, 8, 0].map(|by| (all >> by & 255) as f32 / 255.0)
}

/// The colours of the cells, from the weakest to the strongest: from the
/// panel's own to the hue, and on towards the text's.
fn ramp() -> [[u8; 3]; 256] {
    let (low, hue, high) = (rgb("panel"), rgb("series-1"), rgb("text"));
    std::array::from_fn(|i| shade(i as f32 / 255.0, low, hue, high))
}

/// As `cell` in `card.wgsl`.
fn shade(t: f32, low: [f32; 3], hue: [f32; 3], high: [f32; 3]) -> [u8; 3] {
    let (from, to, part) = if t > 0.65 {
        (hue, high, (t - 0.65) / 0.35 * 0.8)
    } else {
        (low, hue, 0.2 + t / 0.65 * 0.8)
    };
    std::array::from_fn(|i| ((from[i] + (to[i] - from[i]) * part) * 255.0).round() as u8)
}

fn read(host: &Host, frame: &Frame) -> Option<Drawing> {
    let named = |name| host.word(name).and_then(|c| frame.find(c));
    let x = named("x").or_else(|| (0..frame.columns()).find(|c| frame.is_time(*c)))?;
    let mut numbers = (0..frame.columns()).filter(|c| *c != x && frame.is_number(*c));
    let y = named("y").or_else(|| numbers.next())?;
    let value = named("value").or_else(|| numbers.find(|c| *c != y));
    let times = frame.numbers(x);
    let ends = (times.iter().filter(|t| !t.is_nan()))
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), t| {
            (a.min(*t), b.max(*t))
        });
    let range = frame.range().unwrap_or(ends);
    let values = value.map(|v| frame.numbers(v));
    let points: Vec<[f64; 3]> = (times.iter().zip(frame.numbers(y)).enumerate())
        .map(|(i, (x, y))| [x - range.0, y, values.as_ref().map_or(1.0, |v| v[i])])
        .collect();
    let unit = |c: usize| frame.unit(c).to_string();
    let units = (unit(y), value.map(unit).unwrap_or_default());
    let grid = Grid::new(&points, frame.step(), units)?;
    Some(Drawing {
        series: Vec::new(),
        across: Across {
            from: range.0,
            ends: (0.0, range.1 - range.0),
            unit: None,
            log: false,
        },
        grid: Some(grid),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_side_reads_steps_and_ratios() {
        let steps = Side::of(&[30.0, 10.0, 20.0, 60.0], None);
        let told = Side {
            first: 10.0,
            step: 10.0,
            count: 6,
            log: false,
        };
        assert_eq!(steps, Some(told));
        let ratios = Side::of(&[0.5, 1.0, 2.0, 16.0], None).unwrap();
        assert_eq!((ratios.log, ratios.count, ratios.step), (true, 6, 2.0));
        let powers = Side::of(&[128.0, 256.0, 512.0, 1024.0, 4096.0], None).unwrap();
        assert_eq!((powers.log, powers.count), (true, 6));
        assert!(!Side::of(&[1.0, 2.0, 4.0], None).unwrap().log);
        assert_eq!(
            ratios.place(16.0),
            Some(5),
            "a bound is in the cell it begins"
        );
        assert_eq!((ratios.place(0.4), ratios.place(32.0)), (None, None));
        assert_eq!(Side::of(&[7.0], None).unwrap().count, 1);
        assert_eq!(Side::of(&[], None), None);
        let long: Vec<f64> = (0..10_000).map(f64::from).collect();
        assert!(Side::of(&long, None).unwrap().count <= MOST as usize);
    }

    #[test]
    fn rows_of_a_cell_add_up_and_a_dot_is_the_strongest_of_its_cells() {
        let points = [
            [0.0, 1.0, 2.0],
            [0.0, 1.0, 3.0],
            [10.0, 2.0, 9.0],
            [20.0, 3.0, f64::NAN],
        ];
        let grid = Grid::new(&points, Some(10.0), Default::default()).unwrap();
        assert_eq!(grid.values, [5.0, 0.0, 0.0, 0.0, 9.0, 0.0, 0.0, 0.0, 0.0]);
        assert_eq!(grid.top, 9.0);
        let ramp = std::array::from_fn(|i| [i as u8; 3]);
        let (one, w, h) = grid.picture(1, 1, &ramp);
        assert_eq!(
            (one.as_slice(), w, h),
            ([255, 255, 255, 255].as_slice(), 1, 1)
        );
        let (all, ..) = grid.picture(9, 9, &ramp);
        assert_eq!(
            all[2 * 3 * 4 + 3],
            255,
            "the first cell is at the bottom left"
        );
        assert_eq!(all[3], 0, "nothing is nothing");
    }
}
