//! `candles`: a price over time, by the financial chart of
//! solana-dad/terminal (`dad-chart`), which paints on whatever draws
//! rectangles, paths and words: here a canvas of the browser's own.

use std::cell::RefCell;
use std::rc::Rc;

use dad_chart::canvas::{Backend, Font, LineCap, LineJoin, Path, Rect, Rgba, Stroke};
use dad_chart::chart::Chart;
use dad_chart::core::context::{
    apply_symbol_info, create_chart_context, ChartContextInit, ChartOptions, ThemeColors,
};
use dad_chart::core::theme::build_theme;
use dad_chart::engine::gestures::GestureController;
use dad_chart::engine::interaction::types::{DeltaMode, PointerEvent, WheelEvent};
use dad_chart::types::{Bar, ChartStyleName, LibrarySymbolInfo, VolumeMode};
use dad_chart::util::time::zone::local_time_zone_id;
use dash_visual::{colour, Frame, Host, Kind, Opt, OptKind, Visual};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement};

use crate::chart::{child, pen};

const fn column(name: &'static str, label: &'static str, about: &'static str) -> Opt {
    Opt {
        name,
        label,
        about,
        kind: OptKind::Column,
    }
}

pub(crate) const KIND: Kind = Kind {
    name: "candles",
    label: "Candles",
    about: "A price over time: how it opened, its most, its least, how it closed. Drag to \
            move, the wheel with Ctrl to look closer, twice to see it all.",
    options: &[
        column("x", "Time", "The first time of the result unless said."),
        column("open", "Open", "The column named open unless said."),
        column("high", "High", "The column named high unless said."),
        column("low", "Low", "The column named low unless said."),
        column("close", "Close", "The column named close unless said."),
        column(
            "volume",
            "Volume",
            "The column named volume, if there is one, unless said.",
        ),
        Opt {
            name: "name",
            label: "Name",
            about: "What the price is of, written in the corner.",
            kind: OptKind::Text,
        },
    ],
    make: |host| Box::new(Candles::new(host)),
};

struct Held {
    host: Host,
    canvas: HtmlCanvasElement,
    chart: Chart,
    bars: Vec<Bar>,
}

struct Candles {
    held: Rc<RefCell<Held>>,
    /// Kept while the page may call them.
    _heard: Vec<Closure<dyn FnMut(web_sys::MouseEvent)>>,
}

/// The theme the page is in.
fn theme() -> ThemeColors {
    let mut theme = build_theme(None, &Default::default());
    let faded = |name: &str, by: &str| format!("{}{by}", colour(name));
    theme.pane_background = colour("panel");
    theme.scale_background = colour("panel");
    theme.scale_text = colour("faint");
    theme.scale_line = colour("line");
    theme.horz_grid = faded("line", "80");
    theme.vert_grid = faded("line", "80");
    theme.crosshair = colour("faint");
    for up in [
        &mut theme.candle_up,
        &mut theme.border_up,
        &mut theme.wick_up,
    ] {
        *up = colour("good");
    }
    for down in [
        &mut theme.candle_down,
        &mut theme.border_down,
        &mut theme.wick_down,
    ] {
        *down = colour("bad");
    }
    theme.vol_up = faded("good", "48");
    theme.vol_down = faded("bad", "48");
    theme.label_background = Some(colour("line"));
    theme.label_text = Some(colour("text"));
    theme
}

/// The step of the bars as the chart names it: `15S`, `5`, `1D`.
fn resolution(bars: &[Bar]) -> String {
    let steps = bars.windows(2).map(|w| w[1].time - w[0].time);
    let step = steps.fold(f64::INFINITY, f64::min);
    let seconds = if step.is_finite() {
        (step / 1e3).round().max(1.0)
    } else {
        60.0
    };
    match seconds as u64 {
        days if days % 86_400 == 0 => format!("{}D", days / 86_400),
        minutes if minutes % 60 == 0 => format!("{}", minutes / 60),
        seconds => format!("{seconds}S"),
    }
}

