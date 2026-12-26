//! **A chart**: its axes, the names of what it draws, the pointer. What a
//! visual adds is how it reads a result ([`Read`]): the [`Drawing`] it
//! gives is drawn here.
//!
//! Three canvases, one on another: the axes, what is drawn, and what
//! follows the pointer, so that a pointer that moves draws a line and a
//! word again, and no point. Where there is a graphics card and much to
//! draw, what is drawn is on a fourth, the card's own.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use dash_visual::{colour, text, Act, Frame, Host, Visual};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use web_sys::{CanvasRenderingContext2d, Document, Element, HtmlCanvasElement, PointerEvent};

use crate::card::Layer;
use crate::cells::{rgb, Grid};
use crate::scale::Scale;
use crate::{dots, flat};

/// The room of the axes, in pixels: under, left, above, right.
const UNDER: f64 = 20.0;
const LEFT: f64 = 56.0;
const ABOVE: f64 = 6.0;
const RIGHT: f64 = 8.0;

const FONT: &str = "11px ui-sans-serif, system-ui, sans-serif";

/// The colours there are for series.
const COLOURS: usize = 6;

/// From so many points or cells the graphics card is asked: for fewer it
/// gains nothing, and its canvas costs.
const DENSE: usize = 50_000;

/// How a visual reads a result, by its options.
pub(crate) type Read = fn(&Host, &Frame) -> Option<Drawing>;

/// **What a chart draws**, in values and not in pixels.
pub(crate) struct Drawing {
    pub series: Vec<Series>,
    pub across: Across,
    /// Cells, in place of series.
    pub grid: Option<Grid>,
}

/// What is across: a time, or a number.
pub(crate) struct Across {
    /// What the points are counted from (Unix milliseconds for a time): a
    /// 32-bit number then holds them to the pixel.
    pub from: f64,
    /// The two ends, counted from there.
    pub ends: (f64, f64),
    /// A number's unit; none for a time.
    pub unit: Option<String>,
    pub log: bool,
}

impl Across {
    fn say(&self, at: f64) -> String {
        match &self.unit {
            None => text::time(self.from + at, false),
            Some(unit) => text::round(self.from + at, unit),
        }
    }
}

/// How the points of a series are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mark {
    Line,
    /// A line, and what is under it down to zero.
    Area,
    Dots,
}

/// Points of one name and one colour.
pub(crate) struct Series {
    pub name: String,
    pub unit: String,
    /// (What is across, value), by what is across; a value that is no
    /// number is a gap.
    pub points: Vec<[f32; 2]>,
    pub mark: Mark,
}

/// Where a drawing stands on its canvas.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Room {
    pub x: Scale,
    pub y: Scale,
    pub left: f64,
    pub above: f64,
}

impl Room {
    pub fn across(&self, x: f32) -> f64 {
        self.left + self.x.at(f64::from(x))
    }

    pub fn down(&self, y: f32) -> f64 {
        self.above + self.y.length - self.y.at(f64::from(y))
    }
}

struct Held {
    host: Host,
    read: Read,
    page: Document,
    names: Element,
    log: Element,
    axes: HtmlCanvasElement,
    marks: HtmlCanvasElement,
    over: HtmlCanvasElement,
    drawing: Option<Drawing>,
    /// Where it was last drawn: finding it takes a look at every point.
    room: Option<Room>,
    /// The card's canvas, and whether it has the result shown.
    card: Option<Layer>,
    is_handed: bool,
    /// The series a person hid, by name: they stay so as results come.
    hidden: BTreeSet<String>,
    is_log: bool,
    /// Where the pointer is, and where across it went down.
    at: Option<(f64, f64)>,
    from: Option<f64>,
}

/// A chart in its panel.
pub(crate) struct Chart {
    held: Rc<RefCell<Held>>,
    /// Kept while the page may call them.
    _heard: Vec<Closure<dyn FnMut(PointerEvent)>>,
}

