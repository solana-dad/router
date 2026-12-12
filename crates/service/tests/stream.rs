//! **The quote stream, over its socket**: a WebSocket's subscriptions
//! quoted, and quoted again when a write reaches their route; the
//! protocol's small messages; SSE of one subscription from the query.

mod world;

use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::time::Duration;

use dad_source::SlotStatus;
use dad_testkit::accounts::Chain;
use dad_testkit::vaults::VaultsSpec;
use dad_venue::{Accounts, Held};
use serde_json::json;
use world::*;

/// 100 SOL against 10,000 dollars, then `usd` dollars.
fn sol_usd(usd: u64) -> VaultsSpec {
    pool("sol usd", SOL, USD, [100 * E9, usd * 1_000_000], 30)
}

/// **A WebSocket subscription is quoted at once, and again when a write
/// reaches its route**: its first quote is `/quote`'s body, seq 1; a write
/// of the pool 1.5 s later, its fee raised, prices it again, a later seq,
/// less out; a
/// ping is its pong, a WebSocket ping its pong frame, an unsubscribe is
/// said, a close answered (red: a ring not heard; a quote never repriced).
#[test]
fn a_websocket_subscription_is_quoted_and_quoted_again_on_a_write_of_its_route() {
    // The pool's own account, its fee raised: what the feed follows of
    // it by its program.
    let mut later = Chain::new();
    let moved = sol_usd(10_000).fee(300);
    moved.put(&mut later);
    let Held::Present(moved_pool) = Accounts::get(&later, &moved.key) else {
        panic!("the pool");
    };
    let key_of = moved.key;
    let s = start_fed(
        kit(),
        vec![sol_usd(10_000)],
        &[],
        None,
        true,
        move |script| {
            script
                .silent(Duration::from_millis(1_500))
                // Past the slot the node's reads were of.
                .write(key_of, &moved_pool, NODE_SLOT + 1)
                .slot(NODE_SLOT + 1, Some(13), SlotStatus::Processed)
        },
    );
    let key = "dGhlIHNhbXBsZSBub25jZQ==";
    let (head, socket) = Socket::open(s.api, key);
    let mut ws = socket.unwrap_or_else(|| panic!("{head}"));
    assert!(
        head.to_ascii_lowercase()
            .contains("sec-websocket-accept: s3pplmbitxaq9kygzzhzrbk+xoo="),
        "{head}"
    );
    ws.send(&json!({"op": "ping"}).to_string());
    assert_eq!(ws.next_op("pong"), json!({"op": "pong"}));
    let subscribe = json!({
        "op": "subscribe",
        "id": "s1",
        "inputMint": SOL.to_string(),
        "outputMint": USD.to_string(),
        "amount": "1000000000",
    });
    ws.send(&subscribe.to_string());
    assert_eq!(
        ws.next_op("subscribed"),
        json!({"op": "subscribed", "id": "s1"})
    );
    let first = ws.next_op("quote");
    assert_eq!(
        (first["id"].clone(), first["seq"].clone()),
        (json!("s1"), json!(1))
    );
    let out = |q: &serde_json::Value| {
        q["data"]["outAmount"]
            .as_str()
            .unwrap()
            .parse::<u64>()
            .unwrap()
    };
    let before = out(&first);
    // The same body /quote answers, its id, time and ticket aside.
    let (status, body) = get(
        s.api,
        &format!("/quote?inputMint={SOL}&outputMint={USD}&amount=1000000000"),
    );
    assert_eq!(status, 200, "{body}");
    let quoted: serde_json::Value = serde_json::from_str(&body).unwrap();
    for field in [
        "inAmount",
        "outAmount",
        "otherAmountThreshold",
        "routePlan",
        "priceImpactPct",
    ] {
        assert_eq!(first["data"][field], quoted[field], "{field}");
    }
    // Rung by the write: the next push, more out.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let second = loop {
        let quote = ws.next_op("quote");
        if out(&quote) != before {
            break quote;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "never priced again: {quote}"
        );
    };
    assert!(out(&second) < before, "{second}");
    assert!(second["seq"].as_u64().unwrap() >= 2, "{second}");
    assert!(second["slot"].as_u64().unwrap() > NODE_SLOT, "{second}");
    ws.send_frame(0x9, true, b"are you there");
    let pong = ws.next_of(0xA).expect("a pong");
    assert_eq!(pong.payload, b"are you there");
    ws.send(&json!({"op": "unsubscribe", "id": "s1"}).to_string());
    assert_eq!(
        ws.next_op("unsubscribed"),
        json!({"op": "unsubscribed", "id": "s1"})
    );
    ws.send_frame(0x8, true, &1000u16.to_be_bytes());
    assert!(ws.next_of(0x8).is_some(), "the close was not answered");
    assert!(
        series(s.metrics, "dad_router_stream_rings_total").unwrap_or(0) >= 1,
        "no ring counted"
    );
}

