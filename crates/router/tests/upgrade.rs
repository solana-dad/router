//! **A program upgraded under a running router**: the kit's venues, every
//! one's program running a build the operator accepts, a coin's only pool
//! on the kit's vaults; the vaults' program is then written with a build
//! nobody accepts, as an upgrade writes it, and what the router quotes and
//! builds through the vaults is held to what `verify.on_unverified` says.

mod world;

use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

use dad_api::Code;
use dad_router::Settings;
use dad_search::market::VenueIx;
use dad_testkit::accounts::Chain;
use dad_testkit::deploy::{self, Deploy};
use dad_testkit::vaults::VaultsSpec;
use dad_venue::{Address, Venue};
use dad_verify::{Status, Why};
use serde_json::{json, Value};
use world::*;

/// The coin of these tests, against SOL in its only pool, on the vaults.
fn coin_pool() -> VaultsSpec {
    VaultsSpec::canonical(coin("upgraded"), [1_000 * E9, 1_000 * E9])
}

/// A quote of a SOL's worth of the coin.
fn query() -> Value {
    json!({
        "inputMint": SOL.to_string(),
        "outputMint": coin("upgraded").to_string(),
        "amount": "1000000000",
    })
}

/// What a build of `plan` asks, for the tests' wallet.
fn build_body(plan: Value) -> Value {
    let mut body = json!({ "userPublicKey": WALLET.to_string() });
    if let Value::Object(fields) = plan {
        for (k, v) in fields {
            body[k] = v;
        }
    }
    body
}

/// **Every program the router follows runs a build it accepts**, the
/// venues' and the token programs', by what routes are held to: the
/// guard's word reaches it a moment after the guard, and `/ready` later
/// still. Each program starts there unverified.
fn accepted(w: &World) -> bool {
    let mut text = dad_metrics::Text::new("t_");
    w.router.report(&mut text);
    let text = text.finish().expect("a scrape's text");
    let mut tokens = text
        .lines()
        .filter(|line| line.starts_with("t_token_program_unverified{"))
        .peekable();
    assert!(tokens.peek().is_some(), "no token program followed");
    w.router.held().unverified.is_empty() && tokens.all(|line| line.ends_with(" 0"))
}

/// **The kit's venues under `settings`**, each one's program running the
/// kit's build, which the operator accepts, and the coin's pool: once
/// every venue is accepted, none held out.
fn upgradable(mut settings: Settings) -> World {
    let made = Deploy::reference();
    settings.verify.accept = vec![deploy::build()];
    let modules = kit();
    let mut more = Chain::new();
    for module in &modules {
        if let Some(data) = dad_verify::image::program_data(&module.venue().info().program) {
            more.put(data, made.kit_data(1));
        }
    }
    let w = world_with(modules, vec![coin_pool()], Vec::new(), &more, settings);
    assert!(
        w.until(accepted),
        "a program still unverified: {:?}, {:?}",
        w.router.held(),
        w.router.ready().warnings
    );
    w
}

/// **The vaults' program written with a build nobody accepts**, read
/// later than the start's read of it: the vaults unverified once the
/// guard has it, and for the build once it hashed it. Between the two
/// the vaults are held out already, for a program not read yet.
fn upgrade(w: &World, vaults: VenueIx) {
    let made = Deploy::reference();
    let data = dad_verify::image::program_data(&dad_testkit::KIT_VAULTS.info().program)
        .expect("its program data");
    // Past every slot the node read it at.
    let at = w.node.at.load(Ordering::Relaxed) + 10;
    w.router.post_reads(vec![dad_source::Read {
        key: data,
        slot: at,
        account: Some(made.data_account(&deploy::executable(4_096, 0x77), at)),
    }]);
    assert!(
        w.until(|w| w.router.held().unverified.has(vaults)),
        "not unverified: {:?}",
        w.router.held()
    );
    let judged = |w: &World| matches!(w.router.verified(vaults), Status::Unverified(u) if u.why == Why::Build);
    assert!(w.until(judged), "{:?}", w.router.verified(vaults));
}

