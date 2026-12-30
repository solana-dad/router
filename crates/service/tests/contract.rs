//! **What clients of the router read and send, held** (the public half of
//! the consumers' contract): one test a row of what a client does, over
//! the socket where the row is a request, through the same functions the
//! service answers with where it is a cause no made-up feed gives.
//!
//! The requests are written as clients write them (`tests/golden/clients`:
//! numbers as text, a venue list as comma text or in its plural spelling,
//! a quote sent back as it came, a priority fee as lamports or as a level
//! with a most), the made-up mints and wallets filled in. A client reads
//! the fields, the statuses and the words these tests read; each is held
//! as it has always been written (red: a word of a reason clients branch
//! on changes).

mod world;

use std::sync::atomic::Ordering;
use std::time::Duration;

use dad_api::parse::{quote_id, Refused};
use dad_api::ticket::{open, Secret};
use dad_api::{Code, English};
use dad_search::market::VenueIx;
use dad_search::route::{Dust, Fetching, NoAnswer, PoolRefusal, Unpriced};
use dad_venue::{Address, Refusal};
use serde_json::{json, Value};
use world::*;

/// The coin the clients trade, and its pool against SOL.
fn coin_pool(name: &str) -> dad_testkit::vaults::VaultsSpec {
    pool(
        name,
        coin(name),
        SOL,
        [1_000_000 * 1_000_000, 1_000 * E9],
        25,
    )
}

fn sol_usd() -> dad_testkit::vaults::VaultsSpec {
    pool("sol usd", SOL, USD, [100 * E9, 10_000 * 1_000_000], 30)
}

const FEE_WALLET: Address = dad_testkit::accounts::address("contract fee wallet");
const TIP_WALLET: Address = dad_testkit::accounts::address("contract tip wallet");

/// The golden request `file`, its places filled in.
fn golden(file: &str, quote: Option<&Value>) -> String {
    let text = std::fs::read_to_string(format!("tests/golden/clients/{file}")).expect(file);
    let mut text = text
        .trim_end()
        .replace("{SOL}", &SOL.to_string())
        .replace("{USD}", &USD.to_string())
        .replace("{COIN}", &coin("a").to_string())
        .replace("{WALLET}", &WALLET.to_string())
        .replace("{FEE}", &FEE_WALLET.to_string())
        .replace("{TIP}", &TIP_WALLET.to_string())
        .replace("{HASH}", &USD.to_string());
    if let Some(quote) = quote {
        text = text.replace("{QUOTE}", &quote.to_string());
    }
    text
}

/// A text of digits: an amount as clients read it, `int(str(...))`.
fn atoms(v: &Value) -> u64 {
    let text = v
        .as_str()
        .unwrap_or_else(|| panic!("an amount as text: {v}"));
    text.parse()
        .unwrap_or_else(|_| panic!("an amount of digits: {text}"))
}

/// **What a client reads of a quote**, each by its name and as it reads
/// it: amounts as digit strings, the impact as a fraction in text, each
/// step's venue and pool, the share, the slot, the id.
fn read_as_a_client(q: &Value) {
    for key in ["inAmount", "outAmount", "otherAmountThreshold"] {
        atoms(&q[key]);
    }
    let impact: f64 = q["priceImpactPct"].as_str().unwrap().parse().unwrap();
    assert!((0.0..1.0).contains(&impact), "{impact}");
    assert!(q["swapMode"].is_string() && q["slippageBps"].is_u64());
    assert!(q["contextSlot"].is_u64() && q["timeTaken"].is_number());
    assert_eq!(q["quoteId"].as_str().map(str::len), Some(16));
    let plan = q["routePlan"].as_array().unwrap();
    assert!(!plan.is_empty());
    for step in plan {
        let info = &step["swapInfo"];
        for key in ["ammKey", "label", "inputMint", "outputMint"] {
            assert!(info[key].is_string(), "{key}: {step}");
        }
        atoms(&info["inAmount"]);
        atoms(&info["outAmount"]);
        assert!(step["bps"].is_u64() && step["percent"].is_u64(), "{step}");
    }
}

/// **Row: unknown fields, numbers as text, the spellings clients use** —
/// a quote in a body (an amount as text, a list of venues to leave out as
/// comma text, a fee on the input, a bundle, kept keys), one in a query
/// (the plural spelling, a list in one comma text, a switch as `true`),
/// each answered as a client reads it.
#[test]
fn row_lenient_requests_as_clients_write_them_are_answered() {
    let s = service(vec![coin_pool("a"), sol_usd()], &[]);
    for file in ["quote-body.json", "quote-body-fee.json"] {
        let a = call(s.api, "POST", "/quote", Some(&golden(file, None)));
        assert_eq!(a.status, 200, "{file}: {}", a.body);
        read_as_a_client(&a.json());
    }
    let fee = call(
        s.api,
        "POST",
        "/quote",
        Some(&golden("quote-body-fee.json", None)),
    )
    .json();
    assert_eq!(fee["platformFee"]["feeBps"], 50);
    atoms(&fee["platformFee"]["amount"]);
    let (status, body) = get(
        s.api,
        &format!("/quote?{}", golden("quote-query.query", None)),
    );
    assert_eq!(status, 200, "{body}");
    let q: Value = serde_json::from_str(&body).unwrap();
    read_as_a_client(&q);
    assert_eq!(q["routePlan"][0]["swapInfo"]["label"], "Kit Vaults");
    // The plural spelling is read: the coin's only venue left out, no route.
    let a = call(
        s.api,
        "GET",
        &format!("/quote?{}", golden("quote-query-excluded.query", None)),
        None,
    );
    assert!(matches!(a.status, 404 | 422), "{}", a.body);
    assert_eq!(a.json()["error"], "declined", "{}", a.body);
    // A field no router reads is ignored.
    let mut odd: Value = serde_json::from_str(&golden("quote-body.json", None)).unwrap();
    odd["aFieldNoRouterReads"] = json!({"x": [1, 2]});
    let a = post(s.api, "/quote", &odd);
    assert_eq!(a.status, 200, "{}", a.body);
}