/// **A message that does not read, a subscription that does not, and one
/// past a connection's most**, each answered with its error, the
/// connection kept; a message in two frames is read whole.
#[test]
fn what_does_not_read_is_answered_and_a_message_in_frames_is_read_whole() {
    let s = service(
        vec![sol_usd(10_000)],
        &[("DAD_ROUTER_STREAM_PER_CONNECTION", "1")],
    );
    let (head, socket) = Socket::open(s.api, "x3JJHMbDL1EzLkh9GBhXDw==");
    let mut ws = socket.unwrap_or_else(|| panic!("{head}"));
    ws.send("{not json");
    let error = ws.next_op("error");
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .starts_with("bad message: "),
        "{error}"
    );
    ws.send(&json!({"op": "subscribe", "id": "bad"}).to_string());
    let error = ws.next_op("error");
    assert_eq!(error["id"], "bad");
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .starts_with("bad subscribe: "),
        "{error}"
    );
    // In two frames: one message.
    let subscribe = json!({
        "op": "subscribe", "id": "a",
        "inputMint": SOL.to_string(), "outputMint": USD.to_string(), "amount": "1000",
    })
    .to_string();
    let (one, two) = subscribe.as_bytes().split_at(20);
    ws.send_frame(0x1, false, one);
    ws.send_frame(0x0, true, two);
    assert_eq!(ws.next_op("subscribed")["id"], "a");
    ws.send(&subscribe.replace("\"a\"", "\"b\""));
    let error = ws.next_op("error");
    assert_eq!(
        (error["id"].clone(), error["message"].clone()),
        (
            json!("b"),
            json!("too many subscriptions on this connection")
        )
    );
}