/// The route the router serves for [`query`], and the plan a client
/// sends back for it, pinned through the vaults.
fn quoted(w: &World) -> (VenueIx, Value) {
    let asked = w.quote_ask(query());
    let quoted = block_on(w.router.quote_request(&asked)).expect("answered");
    // What the quote reads behind it lands first: a build of the coin
    // waits for it.
    assert!(w.settled(&asked), "the coin's reads landed");
    let found = quoted.answer.clone().expect("a route through the vaults");
    let vaults = found.routes[0].steps[0].venue;
    let response = dad_api::quote::answer(&found, &asked, &w.router.wire_venues(), &quoted.stamp())
        .expect("written");
    let pinned = json!({ "quoteResponse": serde_json::to_value(&response).unwrap() });
    (vaults, pinned)
}

fn refused(w: &World, body: Value) -> (Code, String) {
    let ask = w.build_ask(body).expect("reads");
    match block_on(w.router.build(&ask)) {
        Ok(_) => panic!("built"),
        Err(refused) => (refused.code, refused.detail),
    }
}

/// **By default an upgraded venue gets no quote and no build**: with
/// `verify.on_unverified` at its default, a plan pinned through the
/// vaults builds while their program runs a build the operator accepts;
/// once it runs one nobody accepts, the vaults are held out of every
/// route, the coin's quote finds none, the pair's build is not made, and
/// the plan pinned through them is answered 409 `venue_unverified`,
/// naming them (red: the default back to `warn`, which quotes and builds
/// through a program the router has not proved).
#[test]
fn by_default_an_upgraded_venue_gets_no_quote_and_no_build() {
    let mut settings = settings();
    settings.verify.on_unverified = Settings::default().verify.on_unverified;
    let w = upgradable(settings);
    let (vaults, pinned) = quoted(&w);
    let ask = w.build_ask(build_body(pinned.clone())).expect("reads");
    block_on(w.router.build(&ask)).expect("built while accepted");
    upgrade(&w, vaults);
    assert!(w.router.held_out().has(vaults), "{:?}", w.router.held());
    // What `/venues` says of it, and of one whose program is not read yet.
    let mut state = w.router.venues().swap_remove(usize::from(vaults.0));
    assert_eq!(
        state.facts().declined.as_deref(),
        Some("its program runs a build it was not proved on")
    );
    let Status::Unverified(unverified) = &mut state.verified else {
        panic!("verified: {state:?}");
    };
    unverified.why = Why::Unread;
    assert_eq!(
        state.facts().declined.as_deref(),
        Some("its program is not read yet")
    );
    let again = block_on(w.router.quote_request(&w.quote_ask(query()))).expect("answered");
    if let Ok(found) = &again.answer {
        assert!(
            found
                .routes
                .iter()
                .all(|r| r.steps.iter().all(|s| s.venue != vaults)),
            "quoted through a venue held out: {found:?}"
        );
    }
    let ask = w.build_ask(build_body(query())).expect("reads");
    assert!(block_on(w.router.build(&ask)).is_err(), "the pair built");
    assert_eq!(
        refused(&w, build_body(pinned)),
        (Code::VenueUnverified, "KitVaults".to_string())
    );
    assert_eq!(Code::VenueUnverified.row().status, 409);
    w.router.stop();
}

/// **No window between the check and the instruction**: a plan pinned
/// through the vaults passes every check before its build reads the
/// wallet; the vaults' program is upgraded while that read is out; the
/// build, made again on what the read brought, is answered 409
/// `venue_unverified` from the one load of the guard's verdicts its
/// instructions are made in (red: the guard checked before the build
/// alone).
#[test]
fn a_venue_held_out_while_its_build_reads_the_wallet_is_not_built_through() {
    let mut settings = settings();
    settings.verify.on_unverified = dad_router::settings::OnUnverified::Stop;
    let w = upgradable(settings);
    let (vaults, pinned) = quoted(&w);
    let (reached, at_read) = mpsc::channel();
    let (go, wait) = mpsc::channel();
    *w.node.pause.lock().unwrap() = Some((reached, wait));
    let ask = w.build_ask(build_body(pinned)).expect("reads");
    let answer = std::thread::scope(|s| {
        let building = s.spawn(|| block_on(w.router.build(&ask)));
        at_read.recv().expect("the build reads the wallet");
        upgrade(&w, vaults);
        go.send(()).unwrap();
        building.join().unwrap()
    });
    let refused = answer.expect_err("built through a venue held out");
    assert_eq!(
        (refused.code, refused.detail),
        (Code::VenueUnverified, "KitVaults".to_string())
    );
    w.router.stop();
}