/// Whether `new` is `had` some time later: the bars both have are the same,
/// but for the first, cut by the range, and the last, still open.
fn goes_on(had: &[Bar], new: &[Bar]) -> bool {
    let Some(first) = new.first() else {
        return false;
    };
    let from = had.partition_point(|b| b.time < first.time);
    let known = &had[from..had.len().saturating_sub(1).max(from)];
    known.len() > 1 && new.len() > known.len() && known[1..] == new[1..known.len()]
}

/// Four digits of a price that matter, two past the point from one up.
fn price_scale(price: f64) -> f64 {
    let digits = match price {
        p if p > 0.0 && p < 1.0 => ((-p.log10()).ceil() + 3.0).min(15.0),
        _ => 2.0,
    };
    10f64.powf(digits)
}

impl Candles {
    fn new(host: Host) -> Candles {
        let page = web_sys::window()
            .and_then(|w| w.document())
            .unwrap_or_else(|| unreachable!("a visual lives in a page"));
        let canvas: HtmlCanvasElement = child(&page, &host.element, "canvas", "candles");
        let init = ChartContextInit {
            options: ChartOptions {
                timezone: Some(local_time_zone_id()),
                ..ChartOptions::default()
            },
            locale: "en".to_string(),
            font_family: "system-ui".to_string(),
            symbol: host.word("name").unwrap_or_default().to_string(),
            resolution: "1".to_string(),
            theme: theme(),
            chart_style: ChartStyleName::Candles,
            volume_mode: VolumeMode::Overlay,
        };
        // The system's own clock is none in a page.
        let context = create_chart_context(init, Some(Box::new(js_sys::Date::now)));
        let held = Rc::new(RefCell::new(Held {
            host,
            canvas: canvas.clone(),
            chart: Chart::new(context),
            bars: Vec::new(),
        }));
        let hear = |event: &str, act: fn(&mut Chart, &web_sys::MouseEvent) -> bool| {
            let held = held.clone();
            let heard = Closure::<dyn FnMut(_)>::new(move |e: web_sys::MouseEvent| {
                if let Ok(mut held) = held.try_borrow_mut() {
                    if act(&mut held.chart, &e) {
                        e.prevent_default();
                    }
                    held.paint_if_asked();
                }
            });
            let told = heard.as_ref().unchecked_ref();
            let _ = canvas.add_event_listener_with_callback(event, told);
            heard
        };
        let heard = vec![
            hear("pointermove", |c, e| {
                GestureController::pointer_move(c, &pointer(e));
                false
            }),
            hear("pointerdown", |c, e| {
                if let (Some(on), Some(e)) = (e.target(), e.dyn_ref::<web_sys::PointerEvent>()) {
                    let on: &web_sys::Element = on.unchecked_ref();
                    let _ = on.set_pointer_capture(e.pointer_id());
                }
                GestureController::pointer_down(c, &pointer(e));
                false
            }),
            hear("pointerup", |c, e| {
                GestureController::pointer_up(c, &pointer(e));
                false
            }),
            hear("pointerleave", |c, e| {
                GestureController::pointer_leave(c, &pointer(e));
                false
            }),
            hear("dblclick", |c, _| c.fit_content()),
            // Without Ctrl the wheel is the page's: it scrolls the board.
            hear("wheel", |c, e| {
                let by: &web_sys::WheelEvent = e.unchecked_ref();
                let closer = WheelEvent {
                    x: f64::from(e.offset_x()),
                    y: f64::from(e.offset_y()),
                    delta_x: by.delta_x(),
                    delta_y: by.delta_y(),
                    delta_mode: match by.delta_mode() {
                        1 => DeltaMode::Line,
                        2 => DeltaMode::Page,
                        _ => DeltaMode::Pixel,
                    },
                    ..Default::default()
                };
                (e.ctrl_key() || e.meta_key()) && {
                    GestureController::wheel(c, &closer);
                    true
                }
            }),
        ];
        Candles {
            held,
            _heard: heard,
        }
    }
}

