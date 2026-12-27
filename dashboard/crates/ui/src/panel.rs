//! A panel: its query, kept open, and its visual; and, where the board is
//! edited, its handles.

use std::cell::RefCell;
use std::rc::Rc;

use dash_model::board::{settle, Panel, Place, Range, COLUMNS};
use dash_model::query::{self, Ask};
use dash_visual::{Act, Frame, Host, Visual};
use leptos::html::{Div, Section};
use leptos::prelude::*;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use web_sys::{
    Element, IntersectionObserver, IntersectionObserverEntry, IntersectionObserverInit,
    MediaQueryList, PointerEvent, ResizeObserver,
};

use crate::board::{Here, Sheet};
use crate::edit::EditPanel;
use crate::live::Open;

/// The grid's gap, and a row with it, in pixels.
const GAP: f64 = 10.0;
const ROW: f64 = 50.0;

/// What a panel says beside what it draws.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Says {
    Waits,
    Nothing,
    Drawn,
    Fails(String),
}

/// A column of a panel's result, as the editor offers it.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Column {
    pub name: String,
    pub is_number: bool,
    /// The unit it came with.
    pub unit: String,
}

fn columns(frame: &Frame) -> Vec<Column> {
    let column = |c| Column {
        name: frame.name(c).to_string(),
        is_number: frame.is_number(c),
        unit: frame.unit(c).to_string(),
    };
    (0..frame.columns()).map(column).collect()
}

/// Tells a visual to draw again: at each size the grid gives its element,
/// and when the page turns from dark to light. Dropped with the panel.
struct Watch {
    observer: ResizeObserver,
    dark: Option<MediaQueryList>,
    again: Closure<dyn FnMut()>,
}

impl Watch {
    fn new(element: &Element, again: impl FnMut() + 'static) -> Option<Watch> {
        let again = Closure::<dyn FnMut()>::new(again);
        let told = again.as_ref().unchecked_ref();
        let observer = ResizeObserver::new(told).ok()?;
        observer.observe(element);
        let dark = window().match_media("(prefers-color-scheme: dark)").ok()?;
        if let Some(dark) = &dark {
            let _ = dark.add_event_listener_with_callback("change", told);
        }
        Some(Watch {
            observer,
            dark,
            again,
        })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.observer.disconnect();
        if let Some(dark) = &self.dark {
            let told = self.again.as_ref().unchecked_ref();
            let _ = dark.remove_event_listener_with_callback("change", told);
        }
    }
}

/// Tells whether an element is on the screen, or within half a screen of
/// it. Dropped with the panel.
struct Sight {
    observer: IntersectionObserver,
    _told: Closure<dyn FnMut(js_sys::Array)>,
}

impl Sight {
    fn new(element: &Element, tell: impl Fn(bool) + 'static) -> Option<Sight> {
        let told = Closure::<dyn FnMut(js_sys::Array)>::new(move |entries: js_sys::Array| {
            let last = entries.pop().dyn_into::<IntersectionObserverEntry>();
            if let Ok(last) = last {
                tell(last.is_intersecting());
            }
        });
        let how = IntersectionObserverInit::new();
        how.set_root_margin("50% 0px");
        let on = told.as_ref().unchecked_ref();
        let observer = IntersectionObserver::new_with_options(on, &how).ok()?;
        observer.observe(element);
        Some(Sight {
            observer,
            _told: told,
        })
    }
}

impl Drop for Sight {
    fn drop(&mut self) {
        self.observer.disconnect();
    }
}

/// What a panel draws with, and the last it was given.
#[derive(Default)]
struct Drawn {
    visual: Option<Box<dyn Visual>>,
    last: Option<Rc<Frame>>,
}

impl Drawn {
    fn show(&mut self, frame: Rc<Frame>) {
        if let Some(visual) = &mut self.visual {
            visual.show(&frame);
        }
        self.last = Some(frame);
    }
}