pub(crate) fn child<T: JsCast>(page: &Document, of: &Element, tag: &str, class: &str) -> T {
    let made = page
        .create_element(tag)
        .unwrap_or_else(|_| unreachable!("a page makes a {tag}"));
    made.set_class_name(class);
    let _ = of.append_child(&made);
    made.dyn_into()
        .unwrap_or_else(|_| unreachable!("a {tag} is one"))
}

/// The canvas' pen, its size the page's, in the page's pixels.
pub(crate) fn pen(canvas: &HtmlCanvasElement) -> Option<(CanvasRenderingContext2d, f64, f64)> {
    let context = canvas.get_context("2d").ok().flatten()?;
    let c: CanvasRenderingContext2d = context.dyn_into().ok()?;
    let (w, h) = (canvas.client_width(), canvas.client_height());
    let dots = dots_a_pixel();
    // Set even where it is the same: it wipes the canvas.
    canvas.set_width((f64::from(w) * dots) as u32);
    canvas.set_height((f64::from(h) * dots) as u32);
    let _ = c.scale(dots, dots);
    c.set_font(FONT);
    Some((c, w.into(), h.into()))
}

/// The name of the colour of the series at `index`, by its place among them
/// all: one that is hidden leaves the others theirs.
fn hue(index: usize) -> String {
    format!("series-{}", index % COLOURS + 1)
}

/// The dots of the screen in a pixel of the page.
fn dots_a_pixel() -> f64 {
    web_sys::window().map_or(1.0, |w| w.device_pixel_ratio())
}

impl Chart {
    pub fn new(host: Host, read: Read) -> Chart {
        let page = web_sys::window()
            .and_then(|w| w.document())
            .unwrap_or_else(|| unreachable!("a visual lives in a page"));
        let all: Element = child(&page, &host.element, "div", "chart");
        let top: Element = child(&page, &all, "div", "names");
        let names: Element = child(&page, &top, "div", "series");
        let log: Element = child(&page, &top, "button", "log");
        log.set_text_content(Some("log"));
        let _ = log.set_attribute("title", "Give each ten times the same room");
        let plot: Element = child(&page, &all, "div", "plot");
        let [axes, marks, over] = [(); 3].map(|()| child(&page, &plot, "canvas", ""));
        let held = Rc::new(RefCell::new(Held {
            is_log: host.word("scale") == Some("log"),
            host,
            read,
            page,
            names: names.clone(),
            log: log.clone(),
            axes,
            marks,
            over: over.clone(),
            drawing: None,
            room: None,
            card: None,
            is_handed: false,
            hidden: BTreeSet::new(),
            at: None,
            from: None,
        }));
        let hear = |on: &Element, event: &str, act: fn(&mut Held, &PointerEvent) -> Option<Act>| {
            let held = held.clone();
            let heard = Closure::<dyn FnMut(PointerEvent)>::new(move |e: PointerEvent| {
                // An act may have the board hand the chart another result:
                // the chart is let go before it is told.
                let told = {
                    let Ok(mut held) = held.try_borrow_mut() else {
                        return;
                    };
                    act(&mut held, &e).map(|act| (act, held.host.act.clone()))
                };
                if let Some((act, tell)) = told {
                    tell(act);
                }
            });
            let told = heard.as_ref().unchecked_ref();
            let _ = on.add_event_listener_with_callback(event, told);
            heard
        };
        let heard = vec![
            hear(&over, "pointermove", |h, e| {
                h.at = Some((e.offset_x().into(), e.offset_y().into()));
                h.point();
                None
            }),
            hear(&over, "pointerdown", |h, e| {
                h.from = Some(f64::from(e.offset_x()));
                None
            }),
            hear(&over, "pointerleave", |h, _| {
                (h.at, h.from) = (None, None);
                h.point();
                None
            }),
            hear(&over, "pointerup", |h, e| h.closer(f64::from(e.offset_x()))),
            hear(&names, "click", |h, e| {
                h.toggle(e);
                None
            }),
            hear(&log, "click", |h, _| {
                h.is_log = !h.is_log;
                h.draw();
                None
            }),
        ];
        Chart {
            held,
            _heard: heard,
        }
    }
}

impl Visual for Chart {
    fn show(&mut self, frame: &Rc<Frame>) {
        let mut held = self.held.borrow_mut();
        held.drawing = (held.read)(&held.host, frame);
        held.is_handed = false;
        held.draw();
    }