/// **Row: a quote read and sent back** — its fields by their names; the
/// quote sent back as it came is built (pair fields, a quote sent back, a
/// route ticket), each read as a client reads a build; a priority fee as
/// lamports or as a level with a most.
#[test]
fn row_a_quote_is_read_and_sent_back_and_built() {
    let s = service(
        vec![coin_pool("a"), sol_usd()],
        &[(
            "DAD_ROUTER_TICKET_SECRET",
            "a-made-up-secret-for-these-tests-only",
        )],
    );
    let q = call(
        s.api,
        "POST",
        "/quote",
        Some(&golden("quote-body.json", None)),
    )
    .json();
    read_as_a_client(&q);
    assert!(
        q["routeTicket"].is_string(),
        "a ticket where a secret is set: {q}"
    );
    for file in ["build-sent-back.json", "build-sent-back-lamports.json"] {
        let a = call(
            s.api,
            "POST",
            "/swap-instructions",
            Some(&golden(file, Some(&q))),
        );
        assert_eq!(a.status, 200, "{file}: {}", a.body);
        let b = a.json();
        read_a_build(&b);
        assert!(b["swapTransaction"].is_string(), "serialized: {b}");
        assert!(b["lastValidBlockHeight"].is_u64(), "{b}");
        assert_eq!(b["quoteId"], q["quoteId"]);
        assert_eq!(b["outAmount"], q["outAmount"]);
    }
    let a = call(
        s.api,
        "POST",
        "/swap-instructions",
        Some(&golden("build-pair.json", None)),
    );
    assert_eq!(a.status, 200, "{}", a.body);
    read_a_build(&a.json());
    // POST /swap is the same.
    let a = call(
        s.api,
        "POST",
        "/swap",
        Some(&golden("build-pair.json", None)),
    );
    assert_eq!(a.status, 200, "{}", a.body);
    let ticket = json!({
        "userPublicKey": WALLET.to_string(),
        "routeTicket": q["routeTicket"],
        "inputMint": SOL.to_string(),
        "outputMint": coin("a").to_string(),
    });
    let a = post(s.api, "/swap-instructions", &ticket);
    assert_eq!(a.status, 200, "{}", a.body);
    assert_eq!(a.json()["outAmount"], q["outAmount"]);
}

/// **Row: a quote that names its wallet is answered built** — one call,
/// `POST` or `GET`: the quote as `/quote` writes it, and in its `build`
/// what `/swap-instructions` answers for that very quote (the same id,
/// amounts, threshold and pools), the unsigned transaction where it is
/// asked; a quote with no wallet has no `build`, and a fee with no wallet
/// to pay it to is a 400 (red: `/quote` blind to the wallet, or a build
/// quoted apart from the quote it answers with).
#[test]
fn row_a_quote_that_names_its_wallet_is_answered_built() {
    let s = service(vec![coin_pool("a"), sol_usd()], &[]);
    let body = json!({
        "inputMint": SOL.to_string(),
        "outputMint": coin("a").to_string(),
        "amount": "1000000000",
        "slippageBps": 100,
        "userPublicKey": WALLET.to_string(),
        "serialize": true,
    });
    let a = post(s.api, "/quote", &body);
    assert_eq!(a.status, 200, "{}", a.body);
    let q = a.json();
    read_as_a_client(&q);
    let b = &q["build"];
    read_a_build(b);
    assert!(b["swapTransaction"].is_string(), "serialized: {b}");
    for key in ["quoteId", "inAmount", "outAmount", "otherAmountThreshold"] {
        assert_eq!(b[key], q[key], "{key}: {q}");
    }
    let pools = |plan: &Value| -> Vec<Value> {
        plan.as_array()
            .unwrap()
            .iter()
            .map(|step| step["swapInfo"]["ammKey"].clone())
            .collect()
    };
    assert_eq!(pools(&b["routePlan"]), pools(&q["routePlan"]));
    let (status, text) = get(
        s.api,
        &format!(
            "/quote?inputMint={SOL}&outputMint={}&amount=1000000000&wallet={WALLET}",
            coin("a")
        ),
    );
    assert_eq!(status, 200, "{text}");
    let g: Value = serde_json::from_str(&text).unwrap();
    read_a_build(&g["build"]);
    assert_eq!(g["build"]["quoteId"], g["quoteId"]);
    let mut alone = body.clone();
    alone.as_object_mut().unwrap().remove("userPublicKey");
    let a = post(s.api, "/quote", &alone);
    assert_eq!(a.status, 200, "{}", a.body);
    assert!(a.json().get("build").is_none(), "{}", a.body);
    let mut fee = body;
    fee["platformFeeBps"] = json!(50);
    let a = post(s.api, "/quote", &fee);
    assert_eq!(a.status, 400, "{}", a.body);
}

/// **Row: each stage's time in `Server-Timing`** — a quote says `read`,
/// `quote` and `write`, a build of a pair `read`, `quote`, `build` and
/// `write`, a build of a quote sent back no `quote`, a quote with its
/// wallet both, each in milliseconds and in order, then `total`, which
/// none of them passes; a 400 says its `total` (red: no header, a stage
/// left out).
#[test]
fn row_each_stage_is_timed_in_server_timing() {
    let s = service(vec![coin_pool("a"), sol_usd()], &[]);
    let stages = |a: &Answer| -> Vec<(String, f64)> {
        let header = a
            .header("server-timing")
            .unwrap_or_else(|| panic!("no server-timing: {:?}", a.headers));
        header
            .split(", ")
            .map(|stage| {
                let (name, dur) = stage.split_once(";dur=").expect(stage);
                (name.to_string(), dur.parse::<f64>().expect(stage))
            })
            .collect()
    };
    let names = |a: &Answer| -> Vec<String> { stages(a).into_iter().map(|(n, _)| n).collect() };
    let held = |a: &Answer| {
        let all = stages(a);
        let (total, parts) = all.split_last().unwrap();
        assert_eq!(total.0, "total");
        let sum: f64 = parts.iter().map(|(_, d)| d).sum();
        assert!(sum <= total.1 + 0.01, "{all:?}");
    };
    let q = post(
        s.api,
        "/quote",
        &serde_json::from_str::<Value>(&golden("quote-body.json", None)).unwrap(),
    );
    assert_eq!(q.status, 200, "{}", q.body);
    assert_eq!(names(&q), ["read", "quote", "write", "total"]);
    held(&q);
    let b = call(
        s.api,
        "POST",
        "/swap-instructions",
        Some(&golden("build-pair.json", None)),
    );
    assert_eq!(b.status, 200, "{}", b.body);
    assert_eq!(names(&b), ["read", "quote", "build", "write", "total"]);
    held(&b);
    let sent = call(
        s.api,
        "POST",
        "/swap-instructions",
        Some(&golden("build-sent-back.json", Some(&q.json()))),
    );
    assert_eq!(sent.status, 200, "{}", sent.body);
    assert_eq!(names(&sent), ["read", "build", "write", "total"]);
    let mut both: Value = serde_json::from_str(&golden("quote-body.json", None)).unwrap();
    both["userPublicKey"] = json!(WALLET.to_string());
    let a = post(s.api, "/quote", &both);
    assert_eq!(a.status, 200, "{}", a.body);
    assert_eq!(names(&a), ["read", "quote", "build", "write", "total"]);
    let bad = call(s.api, "GET", "/quote?inputMint=x", None);
    assert_eq!(bad.status, 400);
    assert_eq!(names(&bad), ["total"]);
}

