//! **A venue that does not serve the wallet** (`Decline::Trader`), on the
//! kit's made-up venues: a pair is built once more without it, for the same
//! wallet and under the same limits, or declined naming it; a route already
//! chosen is declined and never changed; no other decline is tried again.

mod world;

use dad_api::parse::Refused;
use dad_api::{Code, English, Plan};
use dad_router::build::Building;
use dad_router::Kind;
use dad_search::market::VenueIx;
use dad_testkit::accounts::Chain;
use dad_testkit::curve::CurveSpec;
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::{KIT_CURVE, KIT_VAULTS, MISCONFIGURED, UNSERVED, UNSERVED_TWICE};
use dad_venue::{Address, Venue};
use serde_json::{json, Value};
use world::*;

/// The places of the kit's venues in [`kit`].
const CURVE: VenueIx = VenueIx(0);
const VAULTS: VenueIx = VenueIx(1);

fn x() -> Address {
    coin("unserved x")
}

/// A router holding a pool of the coin that pays best, on the vaults, and,
/// where `curve`, the coin's curve, which pays a little less.
fn world_of(curve: bool) -> World {
    world_on(curve, |_| {})
}

/// [`world_of`], the node set by `node` before the router starts.
fn world_on(curve: bool, node: impl FnOnce(&Node)) -> World {
    let pool = VaultsSpec::canonical(x(), [41_000_000_000_000_000, 1_000 * E9]);
    let curves = curve.then(|| CurveSpec::new(x())).into_iter().collect();
    let (pools, more) = (vec![pool], Chain::new());
    let w = world_node(kit(), pools, curves, &more, settings(), &kit(), None, node);
    let asked = w.quote_ask(pair(json!({})));
    block_on(w.router.quote_request(&asked)).expect("served");
    assert!(w.settled(&asked), "what the quote reads behind it landed");
    w
}

/// A tenth of a SOL for the coin, with `more`.
fn pair(more: Value) -> Value {
    let mut body = json!({
        "inputMint": SOL.to_string(),
        "outputMint": x().to_string(),
        "amount": "100000000",
    });
    for (k, v) in more.as_object().expect("an object") {
        body[k] = v.clone();
    }
    body
}

/// The pair built for `wallet`, with `more`.
fn build(w: &World, wallet: Address, more: Value) -> Result<Building, Refused> {
    let mut body = pair(more);
    body["userPublicKey"] = json!(wallet.to_string());
    block_on(w.router.build(&w.build_ask(body).expect("reads")))
}

/// The venues of the pair's quotes made for a build since `from` records,
/// as each was asked: whether the curve, and whether the vaults.
fn asked_since(w: &World, from: usize) -> Vec<(bool, bool)> {
    w.journal.records()[from..]
        .iter()
        .filter(|r| r.kind == Kind::Build)
        .map(|r| (r.ask.venues.has(CURVE), r.ask.venues.has(VAULTS)))
        .collect()
}

/// The venues of the routes built.
fn crossed(building: &Building) -> Vec<dad_venue::VenueId> {
    let routes = building.routes.routes.iter();
    routes
        .flat_map(|r| r.steps.iter().map(|s| s.venue))
        .collect()
}

/// `refused` is the 409 that names `venue` and nothing else.
fn names_the_venue(refused: &Refused, venue: &dyn Venue) {
    assert_eq!(refused.code, Code::VenueUnavailable, "{refused:?}");
    let reply = refused.reply(&English, Some("00000000000000ab"));
    assert_eq!(reply.status, 409);
    let body: Value = serde_json::from_slice(&reply.to_vec()).unwrap();
    assert_eq!(
        body,
        json!({
            "error": "declined",
            "reason": "venue_unavailable",
            "quoteId": "00000000000000ab",
            "code": "venue_unavailable",
            "venue": venue.info().label,
        })
    );
}

/// **A wallet every venue serves is built as ever**: one quote, on the
/// pool that pays best.
#[test]
fn a_wallet_served_is_built_once_on_the_best_pool() {
    let w = world_of(true);
    let from = w.journal.records().len();
    let built = build(&w, WALLET, json!({})).expect("built");
    assert_eq!(crossed(&built), [KIT_VAULTS.info().id]);
    assert_eq!(asked_since(&w, from), [(true, true)]);
    w.router.stop();
}

