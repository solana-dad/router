//! The made-up build's browser half: `gauge`, a visual of its own, and a
//! page that is no board.

use std::rc::Rc;

use dash_ui::{Page, Parts, Site};
use dash_visual::{Frame, Host, Kind, Visual};
use leptos::prelude::*;

fn main() {
    dash_ui::run(Parts::public().visual(GAUGE).page(ABOUT));
}

const GAUGE: Kind = Kind {
    name: "gauge",
    label: "Gauge",
    about: "The first number of the result, from -1 to 1, as a bar.",
    options: &[],
    make: |host| Box::new(Gauge(host)),
};

struct Gauge(Host);

impl Visual for Gauge {
    fn show(&mut self, frame: &Rc<Frame>) {
        let part = (frame.number(0, 0).unwrap_or(0.0) + 1.0) * 50.0;
        let style = format!("height:100%;background:var(--accent);width:{part:.0}%");
        let element = &self.0.element;
        element.set_text_content(None);
        if let Some(page) = element.owner_document() {
            if let Ok(bar) = page.create_element("div") {
                let _ = bar.set_attribute("style", &style);
                let _ = element.append_child(&bar);
            }
        }
    }
}

const ABOUT: Page = Page {
    name: "about",
    title: "About the tides",
    view: |site: Rc<Site>| {
        let visuals = site.visuals.len();
        view! { <p class="note">{format!("A page of the build, among {visuals} visuals.")}</p> }
            .into_any()
    },
};
