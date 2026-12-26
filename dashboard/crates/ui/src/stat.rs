//! `stat`: the first row of a result, each column a number to be read from
//! afar.

use std::rc::Rc;

use dash_visual::{Frame, Host, Kind, Visual};
use web_sys::Element;

pub(crate) const KIND: Kind = Kind {
    name: "stat",
    label: "Numbers",
    about: "The first row, each column large under its name.",
    options: &[],
    make: |host| Box::new(Stat { host }),
};

struct Stat {
    host: Host,
}

impl Visual for Stat {
    fn show(&mut self, frame: &Rc<Frame>) {
        let Some(page) = web_sys::window().and_then(|w| w.document()) else {
            return;
        };
        let make = |tag: &str, words: &str, of: &Element| {
            let made = page.create_element(tag).ok()?;
            made.set_text_content(Some(words));
            of.append_child(&made).ok()?;
            Some(made)
        };
        self.host.element.set_text_content(None);
        let Some(list) = make("dl", "", &self.host.element) else {
            return;
        };
        list.set_class_name("stat");
        for c in 0..frame.columns() {
            let value = frame.text(c, 0);
            if let Some(one) = make("div", "", &list) {
                make("dt", &frame.name(c).replace('_', " "), &one);
                make("dd", if value.is_empty() { "–" } else { &value }, &one);
            }
        }
    }
}