/// **Nor where that read fails**: as above, the vaults' program is
/// upgraded while the build's read of the wallet is out, and the read
/// then fails; the build is answered 409 `venue_unverified`, not served
/// from the one made before the read, on the guard's verdicts of then
/// (red: that first build served as it was).
#[test]
fn a_venue_held_out_while_the_wallet_read_fails_is_not_built_through() {
    let mut settings = settings();
    settings.verify.on_unverified = dad_router::settings::OnUnverified::Stop;
    let w = upgradable(settings);
    let (vaults, pinned) = quoted(&w);
    let (reached, at_read) = mpsc::channel();
    let (go, wait) = mpsc::channel();
    *w.node.pause.lock().unwrap() = Some((reached, wait));
    let ask = w.build_ask(build_body(pinned)).expect("reads");
    let answer = std::thread::scope(|s| {
        let building = s.spawn(|| block_on(w.router.build(&ask)));
        at_read.recv().expect("the build reads the wallet");
        upgrade(&w, vaults);
        w.node.fail.store(true, Ordering::Relaxed);
        go.send(()).unwrap();
        building.join().unwrap()
    });
    w.node.fail.store(false, Ordering::Relaxed);
    let refused = answer.expect_err("built through a venue held out");
    assert_eq!(
        (refused.code, refused.detail),
        (Code::VenueUnverified, "KitVaults".to_string())
    );
    w.router.stop();
}

/// **A bigger build the operator accepts raises the declared limit**: the
/// pair is built while the vaults' program runs the kit's build, in an
/// account shorter than the image its module declares; the program is
/// then deployed again with a build the operator accepts, in an account
/// of 500,045 bytes: the vaults are accepted, and the same pair's build
/// declares the bytes it loads larger by what that account is over the
/// declared image, to the byte (red: the declared image counted alone,
/// under what the runtime loads).
#[test]
fn an_accepted_bigger_build_raises_the_declared_limit() {
    let big = deploy::executable(500_000, 0x5b);
    let mut settings = settings();
    settings.verify.on_unverified = dad_router::settings::OnUnverified::Stop;
    settings.verify.accept = vec![deploy::build(), deploy::sha256(&big)];
    let made = Deploy::reference();
    let modules = kit();
    let mut more = Chain::new();
    for module in &modules {
        if let Some(data) = dad_verify::image::program_data(&module.venue().info().program) {
            more.put(data, made.kit_data(1));
        }
    }
    let w = world_with(modules, vec![coin_pool()], Vec::new(), &more, settings);
    assert!(w.until(accepted));
    let built = |w: &World| {
        let ask = w.build_ask(build_body(query())).expect("reads");
        block_on(w.router.build(&ask)).expect("built").built
    };
    let vaults = small_venue(&w);
    let small = built(&w);
    let declared = match dad_testkit::KIT_VAULTS.info().image {
        dad_venue::Image::Upgradeable(n) => n,
        dad_venue::Image::Account(n) => n,
    };
    let data = dad_verify::image::program_data(&dad_testkit::KIT_VAULTS.info().program)
        .expect("its program data");
    let account = made.data_account(&big, NODE_SLOT + 10);
    let len = u32::try_from(account.data.len()).unwrap();
    assert_eq!(len, 500_045);
    assert!(len > declared && made.kit_data(1).data.len() < declared as usize);
    w.router.post_reads(vec![dad_source::Read {
        key: data,
        slot: NODE_SLOT + 10,
        account: Some(account),
    }]);
    // The bigger build is the one run, and accepted: the kit's, which ran
    // before, was accepted too.
    let bigger = |w: &World| {
        let builds = w.router.venue_builds(vaults);
        builds.status == Status::Accepted
            && builds.programs.iter().any(|(_, _, running)| {
                matches!(running, dad_verify::Running::Build { executable, .. }
                    if executable.sha256 == deploy::sha256(&big))
            })
            && !w.router.held().unverified.has(vaults)
    };
    assert!(w.until(bigger), "{:?}", w.router.verified(vaults));
    let large = built(&w);
    assert_eq!(large.loaded_bytes - small.loaded_bytes, len - declared);
    w.router.stop();
}

