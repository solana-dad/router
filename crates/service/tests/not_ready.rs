//! **The answers of a service not ready**, byte for byte: each request of
//! `golden/not-ready/answers.jsonl` with the answer clients read (its
//! quote id as `{ID}`, its `Allow` beside a 405). The service, not ready, gives the
//! same bytes; a 503 `not_ready` keeps its keys in their order, `quoteId`
//! before `reasons`, with `codes` after them.

mod world;

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use dad_source::{GapCause, SlotStatus};
use world::*;

const USDC: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";

fn filled(text: &str) -> String {
    text.replace("{SOL}", &SOL.to_string())
        .replace("{USDC}", USDC)
        .replace("{A}", &USD.to_string())
        .replace("{B}", &coin("a").to_string())
}

/// `body` with each quote id as `{ID}`.
fn masked(body: &str) -> String {
    let mut out = String::new();
    let mut rest = body;
    while let Some(at) = rest.find("\"quoteId\":\"") {
        let start = at + 11;
        out.push_str(&rest[..start]);
        out.push_str("{ID}");
        rest = &rest[(start + 16).min(rest.len())..];
    }
    out.push_str(rest);
    out
}

/// **Every answer of the golden file, byte for byte** (red: a key out of
/// its order, a word changed, an `Allow` missing).
#[test]
fn the_answers_are_the_goldens_byte_for_byte() {
    let s = start(kit(), Vec::new(), &[], None, false);
    let started = until(|| get(s.api, "/ready").1.contains("\"memory\""));
    assert!(started);
    let text = std::fs::read_to_string("tests/golden/not-ready/answers.jsonl").unwrap();
    let mut seen = 0;
    for line in text.lines() {
        let case: serde_json::Value = serde_json::from_str(line).unwrap();
        let name = case["case"].as_str().unwrap();
        let body = case["body"].as_str().map(filled);
        let a = call(
            s.api,
            case["method"].as_str().unwrap(),
            &filled(case["path"].as_str().unwrap()),
            body.as_deref(),
        );
        assert_eq!(
            u64::from(a.status),
            case["status"].as_u64().unwrap(),
            "{name}: {}",
            a.body
        );
        assert_eq!(
            masked(&a.body),
            filled(case["answer"].as_str().unwrap()),
            "{name}"
        );
        assert_eq!(a.header("allow"), case["allow"].as_str(), "{name}");
        seen += 1;
    }
    assert_eq!(seen, 23);
}

/// **A 503 `not_ready` keeps its order of keys**: `error`, `quoteId`,
/// `reasons`, then `codes`, on a quote and on a build.
#[test]
fn not_ready_keeps_its_order_of_keys() {
    let s = start(kit(), Vec::new(), &[], None, false);
    let started = until(|| get(s.api, "/ready").1.contains("\"memory\""));
    assert!(started);
    let quote = call(
        s.api,
        "GET",
        &format!("/quote?inputMint={SOL}&outputMint={USDC}&amount=1000"),
        None,
    );
    let build = post(
        s.api,
        "/swap-instructions",
        &serde_json::json!({"userPublicKey": USD.to_string(), "inputMint": SOL.to_string(), "outputMint": USDC, "amount": "1000"}),
    );
    for a in [quote, build] {
        assert_eq!(a.status, 503, "{}", a.body);
        let order: Vec<usize> = ["\"error\":", "\"quoteId\":", "\"reasons\":", "\"codes\":"]
            .iter()
            .map(|k| a.body.find(k).unwrap_or_else(|| panic!("{k}: {}", a.body)))
            .collect();
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{}", a.body);
        assert!(
            a.body
                .starts_with("{\"error\":\"not_ready\",\"quoteId\":\""),
            "{}",
            a.body
        );
    }
}

/// **Holes in the feed one after another turn `/ready` to 503**, at the
/// router's own time: a node that stays below each hole's end lifts no
/// pool's gate, so every quote is 422 `reread_gate` while `/ready` still
/// says 200, then `/ready` is 503 with `store_unread`, and the quote is
/// answered so too; the node past the last hole, both are 200 again (red:
/// `/ready` 200 for as long as the holes last).
#[test]
fn holes_in_a_row_turn_ready_to_503_and_back() {
    const HOLES: u64 = 10;
    let first = NODE_SLOT + 2;
    let s = start_fed(
        kit(),
        vec![pool("a", coin("a"), SOL, [1_000 * E9, 1_000 * E9], 25)],
        &[],
        None,
        true,
        |script| {
            (0..HOLES).fold(script.silent(Duration::from_secs(6)), |script, n| {
                let (last, end) = (if n == 0 { 13 } else { first + 2 * n - 2 }, first + 2 * n);
                script
                    .gap(last, end, GapCause::Announced)
                    .slot(end, None, SlotStatus::Processed)
                    .silent(Duration::from_secs(2))
            })
        },
    );
    let path = format!(
        "/quote?inputMint={SOL}&outputMint={}&amount=1000",
        coin("a")
    );
    let quote = || call(s.api, "GET", &path, None);
    let gated = until(|| quote().status == 422);
    let began = Instant::now();
    assert!(
        gated && quote().body.contains("reread_gate"),
        "{}",
        quote().body
    );
    assert_eq!(get(s.metrics, "/ready").0, 200);

    while get(s.metrics, "/ready").0 == 200 {
        assert!(
            began.elapsed() < Duration::from_secs(40),
            "{}",
            quote().body
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        began.elapsed() > Duration::from_secs(12),
        "{:?}",
        began.elapsed()
    );
    for port in [s.api, s.metrics] {
        let (status, body) = get(port, "/ready");
        assert_eq!(status, 503, "{body}");
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(body["ready"], false);
        assert_eq!(body["codes"], serde_json::json!(["store_unread"]), "{body}");
    }
    let refused = quote();
    assert_eq!(refused.status, 503, "{}", refused.body);
    assert_eq!(refused.json()["error"], "not_ready");

    s.node.slot.store(first + 2 * HOLES, Ordering::Relaxed);
    assert!(
        until(|| get(s.metrics, "/ready").0 == 200),
        "{}",
        get(s.metrics, "/ready").1
    );
    assert!(until(|| quote().status == 200), "{}", quote().body);
}
