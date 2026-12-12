//! **A build signs no route a pool not read yet could beat.** A quote
//! with a route in memory is answered at once, with a ticket, while what
//! its coin misses is read behind it. A build of that ticket, of that
//! quote sent back, or of a ticket of the live stream, is no faster way
//! to sign the route memory gave: where the coin was not looked for in
//! full, the build waits for its read as the build of a pair does, and
//! is answered `discovering` where the read does not land within
//! `request.cold_ms`; the route is then priced again on what the read
//! brought and held to the guard against the pair's price, as a quote
//! sent back always was.
//!
//! The state of each test: a thin pool of a coin against SOL, priced far
//! off the coin's market (a coin for 64 SOL), is held; the pool the coin
//! derives, deep and at the market, is on the node and not read.

mod world;

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use dad_api::build::BuildAsk;
use dad_api::parse::Refused;
use dad_api::quote::QuoteAsk;
use dad_api::Code;
use dad_router::build::Building;
use dad_router::settings::Secret;
use dad_router::Quoted;
use dad_search::route::Flags;
use dad_testkit::accounts::{address, Chain};
use dad_testkit::vaults::VaultsSpec;
use dad_venue::Address;
use serde_json::{json, Value};
use world::*;

const THIN: Address = address("unread thin pool");

fn x() -> Address {
    coin("unread x")
}

/// The state of these tests on a router whose node holds a read of the
/// background lane `slow_ms`, and whose requests wait `cold_ms` at most;
/// the deep pool the coin derives.
fn unread(slow_ms: u64, cold_ms: u32) -> (World, VaultsSpec) {
    let thin = VaultsSpec::new(THIN, x(), SOL, [1 << 28, 1 << 34]);
    let deep = VaultsSpec::canonical(x(), [1 << 40, 1 << 40]);
    let mut more = Chain::new();
    deep.put(&mut more);
    let mut settings = settings();
    settings.ticket.secret = Some(Secret::new("a made-up secret of these tests"));
    settings.request.cold_ms = cold_ms;
    let modules = kit();
    let rowed = modules.clone();
    let w = world_node(
        modules,
        vec![thin],
        Vec::new(),
        &more,
        settings,
        &rowed,
        None,
        |node| node.slow.store(slow_ms, Ordering::Relaxed),
    );
    (w, deep)
}

/// A hundredth of a SOL for the coin.
fn asked(w: &World) -> QuoteAsk {
    w.quote_ask(json!({
        "inputMint": SOL.to_string(),
        "outputMint": x().to_string(),
        "amount": "10000000",
    }))
}

/// A quote of [`asked`], answered at once through the thin pool, with a
/// ticket.
fn at_once(w: &World, asked: &QuoteAsk) -> Quoted {
    let quoted = block_on(w.router.quote_request(asked)).expect("served");
    let found = quoted.answer.as_ref().expect("a route");
    assert_eq!(found.routes[0].steps[0].pool, THIN, "answered at once");
    assert!(quoted.ticket.is_some(), "a ticket issued");
    quoted
}

fn ask_of(w: &World, plan: Value) -> BuildAsk {
    let mut body = json!({ "userPublicKey": WALLET.to_string() });
    if let Value::Object(fields) = plan {
        for (k, v) in fields {
            body[k] = v;
        }
    }
    w.build_ask(body).expect("reads")
}

fn ticket(quoted: &Quoted) -> Value {
    json!({
        "routeTicket": quoted.ticket.clone().expect("a ticket"),
        "inputMint": SOL.to_string(),
        "outputMint": x().to_string(),
    })
}

fn sent_back(w: &World, quoted: &Quoted, asked: &QuoteAsk) -> Value {
    let found = quoted.answer.as_ref().expect("a route");
    let response = dad_api::quote::answer(found, asked, &w.router.wire_venues(), &quoted.stamp())
        .expect("written");
    json!({ "quoteResponse": serde_json::to_value(&response).unwrap() })
}

/// The build of `plan`, and how long it took.
fn build(w: &World, plan: Value) -> (Result<Building, Refused>, Duration) {
    let ask = ask_of(w, plan);
    let begun = Instant::now();
    let built = block_on(w.router.build(&ask));
    (built, begun.elapsed())
}