/// **What a client reads of a build**, each by its name.
fn read_a_build(b: &Value) {
    let swaps = b["swapInstructions"].as_array().expect("swapInstructions");
    assert!(!swaps.is_empty());
    assert!(b["swapInstruction"]["programId"].is_string());
    for key in ["setupInstructions", "otherInstructions"] {
        assert!(b[key].is_array(), "{key}");
    }
    for ix in swaps
        .iter()
        .chain(b["setupInstructions"].as_array().unwrap())
    {
        assert!(ix["programId"].is_string() && ix["data"].is_string());
        for meta in ix["accounts"].as_array().unwrap() {
            assert!(meta["pubkey"].is_string());
            assert!(meta["isSigner"].is_boolean() && meta["isWritable"].is_boolean());
        }
    }
    let config = &b["transactionConfig"];
    assert!(config["computeUnitLimit"].is_u64(), "{b}");
    assert!(config["loadedAccountsDataSizeLimit"].is_u64(), "{b}");
    for key in ["inAmount", "outAmount", "otherAmountThreshold"] {
        atoms(&b[key]);
    }
    assert!(b["maxAmountIn"].is_u64() && b["minReturn"].is_u64());
    atoms(&b["costs"]["rentLamports"]);
    atoms(&b["costs"]["priorityFeeLamports"]);
    assert!(b["routePlan"][0]["swapInfo"]["ammKey"].is_string());
    assert_eq!(b["txVersion"], "v1");
}

/// The steps of `q`'s route as a client splices them: each whole, its
/// share the whole.
fn spliced(q: &Value) -> Vec<Value> {
    q["routePlan"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| json!({"swapInfo": step["swapInfo"], "percent": 100, "bps": 10000}))
        .collect()
}

/// **Row: a client splices its own quote** — a cycle from a buy and a
/// sell on one pool (the input the output, the pool twice, no quote id,
/// its own impact), and a chain through a pair (two quotes, the first
/// leg's fee): each built as it is sent, a cycle that loses included.
#[test]
fn row_a_spliced_cycle_and_a_chain_through_a_pair_are_built_as_sent() {
    let s = service(vec![coin_pool("a"), coin_pool("b"), sol_usd()], &[]);
    let quote = |input: Address, output: Address, amount: &str, extra: Value| {
        let mut body = json!({
            "inputMint": input.to_string(),
            "outputMint": output.to_string(),
            "amount": amount,
            "swapMode": "ExactIn",
            "slippageBps": 100,
            "maxHops": 2,
            "allowSplit": false,
        });
        for (k, v) in extra.as_object().unwrap() {
            body[k] = v.clone();
        }
        let a = post(s.api, "/quote", &body);
        assert_eq!(a.status, 200, "{}", a.body);
        a.json()
    };
    // The cycle: buy, then sell what the buy gave.
    let buy = quote(SOL, coin("a"), "1000000000", json!({}));
    let sell = quote(
        coin("a"),
        SOL,
        buy["outAmount"].as_str().unwrap(),
        json!({}),
    );
    let mut plan = spliced(&buy);
    plan.extend(spliced(&sell));
    let out = atoms(&sell["outAmount"]);
    let cycle = json!({
        "inputMint": SOL.to_string(),
        "outputMint": SOL.to_string(),
        "inAmount": buy["inAmount"],
        "outAmount": out.to_string(),
        "otherAmountThreshold": (out - out / 100).to_string(),
        "swapMode": "ExactIn",
        "slippageBps": 100,
        "priceImpactPct": "0.0042",
        "routePlan": plan,
        "contextSlot": buy["contextSlot"].as_u64().min(sell["contextSlot"].as_u64()),
    });
    let a = post(
        s.api,
        "/swap-instructions",
        &json!({"userPublicKey": WALLET.to_string(), "wrapAndUnwrapSol": true, "serialize": false, "quoteResponse": cycle}),
    );
    assert_eq!(
        a.status, 200,
        "a cycle that loses is built as sent: {}",
        a.body
    );
    let b = a.json();
    read_a_build(&b);
    assert_eq!(b["routePlan"].as_array().unwrap().len(), 2);
    // The chain through the pair: coin a to SOL, its fee on the input,
    // then SOL to coin b.
    let first = quote(
        coin("a"),
        SOL,
        "5000000000",
        json!({"platformFeeBps": 50, "feeOnInput": true}),
    );
    let second = quote(
        SOL,
        coin("b"),
        first["outAmount"].as_str().unwrap(),
        json!({}),
    );
    let mut plan = spliced(&first);
    plan.extend(spliced(&second));
    let out = atoms(&second["outAmount"]);
    let impact: f64 = first["priceImpactPct"]
        .as_str()
        .unwrap()
        .parse::<f64>()
        .unwrap()
        + second["priceImpactPct"]
            .as_str()
            .unwrap()
            .parse::<f64>()
            .unwrap();
    let chain = json!({
        "inputMint": coin("a").to_string(),
        "outputMint": coin("b").to_string(),
        "inAmount": first["inAmount"],
        "outAmount": out.to_string(),
        "otherAmountThreshold": (out - out / 100).to_string(),
        "swapMode": "ExactIn",
        "slippageBps": 100,
        "priceImpactPct": impact.to_string(),
        "routePlan": plan,
        "platformFee": first["platformFee"],
        "contextSlot": first["contextSlot"],
    });
    let a = post(
        s.api,
        "/swap-instructions",
        &json!({
            "userPublicKey": WALLET.to_string(),
            "wrapAndUnwrapSol": true,
            "serialize": false,
            "quoteResponse": chain,
            "feeAccount": FEE_WALLET.to_string(),
            "feeBps": 50,
        }),
    );
    assert_eq!(
        a.status, 200,
        "a chain through a pair is built as sent: {}",
        a.body
    );
    let b = a.json();
    read_a_build(&b);
    assert_eq!(b["outAmount"].as_str(), Some(out.to_string().as_str()));
}

