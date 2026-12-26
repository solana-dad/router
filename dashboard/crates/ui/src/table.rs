//! `table`: the rows as they come, each value written by its unit.

use std::cell::Cell;
use std::rc::Rc;

use dash_visual::{text, Frame, Host, Kind, Opt, OptKind, Visual};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use web_sys::{Document, Element, Event};

pub(crate) const KIND: Kind = Kind {
    name: "table",
    label: "Table",
    about: "The rows as they come: for looking up, and for what no drawing says.",
    options: &[
        Opt {
            name: "bar",
            label: "Bars",
            about: "A column of numbers with a bar beside each, as long as it is large.",
            kind: OptKind::Column,
        },
        Opt {
            name: "cards",
            label: "Cards where it is narrow",
            about: "On a phone, a card for each row with every value and its name, where the \
                    columns do not fit.",
            kind: OptKind::Switch,
        },
        Opt {
            name: "good",
            label: "Good word",
            about: "The word that is written in the colour of what goes well.",
            kind: OptKind::Text,
        },
    ],
    make: |host| Box::new(Table::new(host)),
};

/// The rows shown at most: a page of more is no table to read.
const ROWS: usize = 500;

/// Longer than this, a column of words is let break into lines.
const LINE: usize = 40;

/// How long a copy is said, in milliseconds.
const SAID_MS: u32 = 1_500;

thread_local! {
    static ROUTERS: Cell<usize> = const { Cell::new(0) };
}

/// Takes how many routers there are: where there is one, no row says which.
/// Whether that changed.
pub(crate) fn routers(count: usize) -> bool {
    (ROUTERS.replace(count) > 1) != (count > 1)
}

struct Table {
    host: Host,
    page: Document,
    scroll: Element,
    table: Element,
    head: Element,
    body: Element,
    /// Said under the rows where there are more.
    more: Element,
    last: Option<Rc<Frame>>,
    /// Kept while the page may call them.
    moved: Closure<dyn FnMut()>,
    _pressed: Closure<dyn FnMut(Event)>,
}

fn child(page: &Document, of: &Element, tag: &str) -> Element {
    let made = page
        .create_element(tag)
        .unwrap_or_else(|_| unreachable!("a page makes a {tag}"));
    let _ = of.append_child(&made);
    made
}

/// The `at`-th child of `of`, made where it is not there.
fn nth(page: &Document, of: &Element, at: usize, tag: &str) -> Element {
    let there = of.children().item(at as u32);
    there.unwrap_or_else(|| child(page, of, tag))
}

/// Lets go of the children of `of` past the first `kept`.
fn keep(of: &Element, kept: usize) {
    while of.child_element_count() as usize > kept {
        match of.last_element_child() {
            Some(last) => last.remove(),
            None => return,
        }
    }
}

/// Sets an attribute, or takes it away where `value` is empty.
fn set(of: &Element, name: &str, value: &str) {
    if value.is_empty() {
        if of.has_attribute(name) {
            let _ = of.remove_attribute(name);
        }
    } else if of.get_attribute(name).as_deref() != Some(value) {
        let _ = of.set_attribute(name, value);
    }
}

fn say(of: &Element, text: &str) {
    if of.text_content().as_deref() != Some(text) {
        of.set_text_content(Some(text));
    }
}

/// Tells the panel where its table goes on past what is seen.
fn goes_on(host: &Element, scroll: &Element) {
    let right = scroll.scroll_width() - scroll.client_width() - scroll.scroll_left() > 1;
    let _ = host.class_list().toggle_with_force("goes-on", right);
}

/// Copies what a cell holds whole, and says so in its panel.
fn copy(host: &Element, e: &Event) {
    let cell = (e.target())
        .and_then(|t| t.dyn_into::<Element>().ok())
        .and_then(|t| t.closest("td[data-copy]").ok().flatten());
    let (Some(cell), Some(window)) = (cell, web_sys::window()) else {
        return;
    };
    let Some(whole) = cell.get_attribute("data-copy") else {
        return;
    };
    let _ = window.navigator().clipboard().write_text(&whole);
    set(host, "data-said", &format!("Copied {whole}"));
    let host = host.clone();
    gloo_timers::callback::Timeout::new(SAID_MS, move || set(&host, "data-said", "")).forget();
}

impl Table {
    fn new(host: Host) -> Table {
        let page = web_sys::window()
            .and_then(|w| w.document())
            .unwrap_or_else(|| unreachable!("a visual lives in a page"));
        let scroll = child(&page, &host.element, "div");
        set(&scroll, "class", "table");
        let table = child(&page, &scroll, "table");
        let thead = child(&page, &table, "thead");
        let head = child(&page, &thead, "tr");
        let body = child(&page, &table, "tbody");
        let more = child(&page, &scroll, "p");

        let (panel, scrolled): (Element, _) = (host.element.clone().into(), scroll.clone());
        let on = panel.clone();
        let moved = Closure::<dyn FnMut()>::new(move || goes_on(&on, &scrolled));
        let _ = scroll.add_event_listener_with_callback("scroll", moved.as_ref().unchecked_ref());
        let pressed = Closure::<dyn FnMut(Event)>::new(move |e| copy(&panel, &e));
        let _ = body.add_event_listener_with_callback("click", pressed.as_ref().unchecked_ref());
        Table {
            host,
            page,
            scroll,
            table,
            head,
            body,
            more,
            last: None,
            moved,
            _pressed: pressed,
        }
    }

