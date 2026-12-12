//! **A flagged route is built only with the request's word**, end
//! to end: a route served only because the request raised a limit
//! carries its flag in the answer, in its ticket, and in what a build of
//! its pair, of its ticket or of the quote sent back says; the build
//! declines it without `acknowledge` naming the flag, and builds it with.
//! A quote sent back is held to the guard on the states the router
//! holds: a fee taken out of it is still read.

mod world;

use dad_api::Code;
use dad_router::settings::Secret;
use dad_search::route::Flags;
use dad_testkit::accounts::Chain;
use dad_testkit::vaults::VaultsSpec;
use serde_json::{json, Value};
use world::*;

/// The coin whose only pool keeps seven tenths of a trade.
fn dear() -> VaultsSpec {
    VaultsSpec::canonical(coin("dear"), [1_000 * E9, 1_000 * E9]).fee(7_000)
}

fn quote_query(raise: bool) -> Value {
    let mut query = json!({
        "inputMint": SOL.to_string(),
        "outputMint": coin("dear").to_string(),
        "amount": "1000000000",
    });
    if raise {
        query["maxFeeBps"] = json!(10_000);
    }
    query
}

/// What a build of `plan` asks, with the limits raised where `raise`,
/// and `acknowledge`.
fn build_body(plan: Value, raise: bool, acknowledge: &[&str]) -> Value {
    let mut body = json!({ "userPublicKey": WALLET.to_string() });
    if let Value::Object(fields) = plan {
        for (k, v) in fields {
            body[k] = v;
        }
    }
    if raise {
        body["maxFeeBps"] = json!(10_000);
    }
    body["acknowledge"] = json!(acknowledge);
    body
}

fn refused(w: &World, body: Value) -> (Code, String) {
    let ask = w.build_ask(body).expect("reads");
    match block_on(w.router.build(&ask)) {
        Ok(_) => panic!("built"),
        Err(refused) => (refused.code, refused.detail),
    }
}

fn built(w: &World, body: Value) -> dad_router::build::Building {
    let ask = w.build_ask(body).expect("reads");
    block_on(w.router.build(&ask)).expect("built")
}

/// **A pair**: quoted with the fee limit raised, the route is served
/// flagged `fee_over_limit`; its build is declined `not_acknowledged`
/// without the word, and built flagged with it. Without the limit
/// raised it is declined for its fee, word or not.
#[test]
fn a_flagged_pair_is_built_only_with_its_word() {
    let w = world(kit(), vec![dear()], &Chain::new());
    let quoted = block_on(w.router.quote_request(&w.quote_ask(quote_query(true)))).unwrap();
    let found = quoted.answer.expect("served past the raised limit");
    assert!(found.flags.has(Flags::FEE_OVER_LIMIT), "{:?}", found.flags);

    let plan = quote_query(false);
    assert_eq!(
        refused(&w, build_body(plan.clone(), true, &[])),
        (Code::NotAcknowledged, "fee_over_limit".to_string())
    );
    // Another flag acknowledged is no word for this one.
    assert_eq!(
        refused(&w, build_body(plan.clone(), true, &["impact_unknown"])).0,
        Code::NotAcknowledged
    );
    let building = built(&w, build_body(plan.clone(), true, &["fee_over_limit"]));
    assert!(building.stamp.flags.has(Flags::FEE_OVER_LIMIT));
    assert_eq!(
        refused(&w, build_body(plan, false, &["fee_over_limit"])).0,
        Code::FeeOverLimit
    );
    w.router.stop();
}

/// **A quote sent back with its fee taken out is still flagged**: the
/// answer of the raised quote, written as `/quote` writes it, with its
/// flags, its fee and each step's fee taken out, is declined
/// `not_acknowledged` without the word, built with it; with the limit not
/// raised it is declined for its fee.
#[test]
fn a_fee_edited_out_of_a_quote_sent_back_is_still_flagged() {
    let w = world(kit(), vec![dear()], &Chain::new());
    let asked = w.quote_ask(quote_query(true));
    let quoted = block_on(w.router.quote_request(&asked)).unwrap();
    let found = quoted.answer.clone().expect("served");
    let response = dad_api::quote::answer(&found, &asked, &w.router.wire_venues(), &quoted.stamp())
        .expect("written");
    let mut sent = serde_json::to_value(&response).unwrap();
    assert!(sent.get("flags").is_some(), "{sent}");
    // The client edits what it sends back.
    let fields = sent.as_object_mut().unwrap();
    fields.remove("flags");
    fields.insert("feeBps".to_string(), json!(0));
    for step in sent["routePlan"].as_array_mut().unwrap() {
        step["swapInfo"]["feeAmount"] = json!("0");
    }
    let plan = json!({ "quoteResponse": sent });
    assert_eq!(
        refused(&w, build_body(plan.clone(), true, &[])),
        (Code::NotAcknowledged, "fee_over_limit".to_string())
    );
    let building = built(&w, build_body(plan.clone(), true, &["fee_over_limit"]));
    assert!(building.stamp.flags.has(Flags::FEE_OVER_LIMIT));
    assert_eq!(
        refused(&w, build_body(plan, false, &[])).0,
        Code::FeeOverLimit
    );
    w.router.stop();
}