/// The body of `none`, as the service answers a quote with no route.
fn refused(none: &NoAnswer) -> (u16, Value) {
    let modules = kit();
    let infos: Vec<&'static dad_venue::Info> = modules.iter().map(|m| m.venue().info()).collect();
    let venues = dad_api::labels::Venues::new(&infos, &English);
    let reply = dad_api::quote::refused(none, &venues).reply(&English, Some(&quote_id(7)));
    let body = reply.to_vec();
    (reply.status, serde_json::from_slice(&body).unwrap())
}

/// Whether `text` holds `word` between word boundaries, as a client's
/// expression `\bword\b` finds it.
fn has_word(text: &str, word: &str) -> bool {
    let bytes = text.as_bytes();
    let w = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    text.match_indices(word).any(|(at, _)| {
        let end = at + word.len();
        (at == 0 || !w(bytes[at - 1])) && (end == bytes.len() || !w(bytes[end]))
    })
}

/// What a client matches a refusal by: its reasons joined, else its
/// reason, else its error.
fn said(body: &Value) -> String {
    if let Some(reasons) = body["reasons"].as_array() {
        return reasons
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("; ");
    }
    body["reason"]
        .as_str()
        .or(body["error"].as_str())
        .unwrap_or_default()
        .to_string()
}

/// **Row: a word a cause, the words a client retries and requotes on** —
/// a pool behind the gate is 422 `stale`; accounts being read 422
/// `cold_unresolved`; a pool its module does not price 422 `unsupported`;
/// a route that does not build 422 `unbuildable`; an account a pool needs
/// that is not held 422 `missing_account`, each `declined`, each found by
/// a client's own expression (red: a word changes); and a coin never seen
/// whose reads do not come in time is `cold_unresolved` over the socket.
#[test]
fn row_a_word_a_cause_that_clients_retry_and_requote_on() {
    let pool = Address::new_from_array([3; 32]);
    let missing = Address::new_from_array([4; 32]);
    let refusal = |why| {
        NoAnswer::Refused(PoolRefusal {
            pool,
            venue: VenueIx(1),
            why: Unpriced::Refused(why),
        })
    };
    let causes = [
        (NoAnswer::Gated, 422, "stale"),
        (
            NoAnswer::Fetching(Fetching::default()),
            422,
            "cold_unresolved",
        ),
        (
            refusal(Refusal::Unsupported("a made-up kind")),
            422,
            "unsupported",
        ),
        (
            NoAnswer::Unbuildable("a made-up build word"),
            422,
            "unbuildable",
        ),
        (refusal(Refusal::NotHeld(missing)), 422, "missing_account"),
    ];
    for (none, status, word) in causes {
        let (got, body) = refused(&none);
        assert_eq!(
            (got, body["error"].as_str()),
            (status, Some("declined")),
            "{word}: {body}"
        );
        assert_eq!(body["reason"], word, "{body}");
        assert!(has_word(&said(&body), word), "{word}: {body}");
        assert_eq!(body["quoteId"], "0000000000000007");
    }
    // The account a pool needs is named.
    let (_, body) = refused(&refusal(Refusal::NotHeld(missing)));
    assert_eq!(body["account"], missing.to_string());
    // Over the socket: a coin never seen, its reads late.
    let s = service(
        vec![sol_usd()],
        &[
            ("DAD_ROUTER_REQUEST_COLD_MS", "200"),
            ("DAD_ROUTER_REQUEST_QUOTE_MS", "5000"),
        ],
    );
    s.node
        .delay_ms
        .store(2_000, std::sync::atomic::Ordering::Relaxed);
    let a = call(
        s.api,
        "GET",
        &format!(
            "/quote?inputMint={SOL}&outputMint={}&amount=1000000",
            coin("never")
        ),
        None,
    );
    assert_eq!(a.status, 422, "{}", a.body);
    let body = a.json();
    assert_eq!(body["error"], "declined");
    assert!(has_word(&said(&body), "cold_unresolved"), "{body}");
}

/// **Row: a sale's leg left out on `no_depth`, a sale declined otherwise
/// named** — pools of the pair that fill nothing are 422 `no_depth`, a
/// sale of nothing the pair can sell 422 `no_depth` too, dust 422
/// `low_liquidity` with its number (the venue, the hub's mint and amount);
/// a pair with no pool 404 `no_route` (red: a word changes).
#[test]
fn row_a_sale_declined_is_no_depth_or_low_liquidity_with_its_number() {
    let hub = Address::new_from_array([5; 32]);
    for (none, status, word) in [
        (NoAnswer::NoDepth, 422, "no_depth"),
        (
            NoAnswer::NothingToSell {
                pools_of_pair: true,
            },
            422,
            "no_depth",
        ),
        (NoAnswer::NoRoute, 404, "no_route"),
        (
            NoAnswer::LowLiquidity(Dust {
                pool: Address::new_from_array([6; 32]),
                venue: VenueIx(1),
                hub_mint: hub,
                hub_amount: 4_271_853,
            }),
            422,
            "low_liquidity",
        ),
    ] {
        let (got, body) = refused(&none);
        assert_eq!(got, status, "{word}: {body}");
        assert_eq!(body["error"], "declined");
        assert_eq!(body["reason"], word, "{body}");
    }
    let (_, body) = refused(&NoAnswer::LowLiquidity(Dust {
        pool: Address::new_from_array([6; 32]),
        venue: VenueIx(1),
        hub_mint: hub,
        hub_amount: 4_271_853,
    }));
    assert_eq!(body["liquidity"]["hubMint"], hub.to_string());
    assert_eq!(body["liquidity"]["hubAmount"], "4271853");
    assert_eq!(body["liquidity"]["venue"], "Kit Vaults");
    // Over the socket: a coin with no pool, every candidate looked for.
    let s = service(vec![sol_usd()], &[]);
    let a = call(
        s.api,
        "GET",
        &format!(
            "/quote?inputMint={USD}&outputMint={}&amount=1000000",
            coin("no pool")
        ),
        None,
    );
    assert!(matches!(a.status, 404 | 422), "{}", a.body);
    assert_eq!(a.json()["error"], "declined");
}