/// The vaults' place among the router's venues: the first step of the
/// route it serves for [`query`].
fn small_venue(w: &World) -> VenueIx {
    quoted(w).0
}

/// **An upgraded token program holds out the routes that move its
/// tokens**: a coin under SPL Token and one under Token-2022, each against
/// SOL on the vaults, every program the router follows running a build the
/// operator accepts, both quoted and the second's plan built; Token-2022's
/// program is then written with a build nobody accepts: the coin under it
/// is answered 409 `token_program_unverified`, naming the program, and so
/// is its plan pinned before; the coin under SPL Token is quoted and
/// built as before; readiness warns `held_out:Token2022` and
/// `unverified:Token2022` and is never red for it (red: the token
/// programs not followed).
#[test]
fn an_upgraded_token_program_holds_out_the_routes_that_move_its_tokens() {
    use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
    let mut settings = settings();
    settings.verify.on_unverified = Settings::default().verify.on_unverified;
    settings.verify.accept = vec![deploy::build()];
    let made = Deploy::reference();
    let modules = kit();
    let mut more = Chain::new();
    for module in &modules {
        if let Some(data) = dad_verify::image::program_data(&module.venue().info().program) {
            more.put(data, made.kit_data(1));
        }
    }
    let t22 = VaultsSpec::canonical(coin("t22"), [1_000 * E9, 1_000 * E9])
        .programs(TOKEN_2022_PROGRAM, TOKEN_PROGRAM);
    let w = world_with(modules, vec![coin_pool(), t22], Vec::new(), &more, settings);
    let warned = |w: &World, code: dad_api::Warning| {
        w.router
            .ready()
            .warnings
            .iter()
            .any(|s| s.code == code && s.name.as_deref() == Some("Token2022"))
    };
    assert!(w.until(accepted), "{:?}", w.router.ready().warnings);
    let ask = |name: &str| {
        w.quote_ask(json!({
            "inputMint": SOL.to_string(),
            "outputMint": coin(name).to_string(),
            "amount": "1000000000",
        }))
    };
    let quoted = block_on(w.router.quote_request(&ask("t22"))).expect("answered");
    assert!(w.settled(&ask("t22")), "the coin's reads landed");
    let found = quoted
        .answer
        .clone()
        .expect("a route to the coin under Token-2022");
    let response = dad_api::quote::answer(
        &found,
        &ask("t22"),
        &w.router.wire_venues(),
        &quoted.stamp(),
    )
    .expect("written");
    let pinned = build_body(json!({ "quoteResponse": serde_json::to_value(&response).unwrap() }));
    let built = w.build_ask(pinned.clone()).expect("reads");
    block_on(w.router.build(&built)).expect("built while accepted");

    let data = dad_verify::image::program_data(&TOKEN_2022_PROGRAM).expect("its program data");
    w.router.post_reads(vec![dad_source::Read {
        key: data,
        slot: NODE_SLOT + 10,
        account: Some(made.data_account(&deploy::executable(4_096, 0x78), NODE_SLOT + 10)),
    }]);
    assert!(
        w.until(|w| warned(w, dad_api::Warning::HeldOut)),
        "{:?}",
        w.router.ready().warnings
    );
    assert!(warned(&w, dad_api::Warning::Unverified));
    let held = block_on(w.router.quote_request(&ask("t22"))).expect("answered");
    match &held.answer {
        Err(none) => {
            assert_eq!(Code::of_answer(none), Code::TokenProgramUnverified);
            assert_eq!(
                *none,
                dad_search::route::NoAnswer::TokenProgramUnverified(TOKEN_2022_PROGRAM)
            );
        }
        Ok(found) => panic!("quoted through a token program held out: {found:?}"),
    }
    assert_eq!(
        refused(&w, pinned),
        (Code::TokenProgramUnverified, TOKEN_2022_PROGRAM.to_string())
    );
    // The coin under SPL Token, as before.
    let spl = block_on(w.router.quote_request(&ask("upgraded"))).expect("answered");
    assert!(spl.answer.is_ok(), "{:?}", spl.answer);
    assert!(w.settled(&ask("upgraded")), "the coin's reads landed");
    let pair = w.build_ask(build_body(query())).expect("reads");
    block_on(w.router.build(&pair)).expect("built");
    assert!(w.router.ready().ready(), "{:?}", w.router.ready().reds);
    w.router.stop();
}

