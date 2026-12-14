//! **The request surface, over its socket**: each path answered by the
//! router's library and written as clients read it; what is read before
//! readiness; the limits a request is held to.

mod world;

use std::time::{Duration, Instant};

use dad_api::paths::{Port, PATHS};
use dad_router::Module;
use dad_testkit::{KIT_CURVE, KIT_VAULTS, KIT_WALK};
use serde_json::json;
use world::*;

/// A pool of SOL against the dollar coin: 100 SOL, 10,000 dollars.
fn sol_usd() -> dad_testkit::vaults::VaultsSpec {
    pool("sol usd", SOL, USD, [100 * E9, 10_000 * 1_000_000], 30)
}

/// **Every path of the table is answered on its ports by each of its
/// methods, another method is 405 with no body, a path not there 404**:
/// what the service routes is the table the OpenAPI file describes (red:
/// a path of the table the service does not route).
#[test]
fn every_path_of_the_table_answers_its_methods_and_405_to_the_others() {
    let s = service(vec![sol_usd()], &[]);
    for path in PATHS {
        for port in path.ports {
            let at = match port {
                Port::Api => s.api,
                Port::Metrics => s.metrics,
            };
            for method in ["GET", "POST", "PUT", "DELETE"] {
                let body = (method != "GET").then_some("{}");
                let a = call(at, method, path.path, body);
                if path.takes(method) {
                    assert!(
                        a.status != 404 && a.status != 405,
                        "{method} {} on {port:?}: {} {}",
                        path.path,
                        a.status,
                        a.body
                    );
                } else {
                    assert_eq!(
                        (a.status, a.body.as_str()),
                        (405, ""),
                        "{method} {} on {port:?}",
                        path.path
                    );
                    assert_eq!(
                        a.header("allow"),
                        Some(path.allow().as_str()),
                        "{method} {}",
                        path.path
                    );
                }
            }
        }
    }
    let a = call(s.api, "GET", "/no/such/path", None);
    assert_eq!(
        (a.status, a.body.as_str()),
        (404, r#"{"error":"not_found","reason":"no such route"}"#)
    );
    assert_eq!(call(s.metrics, "GET", "/quote", None).status, 404);
    assert_eq!(call(s.api, "GET", "/metrics", None).status, 404);
}

/// **A body past 256 KiB is 413**, today's words in plain text, before
/// anything reads it; one of 256 KiB is read (here: a 400, it is not a
/// request).
/// **The swaps that follow a quote** (`next`), over the socket: through a
/// pool whose module does not say the pool a swap leaves, 422
/// `unsupported`, the quote's id beside it; a quote that builds, or a
/// `next` the request cannot have, 400 (red: `next` read and dropped).
#[test]
fn the_swaps_that_follow_a_quote_are_refused_where_they_cannot_be_priced() {
    let s = service(vec![sol_usd()], &[]);
    let a = call(
        s.api,
        "GET",
        &format!("/quote?inputMint={SOL}&outputMint={USD}&amount=1000000&next=2000000,500000"),
        None,
    );
    assert_eq!(a.status, 422, "{}", a.body);
    let body = a.json();
    assert_eq!(body["error"], "declined");
    assert_eq!(body["code"], "unsupported");
    assert_eq!(body["quoteId"].as_str().map(str::len), Some(16));
    for (more, reason) in [
        (
            json!({"swapMode": "ExactOut"}),
            "next: the swaps that follow are exact in",
        ),
        (json!({"next": [0]}), "next: an amount of zero"),
        (
            json!({"userPublicKey": WALLET.to_string()}),
            "next: a quote that builds is one swap",
        ),
    ] {
        let mut asked = json!({
            "inputMint": SOL.to_string(),
            "outputMint": USD.to_string(),
            "amount": "1000000",
            "next": ["2000000"],
        });
        for (key, value) in more.as_object().unwrap() {
            asked[key] = value.clone();
        }
        let a = post(s.api, "/quote", &asked);
        assert_eq!(a.status, 400, "{more}: {}", a.body);
        assert_eq!(a.json()["reason"], reason, "{more}");
    }
}

#[test]
fn a_body_past_its_most_is_413_and_one_at_it_is_read() {
    let s = service(vec![sol_usd()], &[]);
    let at_most = format!("{{\"x\":\"{}\"}}", "a".repeat((256 << 10) - 8));
    assert_eq!(at_most.len(), 256 << 10);
    let a = call(s.api, "POST", "/quote", Some(&at_most));
    assert_eq!(a.status, 400, "{}", a.body);
    let over = format!("{{\"x\":\"{}\"}}", "a".repeat((256 << 10) - 7));
    let a = call(s.api, "POST", "/swap-instructions", Some(&over));
    assert_eq!(a.status, 413);
    assert_eq!(
        a.body,
        "Failed to buffer the request body: length limit exceeded"
    );
    assert_eq!(a.header("content-type"), Some("text/plain; charset=utf-8"));
}

/// **A request that does not read is its 400 while the router is not
/// ready**, and one that reads is 503 `not_ready` with every red, a quote
/// id beside them (red: readiness asked before the request is read).
#[test]
fn a_request_that_does_not_read_is_400_while_not_ready() {
    let s = start(kit(), Vec::new(), &[], None, false);
    // The router started, its feed silent.
    let red = until(|| {
        let (status, body) = get(s.api, "/ready");
        status == 503 && body.contains("\"memory\"")
    });
    assert!(red, "{}", get(s.api, "/ready").1);
    // Past the slippage's most: read, and refused.
    let a = call(
        s.api,
        "GET",
        &format!("/quote?inputMint={SOL}&outputMint={USD}&amount=1&slippageBps=10001"),
        None,
    );
    assert_eq!(a.status, 400, "{}", a.body);
    let body = a.json();
    assert_eq!(body["error"], "bad_request");
    assert_eq!(body["reason"], "slippageBps above 10000");
    assert_eq!(body["quoteId"].as_str().map(str::len), Some(16));
    // Not the shape of a request: no quote id.
    let a = post(s.api, "/quote", &json!({"inputMint": SOL.to_string()}));
    assert_eq!(a.status, 400, "{}", a.body);
    assert!(a.json().get("quoteId").is_none(), "{}", a.body);
    // A build with no wallet.
    let a = post(
        s.api,
        "/swap-instructions",
        &json!({"inputMint": SOL.to_string(), "outputMint": USD.to_string(), "amount": "1"}),
    );
    assert_eq!(a.status, 400, "{}", a.body);
    assert_eq!(a.json()["reason"], "userPublicKey is required");
    // A request that reads: 503 with every red.
    let a = call(
        s.api,
        "GET",
        &format!("/quote?inputMint={SOL}&outputMint={USD}&amount=1"),
        None,
    );
    assert_eq!(a.status, 503, "{}", a.body);
    let body = a.json();
    assert_eq!(body["error"], "not_ready");
    assert!(body["reasons"].as_array().is_some_and(|r| !r.is_empty()));
    assert!(body["codes"]
        .as_array()
        .is_some_and(|c| c.contains(&json!("store_cold"))));
    assert_eq!(body["quoteId"].as_str().map(str::len), Some(16));
    // `/tx/v1` reads no state: answered all the same.
    let tx = json!({
        "payer": WALLET.to_string(),
        "blockhash": SOL.to_string(),
        "instructions": [{"programId": "11111111111111111111111111111111", "accounts": [], "data": "AQ=="}],
        "config": {"computeUnitLimit": 200000, "loadedAccountsDataSizeLimit": 65536}
    });
    let a = post(s.api, "/tx/v1", &tx);
    assert_eq!(a.status, 200, "{}", a.body);
    assert!(a.json()["swapTransaction"].is_string());
}

/// **A quote not answered by its deadline is 503**: a coin
/// never seen, whose reads the node answers in three seconds, while the
/// router would wait two for them; at `request.quote_ms` (300 ms) the
/// quote is answered 503 `not_ready` `request_deadline`, and a build of
/// the same pair at `request.build_ms` (red: no deadline, the quote
/// answered when the reads come).
#[test]
fn a_quote_or_a_build_not_answered_by_its_deadline_is_503() {
    let s = service(
        vec![sol_usd()],
        &[
            ("DAD_ROUTER_REQUEST_QUOTE_MS", "300"),
            ("DAD_ROUTER_REQUEST_BUILD_MS", "300"),
            ("DAD_ROUTER_REQUEST_COLD_MS", "2000"),
        ],
    );
    s.node
        .delay_ms
        .store(3_000, std::sync::atomic::Ordering::Relaxed);
    let never = coin("never seen");
    let asked = Instant::now();
    let a = call(
        s.api,
        "GET",
        &format!("/quote?inputMint={SOL}&outputMint={never}&amount=1000000"),
        None,
    );
    let took = asked.elapsed();
    assert_eq!(a.status, 503, "{}", a.body);
    let body = a.json();
    assert_eq!(body["error"], "not_ready");
    assert_eq!(body["reasons"], json!(["request deadline"]));
    assert_eq!(body["codes"], json!(["request_deadline"]));
    assert!(took >= Duration::from_millis(300), "{took:?}");
    assert!(took < Duration::from_millis(1_500), "{took:?}");
    let asked = Instant::now();
    let a = post(
        s.api,
        "/swap-instructions",
        &json!({
            "userPublicKey": WALLET.to_string(),
            "inputMint": SOL.to_string(),
            "outputMint": never.to_string(),
            "amount": "1000000",
        }),
    );
    let took = asked.elapsed();
    assert_eq!(a.status, 503, "{}", a.body);
    assert_eq!(a.json()["codes"], json!(["request_deadline"]));
    assert!(took < Duration::from_millis(1_500), "{took:?}");
    assert_eq!(
        series(
            s.metrics,
            "dad_router_requests_deadline_total{path=\"quote\"}"
        ),
        Some(1)
    );
    assert_eq!(
        series(
            s.metrics,
            "dad_router_requests_deadline_total{path=\"build\"}"
        ),
        Some(1)
    );
}

/// **Past `request.in_flight` requests, one more is 503 `overloaded`** at
/// once, while the one held waits for its reads (red: no bound).
#[test]
fn past_the_requests_in_flight_one_more_is_503_overloaded() {
    let s = service(
        vec![sol_usd()],
        &[
            ("DAD_ROUTER_REQUEST_IN_FLIGHT", "1"),
            ("DAD_ROUTER_REQUEST_COLD_MS", "1500"),
        ],
    );
    s.node
        .delay_ms
        .store(1_000, std::sync::atomic::Ordering::Relaxed);
    let api = s.api;
    let never = coin("held");
    let held = std::thread::spawn(move || {
        call(
            api,
            "GET",
            &format!("/quote?inputMint={SOL}&outputMint={never}&amount=1000000"),
            None,
        )
    });
    let busy = until(|| series(s.metrics, "dad_router_requests_in_flight") == Some(1));
    assert!(busy);
    let asked = Instant::now();
    let a = call(
        s.api,
        "GET",
        &format!("/quote?inputMint={SOL}&outputMint={USD}&amount=1000"),
        None,
    );
    assert!(asked.elapsed() < Duration::from_millis(500));
    assert_eq!(a.status, 503, "{}", a.body);
    assert_eq!(a.json()["codes"], json!(["overloaded"]));
    assert_ne!(held.join().unwrap().status, 503);
    assert_eq!(
        series(s.metrics, "dad_router_requests_overloaded_total"),
        Some(1)
    );
    // Let go: served again.
    assert_eq!(
        get(
            s.api,
            &format!("/quote?inputMint={SOL}&outputMint={USD}&amount=1000")
        )
        .0,
        200
    );
}

/// **`/venues`: a row a venue, in the order of their identifiers**,
/// whatever the order the modules were given in, with the pools the index
/// numbers of each (red: the modules' order; no pool counted).
#[test]
fn the_venues_are_listed_in_the_order_of_their_identifiers_with_their_pools() {
    let modules = vec![
        Module::new(&KIT_WALK),
        Module::new(&KIT_VAULTS),
        Module::new(&KIT_CURVE),
    ];
    let pools = vec![sol_usd(), pool("coin a", coin("a"), SOL, [E9, 5 * E9], 25)];
    let s = service_of(modules, pools, &[]);
    let (status, body) = get(s.api, "/venues");
    assert_eq!(status, 200, "{body}");
    let body: serde_json::Value = serde_json::from_str(&body).unwrap();
    let rows = body["venues"].as_array().unwrap();
    let dex: Vec<&str> = rows.iter().map(|r| r["dex"].as_str().unwrap()).collect();
    assert_eq!(dex, ["Kit Curve", "Kit Vaults", "Kit Walk"]);
    let pools: Vec<u64> = rows
        .iter()
        .map(|r| r["indexedPools"].as_u64().unwrap())
        .collect();
    assert_eq!(pools, [0, 2, 0]);
    let vaults = &rows[1];
    for key in ["buildable", "servable", "wireSafe"] {
        assert_eq!(vaults[key], true, "{key}: {vaults}");
    }
    assert_eq!(vaults["oracle"]["verdict"], "nodata");
    assert_eq!(vaults["build"], "route");
    assert_eq!(vaults["pools"], 2);
}

/// **One line a quote**: a quote served is its record's line alone, no
/// request line beside it; a quote refused by the search too; a request
/// refused before its quote was made is one request line (red: the
/// surface writes its own line beside the quote's).
#[test]
fn a_quote_is_one_line_its_record() {
    let s = service(vec![sol_usd()], &[]);
    let bad = "\"path\":\"/quote\",\"status\":400";
    let of_id = |event: &str, id: &str| -> Vec<String> {
        let id = format!("\"quoteId\":\"{id}\"");
        s.lines
            .of(event)
            .into_iter()
            .filter(|l| l.contains(&id))
            .collect()
    };
    let a = call(
        s.api,
        "GET",
        &format!("/quote?inputMint={SOL}&outputMint={USD}&amount=1000000000"),
        None,
    );
    assert_eq!(a.status, 200, "{}", a.body);
    let id = a.json()["quoteId"].as_str().unwrap().to_string();
    let a = call(
        s.api,
        "GET",
        &format!(
            "/quote?inputMint={SOL}&outputMint={}&amount=1000",
            coin("none")
        ),
        None,
    );
    assert_ne!(a.status, 200, "{}", a.body);
    let refused = a.json()["quoteId"].as_str().unwrap().to_string();
    let bad_before = s
        .lines
        .of("request")
        .iter()
        .filter(|l| l.contains(bad))
        .count();
    let a = call(s.api, "GET", "/quote?amount=x", None);
    assert_eq!(a.status, 400, "{}", a.body);
    let settled = until(|| {
        of_id("quote", &id).len() == 1
            && of_id("quote", &refused).len() == 1
            && s.lines
                .of("request")
                .iter()
                .filter(|l| l.contains(bad))
                .count()
                == bad_before + 1
    });
    assert!(settled, "{:?}", s.lines.lines());
    std::thread::sleep(Duration::from_millis(50));
    let served = of_id("quote", &id);
    assert_eq!(served.len(), 1, "{served:?}");
    let served = &served[0];
    for field in [
        "\"kind\":\"quote\"",
        "\"status\":200",
        "\"steps\":[{\"pool\":",
        "\"venue\":\"KitVaults\"",
        "\"state_slot\":",
        "\"quotes\":",
        "\"memo\":",
        "\"us\":",
    ] {
        assert!(served.contains(field), "{field}: {served}");
    }
    assert_eq!(of_id("quote", &refused).len(), 1);
    // No line of the surface's beside either quote's record.
    assert!(
        of_id("request", &id).is_empty(),
        "{:?}",
        of_id("request", &id)
    );
    assert!(of_id("request", &refused).is_empty());
    let bad_after = s
        .lines
        .of("request")
        .iter()
        .filter(|l| l.contains(bad))
        .count();
    assert_eq!(bad_after, bad_before + 1);
}

/// **A full ring: a quote waits 2 ms for room, then is 503 `log_behind`**,
/// and no quote served lacks its line: the ring held, the output stuck,
/// every quote answered 200 has its record once the output moves (red: a
/// quote served without its record).
#[test]
fn a_quote_the_ring_has_no_room_for_is_503_and_none_served_is_lost() {
    let block = size_of::<dad_service::log::Record>() as u64;
    let s = start(
        kit(),
        vec![sol_usd()],
        &[],
        Some((
            dad_service::log::RESERVE + 160 * block,
            Duration::from_millis(2),
        )),
        true,
    );
    s.lines.close();
    let path = format!("/quote?inputMint={SOL}&outputMint={USD}&amount=1000000000");
    let (mut served, mut behind) = (Vec::new(), 0);
    for _ in 0..400 {
        let a = call(s.api, "GET", &path, None);
        match a.status {
            200 => served.push(a.json()["quoteId"].as_str().unwrap().to_string()),
            503 => {
                behind += 1;
                assert_eq!(a.json()["codes"], json!(["log_behind"]), "{}", a.body);
            }
            other => panic!("{other}: {}", a.body),
        }
        if behind >= 5 {
            break;
        }
    }
    s.lines.open();
    let written = until(|| {
        let lines = s.lines.of("quote");
        served.iter().all(|id| {
            lines
                .iter()
                .any(|l| l.contains(&format!("\"quoteId\":\"{id}\"")))
        })
    });
    assert!(written, "{} served, a record missing", served.len());
    assert!(
        behind >= 5,
        "the ring never filled: {} served",
        served.len()
    );
    let warned = get(s.metrics, "/ready").1;
    assert!(warned.contains("log_behind"), "{warned}");
}

/// **A cycle that pays on the net and loses on the gross is refused
/// before its record is kept**: two pools of the pair half a percent
/// apart, a fee of 100 bps: the answer is 404 `no_cycle`, and the one line
/// of that quote says so, with no route (red: the line says 200 with the
/// route the answer refused).
#[test]
fn a_cycle_the_fee_makes_lose_is_journaled_as_refused() {
    let s = service(
        vec![
            pool("low", SOL, USD, [100 * E9, 10_000 * 1_000_000], 1),
            pool("high", SOL, USD, [100 * E9, 10_050 * 1_000_000], 1),
        ],
        &[(
            "DAD_ROUTER_TICKET_SECRET",
            "a-made-up-secret-for-these-tests-only",
        )],
    );
    let a = call(
        s.api,
        "GET",
        &format!("/quote?inputMint={SOL}&outputMint={SOL}&amount=100000000&platformFeeBps=100"),
        None,
    );
    assert_eq!(a.status, 404, "{}", a.body);
    let body = a.json();
    assert_eq!(body["reason"], "no_cycle", "{body}");
    let id = body["quoteId"].as_str().unwrap().to_string();
    let line = format!("\"quoteId\":\"{id}\"");
    let logged = until(|| s.lines.of("quote").iter().any(|l| l.contains(&line)));
    assert!(logged, "no line for {id}");
    let lines: Vec<String> = s
        .lines
        .of("quote")
        .into_iter()
        .filter(|l| l.contains(&line))
        .collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("\"status\":404"), "{}", lines[0]);
    assert!(lines[0].contains("\"code\":\"no_cycle\""), "{}", lines[0]);
    assert!(!lines[0].contains("\"steps\""), "{}", lines[0]);
    // Without the fee, the same cycle gains, and is served.
    let a = call(
        s.api,
        "GET",
        &format!("/quote?inputMint={SOL}&outputMint={SOL}&amount=100000000"),
        None,
    );
    assert_eq!(a.status, 200, "{}", a.body);
}