    /// Lays the rows out as cards where the columns have no room, and tells
    /// the panel where they go on.
    fn fit(&self) {
        if self.host.options.get("cards") == Some(&true.into()) {
            // Measured as a table, the place of who reads on kept.
            let at = self.scroll.scroll_top();
            set(&self.table, "class", "");
            if self.scroll.scroll_width() - self.scroll.client_width() > 1 {
                set(&self.table, "class", "cards");
            }
            if self.scroll.scroll_top() != at {
                self.scroll.set_scroll_top(at);
            }
        }
        goes_on(&self.host.element, &self.scroll);
    }

    /// The class of a column: a number, words that take lines, or none.
    fn class(frame: &Frame, column: usize, rows: usize) -> &'static str {
        if frame.is_number(column) {
            return "number";
        }
        let long = |r| frame.unit(column).is_empty() && frame.text(column, r).len() > LINE;
        if (0..rows).any(long) {
            "words"
        } else {
            ""
        }
    }
}

impl Drop for Table {
    fn drop(&mut self) {
        let on = self.moved.as_ref().unchecked_ref();
        let _ = self
            .scroll
            .remove_event_listener_with_callback("scroll", on);
        // What is drawn next in its place may not go on to the right.
        let _ = self.host.element.class_list().remove_1("goes-on");
    }
}

impl Visual for Table {
    fn show(&mut self, frame: &Rc<Frame>) {
        self.last = Some(frame.clone());
        let rows = frame.rows().min(ROWS);
        let alone = ROUTERS.get() < 2;
        let columns: Vec<(usize, &str, String)> = (0..frame.columns())
            .filter(|c| *c == 0 || !alone || frame.name(*c) != "router")
            .map(|c| {
                let name = frame.name(c).replace('_', " ");
                (c, Table::class(frame, c, rows), name)
            })
            .collect();
        let bar = self.host.word("bar").and_then(|c| frame.find(c));
        for (at, (_, class, name)) in columns.iter().enumerate() {
            let cell = nth(&self.page, &self.head, at, "th");
            say(&cell, name);
            set(&cell, "class", class);
        }
        keep(&self.head, columns.len());
        let (most, long) = bar.map_or((0.0, 0), |c| {
            let values = (0..frame.rows()).filter_map(|r| frame.number(c, r));
            let long = (0..rows).map(|r| frame.text(c, r).chars().count()).max();
            (values.fold(0.0, f64::max), long.unwrap_or(0))
        });
        // Rows of a table with few of them share its room, up to a height;
        // the numbers beside a bar are all as wide as the longest.
        let sizes = format!("--rows:{};--long:{long}ch", rows + 1);
        set(&self.table, "style", &sizes);
        let good = self.host.word("good");
        for r in 0..rows {
            let row = nth(&self.page, &self.body, r, "tr");
            for (at, (c, class, name)) in columns.iter().enumerate() {
                let c = *c;
                let cell = nth(&self.page, &row, at, "td");
                let text = frame.text(c, r);
                // What a card says before the value, where there is one.
                let name = if text.is_empty() { "" } else { name };
                set(&cell, "data-name", name);
                set(&cell, "title", &frame.more(c, r).unwrap_or_default());
                let copied = if frame.is_name(c) {
                    frame.plain(c, r)
                } else {
                    String::new()
                };
                set(&cell, "data-copy", &copied);
                if bar == Some(c) {
                    // The bar has a room of its own, as wide in every row,
                    // and the number stands after it.
                    set(&cell, "class", "part");
                    let track = nth(&self.page, &cell, 0, "i");
                    let part = frame.number(c, r).filter(|_| most > 0.0);
                    let part = part.map_or(0.0, |v| (v / most * 100.0).max(0.0));
                    set(&track, "style", &format!("--part:{part:.1}%"));
                    let number = nth(&self.page, &cell, 1, "b");
                    say(&number, &text);
                    continue;
                }
                say(&cell, &text);
                let word = good.is_some() && good == Some(text.as_str());
                set(&cell, "class", if word { "good" } else { class });
            }
            keep(&row, columns.len());
        }
        keep(&self.body, rows);
        let more = match (frame.rows() > rows, frame.is_cut()) {
            (false, _) => String::new(),
            (true, cut) => format!(
                "The first {rows} of {}{} rows",
                if cut { "more than " } else { "" },
                text::number(&frame.rows().to_string(), "")
            ),
        };
        say(&self.more, &more);
        self.fit();
    }

    fn again(&mut self) {
        if let Some(frame) = self.last.clone() {
            self.show(&frame);
        }
    }
}