/// **Row: the statuses clients branch on** — `/ready` 503 then 200 on
/// both ports, its `reasons` an array; a quote while not ready 503
/// `not_ready` with its reasons; a quote sent back through a pool the
/// router does not hold 409 `declined` `pool_missing`.
#[test]
fn row_the_statuses_clients_branch_on() {
    let cold = start(kit(), Vec::new(), &[], None, false);
    for port in [cold.api, cold.metrics] {
        let (status, body) = get(port, "/ready");
        assert_eq!(status, 503, "{body}");
        let body: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(body["ready"], false);
        assert!(body["reasons"].as_array().is_some_and(|r| !r.is_empty()));
    }
    let a = call(
        cold.api,
        "GET",
        &format!("/quote?inputMint={SOL}&outputMint={USD}&amount=1"),
        None,
    );
    assert_eq!(a.status, 503, "{}", a.body);
    let body = a.json();
    assert!(body["reasons"].is_array(), "{body}");
    assert!(has_word(&body["error"].to_string(), "not_ready"), "{body}");
    drop(cold);
    let s = service(vec![coin_pool("a"), sol_usd()], &[]);
    for port in [s.api, s.metrics] {
        let (status, body) = get(port, "/ready");
        assert_eq!(status, 200, "{body}");
        let body: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            (body["ready"].clone(), body["reasons"].clone()),
            (json!(true), json!([]))
        );
    }
    let mut q = call(
        s.api,
        "POST",
        "/quote",
        Some(&golden("quote-body.json", None)),
    )
    .json();
    q["routePlan"][0]["swapInfo"]["ammKey"] = json!(Address::new_from_array([9; 32]).to_string());
    let a = post(
        s.api,
        "/swap-instructions",
        &json!({"userPublicKey": WALLET.to_string(), "quoteResponse": q}),
    );
    assert_eq!(a.status, 409, "{}", a.body);
    let body = a.json();
    assert_eq!(
        (body["error"].clone(), body["reason"].clone()),
        (json!("declined"), json!("pool_missing"))
    );
}

/// **Row: a route sent back through a venue that does not serve the
/// wallet** — 409 `declined` `venue_unavailable`, the venue named by the
/// label its step carries, and nothing else said; the route is not
/// changed.
#[test]
fn row_a_route_sent_back_names_the_venue_that_does_not_serve_the_wallet() {
    let s = service(vec![coin_pool("a"), sol_usd()], &[]);
    let q = call(
        s.api,
        "POST",
        "/quote",
        Some(&golden("quote-body.json", None)),
    )
    .json();
    let a = post(
        s.api,
        "/swap-instructions",
        &json!({"userPublicKey": dad_testkit::UNSERVED.to_string(), "quoteResponse": q}),
    );
    assert_eq!(a.status, 409, "{}", a.body);
    let body = a.json();
    assert_eq!(
        body,
        json!({
            "error": "declined",
            "reason": "venue_unavailable",
            "quoteId": q["quoteId"],
            "code": "venue_unavailable",
            "venue": q["routePlan"][0]["swapInfo"]["label"],
        })
    );
}

/// **Row: a venue whose word on the wallet was not read** — 503 `declined`
/// `trader_unread`, never the 409 of a venue that refuses the wallet: the
/// venue named by the label its step carries, and no wallet or account,
/// in the answer and in the log. A read that hangs is answered so within
/// `request.build_ms`, not `request_deadline`. The route sent back is not
/// changed: once the node answers it is built, or, the account there,
/// refused by the venue.
#[test]
fn row_a_wallet_a_venue_could_not_judge_is_said_apart_from_its_refusal() {
    let s = service(
        vec![coin_pool("a"), sol_usd()],
        &[("DAD_ROUTER_REQUEST_BUILD_MS", "1000")],
    );
    let quote = golden("quote-body.json", None);
    let q = call(s.api, "POST", "/quote", Some(&quote)).json();
    let (wallet, standing) = (
        dad_testkit::JUDGED.to_string(),
        dad_testkit::standing(&dad_testkit::JUDGED).to_string(),
    );
    let sent = json!({"userPublicKey": wallet, "quoteResponse": q});
    let mut said = sent.clone();
    said["userAccounts"] = json!({ standing.as_str(): "absent" });
    let mut fresh: Value = serde_json::from_str(&quote).unwrap();
    fresh["userPublicKey"] = json!(wallet);
    let unread = |path: &str, body: &Value| {
        let a = post(s.api, path, body);
        assert_eq!(a.status, 503, "{}", a.body);
        let mut answer = a.json();
        let id = answer.as_object_mut().unwrap().remove("quoteId").unwrap();
        assert_eq!(id == q["quoteId"], body["quoteResponse"].is_object());
        assert_eq!(
            answer,
            json!({
                "error": "declined",
                "reason": "trader_unread",
                "code": "trader_unread",
                "venue": q["routePlan"][0]["swapInfo"]["label"],
            })
        );
    };
    let asked = [
        ("/swap-instructions", &sent),
        ("/swap-instructions", &said),
        ("/swap-instructions", &fresh),
        ("/quote", &fresh),
    ];
    s.node.fail.store(true, Ordering::Relaxed);
    for (path, body) in asked {
        unread(path, body);
    }
    s.node.fail.store(false, Ordering::Relaxed);
    s.node.delay_ms.store(3_000, Ordering::Relaxed);
    for (path, body) in asked {
        unread(path, body);
    }
    s.node.delay_ms.store(0, Ordering::Relaxed);
    for (path, body) in asked {
        let a = post(s.api, path, body);
        assert_eq!(a.status, 200, "{}", a.body);
    }
    let there = dad_testkit::accounts::account(USD, vec![1], 1);
    let key = dad_testkit::standing(&dad_testkit::JUDGED);
    s.node.chain.lock().unwrap().put(key, there);
    for (path, body) in asked {
        let a = post(s.api, path, body);
        assert_eq!(a.status, 409, "{}", a.body);
        assert_eq!(a.json()["code"], "venue_unavailable", "{}", a.body);
    }
    for line in s.lines.lines() {
        assert!(!line.contains(&standing), "{line}");
        assert!(!line.contains(&wallet), "{line}");
    }
}