/// **A quote in a body of chunks is read as one**, as it always has been
/// (red: the chunks taken as an empty body).
#[test]
fn a_quote_in_a_body_of_chunks_is_read() {
    let s = service(vec![sol_usd()], &[]);
    let body = format!(r#"{{"inputMint":"{SOL}","outputMint":"{USD}","amount":"1000000000"}}"#);
    let (one, two) = body.split_at(20);
    let ask = format!(
        "POST /quote HTTP/1.1\r\nhost: x\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n{:x}\r\n{one}\r\n{:x}\r\n{two}\r\n0\r\n\r\n",
        one.len(),
        two.len()
    );
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", s.api)).unwrap();
    std::io::Write::write_all(&mut stream, ask.as_bytes()).unwrap();
    let mut answer = String::new();
    std::io::Read::read_to_string(&mut stream, &mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");
    assert!(answer.contains("\"outAmount\""), "{answer}");
}

/// **A served quote's line carries what the guard measured, and each
/// step**: on a route of two steps through pools of different fees, the
/// journal's line says the trade's `fee_bps`, its `impact_bps` and what it
/// was measured `against`, and its `steps` in order, each its pool, venue,
/// amounts, fee and state slot, all equal to what the answer gave (red: a
/// line missing one of them, or saying another number than the answer).
#[test]
fn a_served_quote_is_journaled_with_its_fee_impact_and_steps() {
    let coin = coin("journal");
    let s = service(
        vec![
            sol_usd(),
            pool(
                "usd coin",
                USD,
                coin,
                [10_000 * 1_000_000, 1_000 * 1_000_000],
                100,
            ),
        ],
        &[],
    );
    let a = call(
        s.api,
        "GET",
        &format!("/quote?inputMint={SOL}&outputMint={coin}&amount=1000000000"),
        None,
    );
    assert_eq!(a.status, 200, "{}", a.body);
    let body = a.json();
    let plan = body["routePlan"].as_array().expect("a route plan");
    assert_eq!(plan.len(), 2, "{body}");
    let id = body["quoteId"].as_str().unwrap().to_string();
    let mark = format!("\"quoteId\":\"{id}\"");
    assert!(
        until(|| s.lines.of("quote").iter().any(|l| l.contains(&mark))),
        "no line for {id}"
    );
    let line = s
        .lines
        .of("quote")
        .into_iter()
        .find(|l| l.contains(&mark))
        .unwrap();
    let line: serde_json::Value = serde_json::from_str(&line).expect(&line);
    let number = |v: &serde_json::Value| -> u64 {
        v.as_u64()
            .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
            .unwrap_or_else(|| panic!("not a number: {v}"))
    };
    assert_eq!(line["status"], 200, "{line}");
    assert_eq!(number(&line["in"]), number(&body["inAmount"]), "{line}");
    assert_eq!(number(&line["out"]), number(&body["outAmount"]), "{line}");
    // The trade's fee, compounded over both steps: more than either.
    assert_eq!(line["fee_bps"], body["feeBps"], "{line}");
    assert!((129..=130).contains(&number(&line["fee_bps"])), "{line}");
    // The impact and what it was measured against.
    assert_eq!(line["impact_bps"], body["priceImpact"]["bps"], "{line}");
    assert!(number(&line["impact_bps"]) > 0, "{line}");
    assert_eq!(line["against"], body["priceImpact"]["against"], "{line}");
    assert_eq!(line["against"], "own", "{line}");
    // Each step, in the order the answer walks them.
    let steps = line["steps"].as_array().unwrap_or_else(|| panic!("{line}"));
    assert_eq!(steps.len(), plan.len(), "{line}");
    for ((step, leg), fee) in steps.iter().zip(plan).zip([30, 100]) {
        let leg = &leg["swapInfo"];
        assert_eq!(step["pool"], leg["ammKey"], "{line}");
        assert_eq!(step["venue"], "KitVaults", "{line}");
        assert_eq!(number(&step["in"]), number(&leg["inAmount"]), "{line}");
        assert_eq!(number(&step["out"]), number(&leg["outAmount"]), "{line}");
        assert_eq!(number(&step["fee_bps"]), fee, "{line}");
        assert_eq!(step["state_slot"], leg["stateSlot"], "{line}");
    }
}