/// The pool the build's route goes through, or the code it was refused.
fn said(built: &Result<Building, Refused>) -> Result<Address, Code> {
    built
        .as_ref()
        .map(|b| b.routes.routes[0].steps[0].pool)
        .map_err(|refused| refused.code)
}

/// **The ticket of an answer given at once waits for the read and is
/// judged on it.** The node holds the read behind the quote 300 ms a
/// call; the build of its ticket waits for that read and is then held to
/// the guard against the pair's price, which the deep pool now gives:
/// declined. The same ticket built once the read has landed: declined.
///
/// Red (a ticket built as signed, on the pools held): built through the
/// thin pool, at once.
#[test]
fn the_ticket_of_an_answer_given_at_once_is_judged_on_what_the_read_brings() {
    let (w, deep) = unread(300, 5_000);
    let asked = asked(&w);
    let quoted = at_once(&w, &asked);
    let (built, took) = build(&w, ticket(&quoted));
    eprintln!("ticket build after {took:?}: {:?}", said(&built));
    assert_eq!(said(&built), Err(Code::ImpactOverLimit), "{took:?}");
    assert!(
        w.prices(deep.key, SOL, x()),
        "the build waited for the read"
    );
    let (again, _) = build(&w, ticket(&quoted));
    assert_eq!(said(&again), Err(Code::ImpactOverLimit));
    let next = block_on(w.router.quote_request(&asked)).expect("served");
    assert_eq!(
        next.answer.expect("a route").routes[0].steps[0].pool,
        deep.key
    );
    w.router.stop();
}

/// **The ticket of an answer given at once, built once the read has
/// landed, is judged on what it brought.** The node answers at once: the
/// read behind the quote lands before the ticket is built, the coin is
/// looked for in full, and the build waits for nothing; the guard holds
/// the thin route against the pair's price the deep pool gives:
/// declined.
///
/// Red (a ticket built as signed, on the pools held): built through the
/// thin pool.
#[test]
fn the_ticket_of_an_answer_given_at_once_built_once_the_read_landed_is_judged() {
    let (w, deep) = unread(0, 5_000);
    let asked = asked(&w);
    let quoted = at_once(&w, &asked);
    assert!(w.settled(&asked), "the read behind lands");
    assert!(w.prices(deep.key, SOL, x()));
    let (built, _) = build(&w, ticket(&quoted));
    assert_eq!(said(&built), Err(Code::ImpactOverLimit));
    w.router.stop();
}

/// **An answer given at once, sent back, waits for the read and is
/// judged on it.** As [`the_ticket_of_an_answer_given_at_once_is_judged_on_what_the_read_brings`],
/// the quote sent back as `quoteResponse`: declined once the read lands.
///
/// Red (a quote sent back judged on the pools held, with no wait):
/// built through the thin pool, the deep pool not read yet.
#[test]
fn an_answer_given_at_once_sent_back_is_judged_on_what_the_read_brings() {
    let (w, deep) = unread(300, 5_000);
    let asked = asked(&w);
    let quoted = at_once(&w, &asked);
    let (built, took) = build(&w, sent_back(&w, &quoted, &asked));
    eprintln!("quoteResponse build after {took:?}: {:?}", said(&built));
    assert_eq!(said(&built), Err(Code::ImpactOverLimit), "{took:?}");
    assert!(
        w.prices(deep.key, SOL, x()),
        "the build waited for the read"
    );
    w.router.stop();
}

/// **A ticket or a quote sent back whose read does not land in time is
/// not built.** The node holds the read behind the quote 3 s, past
/// `request.cold_ms`: the build of the ticket, and of the quote sent
/// back, are answered `discovering` once the deadline is past. Once the
/// read lands, both are declined against the deep pool.
///
/// Red (built with no wait): both through the thin pool, at once.
#[test]
fn a_ticket_or_a_quote_sent_back_whose_read_is_late_is_answered_discovering() {
    let (w, deep) = unread(3_000, 500);
    let asked = asked(&w);
    let quoted = at_once(&w, &asked);
    let (by_ticket, took) = build(&w, ticket(&quoted));
    eprintln!("ticket build after {took:?}: {:?}", said(&by_ticket));
    assert_eq!(said(&by_ticket), Err(Code::Discovering));
    assert!(took >= Duration::from_millis(500), "{took:?}");
    let (by_response, _) = build(&w, sent_back(&w, &quoted, &asked));
    assert_eq!(said(&by_response), Err(Code::Discovering));
    assert!(w.settled(&asked), "the read behind lands");
    assert!(w.prices(deep.key, SOL, x()));
    assert_eq!(
        said(&build(&w, ticket(&quoted)).0),
        Err(Code::ImpactOverLimit)
    );
    assert_eq!(
        said(&build(&w, sent_back(&w, &quoted, &asked)).0),
        Err(Code::ImpactOverLimit)
    );
    w.router.stop();
}

