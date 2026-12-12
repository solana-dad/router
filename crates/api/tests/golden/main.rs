//! **The wire's goldens.**
//!
//! `answers/` holds bodies as clients receive them, byte for byte,
//! written by a serializer apart from this crate's shapes (its untyped
//! bodies keep their keys in the order they were inserted), on made-up
//! pools, wallets and venues (the native and the USD mints are the chain's): quotes (exact-in with a fee and a ticket,
//! exact-out on its cap, a split, a curve bought out), builds (one route,
//! exact-out serialized, a split), every kind of error body, `/ready`
//! green and red, `/venues`, `/tx/v1`, a stream's frames, the bodies of a
//! version 2 and a version 3 ticket. Each is read with its shape and
//! written back: the same bytes.
//!
//! `requests/` holds requests as clients send them: GET queries, POST bodies with numbers as text, lists as arrays
//! and every alias, lists that are a switch or hold one (no filter, or
//! dropped), builds by a quote sent back, by a ticket and by the pair, a
//! client's spliced cycle, `/tx/v1`, a stream's messages. Each is read
//! here, and what it says is checked field by field.
//!
//! Each answer body that gained fields is filled with all of them, and
//! its old bytes are still where they were: the new fields come after.

use std::fs;
use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde::Serialize;

use dad_api::shapes::{
    BuildRequest, BuildResponse, DeclinedRoute, ErrorBody, Fetching, LowLiquidityBody, Memory,
    NotReadyBody, Notice, PriceImpact, PriorityFee, QuoteFrame, QuoteRequest, QuoteResponse,
    ReadyBody, RefusedPool, StreamAsk, SwapInfo, TicketBody, TicketMeasured, TxV1Answer,
    TxV1Request, UserAccount, VenuesBody,
};

const SOL: &str = "So11111111111111111111111111111111111111112";
const USDC: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";
const WALLET: &str = "49djg8MbPrLZB3aTCEGuGF1PhmKGWuwc4UpoaYSH2X1t";
const RECIPIENT: &str = "7aPtZCC2MufBH3gGTFuAk2EarZRAuHd1FsTji6Bs2qKR";
const FEE_WALLET: &str = "8Z9MqLGcZ4j8xev7ingRsNqP71GhLByc5xttdpKBGMG6";

fn golden(path: &str) -> Vec<u8> {
    let at = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(path);
    fs::read(&at).unwrap_or_else(|e| panic!("{}: {e}", at.display()))
}

fn text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).expect("a golden is text")
}

/// The bytes `bytes` are written as once read as `T`.
fn again<T: DeserializeOwned + Serialize>(bytes: &[u8]) -> Vec<u8> {
    let value: T = serde_json::from_slice(bytes).unwrap_or_else(|e| panic!("{e}: {}", text(bytes)));
    serde_json::to_vec(&value).unwrap()
}

/// A golden answer, read as `T`, is written back byte for byte.
fn same<T: DeserializeOwned + Serialize>(path: &str) {
    let bytes = golden(path);
    assert_eq!(text(&again::<T>(&bytes)), text(&bytes), "{path}");
}

/// A golden's name, and the check its bytes are held to.
type Answer = (&'static str, fn(&str));

/// Every answer, written as it was.
const ANSWERS: [Answer; 21] = [
    ("quote-exact-in.json", same::<QuoteResponse>),
    ("quote-exact-out.json", same::<QuoteResponse>),
    ("quote-split.json", same::<QuoteResponse>),
    ("quote-partial-fill.json", same::<QuoteResponse>),
    ("build-one-route.json", same::<BuildResponse>),
    ("build-exact-out-serialized.json", same::<BuildResponse>),
    ("build-split.json", same::<BuildResponse>),
    ("error-declined.json", same::<ErrorBody>),
    ("error-bad-request.json", same::<ErrorBody>),
    ("error-bad-body.json", same::<ErrorBody>),
    ("error-not-found.json", same::<ErrorBody>),
    ("error-route-expired.json", same::<ErrorBody>),
    ("error-txv1-wire-limit.json", same::<ErrorBody>),
    ("error-low-liquidity.json", same::<LowLiquidityBody>),
    ("error-not-ready.json", same::<NotReadyBody>),
    ("ready-green.json", same::<ReadyBody>),
    ("ready-red.json", same::<ReadyBody>),
    ("venues.json", same::<VenuesBody>),
    ("txv1.json", same::<TxV1Answer>),
    ("ticket-v2.json", same::<TicketBody>),
    ("ticket-v3.json", same::<TicketBody>),
];

#[test]
fn every_answer_is_written_byte_for_byte_as_it_was() {
    for (name, check) in ANSWERS {
        check(&format!("answers/{name}"));
    }
}

/// No golden lies unread: every file of the two folders is checked by a
/// test here.
#[test]
fn every_golden_is_read() {
    let mut read: Vec<String> = ANSWERS
        .iter()
        .map(|(n, _)| format!("answers/{n}"))
        .collect();
    read.push("answers/stream-frames.jsonl".into());
    read.extend(REQUESTS.iter().map(|n| format!("requests/{n}")));
    read.sort();
    let mut there = Vec::new();
    for folder in ["answers", "requests"] {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/golden")
            .join(folder);
        for entry in fs::read_dir(dir).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            there.push(format!("{folder}/{name}"));
        }
    }
    there.sort();
    assert_eq!(read, there);
}

