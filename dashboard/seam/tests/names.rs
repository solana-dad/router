//! **What a page writes has its name, however many tokens the store has**:
//! what the browser asks, answered by a store of more than any page takes.

use dash_model::event::Event;
use dash_model::Map;
use dash_store::{now, Limits, Store};
use dash_visual::{names, Frame};
use serde_json::json;

/// More tokens than an answer of names has rows.
const TOKENS: usize = 25_000;

fn address(n: usize) -> String {
    format!("{n:0>40}")
}

#[tokio::test]
async fn every_venue_and_every_token_written_has_its_name_in_a_large_store() {
    let store = Store::open(Limits::default()).expect("opens");
    let put = |n: u64, table: &str, rows: Vec<serde_json::Value>| {
        let rows: Vec<Map> = (rows.into_iter())
            .filter_map(|r| r.as_object().cloned())
            .collect();
        let rows = [(table.to_string(), rows)].into();
        store.put("main", "a", &Event { n, at: now(), rows });
    };
    // The last two have one symbol.
    let symbol = |n: usize| format!("T{}", n.min(TOKENS - 2));
    let token = |n| json!({"mint": address(n), "symbol": symbol(n), "name": "A token"});
    put(1, "tokens", (0..TOKENS).map(token).collect());
    let venue = |n| json!({"venue": format!("Tide{n}"), "label": format!("Tide {n}")});
    put(2, "venues", (0..100).map(venue).collect());

    // A page writes a few, then is told their names.
    for n in [0, TOKENS / 2, TOKENS - 1] {
        assert!(names::mint(&address(n)).contains('…'), "not read yet");
    }
    let asks = [names::venues(), names::tokens().expect("asks")];
    for ask in asks {
        let answer = store.query(&ask).await.expect("answers");
        names::take(&Frame::new(answer.schema, answer.batches));
    }
    for n in 0..100 {
        assert_eq!(names::venue(&format!("Tide{n}")), format!("Tide {n}"));
    }
    assert_eq!(names::mint(&address(0)), "T0");
    assert_eq!(names::mint(&address(TOKENS / 2)), "T12500");
    assert_eq!(names::mint(&address(TOKENS - 1)), "T24998 (0000…4999)");
}
