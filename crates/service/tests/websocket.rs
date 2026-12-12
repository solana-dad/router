//! **The WebSocket as RFC 6455 says**: what breaks the protocol fails the
//! connection with its close code; a client that stops reading never keeps
//! the service from stopping.

mod world;

use std::io::Write as _;
use std::time::Duration;

use serde_json::json;
use world::*;

fn sol_usd() -> dad_testkit::vaults::VaultsSpec {
    pool("sol usd", SOL, USD, [100 * E9, 10_000 * 1_000_000], 30)
}

fn open(s: &Service) -> Socket {
    let (head, socket) = Socket::open(s.api, "dGhlIHNhbXBsZSBub25jZQ==");
    socket.unwrap_or_else(|| panic!("{head}"))
}

/// **Each frame that breaks the protocol fails the connection with its
/// code**: a control frame past 125 bytes, or fragmented; a continuation
/// with no message begun, a message begun inside another; a reserved bit
/// set, a reserved opcode; a close of one byte, or of a code no client
/// sends: 1002. A text that is not UTF-8, or a close reason that is not:
/// 1007. A message past 256 KiB: 1009. A close of a client's code is
/// answered with it, and a ping of 125 bytes with its pong (red: each
/// accepted as before, every close 1000).
#[test]
fn what_breaks_the_protocol_fails_the_connection_with_its_code() {
    let s = service(vec![sol_usd()], &[]);
    let big = vec![b'a'; 64 << 10];
    let cases: Vec<(&str, Vec<Vec<u8>>, u16)> = vec![
        ("a ping past 125 bytes", vec![masked(0x89, &[1; 126])], 1002),
        ("a fragmented ping", vec![masked(0x09, b"half")], 1002),
        (
            "a continuation with no message",
            vec![masked(0x80, b"tail")],
            1002,
        ),
        (
            "a message inside another",
            vec![
                masked(0x01, b"{\"op\":"),
                masked(0x81, b"{\"op\":\"ping\"}"),
            ],
            1002,
        ),
        (
            "a reserved bit",
            vec![masked(0xC1, b"{\"op\":\"ping\"}")],
            1002,
        ),
        ("a reserved opcode", vec![masked(0x83, b"x")], 1002),
        ("a close of one byte", vec![masked(0x88, &[3])], 1002),
        (
            "a close of a code no client sends",
            vec![masked(0x88, &1005u16.to_be_bytes())],
            1002,
        ),
        (
            "a text not UTF-8",
            vec![masked(0x81, &[b'"', 0xff, 0xfe, b'"'])],
            1007,
        ),
        (
            "a close reason not UTF-8",
            vec![masked(0x88, &[0x03, 0xe8, 0xff])],
            1007,
        ),
        (
            "a message past 256 KiB",
            vec![
                masked(0x01, &big),
                masked(0x00, &big),
                masked(0x00, &big),
                masked(0x00, &big),
                masked(0x80, b"x"),
            ],
            1009,
        ),
        (
            "a client's close",
            vec![masked(0x88, &4001u16.to_be_bytes())],
            4001,
        ),
    ];
    for (case, frames, code) in cases {
        let mut ws = open(&s);
        for f in &frames {
            ws.send_raw(f);
        }
        assert_eq!(ws.close_code(), Some(code), "{case}");
    }
    let mut ws = open(&s);
    ws.send_raw(&masked(0x89, &[7; 125]));
    let pong = ws.next_of(0xA).expect("a pong");
    assert_eq!(pong.payload, vec![7; 125]);
}

/// **A WebSocket of another version is refused 426**, with the version
/// this one speaks.
#[test]
fn another_version_is_refused_426_with_the_one_spoken() {
    let s = service(vec![sol_usd()], &[]);
    let head = Socket::open_version(s.api, "8");
    assert!(head.starts_with("HTTP/1.1 426 "), "{head}");
    assert!(
        head.to_ascii_lowercase()
            .contains("sec-websocket-version: 13"),
        "{head}"
    );
}

/// **A client that stops reading does not keep the service from
/// stopping**: it subscribes, then sends pings and never reads their
/// pongs; at a halt the router is still stopped, its last work done
/// (`"router":true`), within a few seconds (red: the stream holds the
/// router until the stop gives up on it, `"router":false`).
#[test]
fn a_client_that_stops_reading_does_not_keep_the_router_from_stopping() {
    let mut s = service(vec![sol_usd()], &[]);
    let mut ws = open(&s);
    ws.send(
        &json!({
            "op": "subscribe",
            "id": "s1",
            "inputMint": SOL.to_string(),
            "outputMint": USD.to_string(),
            "amount": "1000000000",
        })
        .to_string(),
    );
    let mut writer = ws.writer();
    let ping = masked(0x89, &[9; 125]);
    let pinging = std::thread::spawn(move || {
        for _ in 0..400_000 {
            if writer.write_all(&ping).is_err() {
                return;
            }
        }
    });
    std::thread::sleep(Duration::from_millis(1_500));
    let took = s.halt_and_wait();
    let stopped = until(|| !s.lines.of("stopped").is_empty());
    assert!(stopped, "no stop said");
    let line = s.lines.of("stopped").remove(0);
    assert!(line.contains("\"router\":true"), "{line}");
    assert!(took < Duration::from_secs(4), "{took:?}");
    drop(ws);
    let _ = pinging.join();
}