/// The pointer as the chart takes it: always a mouse's, since what it does
/// for a finger asks the system for the time, and a page has none.
fn pointer(e: &web_sys::MouseEvent) -> PointerEvent {
    PointerEvent {
        x: f64::from(e.offset_x()),
        y: f64::from(e.offset_y()),
        pointer_id: 1,
        button: e.button().into(),
        buttons: e.buttons().into(),
        shift: e.shift_key(),
        ctrl: e.ctrl_key(),
        alt: e.alt_key(),
        meta: e.meta_key(),
        ..Default::default()
    }
}

fn read(host: &Host, frame: &Frame) -> Option<Vec<Bar>> {
    let named = |name| host.word(name).and_then(|c| frame.find(c));
    let of = |name| named(name).or_else(|| frame.find(name));
    let x = named("x").or_else(|| (0..frame.columns()).find(|c| frame.is_time(*c)))?;
    let volume = of("volume").map(|c| frame.numbers(c));
    let [time, open, high, low, close] =
        [x, of("open")?, of("high")?, of("low")?, of("close")?].map(|column| frame.numbers(column));
    let bars = (0..frame.rows()).map(|row| Bar {
        time: time[row],
        open: open[row],
        high: high[row],
        low: low[row],
        close: close[row],
        volume: volume.as_ref().map(|v| v[row]).filter(|v| !v.is_nan()),
    });
    let is_whole = |b: &Bar| {
        [b.time, b.open, b.high, b.low, b.close]
            .iter()
            .all(|v| v.is_finite())
    };
    let mut bars: Vec<Bar> = bars.filter(is_whole).collect();
    bars.sort_by(|a, b| a.time.total_cmp(&b.time));
    Some(bars)
}

impl Visual for Candles {
    fn show(&mut self, frame: &Rc<Frame>) {
        let mut held = self.held.borrow_mut();
        let bars = read(&held.host, frame).unwrap_or_default();
        if goes_on(&held.bars, &bars) {
            held.chart.merge_latest(bars.clone());
        } else {
            let last = bars.last().map_or(1.0, |b| b.close);
            let name = held.host.word("name").unwrap_or_default().to_string();
            let about = LibrarySymbolInfo {
                name,
                timezone: local_time_zone_id(),
                pricescale: price_scale(last),
                ..LibrarySymbolInfo::default()
            };
            held.chart.context.resolution = resolution(&bars);
            apply_symbol_info(&mut held.chart.context, Some(about));
            held.chart.set_bars(bars.clone());
            held.chart.fit_content();
        }
        held.bars = bars;
        held.paint();
    }

    fn again(&mut self) {
        let mut held = self.held.borrow_mut();
        held.chart.context.theme = theme();
        held.paint();
    }
}

impl Held {
    fn paint_if_asked(&mut self) {
        self.chart.pump();
        if self.chart.context.take_paint_request() {
            self.paint();
        }
    }

    fn paint(&mut self) {
        // An axis that finds it needs more room asks for one more.
        for _ in 0..2 {
            let Some((c, w, h)) = pen(&self.canvas) else {
                return;
            };
            self.chart.paint(&mut Pen(c), w, h);
            if !self.chart.context.take_paint_request() {
                return;
            }
        }
    }
}

/// The canvas as the chart paints on it.
struct Pen(CanvasRenderingContext2d);

fn css(c: Rgba) -> String {
    let [r, g, b] = [c.r, c.g, c.b].map(|v| (v * 255.0).round());
    format!("rgba({r},{g},{b},{})", c.a)
}

fn font(f: &Font) -> String {
    let slant = if f.italic { "italic " } else { "" };
    format!("{slant}{} {}px {}, sans-serif", f.weight, f.size, f.family)
}