/// Each frame of a stream as it was: a quote's `data` is `/quote`'s body
/// as it was written, a refusal's the error's; the notices `op` first.
#[test]
fn every_stream_frame_is_written_as_it_was() {
    let frames = golden("answers/stream-frames.jsonl");
    let mut ops = Vec::new();
    for line in text(&frames).lines() {
        let bytes = line.as_bytes();
        if line.starts_with(r#"{"op":"quote""#) || line.starts_with(r#"{"op":"no_quote""#) {
            let frame: QuoteFrame = serde_json::from_slice(bytes).unwrap();
            assert_eq!(serde_json::to_string(&frame).unwrap(), line);
            let data = frame.data.get().as_bytes();
            if frame.op == "quote" {
                assert_eq!(text(&again::<QuoteResponse>(data)), text(data));
                assert_eq!(frame.status, None);
            } else {
                assert_eq!(text(&again::<ErrorBody>(data)), text(data));
                assert_eq!(frame.status, Some(404));
            }
            ops.push(frame.op);
        } else {
            let notice: Notice = serde_json::from_slice(bytes).unwrap();
            assert_eq!(serde_json::to_string(&notice).unwrap(), line);
            ops.push(notice.op);
        }
    }
    assert_eq!(
        ops,
        [
            "subscribed",
            "quote",
            "no_quote",
            "quote",
            "unsubscribed",
            "pong",
            "error",
            "error"
        ]
    );
    // A quote frame's `data` is the quote golden itself.
    let second = text(&frames).lines().nth(1).unwrap();
    let frame: QuoteFrame = serde_json::from_str(second).unwrap();
    assert_eq!(
        frame.data.get().as_bytes(),
        golden("answers/quote-exact-in.json")
    );
}

/// Base64url without padding, as a ticket's two halves are written.
fn from_base64url(text: &str) -> Vec<u8> {
    let value = |c: u8| match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'-' => 62,
        b'_' => 63,
        _ => panic!("not base64url: {}", c as char),
    };
    let mut out = Vec::new();
    for chunk in text.as_bytes().chunks(4) {
        let mut group = 0u32;
        for (at, c) in chunk.iter().enumerate() {
            group |= u32::from(value(*c)) << (18 - 6 * at);
        }
        out.extend(&group.to_be_bytes()[1..chunk.len()]);
    }
    out
}

