//! **The events, over their port**: a reader that comes is told what the
//! router is and what it did, each row in a table the hello announced.

mod world;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use world::*;

/// The port of the events, as the log says it.
fn events_port(s: &Service) -> u16 {
    let line = s.lines.of("listening").pop().expect("it listens");
    let line: Value = serde_json::from_str(&line).expect("reads");
    let port = line["events_port"].as_u64().expect("the events' port");
    u16::try_from(port).expect("a port")
}

/// The rows told, by table.
type Rows = BTreeMap<String, Vec<Value>>;

/// The hello, and every row told until they are `enough`: what a test looks
/// for is among them, however late the router tells it.
fn read(port: u16, enough: impl Fn(&Rows) -> bool) -> (Value, Rows) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connects");
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .expect("a timeout");
    write!(stream, "GET /events HTTP/1.1\r\nhost: x\r\n\r\n").expect("asks");
    let lines = BufReader::new(stream).lines();
    let mut lines = lines
        .map(|l| l.expect("a line"))
        .skip_while(|l| !l.is_empty())
        .skip(1)
        .map(|l| serde_json::from_str::<Value>(&l).expect("a line is JSON"));
    let hello = lines.next().expect("the hello")["hello"].clone();
    let mut rows = Rows::new();
    let until = Instant::now() + Duration::from_secs(30);
    for line in lines {
        for (table, new) in line["rows"].as_object().into_iter().flatten() {
            let new = new.as_array().expect("rows").iter().cloned();
            rows.entry(table.clone()).or_default().extend(new);
        }
        if enough(&rows) {
            return (hello, rows);
        }
        assert!(Instant::now() < until, "only {rows:?}");
    }
    panic!("the stream ended");
}

/// **A reader is told what the router is, quotes and builds**, and every
/// row is of a table and of columns the hello announced; a quote's slot is
/// the one its answer says.
#[test]
fn a_reader_is_told_what_the_router_is_and_did() {
    let one = pool("one", coin("one"), SOL, [1_000 * E9, 1_000 * E9], 30);
    let env = [("DAD_ROUTER_LISTEN_EVENTS", "127.0.0.1:0")];
    let s = service(vec![one], &env);
    let pair = json!({
        "inputMint": SOL.to_string(),
        "outputMint": coin("one").to_string(),
        "amount": "1000000000",
        "userPublicKey": WALLET.to_string(),
    });
    let built = post(s.api, "/swap-instructions", &pair);
    let path = format!(
        "/quote?inputMint={SOL}&outputMint={}&amount=1000000000",
        coin("one")
    );
    let quoted: Value = serde_json::from_str(&get(s.api, &path).1).expect("a quote");
    let asked = [
        "quotes",
        "steps",
        "builds",
        "runs",
        "readiness",
        "venues",
        "programs",
        "metrics",
    ];
    // The build left a row of quotes too: the one of the quote asked is told
    // after it, and may come later than a row of every table.
    let its = |q: &&Value| q["quote_id"] == quoted["quoteId"];
    let (hello, rows) = read(events_port(&s), |rows| {
        let has = |t: &&str| rows.get(*t).is_some_and(|r| !r.is_empty());
        asked.iter().all(has) && rows["quotes"].iter().any(|q| its(&q))
    });

    let mut columns = BTreeMap::<&str, BTreeSet<&str>>::new();
    for table in hello["tables"].as_array().expect("tables") {
        let of = table["columns"].as_array().expect("columns").iter();
        let of = of.map(|c| c["name"].as_str().expect("a name")).collect();
        columns.insert(table["name"].as_str().expect("a name"), of);
    }
    for (table, rows) in &rows {
        for (name, _) in rows.iter().flat_map(|r| r.as_object().expect("a row")) {
            assert!(columns[&**table].contains(&**name), "{table}.{name}");
        }
    }
    let quote = rows["quotes"].iter().find(its).expect("the quote asked");
    assert_eq!(quote["slot"], quoted["contextSlot"]);
    assert_eq!(rows["builds"][0]["status"], built.status);
    assert_eq!(rows["runs"][0]["version"], env!("CARGO_PKG_VERSION"));
    let ready = rows["readiness"].last().expect("a verdict");
    assert_eq!(ready["ready"], true, "{ready}");
    let venues = rows["venues"].iter().map(|v| v["venue"].as_str());
    let venues: BTreeSet<_> = venues.collect();
    assert_eq!(rows["runs"][0]["venues"], venues.len());
}

/// **What is refused with no search is said too**: a router not ready keeps
/// no record of a request, and its events say how many it turned away.
#[test]
fn a_reader_is_told_what_was_turned_away() {
    let env = [("DAD_ROUTER_LISTEN_EVENTS", "127.0.0.1:0")];
    let s = start(kit(), Vec::new(), &env, None, false);
    assert!(until(|| get(s.api, "/ready").1.contains("\"memory\"")));
    let path = format!("/quote?inputMint={SOL}&outputMint={}&amount=1", coin("one"));
    for _ in 0..3 {
        assert_eq!(get(s.api, &path).0, 503);
    }
    // One reader to the end: the router has room for a few, and learns that
    // one has gone only when it next writes to it.
    let all = |rows: &Rows| -> u64 {
        let away = rows.get("turned_away").into_iter().flatten();
        away.filter_map(|r| r["requests"].as_u64()).sum()
    };
    let (_, rows) = read(events_port(&s), |rows| all(rows) >= 3);
    assert_eq!(all(&rows), 3, "{rows:?}");
    let codes = get(s.api, &path).1;
    let first = serde_json::from_str::<Value>(&codes).expect("reads")["codes"][0].clone();
    let first = first.as_str().expect("a code");
    let said = rows["turned_away"][0]["code"].as_str().expect("a code");
    assert_eq!(first.split(':').next(), Some(said));
}

/// **No quote waits for a reader that stopped**: one that asked for the
/// events and reads none of them, and every quote is answered.
#[test]
fn a_stopped_reader_refuses_no_quote() {
    let one = pool("one", coin("one"), SOL, [1_000 * E9, 1_000 * E9], 30);
    let env = [("DAD_ROUTER_LISTEN_EVENTS", "127.0.0.1:0")];
    let s = service(vec![one], &env);
    let mut stopped = TcpStream::connect(("127.0.0.1", events_port(&s))).expect("connects");
    write!(stopped, "GET /events HTTP/1.1\r\nhost: x\r\n\r\n").expect("asks");
    for amount in 1..=300u64 {
        let path = format!(
            "/quote?inputMint={SOL}&outputMint={}&amount={}",
            coin("one"),
            amount * 1_000_000
        );
        let (status, body) = get(s.api, &path);
        assert_eq!(status, 200, "{body}");
    }
    // Its stream is still open, unread.
    stopped.set_nonblocking(true).expect("a socket");
    assert!(stopped.peek(&mut [0u8; 1]).is_ok_and(|n| n == 1));
}