impl Pen {
    /// What `draw` draws, inside `clip` alone.
    fn within(&self, clip: Option<Rect>, draw: impl FnOnce(&CanvasRenderingContext2d)) {
        let Some(r) = clip else {
            return draw(&self.0);
        };
        self.0.save();
        self.0.begin_path();
        self.0.rect(r.x, r.y, r.w, r.h);
        self.0.clip();
        draw(&self.0);
        self.0.restore();
    }

    fn trace(c: &CanvasRenderingContext2d, path: &Path) {
        c.begin_path();
        for part in &path.subpaths {
            for (i, (x, y)) in part.points.iter().enumerate() {
                match i {
                    0 => c.move_to(*x, *y),
                    _ => c.line_to(*x, *y),
                }
            }
            if part.closed {
                c.close_path();
            }
        }
    }
}

impl Backend for Pen {
    fn fill_rect(&mut self, r: Rect, color: Rgba, clip: Option<Rect>) {
        self.within(clip, |c| {
            c.set_fill_style_str(&css(color));
            c.fill_rect(r.x, r.y, r.w, r.h);
        });
    }

    fn fill_path(&mut self, path: &Path, color: Rgba, clip: Option<Rect>) {
        self.within(clip, |c| {
            Pen::trace(c, path);
            c.set_fill_style_str(&css(color));
            c.fill();
        });
    }

    fn stroke_path(&mut self, path: &Path, stroke: &Stroke, color: Rgba, clip: Option<Rect>) {
        self.within(clip, |c| {
            Pen::trace(c, path);
            c.set_stroke_style_str(&css(color));
            c.set_line_width(stroke.width);
            c.set_line_cap(match stroke.cap {
                LineCap::Butt => "butt",
                LineCap::Round => "round",
                LineCap::Square => "square",
            });
            c.set_line_join(match stroke.join {
                LineJoin::Miter => "miter",
                LineJoin::Round => "round",
                LineJoin::Bevel => "bevel",
            });
            let dash: js_sys::Array = stroke
                .dash
                .iter()
                .map(|d| wasm_bindgen::JsValue::from(*d))
                .collect();
            let _ = c.set_line_dash(&dash);
            c.stroke();
        });
    }

    fn fill_text(&mut self, text: &str, x: f64, y: f64, f: &Font, color: Rgba, clip: Option<Rect>) {
        self.within(clip, |c| {
            c.set_font(&font(f));
            c.set_fill_style_str(&css(color));
            let _ = c.fill_text(text, x, y);
        });
    }

    fn measure_text(&mut self, text: &str, f: &Font) -> f64 {
        self.0.set_font(&font(f));
        self.0.measure_text(text).map_or(0.0, |m| m.width())
    }

    fn device_pixel_ratio(&self) -> f64 {
        web_sys::window().map_or(1.0, |w| w.device_pixel_ratio())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(minute: u32, close: f64) -> Bar {
        Bar {
            time: f64::from(minute) * 60_000.0,
            open: 1.0,
            high: 2.0,
            low: 0.5,
            close,
            volume: None,
        }
    }

    #[test]
    fn bars_that_go_on_keep_the_view() {
        let had = [bar(1, 1.0), bar(2, 1.1), bar(3, 1.2), bar(4, 1.3)];
        let later = [bar(2, 1.05), bar(3, 1.2), bar(4, 1.4), bar(5, 1.5)];
        assert!(goes_on(&had, &later), "the first and the last may differ");
        let other = [bar(2, 9.0), bar(3, 9.1), bar(4, 9.2), bar(5, 9.3)];
        assert!(!goes_on(&had, &other), "another token's");
        assert!(!goes_on(&[], &later));
        assert!(!goes_on(&had, &[]));
    }

    #[test]
    fn a_step_is_named_as_the_chart_names_it() {
        assert_eq!(resolution(&[bar(0, 1.0), bar(5, 1.0), bar(15, 1.0)]), "5");
        assert_eq!(resolution(&[bar(0, 1.0), bar(1_440, 1.0)]), "1D");
        assert_eq!(resolution(&[bar(3, 1.0)]), "1");
        assert_eq!(price_scale(0.000_012), 1e8);
    }
}
