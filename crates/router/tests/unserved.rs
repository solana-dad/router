//! **A venue that does not serve the wallet** (`Decline::Trader`), on the
//! kit's made-up venues: a pair is built once more without it, for the same
//! wallet and under the same limits, or declined naming it; a route already
//! chosen is declined and never changed; no other decline is tried again.
//!
//! **And a venue whose word on the wallet is not known**
//! (`Pool::trader_needs`): the account it must know is read for the build,
//! there and not on chain are both answers, and where no read answers it
//! the venue is left out the same way, or the build declined apart from the
//! venue's refusal, naming no account.

mod world;

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use dad_api::parse::Refused;
use dad_api::{Code, English, Plan};
use dad_router::build::Building;
use dad_router::{Kind, Module, Settings};
use dad_search::market::VenueIx;
use dad_testkit::accounts::{address, token_account, Chain};
use dad_testkit::curve::CurveSpec;
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::{
    standing, JUDGED, JUDGED_BY_NONE, JUDGED_TWICE, KIT_CURVE, KIT_JUDGES, KIT_VAULTS, KIT_WALK,
    MISCONFIGURED, UNSERVED, UNSERVED_TWICE,
};
use dad_token::address::TOKEN_PROGRAM;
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
    world_on(curve, settings(), |_| {})
}

/// [`world_of`] on `settings`, the node set by `node` before the router
/// starts.
fn world_on(curve: bool, settings: Settings, node: impl FnOnce(&Node)) -> World {
    world_with(kit(), curve, settings, node)
}

/// [`world_on`], its venues `modules`.
fn world_with(
    modules: Vec<Module>,
    curve: bool,
    settings: Settings,
    node: impl FnOnce(&Node),
) -> World {
    let pool = VaultsSpec::canonical(x(), [41_000_000_000_000_000, 1_000 * E9]);
    let curves = curve.then(|| CurveSpec::new(x())).into_iter().collect();
    let (pools, more) = (vec![pool], Chain::new());
    let rowed = modules.clone();
    let w = world_node(modules, pools, curves, &more, settings, &rowed, None, node);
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
    names(refused, 409, "venue_unavailable", venue);
}

/// `refused` is the 503 of a wallet `venue` could not judge, which names
/// the venue and nothing else: no wallet and no account.
fn names_the_unread(refused: &Refused, venue: &dyn Venue) {
    names(refused, 503, "trader_unread", venue);
}

