//! **What pages ask alike is asked once**, and what they are told changes
//! with the tables: two pages of the made-up build, on their WebSockets.

use std::time::Duration;

use dash_server::{Settings, Site};
use dash_store::Store;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

type Page = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// A page that asks each of `queries`, under a number from 1.
async fn page(at: &str, queries: &[&str]) -> Page {
    let (mut page, _) = connect_async(at).await.expect("opens");
    for (id, sql) in (1..).zip(queries) {
        let ask = json!({"sql": sql, "range": {"last_ms": 900_000}});
        let open: Value = json!({"open": {"id": id, "ask": ask, "every_ms": 250}});
        let open = Message::text(open.to_string());
        page.send(open).await.expect("asks");
    }
    page
}

/// Its next answer: the number, and the rest.
async fn told(page: &mut Page) -> (u32, Vec<u8>) {
    let next = tokio::time::timeout(Duration::from_secs(60), page.next()).await;
    match next.expect("in time").expect("open").expect("reads") {
        Message::Binary(bytes) => {
            let (id, rest) = bytes.split_first_chunk::<4>().expect("a number");
            (u32::from_le_bytes(*id), rest.to_vec())
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn two_pages_that_ask_the_same_are_told_the_same_answer() {
    let mut settings = Settings::read(["--data", "none"].map(String::from)).expect("reads");
    settings.program = env!("CARGO_BIN_EXE_dash-seam").into();
    settings.limits.query = Duration::from_secs(30);
    let store = Store::open(settings.limits.clone()).expect("opens");
    let app = dash_server::start(dash_seam::parts(Site(&[])), &settings, &store).expect("starts");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await;
    let listener = listener.expect("a port");
    let at = listener.local_addr().expect("an address");
    let at = format!("ws://{at}/api/live");
    tokio::spawn(async move { axum::serve(listener, app).await });

    // No two runs of either say the same.
    let (moves, still) = ("select random(), max(event) from tides", "select random()");
    let mut one = page(&at, &[moves, still]).await;
    let first = [told(&mut one).await, told(&mut one).await];
    assert_eq!([first[0].0, first[1].0], [1, 2], "one after another");

    let mut two = page(&at, &[moves]).await;
    for _ in 0..3 {
        let (_, second) = told(&mut two).await;
        loop {
            let (id, answer) = told(&mut one).await;
            assert_eq!(id, 1, "nothing changed what the other one says");
            if answer == second {
                break;
            }
        }
    }

    // One whose own queue is long waits in it for no answer that comes
    // meanwhile, and nobody waits for that queue.
    let endless = "select count(*) from generate_series(1, 9000000000) a (x) \
                   join generate_series(1, 9000000000) b (y) on a.x * b.y < 0";
    let mut three = page(&at, &[endless, moves]).await;
    assert_eq!(told(&mut three).await.0, 2);
    assert_eq!(told(&mut one).await.0, 1);
}