/// **A cold quote that waits does not serve a venue held out during the
/// read**: the vaults' pool of one coin is on the node and not in memory,
/// so the quote waits; while that read is out the vaults' program is
/// written with a build nobody accepts. The quote is not served through
/// them. A coin already held on the curve, another venue, stays quoted,
/// and the router stays ready: a known upgrade holds out the venue that
/// changed and leaves the other (red: the venues of before the wait, the
/// vaults' route served, or the curve taken with them).
#[test]
fn a_cold_quote_does_not_serve_a_venue_held_out_during_its_read() {
    use dad_testkit::curve::CurveSpec;
    let mut settings = settings();
    settings.verify.on_unverified = Settings::default().verify.on_unverified;
    settings.verify.accept = vec![deploy::build()];
    let made = Deploy::reference();
    let modules = kit();
    let mut more = Chain::new();
    for module in &modules {
        if let Some(data) = dad_verify::image::program_data(&module.venue().info().program) {
            more.put(data, made.kit_data(1));
        }
    }
    let cold = VaultsSpec::canonical(coin("cold"), [1_000 * E9, 1_000 * E9]);
    cold.put(&mut more);
    let kept = CurveSpec::new(coin("kept"));
    let w = world_with(modules, Vec::new(), vec![kept], &more, settings);
    assert!(
        w.until(accepted),
        "a program still unverified: {:?}, {:?}",
        w.router.held(),
        w.router.ready().warnings
    );
    let curve = w.quote_ask(json!({
        "inputMint": SOL.to_string(),
        "outputMint": coin("kept").to_string(),
        "amount": "1000",
    }));
    let served = block_on(w.router.quote_request(&curve)).expect("answered");
    let found = served.answer.expect("the curve quoted");
    let curve_venue = found.routes[0].steps[0].venue;
    let program = dad_testkit::KIT_VAULTS.info().program;
    let vaults = (0..8u16)
        .map(VenueIx)
        .find(|ix| {
            w.router
                .venue_builds(*ix)
                .programs
                .iter()
                .any(|row| row.0 == program)
        })
        .expect("the vaults");
    assert_ne!(vaults, curve_venue);

    let (reached, at_read) = mpsc::channel();
    let (go, wait) = mpsc::channel();
    *w.node.pause.lock().unwrap() = Some((reached, wait));
    let cold_ask = w.quote_ask(json!({
        "inputMint": SOL.to_string(),
        "outputMint": coin("cold").to_string(),
        "amount": "1000000000",
    }));
    std::thread::scope(|s| {
        let quoting = s.spawn(|| {
            let answer = block_on(w.router.quote_cold(&cold_ask.ask));
            if let Ok(found) = &answer {
                assert!(
                    found
                        .routes
                        .iter()
                        .all(|r| r.steps.iter().all(|s| s.venue != vaults)),
                    "quoted through a venue held out during the read: {found:?}"
                );
            }
        });
        at_read
            .recv_timeout(Duration::from_secs(8))
            .expect("the cold quote reads");
        upgrade(&w, vaults);
        go.send(()).unwrap();
        quoting.join().unwrap();
    });
    assert!(
        w.until(|w| w.prices(cold.key, SOL, coin("cold"))),
        "the read did not land the pool, so nothing was proved of the quote"
    );
    let still = block_on(w.router.quote_request(&curve)).expect("answered");
    let kept_route = still
        .answer
        .expect("a known upgrade of the vaults took the curve");
    assert!(
        kept_route
            .routes
            .iter()
            .all(|r| r.steps.iter().all(|s| s.venue == curve_venue)),
        "the curve's route moved: {kept_route:?}"
    );
    assert!(w.router.ready().ready(), "{:?}", w.router.ready().reds);
    w.router.stop();
}