/// A panel moved or stretched: where the pointer went down, and where
/// every panel was.
#[derive(Clone)]
struct Held {
    x: f64,
    y: f64,
    /// The width of a column of the grid, its gap with it.
    column: f64,
    stretched: bool,
    places: Vec<(String, Place)>,
}

#[component]
pub(crate) fn Shows(id: String, here: Here) -> impl IntoView {
    let id = StoredValue::new(id);
    let panel = Memo::new(move |_| {
        here.board
            .with(|b| b.panels.iter().find(|p| p.id == id.get_value()).cloned())
    });
    let of = move |read: fn(&Panel) -> String| panel.with(|p| p.as_ref().map(read));
    let says = RwSignal::new(Says::Waits);
    let had = RwSignal::new(Vec::<Column>::new());
    // The rows drawn, where there were more.
    let cut = RwSignal::new(None::<usize>);
    let element = NodeRef::<Div>::new();
    let section = NodeRef::<Section>::new();
    let drawn: Rc<RefCell<Drawn>> = Rc::default();
    let open = StoredValue::new_local(None::<Open>);
    let watch = StoredValue::new_local(None::<Watch>);
    let sight = StoredValue::new_local(None::<Sight>);
    let seen = StoredValue::new(true);
    Effect::new(move |_| {
        let Some(section) = section.get() else {
            return;
        };
        sight.set_value(Sight::new(&section, move |now| {
            let _ = seen.try_set_value(now);
            let _ = open.try_with_value(|open| {
                if let Some(open) = open {
                    open.seen(now);
                }
            });
        }));
    });

    // The visual, made again where the editor chose another, or told it
    // something else.
    let drawing = Memo::new(move |_| panel.get().map(|p| (p.visual, p.options)));
    let made = drawn.clone();
    Effect::new(move |_| {
        let (Some(element), Some((name, options))) = (element.get(), drawing.get()) else {
            return;
        };
        let kind = here
            .site
            .with_value(|s| s.visuals.iter().find(|k| k.name == name).cloned());
        watch.set_value(None);
        made.borrow_mut().visual = None;
        element.set_text_content(None);
        let Some(kind) = kind else {
            says.set(Says::Fails(format!(
                "This dashboard has no visual named `{name}`"
            )));
            return;
        };
        let act = Rc::new(move |act: Act| {
            if let Act::Range { from_ms, to_ms } = act {
                here.range.set(Range::Between { from_ms, to_ms });
            }
        });
        let visual = (kind.make)(Host {
            element: element.clone().into(),
            options,
            act,
        });
        let last = {
            let mut drawn = made.borrow_mut();
            drawn.visual = Some(visual);
            drawn.last.clone()
        };
        if let Some(last) = last {
            made.borrow_mut().show(last);
            says.set(Says::Drawn);
        }
        let again = made.clone();
        watch.set_value(Watch::new(&element, move || {
            if let Ok(mut drawn) = again.try_borrow_mut() {
                if let Some(visual) = &mut drawn.visual {
                    visual.again();
                }
            }
        }));
    });

    // The query, asked again where it, its units, or what it is asked of
    // is another.
    let asked = Memo::new(move |_| panel.get().map(|p| (p.query, p.units, p.place.w, p.rows)));
    let told = drawn.clone();
    Effect::new(move |_| {
        let Some((sql, units, wide, rows)) = asked.get() else {
            return;
        };
        let ask = Ask {
            sql,
            range: here.range.get(),
            // As many as its width shows apart.
            points: 25 * wide,
            variables: here.values.get(),
            rows: rows.unwrap_or_else(query::rows),
        };
        let drawn = told.clone();
        let told = move |result: Result<Frame, String>| {
            let now = match result {
                Err(why) => Says::Fails(why),
                Ok(frame) => {
                    let short = frame.is_cut().then(|| frame.rows());
                    if cut.with_untracked(|c| *c != short) {
                        cut.set(short);
                    }
                    let columns = columns(&frame);
                    if had.with_untracked(|h| *h != columns) {
                        had.set(columns);
                    }
                    if frame.rows() == 0 {
                        drawn.borrow_mut().last = None;
                        Says::Nothing
                    } else {
                        let mut drawn = drawn.borrow_mut();
                        drawn.show(Rc::new(frame.with_units(&units)));
                        match drawn.visual {
                            Some(_) => Says::Drawn,
                            None => return,
                        }
                    }
                }
            };
            if says.with_untracked(|s| *s != now) {
                says.set(now);
            }
        };
        let every_ms = here.board.with_untracked(|b| b.every_ms);
        let live = here.site.with_value(|s| s.live.clone());
        let opened = live.open(ask, every_ms, told);
        opened.seen(seen.get_value());
        open.set_value(Some(opened));
    });

    // The names of tokens came: what names them is written again.
    let named = drawn;
    Effect::new(move |_| {
        here.named.track();
        if let Ok(mut drawn) = named.try_borrow_mut() {
            if let Some(last) = drawn.last.clone() {
                drawn.show(last);
            }
        }
    });

    let held = StoredValue::new(None::<Held>);
    let takes = move |e: PointerEvent, stretched: bool| {
        let (true, Some(section)) = (here.editing.get_untracked(), section.get_untracked()) else {
            return;
        };
        // A press on a button of the bar is the button's.
        let on = e.target().and_then(|t| t.dyn_into::<Element>().ok());
        if on.is_some_and(|t| t.closest("button").ok().flatten().is_some()) {
            return;
        }
        let wide = panel.with_untracked(|p| p.as_ref().map_or(1, |p| p.place.w));
        let place = |p: &Panel| (p.id.clone(), p.place);
        held.set_value(Some(Held {
            x: e.client_x().into(),
            y: e.client_y().into(),
            column: (f64::from(section.offset_width()) + GAP) / f64::from(wide),
            stretched,
            places: here
                .board
                .with_untracked(|b| b.panels.iter().map(place).collect()),
        }));
        let taken = e
            .current_target()
            .and_then(|t| t.dyn_into::<Element>().ok());
        if let Some(taken) = taken {
            let _ = taken.set_pointer_capture(e.pointer_id());
        }
        e.prevent_default();
    };
    let moves = move |e: PointerEvent| {
        let Some(held) = held.get_value() else {
            return;
        };
        let right = ((f64::from(e.client_x()) - held.x) / held.column).round() as i64;
        let down = ((f64::from(e.client_y()) - held.y) / ROW).round() as i64;
        let id = id.get_value();
        here.board.update(|b| {
            for (p, (_, place)) in b.panels.iter_mut().zip(&held.places) {
                p.place = *place;
            }
            let Some(p) = b.panels.iter_mut().find(|p| p.id == id) else {
                return;
            };
            let to = |from: u32, by: i64, least: i64, most: u32| {
                (i64::from(from) + by).clamp(least, i64::from(most).max(least)) as u32
            };
            if held.stretched {
                p.place.w = to(p.place.w, right, 2, COLUMNS - p.place.x);
                p.place.h = to(p.place.h, down, 2, 40);
            } else {
                p.place.x = to(p.place.x, right, 0, COLUMNS - p.place.w);
                p.place.y = to(p.place.y, down, 0, 1_000);
            }
            settle(&mut b.panels, Some(&id));
        });
    };
    let lets_go = move |_: PointerEvent| held.set_value(None);
    // One under another, as a narrow screen shows them: past the next.
    let steps = move |up: bool| {
        let id = id.get_value();
        here.board.update(|b| {
            let mut order: Vec<usize> = (0..b.panels.len()).collect();
            order.sort_by_key(|i| (b.panels[*i].place.y, b.panels[*i].place.x));
            let Some(at) = order.iter().position(|i| b.panels[*i].id == id) else {
                return;
            };
            let other = if up { at.checked_sub(1) } else { Some(at + 1) };
            let Some(other) = other.and_then(|o| order.get(o)).copied() else {
                return;
            };
            let (one, other) = (order[at], other);
            let (a, b_) = (b.panels[one].place, b.panels[other].place);
            (b.panels[one].place.x, b.panels[one].place.y) = (b_.x, b_.y);
            (b.panels[other].place.x, b.panels[other].place.y) = (a.x, a.y);
            settle(&mut b.panels, Some(&id));
        });
    };
    let twin = move |_| {
        let id = id.get_value();
        here.board.update(|b| {
            let Some(mut p) = b.panels.iter().find(|p| p.id == id).cloned() else {
                return;
            };
            p.id = b.free_id();
            p.place.y += p.place.h;
            let twin = p.id.clone();
            b.panels.push(p);
            settle(&mut b.panels, Some(&twin));
        });
    };
    let goes = move |_| {
        here.sheet.set(None);
        let id = id.get_value();
        here.board.update(|b| {
            b.panels.retain(|p| p.id != id);
            settle(&mut b.panels, None);
        });
    };
    let edits = move |_| here.sheet.set(Some(Sheet::Panel(id.get_value())));
    let edited = Memo::new(move |_| here.sheet.get() == Some(Sheet::Panel(id.get_value())));

    let grid = move || {
        let place = panel.with(|p| p.as_ref().map(|p| p.place));
        let p = place.unwrap_or(Place {
            x: 0,
            y: 0,
            w: 1,
            h: 1,
        });
        format!(
            "--x:{};--y:{};--w:{};--h:{};order:{}",
            p.x + 1,
            p.y + 1,
            p.w,
            p.h,
            p.y * COLUMNS + p.x
        )
    };
    view! {
        <section style=grid node_ref=section class:edited=edited>
            <div
                class="top"
                on:pointerdown=move |e| takes(e, false)
                on:pointermove=moves
                on:pointerup=lets_go
                on:pointercancel=lets_go
            >
                <h2>{move || of(|p| p.title.clone())}</h2>
                {move || {
                    here.editing
                        .get()
                        .then(|| {
                            view! {
                                <div class="handles">
                                    <button class="narrow" aria-label="Move up" on:click=move |_| steps(true)>
                                        "↑"
                                    </button>
                                    <button class="narrow" aria-label="Move down" on:click=move |_| steps(false)>
                                        "↓"
                                    </button>
                                    <button on:click=edits>"Edit"</button>
                                    <button on:click=twin>"Copy"</button>
                                    <button on:click=goes>"Delete"</button>
                                </div>
                            }
                        })
                }}
            </div>
            <div class="drawn" node_ref=element class:hidden=move || says.get() != Says::Drawn></div>
            {move || match says.get() {
                // A table says it beside its rows.
                Says::Drawn => {
                    let rows = cut.get().filter(|_| drawing.with(|d| {
                        d.as_ref().is_some_and(|(visual, _)| visual != "table")
                    }))?;
                    let rows = dash_visual::text::number(&rows.to_string(), "");
                    let words = format!(
                        "Only the first {rows} rows: group them in the query, or let the panel have more"
                    );
                    Some(view! { <p class="cut">{words}</p> }.into_any())
                }
                Says::Waits => Some(view! { <p class="says">"…"</p> }.into_any()),
                Says::Nothing => {
                    let words = of(|p| p.empty.clone()).filter(|w| !w.is_empty());
                    let words = words.unwrap_or_else(|| "Nothing in this stretch of time".to_string());
                    Some(view! { <p class="says">{words}</p> }.into_any())
                }
                Says::Fails(why) => Some(view! { <pre class="says bad">{why}</pre> }.into_any()),
            }}
            {move || {
                here.editing
                    .get()
                    .then(|| {
                        view! {
                            <div
                                class="stretch"
                                title="Drag to stretch"
                                on:pointerdown=move |e| takes(e, true)
                                on:pointermove=moves
                                on:pointerup=lets_go
                                on:pointercancel=lets_go
                            ></div>
                        }
                    })
            }}
        </section>
        {move || {
            edited
                .get()
                .then(|| view! { <EditPanel id=id.get_value() here=here had=had says=says/> })
        }}
    }
}