/// **A ticket of the live stream is held the same way.** A live quote is
/// priced from memory with no read and carries a ticket: the thin pool,
/// the coin not looked for. Its build reads what the coin misses (on the
/// immediate lane, which the node does not hold) and is declined against
/// the deep pool.
///
/// Red (a ticket built as signed): built through the thin pool.
#[test]
fn a_ticket_of_the_live_stream_is_judged_on_what_the_read_brings() {
    let (w, deep) = unread(0, 5_000);
    let asked = asked(&w);
    let live = block_on(w.router.reprice(&asked)).expect("served");
    let found = live.answer.as_ref().expect("a route");
    assert_eq!(found.routes[0].steps[0].pool, THIN, "priced from memory");
    let (built, _) = build(&w, ticket(&live));
    assert_eq!(said(&built), Err(Code::ImpactOverLimit));
    assert!(w.prices(deep.key, SOL, x()), "the build read the coin");
    w.router.stop();
}

/// **A flagged ticket is held to what it signed, not freed of the
/// limit.** Twenty SOL through the thin pool, the client's impact limit
/// raised to 9,000 bps: answered at once, over the default limit, its
/// ticket signed `impact_over_limit` at the impact it measured then.
/// Once the read lands, the deep pool gives the pair's price, and the
/// thin route's impact against it is past both the impact the ticket
/// signed and the 9,000 bps the build asks for again: declined, though
/// the build names the flag.
///
/// Red (a signed flag lifting its measure's limit altogether): built
/// through the thin pool.
#[test]
fn a_flagged_ticket_is_held_to_the_impact_it_signed() {
    let (w, deep) = unread(0, 5_000);
    let asked = w.quote_ask(json!({
        "inputMint": SOL.to_string(),
        "outputMint": x().to_string(),
        "amount": "20000000000",
        "maxImpactBps": 9000,
    }));
    let quoted = block_on(w.router.quote_request(&asked)).expect("served");
    let found = quoted.answer.as_ref().expect("a route");
    assert_eq!(found.routes[0].steps[0].pool, THIN, "answered at once");
    assert!(found.flags.has(Flags::IMPACT_OVER_LIMIT));
    let signed = found.measured.impact.expect("an impact measured").bps;
    assert!(signed < 9_000, "{signed}");
    assert!(w.settled(&asked), "the read behind lands");
    assert!(w.prices(deep.key, SOL, x()));
    let mut plan = ticket(&quoted);
    plan["maxImpactBps"] = json!(9000);
    plan["acknowledge"] = json!(["impact_over_limit"]);
    let (built, _) = build(&w, plan);
    assert_eq!(said(&built), Err(Code::ImpactOverLimit));
    w.router.stop();
}

/// **What a quote reads behind it has landed once `settled` says so.**
/// The node holds each read of the background lane 300 ms: the pool the
/// coin derives is read in one call and its vaults in the next, so the
/// coin is looked for in full before the vaults land. Once `settled`
/// returns, the deep pool prices, with no wait.
///
/// Red (`settled` as the pair quoted with its coins looked for in full,
/// alone): returned before the vaults' read landed, the deep pool not
/// pricing.
#[test]
fn settled_returns_once_the_read_behind_a_quote_has_landed() {
    let (w, deep) = unread(300, 5_000);
    let asked = asked(&w);
    at_once(&w, &asked);
    assert!(w.settled(&asked));
    assert!(
        w.prices(deep.key, SOL, x()),
        "settled before the read landed"
    );
    w.router.stop();
}