/// A light router whose coin's pools are on the node and not in memory:
/// the vaults', and the curve's where `curve` says. The vaults pay more
/// of the coin than the curve, so a search they are left to takes them.
/// The feed's head and the node are at slot 40. `vaults` is the vaults'
/// venue.
fn light_cold(
    mut settings: Settings,
    modules: Vec<dad_router::Module>,
    curve: bool,
) -> (World, VaultsSpec, dad_testkit::curve::CurveSpec, VenueIx) {
    use dad_router::settings::ProfileKind;
    use dad_testkit::curve::CurveSpec;
    settings.verify.on_unverified = Settings::default().verify.on_unverified;
    settings.verify.accept = vec![deploy::build()];
    settings.profile.kind = ProfileKind::Light;
    // Not the coin the quote asks: the profile would read a chosen coin's
    // pools before the request, and the quote would not wait.
    settings.profile.mints = vec![coin("other")];
    let made = Deploy::reference();
    let mut more = Chain::new();
    for module in &modules {
        if let Some(data) = dad_verify::image::program_data(&module.venue().info().program) {
            more.put(data, made.kit_data(1));
        }
    }
    let cold = VaultsSpec::canonical(coin("cold"), [100_000_000 * E9, 1_000 * E9]);
    cold.put(&mut more);
    let other = CurveSpec::new(coin("cold"));
    if curve {
        other.put(&mut more);
    }
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            at_slot(13);
        }
    }
    let _reset = Reset;
    at_slot(40);
    let w = world_with(modules, Vec::new(), Vec::new(), &more, settings);
    assert!(
        w.until(accepted),
        "a program still unverified: {:?}, {:?}",
        w.router.held(),
        w.router.ready().warnings
    );
    let program = dad_testkit::KIT_VAULTS.info().program;
    let vaults = (0..8u16)
        .map(VenueIx)
        .find(|ix| {
            w.router
                .venue_builds(*ix)
                .programs
                .iter()
                .any(|row| row.0 == program)
        })
        .expect("the vaults");
    w.node.at.store(40, Ordering::Relaxed);
    (w, cold, other, vaults)
}

/// A light router whose coin has two pools, neither in memory. The feed's
/// head is 40. The vaults are read at that slot; the curve is answered
/// once at slot 11, so the light profile leaves it behind the gate.
/// `vaults` is that venue.
fn light_same_pair(settings: Settings) -> (World, dad_testkit::curve::CurveSpec, VenueIx) {
    let (w, _, curve, vaults) = light_cold(settings, kit(), true);
    *w.node.once_slot.lock().unwrap() = vec![(curve.key(), 11)];
    (w, curve, vaults)
}

fn cold_ask(w: &World) -> dad_search::route::Ask {
    w.quote_ask(json!({
        "inputMint": SOL.to_string(),
        "outputMint": coin("cold").to_string(),
        "amount": "1000000000",
    }))
    .ask
}

/// Quotes the coin while the vaults are upgraded on the read the quote
/// waits for. `during` runs once that read is reached, before it answers.
#[expect(
    clippy::result_large_err,
    reason = "the search's own answer, carried in place with no allocation"
)]
fn quote_while_upgraded(
    w: &World,
    vaults: VenueIx,
    during: impl FnOnce(),
) -> Result<dad_search::route::Answer, dad_search::route::NoAnswer> {
    let (reached, at_read) = mpsc::channel();
    let (go, wait) = mpsc::channel();
    *w.node.pause.lock().unwrap() = Some((reached, wait));
    let ask = cold_ask(w);
    std::thread::scope(
        #[expect(
            clippy::result_large_err,
            reason = "the search's own answer, carried in place with no allocation"
        )]
        |s| {
            let quoting = s.spawn(
                #[expect(
                    clippy::result_large_err,
                    reason = "the search's own answer, carried in place with no allocation"
                )]
                || block_on(w.router.quote_cold(&ask)),
            );
            at_read
                .recv_timeout(Duration::from_secs(8))
                .expect("the cold quote reads");
            during();
            upgrade(w, vaults);
            go.send(()).unwrap();
            quoting.join().unwrap()
        },
    )
}

