//! **The dashboard's pages.** [`run`] starts them in the browser with a
//! build's [`Parts`]: its visuals and its pages, beside the public ones.
//!
//! ```no_run
//! dash_ui::run(dash_ui::Parts::public());
//! ```

mod address;
mod board;
mod edit;
mod live;
mod panel;
mod shell;
mod stat;
mod table;

use std::rc::Rc;

use dash_visual::Kind;
use leptos::prelude::AnyView;

/// **What a build's pages are made of.**
pub struct Parts {
    /// The visuals a panel may name.
    pub visuals: Vec<Kind>,
    /// Pages that are no board, listed after them.
    pub pages: Vec<Page>,
}

/// A page of a build: code, where a board is not enough.
#[derive(Clone, Copy)]
pub struct Page {
    /// Its address: `#/page/<name>`.
    pub name: &'static str,
    pub title: &'static str,
    pub view: fn(Rc<Site>) -> AnyView,
}

/// What a page is given: the visuals there are, and the server's live
/// queries.
pub struct Site {
    pub visuals: Vec<Kind>,
    pub pages: Vec<Page>,
    pub live: live::Live,
}

pub use live::{Live, Open};

impl Parts {
    /// The public visuals, and no page but the boards.
    pub fn public() -> Parts {
        let mut visuals = vec![table::KIND, stat::KIND];
        visuals.extend(dash_render::kinds());
        Parts {
            visuals,
            pages: Vec::new(),
        }
    }

    /// Adds a visual: of two of one name, the one added last is used.
    #[must_use]
    pub fn visual(mut self, kind: Kind) -> Parts {
        self.visuals.retain(|k| k.name != kind.name);
        self.visuals.push(kind);
        self
    }

    #[must_use]
    pub fn page(mut self, page: Page) -> Parts {
        self.pages.push(page);
        self
    }
}

/// **Starts the pages**: the `main` of a build's browser half.
pub fn run(parts: Parts) {
    let site = Rc::new(Site {
        visuals: parts.visuals,
        pages: parts.pages,
        live: Live::connect(),
    });
    leptos::mount::mount_to_body(move || shell::shell(site));
}