/// **A `quoteResponse` comes back as it went**: the answer, sent back
/// inside a build's request, reads as the same value, and is written as
/// the same bytes; its ticket's body is the version 2 golden.
#[test]
fn a_quote_response_comes_back_as_it_went() {
    let quote = golden("answers/quote-exact-in.json");
    let answered: QuoteResponse = serde_json::from_slice(&quote).unwrap();
    let asked: BuildRequest =
        serde_json::from_slice(&golden("requests/build-quote-response.json")).unwrap();
    let sent_back = asked.quote_response.expect("the quote is sent back");
    assert_eq!(sent_back, answered);
    assert_eq!(text(&serde_json::to_vec(&sent_back).unwrap()), text(&quote));
    // What it says, read.
    assert_eq!(sent_back.in_amount, "1000000000");
    assert_eq!(sent_back.out_amount, "9874512337221");
    assert_eq!(sent_back.other_amount_threshold, "9825139775534");
    assert_eq!(sent_back.slippage_bps, 50);
    assert_eq!(sent_back.context_slot, Some(412_000_123));
    assert_eq!(sent_back.route_plan.len(), 2);
    assert_eq!(sent_back.route_plan[1].swap_info.walk_steps, Some(3));
    assert_eq!(
        sent_back.route_plan[0].swap_info.label.as_deref(),
        Some("Kit Vaults")
    );
    let fee = sent_back.platform_fee.as_ref().unwrap();
    assert_eq!(
        (fee.amount.as_str(), fee.fee_bps, fee.fee_mint.as_deref()),
        ("5000000", 50, Some(SOL))
    );
    // Its ticket signs the version 2 golden.
    let ticket = sent_back.route_ticket.as_deref().unwrap();
    let (body, signature) = ticket.split_once('.').unwrap();
    assert_eq!(from_base64url(body), golden("answers/ticket-v2.json"));
    assert_eq!(from_base64url(signature).len(), 32);
    let split = golden("answers/quote-split.json");
    let split: QuoteResponse = serde_json::from_slice(&split).unwrap();
    let (body, _) = split
        .route_ticket
        .as_deref()
        .unwrap()
        .split_once('.')
        .unwrap();
    assert_eq!(from_base64url(body), golden("answers/ticket-v3.json"));
}

/// A quote sent back is read leniently: amounts as numbers, numbers as
/// text; and written as an answer is.
#[test]
fn a_quote_sent_back_reads_its_numbers_either_way() {
    let quote = golden("answers/quote-exact-out.json");
    let mut value: serde_json::Value = serde_json::from_slice(&quote).unwrap();
    value["inAmount"] = serde_json::json!(608_581_331u64);
    value["slippageBps"] = serde_json::json!("100");
    value["routePlan"][0]["swapInfo"]["outAmount"] = serde_json::json!(100_000_000u64);
    value["routePlan"][0]["percent"] = serde_json::json!("100");
    value["somethingNew"] = serde_json::json!({"ignored": true});
    let read: QuoteResponse = serde_json::from_value(value).unwrap();
    assert_eq!(text(&serde_json::to_vec(&read).unwrap()), text(&quote));
}

/// **A new key that does not read, in a quote sent back, is absent**: a
/// client that does not know these keys may send anything there, and a
/// build still takes the quote.
/// A key that reads is read.
#[test]
fn a_new_key_that_does_not_read_is_absent_in_a_quote_sent_back() {
    use serde_json::json;
    let quote = golden("answers/quote-exact-in.json");
    let answered: QuoteResponse = serde_json::from_slice(&quote).unwrap();
    let sent_back = |key: &str, value: serde_json::Value, in_step: bool| {
        let mut value_quote: serde_json::Value = serde_json::from_slice(&quote).unwrap();
        if in_step {
            value_quote["routePlan"][0]["swapInfo"][key] = value;
        } else {
            value_quote[key] = value;
        }
        let asked: BuildRequest =
            serde_json::from_value(json!({"userPublicKey": WALLET, "quoteResponse": value_quote}))
                .unwrap_or_else(|e| panic!("{key}: {e}"));
        asked.quote_response.unwrap()
    };
    let unread = [
        ("priceImpact", json!(-0.0012), false),
        ("feeBps", json!("n/a"), false),
        ("flags", json!("none"), false),
        ("migrating", json!("maybe"), false),
        ("fetching", json!(false), false),
        ("declinedRoutes", json!({}), false),
        ("refusals", json!(7), false),
        ("feeAmount", json!({}), true),
        ("feeMint", json!(5), true),
        ("stateSlot", json!("x"), true),
        ("unverified", json!([true]), true),
    ];
    for (key, value, in_step) in unread {
        assert_eq!(sent_back(key, value, in_step), answered, "{key}");
    }
    assert_eq!(
        sent_back("migrating", json!(true), false).migrating,
        Some(true)
    );
    assert_eq!(sent_back("feeBps", json!("31"), false).fee_bps, Some(31));
    assert_eq!(
        sent_back("stateSlot", json!(412_000_120u64), true).route_plan[0]
            .swap_info
            .state_slot,
        Some(412_000_120)
    );
}