/// Quotes the coin while the vaults are upgraded on the freshness read:
/// the read of `stale` again, after the quote's own read answered it
/// once, which the node holds 1.5 s ([`light_cold`] at `request.cold_ms`
/// 6 s).
#[expect(
    clippy::result_large_err,
    reason = "the search's own answer, carried in place with no allocation"
)]
fn quote_while_reread(
    w: &World,
    stale: Address,
    vaults: VenueIx,
) -> Result<dad_search::route::Answer, dad_search::route::NoAnswer> {
    *w.node.lag_after.lock().unwrap() = (stale, 1_500);
    let ask = cold_ask(w);
    std::thread::scope(
        #[expect(
            clippy::result_large_err,
            reason = "the search's own answer, carried in place with no allocation"
        )]
        |s| {
            let quoting = s.spawn(
                #[expect(
                    clippy::result_large_err,
                    reason = "the search's own answer, carried in place with no allocation"
                )]
                || block_on(w.router.quote_cold(&ask)),
            );
            assert!(
                w.until(|w| w.node.holds.load(Ordering::Relaxed) > 0),
                "the freshness read is out"
            );
            upgrade(w, vaults);
            assert!(
                w.node.holds.load(Ordering::Relaxed) > 0,
                "the freshness read answered before the upgrade"
            );
            quoting.join().unwrap()
        },
    )
}

/// **The same pair, through the pool the upgrade did not touch.** The
/// coin's vaults are on the node and not in memory, so the quote waits;
/// while that read is out the vaults' program is written with a build
/// nobody accepts. The curve of the same coin was answered at slot 11
/// while the head is 40, so a search from memory does not serve it. The
/// quote reads it and is served through it at slot 40, not through the
/// vaults (red: the vaults' route, or the curve left behind the gate).
#[test]
fn a_cold_quote_of_the_same_pair_reads_the_other_pool() {
    let (w, curve, vaults) = light_same_pair(settings());
    let answer = quote_while_upgraded(&w, vaults, || {});
    let found = answer.expect("the curve was read");
    let step = &found.routes[0].steps[0];
    assert_eq!(step.pool, curve.key(), "not the curve: {found:?}");
    assert_ne!(step.venue, vaults, "the vaults held out: {found:?}");
    assert_eq!(step.state_slot, 40, "served on the old state: {found:?}");
    assert!(w.router.ready().ready(), "{:?}", w.router.ready().reds);
    w.router.stop();
}

/// **The fallback does not start a new deadline.** As above, with
/// `cold_ms` at 2 s. The first read is held 1.6 s, so the request has
/// about 0.4 s left. The freshness read of the curve would answer in
/// 0.8 s, inside a new `cold_ms`, and is late for the time left: the
/// quote is refused (red: a new `cold_ms` from the fallback, which would
/// serve the curve, or the curve served from memory with the gate behind
/// it).
#[test]
fn a_cold_quote_does_not_extend_its_deadline_for_the_other_pool() {
    let mut settings = settings();
    settings.request.cold_ms = 2_000;
    let (w, curve, vaults) = light_same_pair(settings);
    // Longer than what the request has left after the pause, shorter than
    // a new cold_ms. The first read still holds the curve's once-slot, so
    // this wait is the freshness read.
    *w.node.lag_after.lock().unwrap() = (curve.key(), 800);
    let answer = quote_while_upgraded(&w, vaults, || {
        std::thread::sleep(Duration::from_millis(1_600));
    });
    assert!(
        matches!(answer, Err(dad_search::route::NoAnswer::RereadUnanswered)),
        "{answer:?}"
    );
    w.router.stop();
}

/// **Nor a venue held out during the freshness read.** The coin's only
/// pool is the vaults', on the node and not in memory, answered once at
/// slot 11 while the head is 40: the quote reads it, and the light
/// profile reads it again before it answers. While that second read is
/// out the vaults' program is written with a build nobody accepts. The
/// quote is refused: the route the freshness check worked out steps
/// through a venue held out now, and the venues held out now leave the
/// pair no route (red: the vaults' route served, marked unverified).
#[test]
fn a_cold_quote_does_not_serve_a_venue_held_out_during_its_freshness_read() {
    let mut settings = settings();
    settings.request.cold_ms = 6_000;
    let (w, cold, _, vaults) = light_cold(settings, kit(), false);
    *w.node.once_slot.lock().unwrap() = vec![(cold.key, 11)];
    // Past the last slot of the start's hole, which the node could be
    // running still: what is not on chain is absent from there.
    w.node.at.store(41, Ordering::Relaxed);
    let answer = quote_while_reread(&w, cold.key, vaults);
    assert!(
        matches!(
            answer,
            Err(dad_search::route::NoAnswer::NoRoute | dad_search::route::NoAnswer::FilteredOut)
        ),
        "{answer:?}"
    );
    w.router.stop();
}