    fn again(&mut self) {
        self.held.borrow_mut().draw();
    }
}

impl Held {
    fn shown(&self) -> impl Iterator<Item = (usize, &Series)> {
        let all = self.drawing.iter().flat_map(|d| &d.series).enumerate();
        all.filter(|(_, s)| !self.hidden.contains(&s.name))
    }

    /// Hides the series pressed, or shows it again; with Alt or Shift, or
    /// a second press at once, shows it alone.
    fn toggle(&mut self, e: &PointerEvent) {
        let pressed = (e.target())
            .and_then(|t| t.dyn_into::<Element>().ok())
            .and_then(|t| t.closest("button").ok().flatten())
            .and_then(|b| b.get_attribute("data-name"));
        let (Some(name), Some(drawing)) = (pressed, &self.drawing) else {
            return;
        };
        if e.alt_key() || e.shift_key() || e.detail() == 2 {
            let others = drawing.series.iter().map(|s| s.name.clone());
            let others: BTreeSet<String> = others.filter(|n| *n != name).collect();
            // Alone already: all of them again.
            self.hidden = if self.hidden == others {
                BTreeSet::new()
            } else {
                others
            };
        } else if !self.hidden.remove(&name) {
            self.hidden.insert(name);
        }
        self.draw();
    }

    fn find_room(&self) -> Option<Room> {
        let drawing = self.drawing.as_ref()?;
        let (w, h) = (
            f64::from(self.marks.client_width()),
            f64::from(self.marks.client_height()),
        );
        let (least, most, log) = match &drawing.grid {
            Some(g) => (g.up.bound(0), g.up.bound(g.up.count), g.up.log),
            None => self.heights(),
        };
        let ends = drawing.across.ends;
        Some(Room {
            x: Scale {
                least: ends.0,
                most: if ends.1 > ends.0 {
                    ends.1
                } else {
                    ends.0 + 1.0
                },
                length: (w - LEFT - RIGHT).max(1.0),
                log: drawing.across.log,
            },
            y: Scale {
                least,
                most,
                length: (h - ABOVE - UNDER).max(1.0),
                log,
            },
            left: LEFT,
            above: ABOVE,
        })
    }

    /// The least and the most an axis up has room for, and whether it is
    /// of logarithms.
    fn heights(&self) -> (f64, f64, bool) {
        let (mut least, mut most, mut above_zero) = (0f32, 0f32, f32::INFINITY);
        for [_, v] in self.shown().flat_map(|(_, s)| &s.points) {
            // No comparison holds for a gap.
            if *v < least {
                least = *v;
            }
            if *v > most {
                most = *v;
            }
            if *v > 0.0 && *v < above_zero {
                above_zero = *v;
            }
        }
        let (least, most) = (f64::from(least), f64::from(most));
        if !self.is_log || above_zero.is_infinite() {
            return (least, if most > 0.0 { most * 1.06 } else { 1.0 }, false);
        }
        // From a round value under the least, so that it stands clear of
        // the floor.
        let above_zero = f64::from(above_zero);
        let power = 10f64.powf(above_zero.log10().floor());
        let round = [5.0, 2.0, 1.0].map(|n| n * power);
        let least = round.into_iter().find(|v| *v < above_zero);
        let least = least.unwrap_or(power / 2.0);
        (least, (most * 1.15).max(least * 10.0), true)
    }

    fn draw(&mut self) {
        let clock = web_sys::window().and_then(|w| w.performance());
        let start = clock.as_ref().map_or(0.0, |c| c.now());
        self.name();
        self.room = self.find_room();
        let Some(room) = self.room else {
            return;
        };
        self.draw_axes(&room);
        let by_card = self.draw_by_card(&room);
        if let (Some((c, ..)), false) = (pen(&self.marks), by_card) {
            self.draw_flat(&c, &room);
        }
        self.point();
        // For whoever wonders where a page's time goes.
        let took = clock.map_or(0.0, |c| c.now()) - start;
        let by = if by_card { "graphics card" } else { "canvas" };
        let _ = self.log.parent_element().map(|top| {
            let _ = top.set_attribute("data-drawn", &format!("{by}, {took:.1} ms"));
        });
    }