/// **What is new is written after what was, and only when it says
/// something**: a quote's new fields close the object in their order, a
/// step's new fields close its `swapInfo`; read back, the same value.
#[test]
fn new_fields_follow_the_old_and_are_left_out_when_silent() {
    let quote = golden("answers/quote-exact-in.json");
    let mut answer: QuoteResponse = serde_json::from_slice(&quote).unwrap();
    answer.fee_bps = Some(31);
    answer.price_impact = Some(PriceImpact {
        bps: 12,
        against: "pair".into(),
    });
    answer.flags = Some(vec!["impact_over_limit".into()]);
    answer.migrating = Some(true);
    answer.refusals = Some(vec![RefusedPool {
        amm_key: "DBVuKHGGbjUsGDwD5SQ8HiFdXnSRLQ2TapFjTdddUrBi".into(),
        label: "Kit Curve".into(),
        code: "inactive".into(),
        detail: Some("the curve is complete".into()),
    }]);
    answer.declined_routes = Some(vec![DeclinedRoute {
        route_plan: vec![answer.route_plan[0].clone()],
        in_amount: "1000000000".into(),
        out_amount: "1".into(),
        fee_bps: 7_000,
        code: "fee_over_limit".into(),
        measure: Some(7_000),
        limit: Some(1_000),
        against: None,
    }]);
    answer.fetching = Some(Fetching {
        accounts: vec![],
        discovering: true,
    });
    let written = String::from_utf8(serde_json::to_vec(&answer).unwrap()).unwrap();
    let old = text(&quote);
    let new = concat!(
        r#","feeBps":31,"priceImpact":{"bps":12,"against":"pair"},"flags":["impact_over_limit"],"#,
        r#""migrating":true,"refusals":[{"ammKey":"DBVuKHGGbjUsGDwD5SQ8HiFdXnSRLQ2TapFjTdddUrBi","#,
        r#""label":"Kit Curve","code":"inactive","detail":"the curve is complete"}],"#,
        r#""declinedRoutes":[{"routePlan":["#
    );
    assert_eq!(&written[..old.len() - 1], &old[..old.len() - 1]);
    assert!(
        written[old.len() - 1..].starts_with(new),
        "{}",
        &written[old.len() - 1..]
    );
    assert!(written.ends_with(r#""fetching":{"accounts":[],"discovering":true}}"#));
    let read: QuoteResponse = serde_json::from_str(&written).unwrap();
    assert_eq!(read, answer);

    let mut step: SwapInfo = answer.route_plan[0].swap_info.clone();
    let before = serde_json::to_string(&step).unwrap();
    step.fee_amount = Some("2985000".into());
    step.fee_mint = Some(SOL.into());
    step.state_slot = Some(412_000_120);
    step.unverified = Some(true);
    let after = serde_json::to_string(&step).unwrap();
    assert_eq!(
        after,
        format!(
            r#"{},"feeAmount":"2985000","feeMint":"{SOL}","stateSlot":412000120,"unverified":true}}"#,
            &before[..before.len() - 1]
        )
    );
}

/// **A body's old bytes, then its new fields**: `filled` is written as
/// `old` up to its closing brace, a comma, and more; read back, the same
/// value.
fn grows<T>(old: &str, filled: &T) -> String
where
    T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug,
{
    let new = serde_json::to_string(filled).unwrap();
    let kept = &old[..old.len() - 1];
    assert!(
        new.starts_with(kept) && new[kept.len()..].starts_with(','),
        "{old}\n{new}"
    );
    assert_eq!(&serde_json::from_str::<T>(&new).unwrap(), filled);
    new
}

/// **Every answer body that gained fields keeps its old bytes first**: each
/// is filled with every new field, and the old body is a prefix of it.
#[test]
fn every_new_field_comes_after_the_old_ones() {
    let old = golden("answers/error-declined.json");
    let mut error: ErrorBody = serde_json::from_slice(&old).unwrap();
    error.code = Some("no_pool".into());
    error.account = Some(SOL.into());
    error.accounts = Some(vec![USDC.into()]);
    error.measure = Some(7_000);
    error.limit = Some(1_000);
    error.against = Some("pair".into());
    let new = grows(text(&old), &error);
    assert!(new.ends_with(&format!(
        r#","code":"no_pool","account":"{SOL}","accounts":["{USDC}"],"measure":7000,"limit":1000,"against":"pair"}}"#
    )));

    let old = golden("answers/error-low-liquidity.json");
    let mut dust: LowLiquidityBody = serde_json::from_slice(&old).unwrap();
    dust.code = Some("low_liquidity".into());
    assert!(grows(text(&old), &dust).ends_with(r#","code":"low_liquidity"}"#));

    let old = golden("answers/error-not-ready.json");
    let mut not_ready: NotReadyBody = serde_json::from_slice(&old).unwrap();
    not_ready.codes = Some(vec!["store_cold".into()]);
    assert!(grows(text(&old), &not_ready).ends_with(r#","codes":["store_cold"]}"#));

    for name in ["answers/ready-red.json", "answers/ready-green.json"] {
        let old = golden(name);
        let mut ready: ReadyBody = serde_json::from_slice(&old).unwrap();
        ready.codes = Some(vec!["store_cold".into()]);
        ready.warning_codes = Some(vec!["join_stalled".into()]);
        ready.memory = Some(Memory {
            limit_bytes: Some(8 << 30),
            budget_bytes: 5 << 30,
            state_bound_bytes: None,
            state_bytes: 1 << 20,
            resident_bytes: None,
            cut_bytes: 0,
        });
        assert!(grows(text(&old), &ready).ends_with(
            r#","codes":["store_cold"],"warning_codes":["join_stalled"],"memory":{"limit_bytes":8589934592,"budget_bytes":5368709120,"state_bytes":1048576,"cut_bytes":0}}"#
        ));
    }

    let old = golden("answers/venues.json");
    let venues: VenuesBody = serde_json::from_slice(&old).unwrap();
    for row in venues.venues {
        let row_old = serde_json::to_string(&row).unwrap();
        assert!(text(&old).contains(&row_old));
        let mut filled = row.clone();
        filled.verified = Some(true);
        filled.build = Some("route".into());
        filled.proved_builds = Some(vec!["00ff".into()]);
        filled.routable = Some("routable".into());
        filled.pools = Some(12);
        assert!(grows(&row_old, &filled).ends_with(
            r#"},"verified":true,"build":"route","provedBuilds":["00ff"],"routable":"routable","pools":12}"#
        ));
    }

    let old = golden("answers/build-one-route.json");
    let mut build: BuildResponse = serde_json::from_slice(&old).unwrap();
    build.flags = Some(vec!["migrating".into()]);
    assert!(grows(text(&old), &build).ends_with(r#"},"flags":["migrating"]}"#));

    let old = golden("answers/ticket-v2.json");
    let mut ticket: TicketBody = serde_json::from_slice(&old).unwrap();
    ticket.flags = Some(vec!["fee_over_limit".into()]);
    ticket.measured = Some(TicketMeasured {
        fee_bps: 7_000,
        impact: Some(PriceImpact {
            bps: 12,
            against: "own".into(),
        }),
    });
    assert!(grows(text(&old), &ticket).ends_with(
        r#","flags":["fee_over_limit"],"measured":{"feeBps":7000,"impact":{"bps":12,"against":"own"}}}"#
    ));
}

/// Every request, by name.
const REQUESTS: [&str; 13] = [
    "quote-get-probe.query",
    "quote-get-filters.query",
    "quote-get-switch-lists.query",
    "quote-post-odd-lists.json",
    "quote-post.json",
    "quote-post-lenient.json",
    "build-quote-response.json",
    "build-ticket.json",
    "build-pair.json",
    "build-tip.json",
    "build-cycle.json",
    "txv1.json",
    "stream-client.jsonl",
];

fn query(path: &str) -> QuoteRequest {
    let bytes = golden(path);
    let line = text(&bytes);
    assert!(
        !line.contains('%') && !line.contains('+'),
        "an encoded query"
    );
    QuoteRequest::from_query(line.split('&').map(|pair| pair.split_once('=').unwrap())).unwrap()
}

fn read<T: DeserializeOwned>(path: &str) -> T {
    serde_json::from_slice(&golden(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

#[test]
fn every_quote_request_reads() {
    let probe = query("requests/quote-get-probe.query");
    assert_eq!(
        probe,
        QuoteRequest {
            input_mint: SOL.into(),
            output_mint: USDC.into(),
            amount: 1_000_000_000,
            slippage_bps: Some(50),
            ..QuoteRequest::default()
        }
    );

    let filters = query("requests/quote-get-filters.query");
    assert_eq!(filters.amount, 250_000_000);
    assert_eq!(filters.swap_mode.as_deref(), Some("ExactOut"));
    assert_eq!(filters.slippage_bps, Some(75));
    assert_eq!(filters.max_hops, Some(2));
    // A list repeated, under its alias.
    assert_eq!(filters.include_dex, ["kit-vaults", "kit-walk"]);
    assert_eq!(filters.exclude_dex, ["kit-curve"]);
    assert_eq!(filters.only_direct_routes, Some(false));
    assert_eq!(filters.allow_split, Some(true));
    assert_eq!(filters.platform_fee_bps, Some(20));
    assert_eq!(filters.fee_on_input, Some(true));
    assert_eq!(filters.reserve_keys, Some(3));
    // `TRUE`, as a query may write it.
    assert_eq!(filters.for_jito_bundle, Some(true));

    let post: QuoteRequest = read("requests/quote-post.json");
    assert_eq!(post.amount, 1_000_000_000);
    assert_eq!(post.swap_mode.as_deref(), Some("ExactIn"));
    assert_eq!((post.slippage_bps, post.max_hops), (Some(100), Some(3)));
    assert_eq!(post.exclude_dex, ["Kit Curve", "kit-walk"]);
    assert_eq!(
        (post.platform_fee_bps, post.fee_on_input),
        (Some(50), Some(true))
    );
    assert_eq!(post.reserve_keys, Some(2));
    assert_eq!(
        (post.only_direct_routes, post.for_jito_bundle),
        (Some(false), Some(false))
    );
    assert_eq!(post.allow_split, Some(true));

    // Numbers as text, a list as an array, an empty list, a field nobody
    // reads, a cycle.
    let lenient: QuoteRequest = read("requests/quote-post-lenient.json");
    assert_eq!(lenient.input_mint, lenient.output_mint);
    assert_eq!(lenient.amount, 5_000_000);
    assert_eq!(lenient.swap_mode.as_deref(), Some("exactOut"));
    assert_eq!(
        (lenient.slippage_bps, lenient.max_hops),
        (Some(50), Some(4))
    );
    assert_eq!(lenient.include_dex, ["Kit Vaults", "kit-walk"]);
    assert!(lenient.exclude_dex.is_empty());
    assert_eq!(lenient.as_legacy_transaction, Some(false));
    assert_eq!(lenient.platform_fee_bps, Some(0));
}

#[test]
fn every_build_request_reads() {
    let by_quote: BuildRequest = read("requests/build-quote-response.json");
    assert_eq!(by_quote.user_public_key.as_deref(), Some(WALLET));
    assert_eq!(by_quote.wrap_and_unwrap_sol, Some(true));
    assert_eq!(by_quote.serialize, Some(false));
    assert_eq!(
        by_quote.destination_token_account.as_deref(),
        Some(RECIPIENT)
    );
    assert_eq!(by_quote.fee_account.as_deref(), Some(FEE_WALLET));
    assert_eq!(
        (by_quote.fee_bps, by_quote.fee_on_input),
        (Some(50), Some(true))
    );
    assert_eq!(by_quote.tip_lamports, Some(10_000));
    assert!(by_quote.tip_wallet.is_some());
    assert_eq!(
        by_quote.prioritization_fee_lamports,
        Some(PriorityFee::Lamports(200_000))
    );
    assert!(by_quote.route_ticket.is_none() && by_quote.amount.is_none());

    let by_ticket: BuildRequest = read("requests/build-ticket.json");
    assert!(by_ticket
        .route_ticket
        .as_deref()
        .is_some_and(|t| t.contains('.')));
    assert_eq!(by_ticket.amount, Some(5_000_000_000));
    assert_eq!(
        by_ticket.prioritization_fee_lamports,
        Some(PriorityFee::Auto)
    );
    assert_eq!(by_ticket.compute_unit_price_micro_lamports, Some(5_000));
    assert_eq!(
        (by_ticket.serialize, by_ticket.tx_version),
        (Some(true), Some(1))
    );

    // Every alias: `wallet`, `unwrapSol`, `recipient`, `feeWallet`,
    // `dexes`, `excludeDexes`.
    let by_pair: BuildRequest = read("requests/build-pair.json");
    assert_eq!(by_pair.user_public_key.as_deref(), Some(WALLET));
    assert_eq!(by_pair.wrap_and_unwrap_sol, Some(false));
    assert_eq!(
        by_pair.destination_token_account.as_deref(),
        Some(RECIPIENT)
    );
    assert_eq!(by_pair.fee_account.as_deref(), Some(FEE_WALLET));
    assert_eq!(by_pair.include_dex, ["Kit Vaults"]);
    assert_eq!(by_pair.exclude_dex, ["Kit Curve"]);
    assert_eq!(
        (
            by_pair.input_mint.as_deref(),
            by_pair.output_mint.as_deref(),
            by_pair.amount
        ),
        (Some(SOL), Some(USDC), Some(100_000_000))
    );
    assert_eq!(by_pair.swap_mode.as_deref(), Some("ExactOut"));
    assert_eq!(
        (by_pair.slippage_bps, by_pair.max_hops),
        (Some(30), Some(2))
    );
    assert_eq!((by_pair.reserve_keys, by_pair.fee_bps), (Some(1), Some(20)));
    assert_eq!(by_pair.only_direct_routes, Some(true));
    assert_eq!(
        by_pair.prioritization_fee_lamports,
        Some(PriorityFee::AutoAtMost(1_000_000))
    );
    assert!(by_pair.quote_response.is_none());

    let tip: BuildRequest = read("requests/build-tip.json");
    assert_eq!(
        tip.prioritization_fee_lamports,
        Some(PriorityFee::Tip(100_000))
    );
    assert_eq!(tip.transactions_fee_lamports, Some(0));
    assert_eq!(
        tip.quote_response.as_ref().map(|q| q.spends_threshold),
        Some(Some(true))
    );

    // A client's splice: a buy and a sell sent back as one cycle.
    let cycle: BuildRequest = read("requests/build-cycle.json");
    let quote = cycle.quote_response.unwrap();
    assert_eq!(quote.input_mint, quote.output_mint);
    assert_eq!(quote.time_taken, 0.0);
    assert_eq!(quote.quote_id, None);
    let plan = &quote.route_plan;
    assert_eq!(plan.len(), 2);
    assert_eq!(plan[0].swap_info.output_mint, plan[1].swap_info.input_mint);
    assert_eq!(plan[0].swap_info.walk_steps, None);
    assert_eq!(plan[1].swap_info.walk_steps, Some(5));
    assert!(plan
        .iter()
        .all(|s| s.percent == Some(100) && s.bps == Some(10_000)));
}

/// Each form of `prioritizationFeeLamports`, and what each names.
#[test]
fn every_priority_form_reads() {
    use serde_json::json;
    let cases = [
        (json!(5000), PriorityFee::Lamports(5_000)),
        (json!("5000"), PriorityFee::Lamports(5_000)),
        (json!("auto"), PriorityFee::Auto),
        (json!("AUTO"), PriorityFee::Auto),
        (json!("high"), PriorityFee::Unread),
        (
            json!({"priorityLevelWithMaxLamports": {"maxLamports": "900"}}),
            PriorityFee::AutoAtMost(900),
        ),
        (json!({"jitoTipLamports": 7}), PriorityFee::Tip(7)),
        (
            json!({"jitoTipLamports": 0, "priorityLevelWithMaxLamports": {"maxLamports": 3}}),
            PriorityFee::AutoAtMost(3),
        ),
        (
            // A tip is read before a level, as it always was.
            json!({"priorityLevelWithMaxLamports": {"maxLamports": 3}, "jitoTipLamports": 7}),
            PriorityFee::Tip(7),
        ),
        (
            json!({"jitoTipLamportsWithPayer": {"lamports": 9}, "priorityLevelWithMaxLamports": {"maxLamports": 3}}),
            PriorityFee::AutoAtMost(3),
        ),
        (
            json!({"jitoTipLamportsWithPayer": {"lamports": 9}}),
            PriorityFee::TipWithPayer(9),
        ),
        (
            json!({"jitoTipLamportsWithPayer": {"lamports": 0}}),
            PriorityFee::Unread,
        ),
        (json!(true), PriorityFee::Unread),
        (json!([1]), PriorityFee::Unread),
    ];
    for (value, want) in cases {
        assert_eq!(PriorityFee::of(&value), want, "{value}");
        let body = json!({"userPublicKey": WALLET, "prioritizationFeeLamports": value});
        let asked: BuildRequest = serde_json::from_value(body).unwrap();
        assert_eq!(asked.prioritization_fee_lamports, Some(want));
    }
    let hints: BuildRequest = serde_json::from_value(json!({
        "userAccounts": {RECIPIENT: "absent", WALLET: "systemFunded", FEE_WALLET: "exists"},
        "acknowledge": "fee_over_limit,migrating",
    }))
    .unwrap();
    let hints_read = hints.user_accounts.unwrap();
    // In the order of their text, whatever order they came in.
    assert_eq!(
        hints_read.into_iter().collect::<Vec<_>>(),
        [
            (WALLET.to_string(), UserAccount::SystemFunded),
            (RECIPIENT.to_string(), UserAccount::Absent),
            (FEE_WALLET.to_string(), UserAccount::Exists),
        ]
    );
    assert_eq!(hints.acknowledge, ["fee_over_limit", "migrating"]);
}

#[test]
fn the_other_requests_read() {
    let tx: TxV1Request = read("requests/txv1.json");
    assert_eq!(tx.instructions.len(), 3);
    assert_eq!(tx.instructions[0].accounts.len(), 2);
    assert!(tx.instructions[0].accounts[0].is_signer && tx.instructions[0].accounts[0].is_writable);
    assert!(!tx.instructions[0].accounts[1].is_signer);
    // An instruction with no accounts and no data says so by leaving them
    // out.
    assert!(tx.instructions[2].accounts.is_empty() && tx.instructions[2].data.is_empty());
    assert_eq!(tx.config.compute_unit_limit, Some(50_000));
    assert_eq!(tx.config.loaded_accounts_data_size_limit, Some(65_536));
    assert_eq!(tx.config.priority_fee_lamports, Some(1_000));
    assert_eq!(tx.config.heap_size, None);

    let messages = golden("requests/stream-client.jsonl");
    let asks: Vec<StreamAsk> = text(&messages)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let [StreamAsk::Subscribe(first), StreamAsk::Subscribe(second), StreamAsk::Subscribe(third), StreamAsk::Unsubscribe { id }, StreamAsk::Ping] =
        &asks[..]
    else {
        panic!("{asks:?}");
    };
    assert_eq!(
        (first.id.as_str(), first.min_interval_ms),
        ("s1", Some(250))
    );
    let quote = first.quote().unwrap();
    assert_eq!(
        (quote.amount, quote.slippage_bps),
        (1_000_000_000, Some(50))
    );
    assert_eq!(quote.include_dex, ["Kit Vaults"]);
    assert!(!first.ask.contains_key("op") && !first.ask.contains_key("id"));
    assert_eq!((second.id.as_str(), second.min_interval_ms), ("s2", None));
    let quote = second.quote().unwrap();
    assert_eq!(quote.amount, 2_500_000);
    assert_eq!(quote.swap_mode.as_deref(), Some("ExactOut"));
    // A step written as text.
    assert_eq!(
        (third.id.as_str(), third.min_interval_ms),
        ("s3", Some(400))
    );
    assert_eq!(third.quote().unwrap().amount, 7);
    assert_eq!(id, "s1");
}

/// Lists the router reads as no filter, or in part: a switch or an object
/// for a list is none; in an array they are dropped, and a number is a
/// name by its digits. Over GET, `true` and `false` are switches.
#[test]
fn a_list_that_is_a_switch_is_no_filter() {
    let odd: QuoteRequest = read("requests/quote-post-odd-lists.json");
    assert!(odd.include_dex.is_empty());
    assert_eq!(odd.exclude_dex, ["Kit Curve", "7"]);
    let odd = query("requests/quote-get-switch-lists.query");
    assert!(odd.include_dex.is_empty() && odd.exclude_dex.is_empty());
    assert_eq!(odd.amount, 1_000);
}