/// **And the same pair keeps the other pool.** As in the test before the
/// one above, with the vaults upgraded while the curve's freshness read
/// is out: the quote is served through the curve at slot 40, not through
/// the vaults (red: the vaults' route the freshness check worked out,
/// served).
#[test]
fn a_cold_quote_held_out_during_its_freshness_read_reads_the_other_pool() {
    let mut settings = settings();
    settings.request.cold_ms = 6_000;
    let (w, curve, vaults) = light_same_pair(settings);
    let answer = quote_while_reread(&w, curve.key(), vaults);
    let found = answer.expect("the curve was read");
    assert!(
        found
            .routes
            .iter()
            .all(|r| r.steps.iter().all(|s| s.venue != vaults)),
        "the vaults held out: {found:?}"
    );
    let step = &found.routes[0].steps[0];
    assert_eq!(step.pool, curve.key(), "not the curve: {found:?}");
    assert_eq!(step.state_slot, 40, "served on the old state: {found:?}");
    w.router.stop();
}

/// A tap on the curve that holds the writer `ms` milliseconds, once, when
/// told of the curve's pool read at slot 40.
struct Slow {
    pool: Address,
    ms: u64,
    held: std::sync::atomic::AtomicBool,
}

impl dad_router::Tap for Slow {
    fn transaction(&self, _tx: &dad_source::TxSeen) {}

    fn account(&self, w: &dad_source::AccountWrite) {
        if w.key == self.pool && w.slot == 40 && !self.held.swap(true, Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(self.ms));
        }
    }

    fn report(&self) -> dad_budget::PartReport {
        dad_budget::PartReport {
            name: "kit.slow",
            tier: dad_budget::Tier::Fixed,
            entries: 0,
            bytes: 0,
            bound: 1 << 20,
            evicted: 0,
            evicted_bytes: 0,
            refused: 0,
            oldest_slots: None,
            reported: true,
        }
    }

    fn shrink(&self, _to_bytes: u64) {}
}

/// **The writer's wait is held to the deadline too.** The same pair, at
/// `cold_ms` 1 s; the node answers the curve's freshness read at once,
/// and the writer publishes it 3 s later, inside the 5 s a fetch waits
/// for the writer. The quote is refused within its 1 s, not answered
/// once the writer publishes (red: a wait of the writer's own 5 s, the
/// quote served past its deadline).
#[test]
fn a_cold_quote_does_not_wait_past_its_deadline_for_the_writer() {
    use dad_testkit::curve::CurveSpec;
    let mut settings = settings();
    settings.request.cold_ms = 1_000;
    let slow: Arc<Slow> = Arc::new(Slow {
        pool: CurveSpec::new(coin("cold")).key(),
        ms: 3_000,
        held: std::sync::atomic::AtomicBool::new(false),
    });
    let modules = vec![
        dad_router::Module::new(&dad_testkit::KIT_CURVE).tap(slow.clone()),
        dad_router::Module::new(&dad_testkit::KIT_VAULTS),
        dad_router::Module::new(&dad_testkit::KIT_WALK),
    ];
    let (w, _, curve, _) = light_cold(settings, modules, true);
    *w.node.once_slot.lock().unwrap() = vec![(curve.key(), 11)];
    let ask = cold_ask(&w);
    let started = std::time::Instant::now();
    let answer = block_on(w.router.quote_cold(&ask));
    let took = started.elapsed();
    assert!(slow.held.load(Ordering::Relaxed), "the writer was not held");
    assert!(
        matches!(answer, Err(dad_search::route::NoAnswer::RereadUnanswered)),
        "{answer:?} after {took:?}"
    );
    assert!(
        took <= Duration::from_millis(1_300),
        "answered after {took:?}"
    );
    w.router.stop();
}