fn names(refused: &Refused, status: u16, code: &str, venue: &dyn Venue) {
    let reply = refused.reply(&English, Some("00000000000000ab"));
    assert_eq!(reply.status, status, "{refused:?}");
    let body: Value = serde_json::from_slice(&reply.to_vec()).unwrap();
    assert_eq!(
        body,
        json!({
            "error": "declined",
            "reason": code,
            "quoteId": "00000000000000ab",
            "code": code,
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
    let w = world_on(true, settings(), |node| *node.hash.lock().unwrap() = None);
    let refused = build(&w, UNSERVED, json!({ "serialize": true })).unwrap_err();
    assert_eq!(refused.code, Code::BlockhashUnavailable, "{refused:?}");
    w.router.stop();
}

/// The ways a read does not answer the account a venue must know.
#[derive(Debug, Clone, Copy)]
enum Unread {
    /// The node fails.
    Fails,
    /// The node takes no call now.
    Busy,
    /// The answer lacks the account.
    Missing,
    /// The answer is of a slot far behind the head.
    Stale,
    /// The answer comes after the build's deadline.
    Late,
}

const UNREAD: [Unread; 5] = [
    Unread::Fails,
    Unread::Busy,
    Unread::Missing,
    Unread::Stale,
    Unread::Late,
];

/// The node of `w` answers `wallet`'s standing no more, `how`.
fn unread(w: &World, wallet: Address, how: Unread) {
    let key = standing(&wallet);
    match how {
        Unread::Fails => w.node.fail.store(true, Ordering::Relaxed),
        Unread::Busy => w.node.busy.store(true, Ordering::Relaxed),
        Unread::Missing => *w.node.omits.lock().unwrap() = Some(key),
        Unread::Stale => {
            let head = w.router.store().head();
            w.node.at.store(
                head - dad_router::build::NEED_BEHIND_MOST - 1,
                Ordering::Relaxed,
            );
        }
        Unread::Late => *w.node.lag_after.lock().unwrap() = (key, 30_000),
    }
}

/// The node of `w` answers again, at the slot `at` ([`unread`]).
fn answers_again(w: &World, at: u64) {
    w.node.fail.store(false, Ordering::Relaxed);
    w.node.busy.store(false, Ordering::Relaxed);
    *w.node.omits.lock().unwrap() = None;
    w.node.at.store(at, Ordering::Relaxed);
    *w.node.lag_after.lock().unwrap() = (Address::default(), 0);
}

/// What a request says of the wallet: nothing, and its accounts, the
/// standing among them as not on chain.
fn said(wallet: Address) -> [Value; 2] {
    let accounts = json!({ standing(&wallet).to_string(): "absent" });
    [json!({}), json!({ "userAccounts": accounts })]
}

/// The settings of a build held to 600 ms.
fn short() -> Settings {
    let mut settings = settings();
    settings.request.build_ms = 600;
    settings
}

/// **There and not on chain are both answers**: read in the build's one
/// call, whatever the request says of the account and with
/// `build.read_wallet` off; not on chain, the venue's route is built, and
/// there, the venue does not serve the wallet.
#[test]
fn an_account_a_venue_must_know_is_judged_as_it_was_read() {
    for read_wallet in [true, false] {
        let mut settings = settings();
        settings.build.read_wallet = read_wallet;
        let w = world_on(true, settings, |_| {});
        for more in said(JUDGED) {
            let (from, calls) = (w.journal.records().len(), w.node.calls().len());
            let built = build(&w, JUDGED, more).expect("built");
            assert_eq!(crossed(&built), [KIT_VAULTS.info().id]);
            assert_eq!(built.reads, 1);
            assert_eq!(asked_since(&w, from), [(true, true)]);
            let calls = w.node.calls()[calls..].to_vec();
            assert_eq!(calls.len(), 1, "{calls:?}");
            assert!(calls[0].contains(&standing(&JUDGED)), "{calls:?}");
        }
        w.node.put(standing(&JUDGED), clock(1));
        for more in said(JUDGED) {
            let from = w.journal.records().len();
            let built = build(&w, JUDGED, more.clone()).expect("built on the curve");
            assert_eq!(crossed(&built), [KIT_CURVE.info().id]);
            assert_eq!(asked_since(&w, from), [(true, true), (true, false)]);
            let mut alone = more;
            alone["includeDex"] = json!(KIT_VAULTS.info().label);
            names_the_venue(&build(&w, JUDGED, alone).unwrap_err(), &KIT_VAULTS);
        }
        w.router.stop();
    }
}

/// **An account no read answered is not known**, however it was not and
/// whatever the request says of it: the pair is built once more without
/// the venue, within the build's deadline, and with no other route the
/// decline is not the venue's refusal.
#[test]
fn an_account_no_read_answered_is_neither_served_nor_refused() {
    for how in UNREAD {
        for read_wallet in [true, false] {
            let mut settings = short();
            settings.build.read_wallet = read_wallet;
            let w = world_on(true, settings, |_| {});
            unread(&w, JUDGED, how);
            for more in said(JUDGED) {
                let (from, begun) = (w.journal.records().len(), Instant::now());
                let built = build(&w, JUDGED, more.clone())
                    .unwrap_or_else(|refused| panic!("{how:?}: {refused:?}"));
                assert_eq!(crossed(&built), [KIT_CURVE.info().id], "{how:?}");
                assert_eq!(asked_since(&w, from), [(true, true), (true, false)]);
                assert!(begun.elapsed() < Duration::from_millis(600), "{how:?}");
                let mut alone = more;
                alone["includeDex"] = json!(KIT_VAULTS.info().label);
                let begun = Instant::now();
                names_the_unread(&build(&w, JUDGED, alone).unwrap_err(), &KIT_VAULTS);
                assert!(begun.elapsed() < Duration::from_millis(600), "{how:?}");
            }
            w.router.stop();
        }
    }
}

/// **The router holds a module to it**: a pool that names an account and
/// builds its leg without it is not built through where it was not read.
#[test]
fn a_leg_built_without_the_account_it_must_know_is_not_taken() {
    let w = world_of(false);
    build(&w, JUDGED_BY_NONE, json!({})).expect("built on what was read");
    unread(&w, JUDGED_BY_NONE, Unread::Fails);
    for more in said(JUDGED_BY_NONE) {
        names_the_unread(&build(&w, JUDGED_BY_NONE, more).unwrap_err(), &KIT_VAULTS);
    }
    w.router.stop();
}

/// **One second try, where the other venue is not known to serve the wallet
/// either**: two quotes, and the answer is still that it is not known.
#[test]
fn a_second_venue_not_known_is_the_end_of_it() {
    let w = world_of(true);
    unread(&w, JUDGED_TWICE, Unread::Fails);
    let from = w.journal.records().len();
    names_the_unread(&build(&w, JUDGED_TWICE, json!({})).unwrap_err(), &KIT_CURVE);
    assert_eq!(asked_since(&w, from), [(true, true), (true, false)]);
    w.router.stop();
}

/// **A route already chosen is not changed for a read that did not
/// answer**: a route sent back, and a ticket, are declined, with no quote
/// made, though the curve would serve the wallet; once the read answers,
/// the same route is built.
#[test]
fn a_route_already_chosen_waits_for_the_read() {
    for how in UNREAD {
        let w = world_on(true, short(), |_| {});
        let routes = build(&w, WALLET, json!({})).expect("built").routes;
        let mut body = pair(json!({}));
        body["userPublicKey"] = json!(JUDGED.to_string());
        let mut ask = w.build_ask(body).expect("reads");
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
            let known = block_on(w.router.build(&ask)).expect("built on what was read");
            assert_eq!(crossed(&known), [KIT_VAULTS.info().id]);
            let at = w.node.at.load(Ordering::Relaxed);
            unread(&w, JUDGED, how);
            names_the_unread(&block_on(w.router.build(&ask)).unwrap_err(), &KIT_VAULTS);
            assert_eq!(w.journal.records().len(), from, "no quote was made");
            answers_again(&w, at);
        }
        w.router.stop();
    }
}

/// Another wallet the output is paid to.
const NAMED: Address = address("unserved recipient named");

/// Each way a request and the settings leave the trader's accounts to be
/// read or not, the output paid to [`NAMED`].
fn paid_to_another(mut each: impl FnMut(&World, &Value)) {
    for read_wallet in [true, false] {
        let mut settings = short();
        settings.build.read_wallet = read_wallet;
        for mut more in said(JUDGED) {
            let w = world_on(true, settings.clone(), |_| {});
            more["destinationTokenAccount"] = json!(NAMED.to_string());
            each(&w, &more);
            w.router.stop();
        }
    }
}

/// `more`, on the vaults alone.
fn alone(more: &Value) -> Value {
    let mut alone = more.clone();
    alone["includeDex"] = json!(KIT_VAULTS.info().label);
    alone
}

/// `built` pays the coin to [`NAMED`] and nothing to the trader.
fn pays_the_other(built: &Building) {
    let names = |wallet: &Address| {
        let account = dad_token::pda::ata(wallet, &TOKEN_PROGRAM, &x()).unwrap();
        let mut metas = built.built.instructions.iter().flat_map(|ix| &ix.accounts);
        metas.any(|meta| meta.pubkey == account)
    };
    assert!(names(&NAMED) && !names(&JUDGED));
}

/// A read that names the trader's standing alone fails, or never ends: a
/// second try, which does not need it, is answered.
fn first_read_unanswered(w: &World, late: bool) {
    let key = standing(&JUDGED);
    match late {
        true => *w.node.lag_after.lock().unwrap() = (key, 30_000),
        false => *w.node.fails_for.lock().unwrap() = Some(key),
    }
}

/// **Another recipient, the call answered**: the account the venue must
/// know and the recipient are read together, and the venue is judged as
/// for the trader paid.
#[test]
fn another_recipient_is_paid_where_the_read_answers() {
    paid_to_another(|w, more| {
        let calls = w.node.calls().len();
        let built = build(w, JUDGED, more.clone()).expect("built");
        assert_eq!(crossed(&built), [KIT_VAULTS.info().id]);
        pays_the_other(&built);
        let calls = w.node.calls()[calls..].to_vec();
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert!(calls[0].contains(&NAMED) && calls[0].contains(&standing(&JUDGED)));
        w.node.put(standing(&JUDGED), clock(1));
        let built = build(w, JUDGED, more.clone()).expect("built on the curve");
        assert_eq!(crossed(&built), [KIT_CURVE.info().id]);
        pays_the_other(&built);
        names_the_venue(&build(w, JUDGED, alone(more)).unwrap_err(), &KIT_VAULTS);
    });
}

/// **Another recipient, the call not answered**: neither it nor the account
/// the venue must know is known. The pair is tried once more without the
/// venue, and built where that try reads the recipient itself; with no
/// other route the decline is the venue's unread account.
#[test]
fn another_recipient_does_not_keep_a_pair_from_its_second_try() {
    for late in [false, true] {
        paid_to_another(|w, more| {
            first_read_unanswered(w, late);
            let (from, calls) = (w.journal.records().len(), w.node.calls().len());
            let built = build(w, JUDGED, more.clone()).expect("built on the curve");
            assert_eq!(crossed(&built), [KIT_CURVE.info().id]);
            pays_the_other(&built);
            assert_eq!(asked_since(w, from), [(true, true), (true, false)]);
            let calls = w.node.calls()[calls..].to_vec();
            assert_eq!(calls.len(), 2, "{calls:?}");
            assert!(calls.iter().all(|keys| keys.contains(&NAMED)), "{calls:?}");
            names_the_unread(&build(w, JUDGED, alone(more)).unwrap_err(), &KIT_VAULTS);
        });
    }
}

/// **A second try pays no recipient it did not read**: not read there
/// either, 503 `rpc`, a failure of the router's own said as it is; a token
/// account, 400 `bad_recipient`. Two quotes, and nothing built.
#[test]
fn a_second_try_never_pays_another_recipient_blind() {
    for late in [false, true] {
        paid_to_another(|w, more| {
            first_read_unanswered(w, late);
            *w.node.omits.lock().unwrap() = Some(NAMED);
            let from = w.journal.records().len();
            let refused = build(w, JUDGED, more.clone()).unwrap_err();
            assert_eq!(refused.code, Code::Rpc, "{refused:?}");
            assert_eq!(asked_since(w, from), [(true, true), (true, false)]);
            *w.node.omits.lock().unwrap() = None;
            w.node
                .put(NAMED, token_account(&x(), &NAMED, 5, &TOKEN_PROGRAM));
            let from = w.journal.records().len();
            let refused = build(w, JUDGED, more.clone()).unwrap_err();
            assert_eq!(refused.code, Code::BadRecipient, "{refused:?}");
            assert_eq!(asked_since(w, from), [(true, true), (true, false)]);
        });
    }
}

/// **What is known of the recipient alone is said as ever, and not tried
/// again**: a token account, though the venue's account was not read, 400
/// `bad_recipient`; a recipient not read, where the venue's account was or
/// no venue must know one, 503 `rpc`.
#[test]
fn a_recipient_refused_or_not_read_is_not_the_venues() {
    let once = |w: &World, wallet: Address, more: &Value, code: Code| {
        let from = w.journal.records().len();
        let refused = build(w, wallet, more.clone()).unwrap_err();
        assert_eq!(refused.code, code, "{refused:?}");
        assert_eq!(asked_since(w, from), [(true, true)]);
    };
    paid_to_another(|w, more| {
        *w.node.omits.lock().unwrap() = Some(NAMED);
        once(w, JUDGED, more, Code::Rpc);
        *w.node.omits.lock().unwrap() = Some(standing(&JUDGED));
        w.node
            .put(NAMED, token_account(&x(), &NAMED, 5, &TOKEN_PROGRAM));
        once(w, JUDGED, more, Code::BadRecipient);
        w.node.fail.store(true, Ordering::Relaxed);
        once(w, WALLET, more, Code::Rpc);
    });
}

/// **A route already chosen, paid to another recipient**: a route sent
/// back, and a ticket, whose call is not answered are declined for the
/// venue's unread account, with no quote made and nothing changed.
#[test]
fn a_route_already_chosen_paid_to_another_is_not_changed() {
    for late in [false, true] {
        paid_to_another(|w, more| {
            let routes = build(w, WALLET, json!({})).expect("built").routes;
            let mut body = pair(more.clone());
            body["userPublicKey"] = json!(JUDGED.to_string());
            let mut ask = w.build_ask(body).expect("reads");
            let ticket = dad_api::Ticket {
                version: 2,
                routes: routes.clone(),
                flags: dad_search::route::Flags::NONE,
                measured: None,
                expires_at_unix: u64::MAX,
            };
            first_read_unanswered(w, late);
            for plan in [Plan::Pinned(routes), Plan::Ticket(ticket)] {
                ask.plan = plan;
                let from = w.journal.records().len();
                names_the_unread(&block_on(w.router.build(&ask)).unwrap_err(), &KIT_VAULTS);
                assert_eq!(w.journal.records().len(), from, "no quote was made");
            }
        });
    }
}

/// [`kit`], its vaults a venue that judges every wallet ([`KIT_JUDGES`]).
fn judging() -> Vec<Module> {
    vec![
        Module::new(&KIT_CURVE),
        Module::new(&KIT_JUDGES),
        Module::new(&KIT_WALK),
    ]
}

/// **A venue that judges every wallet is quoted as one that judges none**:
/// the same route at the same price, on the venue alone too.
#[test]
fn a_venue_that_judges_every_wallet_is_quoted() {
    let (plain, judges) = (
        world_of(true),
        world_with(judging(), true, settings(), |_| {}),
    );
    for more in [json!({}), alone(&json!({}))] {
        let [plain, judges] = [&plain, &judges].map(|w| {
            let asked = w.quote_ask(pair(more.clone()));
            let quoted = block_on(w.router.quote_request(&asked)).expect("served");
            quoted.answer.expect("a route")
        });
        // But for when each router read its pool.
        let route = |answer: &dad_search::route::Answer| {
            let steps = answer.routes.iter().flat_map(|r| r.steps.iter());
            let steps = steps.map(|s| dad_search::route::Step {
                state_slot: 0,
                ..*s
            });
            steps.collect::<Vec<_>>()
        };
        assert_eq!(route(&judges)[0].venue, VAULTS);
        assert_eq!(route(&judges), route(&plain));
        assert_eq!(judges.threshold, plain.threshold);
        assert_eq!(judges.amount_out, plain.amount_out);
    }
    plain.router.stop();
    judges.router.stop();
}

/// **And it is built for no wallet it has not judged**: any wallet, the
/// made-up one of a shape too. Its account read not on chain, the venue's
/// route is built; there, it is the venue's refusal; read by nothing, the
/// decline is 503 `trader_unread`, whatever the request says of it.
#[test]
fn a_venue_that_judges_every_wallet_builds_for_none_unread() {
    for wallet in [WALLET, dad_assembler::WALLET] {
        for how in UNREAD {
            let w = world_with(judging(), true, short(), |_| {});
            for more in said(wallet) {
                let built = build(&w, wallet, more).expect("built on what was read");
                assert_eq!(crossed(&built), [KIT_JUDGES.info().id]);
                assert_eq!(built.reads, 1);
            }
            let at = w.node.at.load(Ordering::Relaxed);
            unread(&w, wallet, how);
            for more in said(wallet) {
                names_the_unread(&build(&w, wallet, alone(&more)).unwrap_err(), &KIT_JUDGES);
            }
            answers_again(&w, at);
            w.node.put(standing(&wallet), clock(1));
            for more in said(wallet) {
                names_the_venue(&build(&w, wallet, alone(&more)).unwrap_err(), &KIT_JUDGES);
            }
            w.router.stop();
        }
    }
}

/// **The route chosen on it is kept**: a route sent back, and a ticket, are
/// declined while the read does not answer, with no quote made, and built
/// as they were once it does.
#[test]
fn a_route_chosen_on_a_venue_that_judges_every_wallet_is_kept() {
    for how in UNREAD {
        let w = world_with(judging(), true, short(), |_| {});
        let routes = build(&w, WALLET, json!({})).expect("built").routes;
        let mut body = pair(json!({}));
        body["userPublicKey"] = json!(WALLET.to_string());
        let mut ask = w.build_ask(body).expect("reads");
        let ticket = dad_api::Ticket {
            version: 2,
            routes: routes.clone(),
            flags: dad_search::route::Flags::NONE,
            measured: None,
            expires_at_unix: u64::MAX,
        };
        for plan in [Plan::Pinned(routes.clone()), Plan::Ticket(ticket)] {
            ask.plan = plan;
            let from = w.journal.records().len();
            let at = w.node.at.load(Ordering::Relaxed);
            unread(&w, WALLET, how);
            names_the_unread(&block_on(w.router.build(&ask)).unwrap_err(), &KIT_JUDGES);
            answers_again(&w, at);
            let built = block_on(w.router.build(&ask)).expect("built on what was read");
            assert_eq!(built.routes, routes);
            assert_eq!(w.journal.records().len(), from, "no quote was made");
        }
        w.router.stop();
    }
}