/// **A ticket carries the flags it was served with**: issued at version 4
/// for the flagged route, its build is declined without the word and
/// built with it.
#[test]
fn a_flagged_ticket_is_built_only_with_its_word() {
    let mut settings = settings();
    settings.ticket.secret = Some(Secret::new("a made-up secret of these tests"));
    let w = world_with(kit(), vec![dear()], Vec::new(), &Chain::new(), settings);
    let quoted = block_on(w.router.quote_request(&w.quote_ask(quote_query(true)))).unwrap();
    let ticket = quoted.ticket.expect("a ticket issued");
    let plan = json!({
        "routeTicket": ticket,
        "inputMint": SOL.to_string(),
        "outputMint": coin("dear").to_string(),
    });
    assert_eq!(
        refused(&w, build_body(plan.clone(), false, &[])),
        (Code::NotAcknowledged, "fee_over_limit".to_string())
    );
    let building = built(&w, build_body(plan, false, &["fee_over_limit"]));
    assert!(building.stamp.flags.has(Flags::FEE_OVER_LIMIT));
    w.router.stop();
}

/// **An honest quote sent back builds with no word**: what the guard
/// reads of it is what its pool says, and it is over nothing.
#[test]
fn an_honest_quote_sent_back_builds_with_no_word() {
    let fair = VaultsSpec::canonical(coin("fair"), [1_000 * E9, 1_000 * E9]);
    let w = world(kit(), vec![fair], &Chain::new());
    let asked = w.quote_ask(json!({
        "inputMint": SOL.to_string(),
        "outputMint": coin("fair").to_string(),
        "amount": "1000000000",
    }));
    let quoted = block_on(w.router.quote_request(&asked)).unwrap();
    let found = quoted.answer.clone().expect("served");
    assert_eq!(found.flags, Flags::NONE);
    let response = dad_api::quote::answer(&found, &asked, &w.router.wire_venues(), &quoted.stamp())
        .expect("written");
    let plan = json!({ "quoteResponse": serde_json::to_value(&response).unwrap() });
    let building = built(&w, build_body(plan, false, &[]));
    assert_eq!(building.stamp.flags, Flags::NONE);
    assert_eq!(building.built.amount_out, found.amount_out);
    w.router.stop();
}

/// **A quote sent back is measured as `/quote` measured it**: of a pool
/// too small for a large amount, `/quote` declines the trade at the
/// default limits for its impact and serves it flagged `impact_over_limit`
/// with the limit raised. Sent back, its flags left out, it is declined for
/// its impact at the default limits, declined `not_acknowledged` with the
/// limit raised and no word, and built with the word. A deep pool beside
/// such a pool at another price is not measured against it, which cannot
/// carry the trade: `/quote` serves the deep one with no flag, and sent
/// back it builds with no word.
#[test]
fn a_quote_sent_back_is_measured_as_quote_measured_it() {
    let c = coin("skewed");
    let query = |raise: bool| {
        let mut q = json!({
            "inputMint": SOL.to_string(),
            "outputMint": c.to_string(),
            "amount": (100 * E9).to_string(),
        });
        if raise {
            q["maxImpactBps"] = json!(10_000);
        }
        q
    };
    let small = VaultsSpec::canonical(c, [60 * E9, 60 * E9]);
    let w = world(kit(), vec![small], &Chain::new());
    let plain = block_on(w.router.quote_request(&w.quote_ask(query(false)))).unwrap();
    assert!(plain.answer.is_err(), "{:?}", plain.answer);
    let asked = w.quote_ask(query(true));
    let quoted = block_on(w.router.quote_request(&asked)).unwrap();
    let found = quoted.answer.clone().expect("served past the raised limit");
    assert_eq!(found.routes[0].steps[0].pool, small.key);
    assert!(
        found.flags.has(Flags::IMPACT_OVER_LIMIT),
        "{:?}",
        found.flags
    );
    let response = dad_api::quote::answer(&found, &asked, &w.router.wire_venues(), &quoted.stamp())
        .expect("written");
    let mut sent = serde_json::to_value(&response).unwrap();
    sent.as_object_mut().unwrap().remove("flags");
    let plan = json!({ "quoteResponse": sent });
    assert_eq!(
        refused(&w, build_body(plan.clone(), false, &[])).0,
        Code::ImpactOverLimit
    );
    let raised = |mut body: Value| {
        body["maxImpactBps"] = json!(10_000);
        body
    };
    assert_eq!(
        refused(&w, raised(build_body(plan.clone(), false, &[]))),
        (Code::NotAcknowledged, "impact_over_limit".to_string())
    );
    let building = built(&w, raised(build_body(plan, false, &["impact_over_limit"])));
    assert!(building.stamp.flags.has(Flags::IMPACT_OVER_LIMIT));
    w.router.stop();

    // A deep pool at 0.4 of the coin a SOL beside one of 10 SOL at one for
    // one.
    let deep = VaultsSpec::canonical(c, [4_000 * E9, 10_000 * E9]);
    let shallow = pool("shallow", c, SOL, [10 * E9, 10 * E9], 30);
    let w = world(kit(), vec![deep, shallow], &Chain::new());
    let asked = w.quote_ask(query(false));
    let quoted = block_on(w.router.quote_request(&asked)).unwrap();
    let found = quoted.answer.clone().expect("served");
    assert_eq!(found.routes[0].steps[0].pool, deep.key);
    assert_eq!(found.flags, Flags::NONE);
    let response = dad_api::quote::answer(&found, &asked, &w.router.wire_venues(), &quoted.stamp())
        .expect("written");
    let plan = json!({ "quoteResponse": serde_json::to_value(&response).unwrap() });
    let building = built(&w, build_body(plan, false, &[]));
    assert_eq!(building.stamp.flags, Flags::NONE);
    w.router.stop();
}