    /// Draws by the graphics card: false where it is not worth it, or there
    /// is none.
    fn draw_by_card(&mut self, room: &Room) -> bool {
        let Some(drawing) = &self.drawing else {
            return false;
        };
        let points: usize = drawing.series.iter().map(|s| s.points.len()).sum();
        let cells = drawing.grid.as_ref().map_or(0, |g| g.values.len());
        let mut layer = None;
        if points + cells >= DENSE {
            let had = self.card.take();
            self.is_handed &= had.is_some();
            layer = Layer::of(had, &self.marks);
        }
        if let Some(layer) = &mut layer {
            if !self.is_handed && !layer.take(drawing) {
                return false;
            }
            self.is_handed = true;
            let hues: Vec<Option<[f32; 3]>> = (drawing.series.iter().enumerate())
                .map(|(i, s)| (!self.hidden.contains(&s.name)).then(|| rgb(&hue(i))))
                .collect();
            if !layer.draw(room, drawing, &hues, dots_a_pixel()) {
                return false;
            }
        }
        self.card = layer;
        self.card.is_some()
    }

    fn draw_flat(&self, c: &CanvasRenderingContext2d, room: &Room) {
        if let Some(grid) = self.drawing.as_ref().and_then(|d| d.grid.as_ref()) {
            let _ = grid.flat(c, room, dots_a_pixel());
        }
        let is_dots = |s: &Series| s.mark == Mark::Dots;
        let dotted: Vec<_> = (self.shown().filter(|(_, s)| is_dots(s)))
            .map(|(i, s)| (s, rgb(&hue(i))))
            .collect();
        if !dotted.is_empty() {
            let _ = dots::flat(c, room, &dotted, dots_a_pixel());
        }
        for (i, s) in self.shown().filter(|(_, s)| !is_dots(s)) {
            flat::line(c, room, s, &colour(&hue(i)));
        }
    }

    /// The axes: a line across for each value named, the moments under.
    fn draw_axes(&self, room: &Room) {
        let (Some((c, w, h)), Some(drawing)) = (pen(&self.axes), &self.drawing) else {
            return;
        };
        c.set_line_width(1.0);
        c.set_stroke_style_str(&colour("line"));
        c.set_fill_style_str(&colour("faint"));
        c.set_text_baseline("middle");
        c.set_text_align("right");
        let first = self.shown().next().map(|(_, s)| &s.unit);
        let unit = drawing.grid.as_ref().map(|g| &g.up_unit).or(first);
        let unit = unit.map_or("", String::as_str);
        for v in room.y.ticks(28.0, unit) {
            let at = room.down(v as f32).round() + 0.5;
            c.begin_path();
            c.move_to(LEFT, at);
            c.line_to(w - RIGHT, at);
            c.stroke();
            let _ = c.fill_text(&text::brief(v, unit), LEFT - 6.0, at);
        }
        c.set_text_align("center");
        c.set_text_baseline("alphabetic");
        let across = Scale {
            least: drawing.across.from + room.x.least,
            most: drawing.across.from + room.x.most,
            ..room.x
        };
        let named = match &drawing.across.unit {
            None => across.moments(80.0),
            Some(unit) => across.ticks(80.0, unit),
        };
        for v in named {
            let at = LEFT + across.at(v);
            if at > LEFT + 20.0 && at < w - 24.0 {
                let words = match &drawing.across.unit {
                    None => drawing.across.say(v - drawing.across.from),
                    Some(unit) => text::brief(v, unit),
                };
                let _ = c.fill_text(&words, at, h - 6.0);
            }
        }
    }

    /// Where the pointer is on the plot, as the axes count it.
    fn pointed(&self, room: &Room) -> Option<(f64, f64)> {
        let (x, y) = self.at?;
        let (x, y) = (x - room.left, room.above + room.y.length - y);
        let inside =
            (0.0..=room.x.length).contains(&x) && (-UNDER..=room.y.length + ABOVE).contains(&y);
        inside.then(|| (room.x.value(x), room.y.value(y.clamp(0.0, room.y.length))))
    }