/// `body` posted to `path`: its status, its body, and the id the log's
/// one line of that request has, which is the request's own.
fn asked(s: &Service, path: &str, body: &Value) -> (u16, Value, String) {
    let of_path = format!("\"path\":\"{path}\"");
    let lines = || {
        let mut lines = s.lines.of("request");
        lines.retain(|line| line.contains(&of_path));
        lines
    };
    let before = lines().len();
    let a = post(s.api, path, body);
    assert!(until(|| lines().len() > before), "no line of {path}");
    let lines = lines();
    assert_eq!(lines.len(), before + 1, "{lines:?}");
    let line: Value = serde_json::from_str(&lines[before]).unwrap();
    assert_eq!(line["status"], a.status, "{line}");
    let answer = a.json();
    if let Some(code) = answer.get("code") {
        assert_eq!(&line["code"], code, "{line}");
    }
    let own = line["quoteId"].as_str().expect("an id").to_string();
    (a.status, answer, own)
}

/// **Row: a refusal for the wallet names the quote it is of** — the
/// `quoteId` a client sent back, or its ticket was signed with, on the 409
/// `venue_unavailable` and the 503 `trader_unread` as on the 200, on both
/// paths, whole answers held; the log keeps the request's own id, and no
/// other quote is made. A quote with no id that reads, a pair, a plan
/// refused as it is read, another decline and `/quote` answer the
/// request's own, as before (red: a client that checks the id takes the
/// refusal of its quote for another's).
#[test]
fn row_a_wallet_refused_is_answered_with_the_id_of_its_quote() {
    let secret = "a-made-up-secret-for-these-tests-only";
    let s = service(
        vec![coin_pool("a"), sol_usd()],
        &[("DAD_ROUTER_TICKET_SECRET", secret)],
    );
    let pair = golden("quote-body.json", None);
    let q = call(s.api, "POST", "/quote", Some(&pair)).json();
    let sent = q["quoteId"].as_str().unwrap();
    let label = &q["routePlan"][0]["swapInfo"]["label"];
    let mut renamed = q.clone();
    renamed["quoteId"] = json!("5F3C2A10000000C7");
    let with = |key: &str, plan: &Value, wallet: Address| {
        let mut body = json!({"userPublicKey": wallet.to_string()});
        body[key] = plan.clone();
        body
    };
    let plans = [
        ("quoteResponse", &q, sent),
        ("quoteResponse", &renamed, "5f3c2a10000000c7"),
        ("routeTicket", &q["routeTicket"], sent),
    ];
    let refusals = [
        (dad_testkit::UNSERVED, 409, "venue_unavailable"),
        (dad_testkit::JUDGED, 503, "trader_unread"),
    ];
    let paths = ["/swap", "/swap-instructions"];
    // The harness quotes as it starts: this one's line is the last.
    let its = |line: &String| line.contains(sent);
    assert!(until(|| s.lines.of("quote").last().is_some_and(its)));
    let quotes = s.lines.of("quote");
    s.node.fail.store(true, Ordering::Relaxed);
    for path in paths {
        for (key, plan, id) in plans {
            for (wallet, status, word) in refusals {
                let (got, body, own) = asked(&s, path, &with(key, plan, wallet));
                assert_eq!(got, status, "{path} {key}: {body}");
                assert_eq!(
                    body,
                    json!({
                        "error": "declined",
                        "reason": word,
                        "quoteId": id,
                        "code": word,
                        "venue": label,
                    }),
                    "{path} {key}"
                );
                assert_ne!(own, id, "{path} {key}: the log's");
            }
        }
    }
    assert_eq!(s.lines.of("quote"), quotes, "no other quote is made");

    // The request's own id: no id that reads, and a pair.
    let own_id = |path: &str, body: &Value, status: u16, word: &str| {
        let (got, answer, own) = asked(&s, path, body);
        assert_eq!(got, status, "{path}: {answer}");
        let key = if status == 400 { "error" } else { "reason" };
        assert_eq!(answer[key], word, "{path}: {answer}");
        assert_eq!(answer["quoteId"], own.as_str(), "{path}: {answer}");
        assert_ne!(own, sent, "{path}");
    };
    let ids = [
        json!(null),
        json!(""),
        json!("not hex"),
        json!("15f3c2a10000000c7"),
    ];
    for path in paths {
        for (wallet, status, word) in refusals {
            for id in &ids {
                let mut q = q.clone();
                q["quoteId"] = id.clone();
                own_id(path, &with("quoteResponse", &q, wallet), status, word);
            }
            let mut fresh: Value = serde_json::from_str(&pair).unwrap();
            fresh["userPublicKey"] = json!(wallet.to_string());
            own_id(path, &fresh, status, word);
            own_id("/quote", &fresh, status, word);
        }
    }
    s.node.fail.store(false, Ordering::Relaxed);

    // Another decline of a quote accepted.
    let mut gone = q.clone();
    gone["routePlan"][0]["swapInfo"]["ammKey"] =
        json!(Address::new_from_array([9; 32]).to_string());
    // Plans refused as they are read: the same ticket signed with another
    // secret, one of another amount, a quote with no route.
    let key = |key: &str| Secret::new(key.as_bytes()).unwrap();
    let ticket = q["routeTicket"].as_str().unwrap();
    let signed = open(ticket, &key(secret), 0).expect("the router's own");
    let forged = key("another-made-up-secret").issue(&signed).unwrap();
    let mut other = with("routeTicket", &q["routeTicket"], dad_testkit::UNSERVED);
    other["amount"] = json!("7");
    let mut empty = q.clone();
    empty["routePlan"] = json!([]);
    for path in paths {
        own_id(
            path,
            &with("quoteResponse", &gone, WALLET),
            409,
            "pool_missing",
        );
        let forged = with("routeTicket", &json!(forged), dad_testkit::UNSERVED);
        own_id(path, &forged, 400, "invalid_route_ticket");
        own_id(path, &other, 400, "route_ticket_mismatch");
        let empty = with("quoteResponse", &empty, dad_testkit::UNSERVED);
        own_id(path, &empty, 400, "bad_request");
        // And the 200, as it was.
        for (key, plan, id) in plans {
            let (status, built, _) = asked(&s, path, &with(key, plan, dad_testkit::JUDGED));
            assert_eq!(status, 200, "{path} {key}: {built}");
            assert_eq!(built["quoteId"], id, "{path} {key}");
            assert_eq!(built["outAmount"], q["outAmount"], "{path} {key}");
        }
    }
}

