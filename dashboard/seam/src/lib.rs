//! What the made-up build adds: [`Tides`], a source whose table the public
//! crates never heard of, and a board on it that names a visual of the
//! build's browser half.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use dash_model::event::Event;
use dash_model::table::{Column, Kind, Table};
use dash_server::{Parts, Site};
use dash_store::{now, Source, Store};
use serde_json::json;

/// The build's parts: the public ones, its source and its board.
pub fn parts(site: Site) -> Parts {
    Parts::public(site)
        .source(Tides)
        .board("tides", include_str!("../tides.board.json"))
}

/// A made-up source: a tide, twice a second.
pub struct Tides;

fn table() -> Table {
    let column = |name: &str, kind| Column {
        name: name.to_string(),
        kind,
        unit: String::new(),
        about: String::new(),
    };
    Table {
        name: "tides".to_string(),
        about: "A made-up tide.".to_string(),
        columns: vec![column("port", Kind::Text), column("height", Kind::F64)],
    }
}

impl Source for Tides {
    fn run(self: Box<Self>, store: Store) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(async move {
            if let Err(why) = store.announce(&table()) {
                eprintln!("{why}");
                return;
            }
            let run = now().to_string();
            let mut n = 0;
            loop {
                n += 1;
                let height = (n as f64 / 20.0).sin();
                let row = json!({"port": "north", "height": height});
                let rows = row.as_object().cloned().into_iter().collect();
                let event = Event {
                    n,
                    at: now(),
                    rows: [("tides".to_string(), rows)].into(),
                };
                store.put("sea", &run, &event);
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        })
    }
}