    /// Draws what follows the pointer, and each series' value there.
    fn point(&self) {
        let (Some((c, ..)), Some(room), Some(drawing)) =
            (pen(&self.over), self.room, &self.drawing)
        else {
            return;
        };
        if let (Some(from), Some((to, _))) = (self.from, self.at) {
            c.set_fill_style_str(&colour("accent"));
            c.set_global_alpha(0.18);
            c.fill_rect(from.min(to), ABOVE, (to - from).abs(), room.y.length);
            c.set_global_alpha(1.0);
        }
        let pointed = self.pointed(&room);
        let mut across = pointed.map(|p| p.0);
        if let Some((x, y)) = pointed {
            let mut words = Some(drawing.across.say(x));
            if let Some(grid) = &drawing.grid {
                words = grid.say(drawing.across.from, x, y);
            } else if drawing.series.iter().any(|s| s.mark == Mark::Dots) {
                // The dot under the pointer, and nothing between dots.
                let dot = self.dot_at(&room);
                across = dot.map(|(_, [x, _])| f64::from(x));
                words = dot.map(|(i, [x, y])| {
                    ring(&c, &room, [x, y], &colour(&hue(i)));
                    let s = &drawing.series[i];
                    let value = text::round(f64::from(y), &s.unit);
                    format!("{}, {value}", drawing.across.say(x.into()))
                });
            } else {
                let at = (room.left + room.x.at(x)).round() + 0.5;
                c.set_stroke_style_str(&colour("faint"));
                c.begin_path();
                c.move_to(at, ABOVE);
                c.line_to(at, ABOVE + room.y.length);
                c.stroke();
                for (i, s) in self.shown() {
                    if let Some(p) = near(&s.points, x as f32).filter(|p| !p[1].is_nan()) {
                        ring(&c, &room, p, &colour(&hue(i)));
                    }
                }
            }
            if let Some(words) = words {
                let at = room.left + room.x.at(x);
                let up = if drawing.grid.is_some() {
                    room.above + room.y.length - room.y.at(y) - 22.0
                } else {
                    ABOVE
                };
                say(&c, &room, &words, at, up.max(ABOVE));
            }
        }
        self.values(across);
    }