/// **Row: the keys clients read of `/ready` and `/venues`** — `ready`,
/// `reasons`, `red_pass`, `probation` beside them where there are some;
/// `venues`, each row's `dex`, `buildable`, `servable`, `oracle.verdict`;
/// the whole of `/venues` as the golden file has it.
#[test]
fn row_the_keys_of_ready_and_venues() {
    let s = service(vec![coin_pool("a"), sol_usd()], &[]);
    let (_, ready) = get(s.metrics, "/ready");
    let ready: Value = serde_json::from_str(&ready).unwrap();
    assert!(ready["ready"].is_boolean() && ready["reasons"].is_array());
    for key in ["red_pass", "probation"] {
        assert!(ready.get(key).is_none_or(Value::is_array), "{key}: {ready}");
    }
    let (_, venues) = get(s.api, "/venues");
    let body: Value = serde_json::from_str(&venues).unwrap();
    let rows = body["venues"].as_array().unwrap();
    assert!(!rows.is_empty());
    for row in rows {
        assert!(row["dex"].is_string());
        assert!(row["buildable"].is_boolean() && row["servable"].is_boolean());
        assert!(row["oracle"]["verdict"].is_string());
    }
    // A client keeps the rows it can build and serve, by their label.
    let kept: Vec<&str> = rows
        .iter()
        .filter(|r| r["buildable"] == true && r["servable"] == true)
        .map(|r| r["dex"].as_str().unwrap())
        .collect();
    assert_eq!(kept, ["Kit Curve", "Kit Vaults", "Kit Walk"]);
    let file = "tests/golden/clients/venues.json";
    if std::env::var_os("DAD_WRITE_GOLDEN").is_some() {
        std::fs::write(file, format!("{venues}\n")).unwrap();
    }
    let golden = std::fs::read_to_string(file).unwrap_or_default();
    assert_eq!(venues, golden.trim_end(), "{file}");
}

/// **Row: `/health`, `/ready`, a SOL to dollar quote** — what a watcher
/// asks: `ok`, 200, and an `outAmount` it reads as a whole number.
#[test]
fn row_a_watcher_asks_health_ready_and_a_sol_quote() {
    let s = service(vec![sol_usd()], &[]);
    assert_eq!(get(s.api, "/health"), (200, "ok".to_string()));
    assert_eq!(get(s.api, "/ready").0, 200);
    let (status, body) = get(
        s.api,
        &format!("/quote?{}", golden("quote-probe.query", None)),
    );
    assert_eq!(status, 200, "{body}");
    let q: Value = serde_json::from_str(&body).unwrap();
    let out = atoms(&q["outAmount"]);
    assert!(out > 90 * 1_000_000 && out < 100 * 1_000_000, "{out}");
    // A client's own instructions in one transaction, answered.
    let a = call(s.api, "POST", "/tx/v1", Some(&golden("tx-v1.json", None)));
    assert_eq!(a.status, 200, "{}", a.body);
    assert!(a.json()["swapTransaction"].is_string());
}

/// **Row: series read by their exact line** — `dad_router_quotes_total`
/// with no label, `dad_router_declines_total{reason="stale"}` with the
/// reason alone; a decline counted under its word; the latency of quotes
/// in buckets (red: a line's name or label changes).
#[test]
fn row_series_read_by_their_exact_line() {
    let s = service(vec![sol_usd()], &[]);
    let (_, text) = get(s.metrics, "/metrics");
    let line = |name: &str| -> Option<u64> {
        text.lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix(' ')?.parse().ok())
    };
    let quotes = line("dad_router_quotes_total").expect("dad_router_quotes_total");
    assert_eq!(
        line("dad_router_declines_total{reason=\"stale\"}"),
        Some(0),
        "{text}"
    );
    let a = call(
        s.api,
        "GET",
        &format!(
            "/quote?inputMint={USD}&outputMint={}&amount=1000000",
            coin("no pool")
        ),
        None,
    );
    let reason = a.json()["reason"].as_str().unwrap().to_string();
    std::thread::sleep(Duration::from_millis(20));
    let (_, text) = get(s.metrics, "/metrics");
    let line = |name: &str| -> Option<u64> {
        text.lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix(' ')?.parse().ok())
    };
    assert_eq!(line("dad_router_quotes_total"), Some(quotes + 1), "{text}");
    assert_eq!(
        line(&format!("dad_router_declines_total{{reason=\"{reason}\"}}")),
        Some(1),
        "{text}"
    );
    assert!(
        text.lines()
            .any(|l| l.starts_with("dad_router_quote_latency_us_bucket{le=\"")),
        "{text}"
    );
    assert!(line("dad_router_quote_latency_us_count").is_some_and(|n| n >= 1));
}