/// **A pair is built once more without the venue**: the same wallet signs,
/// the route crosses the curve alone, and the answer's quote is that
/// route's, its id with it.
#[test]
fn a_pair_is_built_without_the_venue_that_does_not_serve_the_wallet() {
    let w = world_of(true);
    let from = w.journal.records().len();
    let built = build(&w, UNSERVED, json!({})).expect("built on the curve");
    assert_eq!(crossed(&built), [KIT_CURVE.info().id]);
    assert_eq!(asked_since(&w, from), [(true, true), (true, false)]);
    let quoted = built.quoted.as_ref().expect("a pair's quote");
    assert_eq!(quoted.quote_id, built.stamp.quote_id);
    let last = w.journal.records().pop().expect("a record");
    assert_eq!(last.quote_id, built.stamp.quote_id);
    let signers: Vec<Address> = built
        .built
        .instructions
        .iter()
        .flat_map(|ix| ix.accounts.iter().filter(|a| a.is_signer).map(|a| a.pubkey))
        .collect();
    assert!(!signers.is_empty() && signers.iter().all(|s| *s == UNSERVED));
    w.router.stop();
}

/// **With no other route the build is declined, naming the venue**: no
/// other pool of the pair, or a venue the request left out itself, which
/// the second try does not bring back.
#[test]
fn with_no_other_route_the_decline_names_the_venue() {
    let w = world_of(false);
    names_the_venue(&build(&w, UNSERVED, json!({})).unwrap_err(), &KIT_VAULTS);
    w.router.stop();
    let w = world_of(true);
    for more in [
        json!({ "includeDex": KIT_VAULTS.info().label }),
        json!({ "excludeDex": KIT_CURVE.info().label }),
    ] {
        names_the_venue(&build(&w, UNSERVED, more).unwrap_err(), &KIT_VAULTS);
    }
    w.router.stop();
}

/// **The build is tried again once and no more**: the curve does not serve
/// the wallet either; two quotes, and the first decline is the answer.
#[test]
fn a_build_is_tried_again_once() {
    let w = world_of(true);
    let from = w.journal.records().len();
    names_the_venue(
        &build(&w, UNSERVED_TWICE, json!({})).unwrap_err(),
        &KIT_VAULTS,
    );
    assert_eq!(asked_since(&w, from), [(true, true), (true, false)]);
    w.router.stop();
}

/// **A route already chosen is not changed**: a route sent back, and a
/// ticket, through the venue are declined naming it, with no quote made,
/// though the curve would serve the wallet.
#[test]
fn a_route_already_chosen_is_declined_and_not_changed() {
    let w = world_of(true);
    let routes = build(&w, WALLET, json!({})).expect("built").routes;
    let mut ask = w
        .build_ask({
            let mut body = pair(json!({}));
            body["userPublicKey"] = json!(UNSERVED.to_string());
            body
        })
        .expect("reads");
    let ticket = dad_api::Ticket {
        version: 2,
        routes: routes.clone(),
        flags: dad_search::route::Flags::NONE,
        measured: None,
        expires_at_unix: u64::MAX,
    };
    for plan in [Plan::Pinned(routes), Plan::Ticket(ticket)] {
        ask.plan = plan;
        let from = w.journal.records().len();
        names_the_venue(&block_on(w.router.build(&ask)).unwrap_err(), &KIT_VAULTS);
        assert_eq!(w.journal.records().len(), from, "no quote was made");
    }
    w.router.stop();
}

/// **Another decline is not tried again**: a leg declined for its config
/// is the answer it has always been, though the curve would build.
#[test]
fn another_decline_is_not_tried_again() {
    let w = world_of(true);
    let from = w.journal.records().len();
    let refused = build(&w, MISCONFIGURED, json!({})).unwrap_err();
    assert_eq!(refused.code, Code::Satellite, "{refused:?}");
    assert_eq!(refused.named, None);
    assert_eq!(asked_since(&w, from), [(true, true)]);
    w.router.stop();
}

/// **The second try is held to the request's limits**: a size the vaults
/// fill and the curve only past the impact limit is declined naming the
/// venue; the client that accepts the impact is built on the curve.
#[test]
fn another_route_past_a_limit_is_not_built() {
    let w = world_of(true);
    let size = json!({ "amount": "10000000000" });
    names_the_venue(&build(&w, UNSERVED, size.clone()).unwrap_err(), &KIT_VAULTS);
    let mut without = size;
    without["excludeDex"] = json!(KIT_VAULTS.info().label);
    let refused = build(&w, UNSERVED, without).unwrap_err();
    assert_eq!(refused.code, Code::ImpactOverLimit, "{refused:?}");
    w.router.stop();
}

/// **A failure of the router's own in the second try is said as it is**: a
/// transaction asked for with no blockhash held is 503, not the venue's.
#[test]
fn a_failure_of_the_routers_own_is_said_as_it_is() {
    let w = world_on(true, |node| *node.hash.lock().unwrap() = None);
    let refused = build(&w, UNSERVED, json!({ "serialize": true })).unwrap_err();
    assert_eq!(refused.code, Code::BlockhashUnavailable, "{refused:?}");
    w.router.stop();
}