    /// The dot nearest to the pointer, a finger's width from it at most.
    fn dot_at(&self, room: &Room) -> Option<(usize, [f32; 2])> {
        const REACH: f64 = 12.0;
        let (x, y) = self.at?;
        let end = |by: f64| room.x.value(x - room.left + by) as f32;
        let (from, to) = (end(-REACH), end(REACH));
        let far = |p: &[f32; 2]| (room.across(p[0]) - x).hypot(room.down(p[1]) - y);
        let near = self.shown().flat_map(|(i, s)| {
            let first = s.points.partition_point(|p| p[0] < from);
            let past = s.points.partition_point(|p| p[0] <= to);
            s.points[first..past.max(first)]
                .iter()
                .map(move |p| (i, *p))
        });
        near.map(|(i, p)| (far(&p), i, p))
            .filter(|(far, ..)| *far <= REACH)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, i, p)| (i, p))
    }

    /// The names of the series, each a button that hides it.
    fn name(&self) {
        let series: &[Series] = self.drawing.as_ref().map_or(&[], |d| &d.series);
        for (i, s) in series.iter().enumerate() {
            let there = self.names.children().item(i as u32);
            let button = there.unwrap_or_else(|| {
                let made: Element = child(&self.page, &self.names, "button", "");
                for tag in ["i", "span", "b"] {
                    child::<Element>(&self.page, &made, tag, "");
                }
                let title = "Hide it, or show it again; twice, or with Shift, to see it alone";
                let _ = made.set_attribute("title", title);
                made
            });
            if button.get_attribute("data-name").as_deref() != Some(&s.name) {
                let _ = button.set_attribute("data-name", &s.name);
                if let Some(name) = button.children().item(1) {
                    name.set_text_content(Some(&s.name));
                }
            }
            let colour = format!("--hue:var(--series-{})", i % COLOURS + 1);
            let _ = button.set_attribute("style", &colour);
            let shown = !self.hidden.contains(&s.name);
            let _ = button.set_attribute("aria-pressed", if shown { "true" } else { "false" });
        }
        while self.names.child_element_count() as usize > series.len() {
            match self.names.last_element_child() {
                Some(last) => last.remove(),
                None => break,
            }
        }
        let _ =
            (self.log).set_attribute("aria-pressed", if self.is_log { "true" } else { "false" });
        // Cells have the scale their steps make.
        let has_grid = self.drawing.as_ref().is_some_and(|d| d.grid.is_some());
        let _ = self.log.toggle_attribute_with_force("hidden", has_grid);
    }

    /// Each series' value there across, or its last; of dots, how many.
    fn values(&self, across: Option<f64>) {
        let series = self.drawing.iter().flat_map(|d| &d.series).enumerate();
        for (i, s) in series {
            let value = match across {
                Some(across) => near(&s.points, across as f32),
                None => s.points.last().copied(),
            };
            let words = match value {
                _ if s.mark == Mark::Dots => text::round(s.points.len() as f64, ""),
                Some([_, value]) if !value.is_nan() => text::round(f64::from(value), &s.unit),
                _ => "–".to_string(),
            };
            let button = self.names.children().item(i as u32);
            if let Some(b) = button.and_then(|b| b.last_element_child()) {
                if b.text_content().as_deref() != Some(&words) {
                    b.set_text_content(Some(&words));
                }
            }
        }
    }

    /// The pointer went up at `x`: past a short drag, the board is asked
    /// for the stretch crossed.
    fn closer(&mut self, x: f64) -> Option<Act> {
        let from = self.from.take()?;
        let (room, drawing) = (self.room?, self.drawing.as_ref()?);
        if (x - from).abs() < 8.0 || drawing.across.unit.is_some() {
            self.point();
            return None;
        }
        let ms = |x: f64| {
            let at = (x - room.left).clamp(0.0, room.x.length);
            (drawing.across.from + room.x.value(at)) as i64
        };
        Some(Act::Range {
            from_ms: ms(from.min(x)),
            to_ms: ms(from.max(x)),
        })
    }
}

/// A dot on a point.
fn ring(c: &CanvasRenderingContext2d, room: &Room, [x, y]: [f32; 2], hue: &str) {
    c.set_fill_style_str(hue);
    c.begin_path();
    let full = std::f64::consts::TAU;
    let _ = c.arc(room.across(x), room.down(y), 3.0, 0.0, full);
    c.fill();
}

/// Words beside the pointer at `at`, on the side that has the room.
fn say(c: &CanvasRenderingContext2d, room: &Room, words: &str, at: f64, above: f64) {
    let wide = c.measure_text(words).map_or(48.0, |m| m.width()) + 8.0;
    let left = if at + wide + 4.0 < room.left + room.x.length {
        at + 4.0
    } else {
        (at - wide - 4.0).max(0.0)
    };
    c.set_fill_style_str(&colour("panel"));
    c.fill_rect(left, above, wide, 16.0);
    c.set_fill_style_str(&colour("text"));
    let _ = c.fill_text(words, left + 4.0, above + 12.0);
}

/// The point whose place across is nearest to `at`.
fn near(points: &[[f32; 2]], at: f32) -> Option<[f32; 2]> {
    let after = points.partition_point(|p| p[0] < at);
    let after = after.min(points.len().checked_sub(1)?);
    let before = after.saturating_sub(1);
    let nearer = (at - points[before][0]).abs() < (points[after][0] - at).abs();
    Some(points[if nearer { before } else { after }])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_nearest_point_is_named_past_either_end_too() {
        let points = [[0.0, 1.0], [10.0, 2.0], [20.0, 3.0]];
        assert_eq!(near(&points, -5.0), Some([0.0, 1.0]));
        assert_eq!(near(&points, 14.0), Some([10.0, 2.0]));
        assert_eq!(near(&points, 99.0), Some([20.0, 3.0]));
        assert_eq!(near(&[], 1.0), None);
    }
}
