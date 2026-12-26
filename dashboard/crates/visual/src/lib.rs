//! **What draws a panel.** A [`Kind`] is a visual a build has: its name in
//! a board's file, the options it takes, and what makes one. The pages
//! make it once for a panel, in an element of theirs, and hand it each new
//! result; everything inside that element is the visual's.
//!
//! The pages know no visual by name, and a visual knows no page: the two
//! are written apart, and a build adds a visual of its own to the list.

mod frame;
pub mod names;
pub mod text;

use std::rc::Rc;

use dash_model::Map;
use web_sys::HtmlElement;

pub use frame::Frame;

/// **A visual a build has.**
#[derive(Clone)]
pub struct Kind {
    /// Its name in a board's file (`table`).
    pub name: &'static str,
    /// Its name for people, and what it is good for: the editor shows both.
    pub label: &'static str,
    pub about: &'static str,
    /// The options it reads: the editor makes its form of them. One it is
    /// given and does not list is kept in the file and passed over.
    pub options: &'static [Opt],
    pub make: fn(Host) -> Box<dyn Visual>,
}

/// An option of a visual.
#[derive(Debug, Clone, Copy)]
pub struct Opt {
    pub name: &'static str,
    pub label: &'static str,
    pub about: &'static str,
    pub kind: OptKind,
}

/// What an option holds, and so how it is asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum OptKind {
    Text,
    Number,
    Switch,
    /// One of these words, the first unless said.
    Choice(&'static [&'static str]),
    /// The name of a column of the result.
    Column,
    /// Names of columns, a JSON list.
    Columns,
}

/// **Where a visual lives**: its element, its options, and how it asks
/// something of the board.
#[derive(Clone)]
pub struct Host {
    /// Empty, sized by the grid; the visual fills it and never sizes it.
    pub element: HtmlElement,
    pub options: Map,
    pub act: Rc<dyn Fn(Act)>,
}

impl Host {
    /// A word among the options.
    pub fn word(&self, name: &str) -> Option<&str> {
        self.options.get(name).and_then(|v| v.as_str())
    }
}

/// What a visual asks of its board.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Act {
    /// Show this stretch of time, in Unix milliseconds.
    Range { from_ms: i64, to_ms: i64 },
}

/// **One visual, in one panel.** It is dropped with its panel.
pub trait Visual {
    /// Draws `frame`, in place of what it drew. An empty result is the
    /// page's to say: a visual is handed one row at least.
    fn show(&mut self, frame: &Rc<Frame>);

    /// The element has another size, or the colours changed: draw the same
    /// again. What the browser lays out by itself needs nothing.
    fn again(&mut self) {}
}

/// **A colour of the page**, by the name of its CSS variable without the
/// dashes: `text`, `faint`, `line`, `panel`, `accent`, `good`, `bad`, and
/// `series-1` to `series-6`. Read when drawing: the page may turn from dark
/// to light.
pub fn colour(name: &str) -> String {
    let window = web_sys::window();
    let root = window
        .as_ref()
        .and_then(web_sys::Window::document)
        .and_then(|d| d.document_element());
    window
        .zip(root)
        .and_then(|(w, root)| w.get_computed_style(&root).ok().flatten())
        .and_then(|style| style.get_property_value(&format!("--{name}")).ok())
        .map(|c| c.trim().to_string())
        .unwrap_or_default()
}