/// The refusals that keep their words whatever else changes: every code
/// a client branches on, its status and its `reason`.
#[test]
fn the_words_clients_branch_on_keep_their_status_and_reason() {
    let table = [
        (Code::RereadGate, 422, "stale"),
        (Code::RereadLimit, 422, "stale"),
        (Code::Fetching, 422, "cold_unresolved"),
        (Code::Discovering, 422, "cold_unresolved"),
        (Code::Unsupported, 422, "unsupported"),
        (Code::Unbuildable, 422, "unbuildable"),
        (Code::NotHeld, 422, "missing_account"),
        (Code::NoDepth, 422, "no_depth"),
        (Code::NothingToSell, 422, "no_depth"),
        (Code::LowLiquidity, 422, "low_liquidity"),
        (Code::NoPool, 404, "no_route"),
        (Code::WireLimit, 422, "wire_limit"),
        (Code::PoolMissing, 409, "pool_missing"),
        (Code::ProgramHopLimit, 422, "program_hop_limit"),
        (Code::DarkTrader, 422, "dark_trader"),
        (Code::ZeroAmount, 400, "zero_amount"),
    ];
    for (code, status, reason) in table {
        let reply = Refused::new(code, "").reply(&English, None);
        let body: Value = serde_json::from_slice(&reply.to_vec()).unwrap();
        assert_eq!(
            (reply.status, body["reason"].as_str()),
            (status, Some(reason)),
            "{code:?}"
        );
    }
}

/// **Row: what a client counts quotes by** — `dad_router_quotes_total`
/// grows by one for every `/quote` read as a request, whatever its answer
/// (served, a 400 of a field, declined, 503 not ready), as it always has;
/// not for a body that is no request's shape, nor for a build's quote of
/// its pair (red: the router's own count of quotes it answered).
#[test]
fn row_quotes_total_counts_every_quote_request() {
    let quotes = |metrics: u16| series(metrics, "dad_router_quotes_total").expect("the line");
    let cold = start(kit(), Vec::new(), &[], None, false);
    let started = until(|| get(cold.api, "/ready").1.contains("\"memory\""));
    assert!(started);
    let before = quotes(cold.metrics);
    let a = call(
        cold.api,
        "GET",
        &format!("/quote?inputMint={SOL}&outputMint={USD}&amount=1"),
        None,
    );
    assert_eq!(a.status, 503, "{}", a.body);
    assert_eq!(quotes(cold.metrics), before + 1, "a quote while not ready");
    drop(cold);
    let s = service(vec![coin_pool("a"), sol_usd()], &[]);
    let before = quotes(s.metrics);
    let served = call(
        s.api,
        "POST",
        "/quote",
        Some(&golden("quote-body.json", None)),
    );
    assert_eq!(served.status, 200);
    let bad = call(
        s.api,
        "GET",
        &format!("/quote?inputMint={SOL}&outputMint={USD}&amount=1000&slippageBps=10001"),
        None,
    );
    assert_eq!(bad.status, 400);
    let declined = call(
        s.api,
        "GET",
        &format!(
            "/quote?inputMint={USD}&outputMint={}&amount=1000000",
            coin("no pool")
        ),
        None,
    );
    assert!(declined.status >= 400);
    assert_eq!(
        quotes(s.metrics),
        before + 3,
        "served, a 400 of a field, declined"
    );
    // No request's shape: not a quote request.
    assert_eq!(call(s.api, "GET", "/quote?amount=x", None).status, 400);
    // A build's quote of its pair: not a quote request.
    let built = call(
        s.api,
        "POST",
        "/swap-instructions",
        Some(&golden("build-pair.json", None)),
    );
    assert_eq!(built.status, 200, "{}", built.body);
    assert_eq!(quotes(s.metrics), before + 3);
}

/// **Row: a tip named only by its lamports** (`jitoTipLamports`, no
/// `tipWallet`) goes to the public tip account the router has always
/// tipped (red: a 400 for want of a setting).
#[test]
fn row_a_tip_named_by_its_lamports_alone_goes_to_the_public_tip_account() {
    let s = service(vec![coin_pool("a"), sol_usd()], &[]);
    let a = post(
        s.api,
        "/swap-instructions",
        &json!({
            "userPublicKey": WALLET.to_string(),
            "inputMint": SOL.to_string(),
            "outputMint": coin("a").to_string(),
            "amount": "1000000000",
            "prioritizationFeeLamports": {"jitoTipLamports": 10000},
        }),
    );
    assert_eq!(a.status, 200, "{}", a.body);
    let tip = "96gYZGLnJYVFmbjzopPSU6QiEV5fGqZNyN9nmNhvrZU5";
    assert!(a.body.contains(tip), "{}", a.body);
    assert_eq!(a.json()["costs"]["tipLamports"], "10000");
}

/// **Row: `/ready`'s warming keys** — `warming.reread_done_to` and
/// `warming.covered_since` by those names, a zero written as 0, while the
/// reread is behind; no `warming` when it is not.
#[test]
fn row_the_warming_keys_of_ready() {
    let view = dad_api::ReadyView {
        warming: Some(dad_api::shapes::Warming {
            reread_done_to: 0,
            covered_since: 412_000_450,
        }),
        ..dad_api::ReadyView::default()
    };
    let body = serde_json::to_value(dad_service::ops::ready_body(&view, &English)).unwrap();
    assert_eq!(body["warming"]["reread_done_to"], json!(0));
    assert_eq!(body["warming"]["covered_since"], json!(412_000_450u64));
    let body = serde_json::to_value(dad_service::ops::ready_body(
        &dad_api::ReadyView::default(),
        &English,
    ))
    .unwrap();
    assert!(body.get("warming").is_none(), "{body}");
}

/// **Row: a quote of no amount** is 400 `zero_amount`, as a client's page
/// branches on.
#[test]
fn row_a_quote_of_no_amount_is_400_zero_amount() {
    let s = service(vec![sol_usd()], &[]);
    let a = call(
        s.api,
        "GET",
        &format!("/quote?inputMint={SOL}&outputMint={USD}&amount=0"),
        None,
    );
    assert_eq!(a.status, 400, "{}", a.body);
    assert_eq!(a.json()["reason"], "zero_amount", "{}", a.body);
}