/// **SSE: one subscription from the query**, events named by their `op`,
/// in chunks; a query that does not read is its 400 before any event.
#[test]
fn an_sse_stream_is_one_subscription_from_its_query() {
    let s = service(vec![sol_usd(10_000)], &[]);
    let mut stream = TcpStream::connect(("127.0.0.1", s.api)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let ask = format!(
        "GET /quote/stream?inputMint={SOL}&outputMint={USD}&amount=1000000000&minIntervalMs=500 HTTP/1.1\r\nhost: x\r\n\r\n"
    );
    stream.write_all(ask.as_bytes()).unwrap();
    let mut seen = String::new();
    let mut chunk = [0u8; 4096];
    while !seen.contains("\n\n\r\n") || !seen.contains("event: quote") {
        let n = stream.read(&mut chunk).expect("events");
        assert!(n > 0, "closed: {seen}");
        seen.push_str(&String::from_utf8_lossy(&chunk[..n]));
    }
    let (head, body) = seen.split_once("\r\n\r\n").unwrap();
    assert!(head.starts_with("HTTP/1.1 200 "), "{head}");
    assert!(head.contains("content-type: text/event-stream"), "{head}");
    assert!(head.contains("transfer-encoding: chunked"), "{head}");
    let event = body
        .lines()
        .skip_while(|l| !l.starts_with("event: "))
        .collect::<Vec<_>>();
    assert_eq!(event[0], "event: quote");
    let data: serde_json::Value =
        serde_json::from_str(event[1].strip_prefix("data: ").unwrap()).unwrap();
    assert_eq!(
        (data["op"].clone(), data["id"].clone()),
        (json!("quote"), json!("sse"))
    );
    assert!(data["data"]["outAmount"].is_string(), "{data}");
    drop(stream);
    let a = call(s.api, "GET", "/quote/stream?amount=1", None);
    assert_eq!(a.status, 400, "{}", a.body);
    assert_eq!(a.json()["error"], "bad_request");
}

/// **A cycle's subscription, pushed with its build**: two pools of one
/// coin against SOL disagree by a tenth, but one keeps 9% of a swap, so
/// the cycle is `no_quote` at first, and still watched around its mint
/// with no route; a write of that pool's account lowers its fee and makes
/// the cycle pay, and the push that follows carries the size in the range
/// that pays most, each step's state slot, and the build of that very
/// quote, its instructions ready (red: a cycle with no route not watched;
/// a subscription with its wallet pushed without its build).
#[test]
fn a_cycle_subscription_is_pushed_with_its_build_when_a_write_makes_it_pay() {
    let middle = coin("cycle");
    let one = pool("cycle one", middle, SOL, [1_000 * E9, 1_000 * E9], 25);
    let other = pool("cycle other", middle, SOL, [1_000 * E9, 1_100 * E9], 900);
    // The pool's own account, its fee lowered: what the feed follows of
    // it by its program.
    let mut later = Chain::new();
    let moved = other.fee(25);
    moved.put(&mut later);
    let Held::Present(own) = Accounts::get(&later, &moved.key) else {
        panic!("the pool");
    };
    let at = moved.key;
    let s = start_fed(
        kit(),
        vec![sol_usd(10_000), one, other],
        &[],
        None,
        true,
        move |script| {
            script
                .silent(Duration::from_millis(2_500))
                .write(at, &own, NODE_SLOT + 1)
                .slot(NODE_SLOT + 1, Some(13), SlotStatus::Processed)
        },
    );
    let (head, socket) = Socket::open(s.api, "Y3ljbGUgc3Vic2NyaXB0aW9u");
    let mut ws = socket.unwrap_or_else(|| panic!("{head}"));
    ws.send(
        &json!({
            "op": "subscribe", "id": "c",
            "inputMint": SOL.to_string(), "outputMint": SOL.to_string(),
            "amount": "100000000", "maxAmount": "100000000000", "minProfit": "0",
            "middleMints": [middle.to_string()],
            "userPublicKey": WALLET.to_string(),
        })
        .to_string(),
    );
    assert_eq!(ws.next_op("subscribed")["id"], "c");
    let none = ws.next_op("no_quote");
    assert_eq!(none["data"]["code"], "no_cycle", "{none}");
    assert!(
        series(s.metrics, "dad_router_stream_watches").unwrap_or(0) >= 1,
        "a cycle with no route is watched around its mint"
    );
    // The frames until the cycle is quoted, kept to say why if it is not.
    let mut seen = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    let paid = loop {
        assert!(
            std::time::Instant::now() < deadline,
            "no quote within 15 s: {seen:?}"
        );
        let frame = ws.next().unwrap_or_else(|| panic!("closed: {seen:?}"));
        if frame.opcode != 0x1 {
            continue;
        }
        let json = frame.json();
        if json["op"] == "quote" {
            break json;
        }
        seen.push(json);
    };
    let q = &paid["data"];
    let atoms = |v: &serde_json::Value| v.as_str().unwrap().parse::<u64>().unwrap();
    assert!(atoms(&q["outAmount"]) > atoms(&q["inAmount"]), "{q}");
    assert!(
        atoms(&q["inAmount"]) > 100_000_000,
        "sized in its range: {q}"
    );
    for step in q["routePlan"].as_array().unwrap() {
        assert!(step["swapInfo"]["stateSlot"].is_u64(), "{step}");
    }
    let b = &q["build"];
    assert!(b["swapInstruction"]["programId"].is_string(), "{q}");
    for key in ["quoteId", "inAmount", "outAmount", "otherAmountThreshold"] {
        assert_eq!(b[key], q[key], "{key}");
    }
}
