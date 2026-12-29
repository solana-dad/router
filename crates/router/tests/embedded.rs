//! **The router embedded in a program, with no socket**: it quotes and
//! builds on the kit's made-up venues; a coin it never saw is read within
//! the build's deadline; what is known of the wallet comes from the
//! request alone, or one read; a live quote is priced again when a pool
//! of its route is written, and only then.

mod world;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use dad_assembler::Form;
use dad_search::route::{Answer, Ask, NoAnswer};
use dad_testkit::accounts::Chain;
use dad_testkit::vaults::VaultsSpec;
use dad_venue::Address;
use serde_json::json;
use world::*;

/// The coin of these tests, against SOL in its canonical pool.
fn coin_pool(name: &str, held: [u64; 2]) -> VaultsSpec {
    VaultsSpec::canonical(coin(name), held)
}

/// **Embedded with no HTTP it quotes and builds**: a quote request
/// answers a route with its id and record; the pair's build is that
/// route, one swap, every key of the wallet's own, no signature asked
/// of anyone but the wallet, and its bytes on the node's blockhash, held
/// by the router ahead of the build and never asked on its path.
#[test]
fn embedded_with_no_http_it_quotes_and_builds() {
    let one = coin_pool("one", [1_000 * E9, 1_000 * E9]);
    let w = world(kit(), vec![one], &Chain::new());
    let asked = w.quote_ask(json!({
        "inputMint": SOL.to_string(),
        "outputMint": coin("one").to_string(),
        "amount": "1000000000",
    }));
    let quoted = block_on(w.router.quote_request(&asked)).expect("served");
    let found = quoted.answer.as_ref().expect("a route");
    assert_eq!(found.routes[0].steps[0].pool, one.key);
    assert!(found.amount_out > 0);
    assert!(w.settled(&asked), "what the quote reads behind it landed");
    let records = w.journal.records();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].quote_id, quoted.quote_id);

    let ask = w
        .build_ask(json!({
            "userPublicKey": WALLET.to_string(),
            "inputMint": SOL.to_string(),
            "outputMint": coin("one").to_string(),
            "amount": "1000000000",
            "asLegacyTransaction": false,
            "serialize": true,
        }))
        .expect("reads");
    assert!(
        w.until(|w| w.router.blockhash().is_some()),
        "no blockhash held"
    );
    let before = w.node.calls().len();
    let here = w.node.calls_here().len();
    let building = block_on(w.router.build(&ask)).expect("built");
    let built = &building.built;
    assert_eq!(built.amount_out, found.amount_out);
    assert_eq!(building.routes.routes[0].steps[0].pool, one.key);
    let tx = built.transaction.as_ref().expect("the transaction's bytes");
    assert!(
        tx.windows(32).any(|w| w == HASH),
        "built on the node's blockhash"
    );
    assert_eq!(
        w.node.calls_here()[here..],
        ["accounts"],
        "the wallet's one read, and no blockhash, on the build's path"
    );
    // The wallet's accounts were read once, in one call: its token
    // accounts of the two mints.
    let calls = w.node.calls();
    assert_eq!(calls.len(), before + 1, "{calls:?}");
    let mut wallet = vec![
        dad_token::pda::ata(&WALLET, &dad_token::address::TOKEN_PROGRAM, &SOL).unwrap(),
        dad_token::pda::ata(&WALLET, &dad_token::address::TOKEN_PROGRAM, &coin("one")).unwrap(),
    ];
    wallet.sort_unstable();
    let mut read = calls[before].clone();
    read.sort_unstable();
    assert_eq!(read, wallet);
    assert_eq!(building.reads, 1);
    // A second record: the quote made for the build, said so.
    let records = w.journal.records();
    assert_eq!(records.len(), 2);
    assert_eq!(
        records.iter().map(|r| r.kind).collect::<Vec<_>>(),
        [dad_router::Kind::Quote, dad_router::Kind::Build]
    );
    assert_eq!(
        built.form,
        Form::Route,
        "through the swap program: its venue has a row"
    );
    w.router.stop();
}

/// A pair build of SOL for `coin`, the wallet's accounts as `accounts`
/// says them (none: nothing said).
fn pair_build(coin: Address, accounts: Option<serde_json::Value>) -> serde_json::Value {
    let mut body = json!({
        "userPublicKey": WALLET.to_string(),
        "inputMint": SOL.to_string(),
        "outputMint": coin.to_string(),
        "amount": "1000000000",
    });
    if let Some(accounts) = accounts {
        body["userAccounts"] = accounts;
    }
    body
}

/// The wallet's associated account of `mint`.
fn ata(mint: &Address) -> Address {
    dad_token::pda::ata(&WALLET, &dad_token::address::TOKEN_PROGRAM, mint).unwrap()
}

/// Whether `built` creates `account`, and idempotently.
fn creates(built: &dad_assembler::Built, account: &Address) -> Option<bool> {
    built
        .instructions
        .iter()
        .find(|ix| {
            ix.program_id == dad_token::address::ASSOCIATED_TOKEN_PROGRAM
                && ix.accounts.get(1).map(|m| m.pubkey) == Some(*account)
        })
        .map(|ix| ix.data.first() == Some(&1))
}

/// **A coin the router never saw waits for its fetch within the
/// deadline**: its pool, which its coin derives, is on the node and
/// nowhere in the router; a pair build of it reads it, and the route is
/// built on what was read.
#[test]
fn a_never_seen_coin_waits_for_its_fetch_within_the_deadline() {
    let held = coin_pool("held", [1_000 * E9, 1_000 * E9]);
    let far = coin_pool("far", [500 * E9, 500 * E9]);
    let mut more = Chain::new();
    far.put(&mut more);
    let w = world(kit(), vec![held], &more);
    assert!(matches!(
        w.router.store().get(&far.key),
        dad_store::Got::NotHeld
    ));
    let ask = w.build_ask(pair_build(coin("far"), None)).expect("reads");
    let begun = std::time::Instant::now();
    let building = block_on(w.router.build(&ask)).expect("built on what was read");
    assert!(
        begun.elapsed()
            < std::time::Duration::from_millis(u64::from(w.router.settings().request.build_ms))
    );
    assert_eq!(building.routes.routes[0].steps[0].pool, far.key);
    assert!(
        w.node.calls().iter().any(|keys| keys.contains(&far.key)),
        "{:?}",
        w.node.calls()
    );
    w.router.stop();
}

/// **No reader: built from what is held.** The node answers nothing the
/// calls ask: the build is made with nothing known of the wallet, every
/// account it needs created idempotently and closed never, its rent not
/// said exact.
#[test]
fn no_reader_builds_from_what_is_held() {
    let one = coin_pool("one", [1_000 * E9, 1_000 * E9]);
    let w = world(kit(), vec![one], &Chain::new());
    // A quote first: what the cold path asks of the node is asked now.
    let asked = w.quote_ask(json!({
        "inputMint": SOL.to_string(),
        "outputMint": coin("one").to_string(),
        "amount": "1000000000",
    }));
    block_on(w.router.quote_request(&asked)).expect("served");
    assert!(w.settled(&asked), "what the quote reads behind it landed");
    w.node.fail.store(true, Ordering::Relaxed);
    let ask = w.build_ask(pair_build(coin("one"), None)).expect("reads");
    let building = block_on(w.router.build(&ask)).expect("built from what is held");
    assert_eq!(creates(&building.built, &ata(&coin("one"))), Some(true));
    assert_eq!(creates(&building.built, &ata(&SOL)), Some(true));
    assert!(!building.built.rent.exact);
    w.router.stop();
}

/// **`userAccounts`: no read; else one round**, and an account the
/// request does not name is never taken as there: it is created,
/// idempotently, its rent not said exact.
#[test]
fn user_accounts_are_read_from_the_request_and_nothing_else() {
    let one = coin_pool("one", [1_000 * E9, 1_000 * E9]);
    let w = world(kit(), vec![one], &Chain::new());
    let asked = w.quote_ask(json!({
        "inputMint": SOL.to_string(),
        "outputMint": coin("one").to_string(),
        "amount": "1000000000",
    }));
    block_on(w.router.quote_request(&asked)).expect("served");
    assert!(w.settled(&asked), "what the quote reads behind it landed");
    let before = w.node.calls().len();

    // Both said: nothing read; the one there not created, the one absent
    // created, the rent exact.
    let said = json!({
        ata(&SOL).to_string(): "exists",
        ata(&coin("one")).to_string(): "absent",
    });
    let ask = w
        .build_ask(pair_build(coin("one"), Some(said)))
        .expect("reads");
    let building = block_on(w.router.build(&ask)).expect("built");
    assert_eq!(building.reads, 0);
    assert_eq!(w.node.calls().len(), before, "{:?}", w.node.calls());
    assert_eq!(creates(&building.built, &ata(&SOL)), None);
    assert!(creates(&building.built, &ata(&coin("one"))).is_some());
    assert!(building.built.rent.exact);

    // One said: the other is not known, never found.
    let said = json!({ ata(&SOL).to_string(): "exists" });
    let ask = w
        .build_ask(pair_build(coin("one"), Some(said)))
        .expect("reads");
    let building = block_on(w.router.build(&ask)).expect("built");
    assert_eq!(building.reads, 0);
    assert_eq!(w.node.calls().len(), before);
    assert_eq!(creates(&building.built, &ata(&coin("one"))), Some(true));
    assert!(!building.built.rent.exact);

    // Nothing said: one round, of the accounts the build asked about.
    let ask = w.build_ask(pair_build(coin("one"), None)).expect("reads");
    let building = block_on(w.router.build(&ask)).expect("built");
    assert_eq!(building.reads, 1);
    assert_eq!(w.node.calls().len(), before + 1);
    // Neither is on the node: both read absent, created, the rent exact.
    assert!(creates(&building.built, &ata(&coin("one"))).is_some());
    assert!(building.built.rent.exact);
    w.router.stop();
}

/// **A live quote is priced again on a write of its route, and only
/// then**: a write of an account the route does not read
/// rings nothing; a write of its pool's vault rings it once that write
/// is published, and the quote priced again from memory pays what the
/// pool pays now, with no read of the node.
#[test]
fn a_live_quote_is_priced_again_on_a_write_of_its_route_only() {
    let one = coin_pool("one", [1_000 * E9, 1_000 * E9]);
    let other = coin_pool("other", [1_000 * E9, 1_000 * E9]);
    let w = world(kit(), vec![one, other], &Chain::new());
    let asked = w.quote_ask(json!({
        "inputMint": SOL.to_string(),
        "outputMint": coin("one").to_string(),
        "amount": "1000000000",
    }));
    let first = block_on(w.router.quote_request(&asked)).expect("served");
    let found = first.answer.expect("a route");
    assert!(w.settled(&asked), "what the quote reads behind it landed");
    let watch = w.router.watch(&found.routes).expect("watched");
    let calls = w.node.calls().len();

    // Another pool's vault is written: nothing rings.
    let moved = |spec: &VaultsSpec, held: [u64; 2]| {
        let mut chain = Chain::new();
        let mut spec = *spec;
        spec.reserves = held;
        spec.put(&mut chain);
        let dad_venue::Held::Present(vault) =
            dad_venue::Accounts::get(&chain, &spec.state.quote_vault)
        else {
            panic!("no vault");
        };
        (spec.state.quote_vault, vault)
    };
    w.post(vec![moved(&other, [1_000 * E9, 900 * E9])], 20);
    // Its own pool's vault: rung, once published.
    w.post(vec![moved(&one, [1_000 * E9, 1_100 * E9])], 21);
    let rung = w.until(|_| watch.rings() >= 1);
    assert!(rung, "not rung");
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert_eq!(watch.rings(), 1, "rung by a write of another pool");
    assert!(watch.rung());
    assert!(!watch.rung(), "a ring is taken once");

    let again = block_on(w.router.reprice(&asked)).expect("priced again");
    let now = again.answer.expect("a route");
    assert_ne!(
        now.amount_out, found.amount_out,
        "priced on the state written"
    );
    assert_eq!(
        w.node.calls().len(),
        calls,
        "no read on a live quote's path"
    );
    let records = w.journal.records();
    assert_eq!(
        records.last().map(|r| r.kind),
        Some(dad_router::Kind::Stream)
    );
    drop(watch);
    w.router.stop();
}

/// **A venue not safe in a bundle is left out of a quote asked for one**:
/// the coin's only pool is on it; asked for a bundle there
/// is no route, asked plainly there is.
#[test]
fn a_venue_not_safe_in_a_bundle_is_left_out_of_one() {
    let modules = vec![
        dad_router::Module::new(&dad_testkit::KIT_CURVE),
        dad_router::Module::new(&dad_testkit::KIT_VAULTS).bundle_safe(false),
        dad_router::Module::new(&dad_testkit::KIT_WALK),
    ];
    let one = coin_pool("one", [1_000 * E9, 1_000 * E9]);
    let w = world(modules, vec![one], &Chain::new());
    let ask = |bundle: bool| {
        w.quote_ask(json!({
            "inputMint": SOL.to_string(),
            "outputMint": coin("one").to_string(),
            "amount": "1000000000",
            "forJitoBundle": bundle,
        }))
    };
    let plain = block_on(w.router.quote_request(&ask(false))).expect("served");
    assert_eq!(
        plain.answer.expect("a route").routes[0].steps[0].pool,
        one.key
    );
    let bundled = block_on(w.router.quote_request(&ask(true))).expect("served");
    assert!(bundled.answer.is_err(), "{:?}", bundled.answer);
    let venues = w.router.venues();
    assert!(!venues[1].bundle_safe && venues[0].bundle_safe);
    w.router.stop();
}

/// **A pair build and a quote answer alike**: the same
/// request quoted and built serves the same route at the same amounts
/// with the same flags, a venue left out by `excludeDex` left out of
/// both.
#[test]
fn a_pair_build_and_a_quote_answer_alike() {
    let two = coin("two");
    let vaults = VaultsSpec::canonical(two, [1_000 * E9, 1_000 * E9]);
    let curve = dad_testkit::curve::CurveSpec::new(two);
    let w = world_with(kit(), vec![vaults], vec![curve], &Chain::new(), settings());
    let label = |at: usize| w.router.venues()[at].info.label;
    for (amount, exclude) in [
        ("1000000", None),
        ("1000000000", None),
        ("1000000", Some(0)),
        ("1000000", Some(1)),
        ("1000000000", Some(0)),
        ("1000000000", Some(1)),
    ] {
        let mut query = json!({
            "inputMint": SOL.to_string(),
            "outputMint": two.to_string(),
            "amount": amount,
        });
        if let Some(at) = exclude {
            query["excludeDexes"] = json!([label(at)]);
        }
        let asked = w.quote_ask(query.clone());
        let quoted = block_on(w.router.quote_request(&asked)).expect("served");
        let found = quoted.answer.expect("a route");
        if let Some(at) = exclude {
            let at = dad_search::market::VenueIx(at as u16);
            assert!(found
                .routes
                .iter()
                .all(|r| r.steps.iter().all(|s| s.venue != at)));
        }
        let mut body = query;
        body["userPublicKey"] = json!(WALLET.to_string());
        let ask = w.build_ask(body).expect("reads");
        let building = block_on(w.router.build(&ask)).expect("built");
        let served: Vec<_> = found
            .routes
            .iter()
            .flat_map(|r| r.steps.iter().map(|s| (s.pool, s.amount_in, s.amount_out)))
            .collect();
        let built: Vec<_> = building
            .routes
            .routes
            .iter()
            .flat_map(|r| r.steps.iter().map(|s| (s.pool, s.amount_in, s.amount_out)))
            .collect();
        assert_eq!(built, served, "{amount} {exclude:?}");
        assert_eq!(building.stamp.flags, found.flags);
        assert_eq!(
            (building.built.amount_in, building.built.amount_out),
            (found.amount_in, found.amount_out)
        );
    }
    w.router.stop();
}

/// **A quote serves only a route the assembler builds**: a coin reached
/// best in two steps through a venue whose deploy has no row (a route
/// through it does not build) and less well in one step on a venue that
/// has one is quoted the one step; with a row for every venue, the two.
#[test]
fn a_quote_serves_only_a_route_that_builds() {
    let c = coin("rowless");
    let pools = || {
        vec![
            pool("sol usd", SOL, USD, [1_000_000 * E9, 1_000_000 * E9], 30),
            pool("usd coin", c, USD, [6_000_000_000 * E9, 100_000 * E9], 30),
        ]
    };
    let curve = dad_testkit::curve::CurveSpec::new(c);
    // The one step pays a third under the two, which it is measured
    // against: the ask accepts half.
    let ask = json!({
        "inputMint": SOL.to_string(),
        "outputMint": c.to_string(),
        "amount": "1000000",
        "maxImpactBps": 5000,
    });
    let served = |w: &World| {
        let found = block_on(w.router.quote_request(&w.quote_ask(ask.clone())))
            .expect("served")
            .answer
            .expect("a route");
        eprintln!(
            "served {} out {}",
            found.routes[0].steps.len(),
            found.amount_out
        );
        found.routes[0].steps.len()
    };
    // The middle a hub: a route of two steps through it is looked at.
    let hubbed = || {
        let mut settings = settings();
        settings.route.hubs = vec![SOL, USD];
        settings
    };
    let all = world_with(kit(), pools(), vec![curve], &Chain::new(), hubbed());
    assert_eq!(served(&all), 2, "the two steps pay more");
    all.router.stop();
    // No row for the vaults' venue: its route of two steps does not build.
    let rowed = [
        dad_router::Module::new(&dad_testkit::KIT_CURVE),
        dad_router::Module::new(&dad_testkit::KIT_WALK),
    ];
    let w = world_rowed(
        kit(),
        pools(),
        vec![curve],
        &Chain::new(),
        settings(),
        &rowed,
    );
    assert_eq!(served(&w), 1, "a route that does not build is not quoted");
    w.router.stop();
}

/// **`"auto"` priority is today's floor** while the node gives no recent
/// fee: 10,000 micro-lamports a unit, said `floor`.
#[test]
fn auto_priority_is_todays_floor() {
    let one = coin_pool("one", [1_000 * E9, 1_000 * E9]);
    let w = world(kit(), vec![one], &Chain::new());
    let mut body = pair_build(coin("one"), None);
    body["prioritizationFeeLamports"] = json!("auto");
    let ask = w.build_ask(body).expect("reads");
    let building = block_on(w.router.build(&ask)).expect("built");
    assert_eq!(building.built.priority_micro_lamports, 10_000);
    assert_eq!(
        building.stamp.priority_source,
        dad_api::priority::Source::Floor
    );
    w.router.stop();
}

/// **A live quote carries its route ticket**, as a quote request does,
/// where the router has a secret: one this router verifies.
#[test]
fn a_live_quote_carries_its_ticket() {
    let one = coin_pool("one", [1_000 * E9, 1_000 * E9]);
    let mut settings = settings();
    settings.ticket.secret = Some(dad_router::settings::Secret::new(
        "a made-up secret of these tests",
    ));
    let w = world_with(kit(), vec![one], Vec::new(), &Chain::new(), settings);
    let asked = w.quote_ask(json!({
        "inputMint": SOL.to_string(),
        "outputMint": coin("one").to_string(),
        "amount": "1000000000",
    }));
    let live = block_on(w.router.reprice(&asked)).expect("priced");
    let ticket = live.ticket.expect("a ticket");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let verified =
        dad_api::build::Tickets::verify(&w.router.tickets(now), &ticket).expect("verifies");
    assert_eq!(
        verified.ticket.expect("its routes").routes.routes[0].steps[0].pool,
        one.key
    );
    w.router.stop();
}

/// **The fee a build's policy sets is quoted as it is built**: a request
/// that names no fee is quoted with the policy's, its amounts with the fee
/// in them; the pair's build takes the fee, pays the fee wallet, and
/// delivers what the quote answered.
#[test]
fn a_policy_fee_is_quoted_as_it_is_built() {
    struct Fifty;
    impl dad_router::Policy for Fifty {
        fn fee(&self, _ask: &dad_search::route::Ask) -> Option<dad_assembler::Fee> {
            Some(dad_assembler::Fee {
                wallet: dad_testkit::accounts::address("calls fee wallet"),
                bps: 50,
                on_input: true,
                priced: None,
            })
        }
    }
    let one = coin_pool("one", [1_000 * E9, 1_000 * E9]);
    let plain = world(kit(), vec![one], &Chain::new());
    let query = json!({
        "inputMint": SOL.to_string(),
        "outputMint": coin("one").to_string(),
        "amount": "1000000000",
    });
    let without = block_on(plain.router.quote_request(&plain.quote_ask(query.clone())))
        .expect("served")
        .answer
        .expect("a route");
    plain.router.stop();

    let w = world_policy(kit(), vec![one], Box::new(Fifty));
    let quoted = block_on(w.router.quote_request(&w.quote_ask(query.clone()))).expect("served");
    let found = quoted.answer.clone().expect("a route");
    assert_eq!(quoted.asked.fee.map(|f| f.bps), Some(50));
    let served = dad_api::quote::served(&found, &quoted.asked);
    assert_eq!(served.amount_in, E9);
    assert!(served.fee > 0);
    assert!(
        served.amount_out < without.amount_out,
        "{} {}",
        served.amount_out,
        without.amount_out
    );

    let mut body = query;
    body["userPublicKey"] = json!(WALLET.to_string());
    let ask = w.build_ask(body).expect("reads");
    let building = block_on(w.router.build(&ask)).expect("built");
    assert_eq!(
        (building.built.amount_in, building.built.amount_out),
        (served.amount_in, served.amount_out)
    );
    let fee_account = dad_token::pda::ata(
        &dad_testkit::accounts::address("calls fee wallet"),
        &dad_token::address::TOKEN_PROGRAM,
        &SOL,
    )
    .unwrap();
    assert!(
        keys_of(&building.built.instructions).contains(&fee_account),
        "the fee wallet is paid"
    );
    w.router.stop();
}

/// The account of `trader`'s a leg of [`NEEDY`] reads, which the router
/// does not follow. The leg a search measures reads none.
fn needed(trader: &Address) -> Address {
    let mut bytes = trader.to_bytes();
    bytes[0] ^= 0x5a;
    Address::new_from_array(bytes)
}

/// **The kit's vaults, whose leg reads an account of the wallet's own**
/// that no quote reads and the router does not hold (as a venue that
/// keeps a wallet's volume does): a build's leg asks for it.
struct Needy;
static NEEDY: Needy = Needy;

struct NeedyPool(std::sync::Arc<dyn dad_venue::Pool>);

impl dad_venue::Venue for Needy {
    fn info(&self) -> &'static dad_venue::Info {
        dad_testkit::KIT_VAULTS.info()
    }
    fn derive(&self, mint: &Address) -> Vec<dad_venue::Candidate> {
        dad_testkit::KIT_VAULTS.derive(mint)
    }
    fn pool_of(&self, role: dad_venue::Role, data: &[u8]) -> Option<Address> {
        dad_testkit::KIT_VAULTS.pool_of(role, data)
    }
    fn names(&self, role: dad_venue::Role, data: &[u8]) -> Option<dad_venue::Named> {
        dad_testkit::KIT_VAULTS.names(role, data)
    }
    fn trading(&self, role: dad_venue::Role, data: &[u8]) -> Option<bool> {
        dad_testkit::KIT_VAULTS.trading(role, data)
    }
    fn scan(&self, mint: &Address) -> Vec<dad_venue::Scan> {
        dad_testkit::KIT_VAULTS.scan(mint)
    }
    fn open(
        &self,
        at: &dad_venue::Candidate,
        accounts: &dyn dad_venue::Accounts,
    ) -> Result<std::sync::Arc<dyn dad_venue::Pool>, dad_venue::Refusal> {
        dad_testkit::KIT_VAULTS
            .open(at, accounts)
            .map(|pool| std::sync::Arc::new(NeedyPool(pool)) as std::sync::Arc<dyn dad_venue::Pool>)
    }
    fn row(&self) -> dad_venue::Row {
        dad_testkit::KIT_VAULTS.row()
    }
}

impl dad_venue::Pool for NeedyPool {
    fn info(&self) -> &'static dad_venue::Info {
        self.0.info()
    }
    fn key(&self) -> Address {
        self.0.key()
    }
    fn pair(&self) -> dad_venue::Pair {
        self.0.pair()
    }
    fn quotes_exact_out(&self, input: &Address) -> bool {
        self.0.quotes_exact_out(input)
    }
    fn reads(
        &self,
        input: &Address,
        walk: dad_venue::Walk,
        accounts: &dyn dad_venue::Accounts,
    ) -> Vec<Address> {
        self.0.reads(input, walk, accounts)
    }
    fn quote(&self, q: &dad_venue::Query<'_>) -> Result<dad_venue::Quoted, dad_venue::Refusal> {
        self.0.quote(q)
    }
    fn at_spot(&self, q: &dad_venue::Query<'_>) -> Result<u64, dad_venue::Refusal> {
        self.0.at_spot(q)
    }
    fn small_trade_bound(&self, q: &dad_venue::Query<'_>) -> u64 {
        self.0.small_trade_bound(q)
    }
    fn quote_after(&self, q: &dad_venue::Query<'_>) -> Option<dad_venue::After> {
        self.0.quote_after(q)
    }
    fn leg(
        &self,
        req: &dad_venue::LegReq,
        accounts: &dyn dad_venue::Accounts,
        clock: &dad_venue::Clock,
    ) -> Result<dad_venue::Leg, dad_venue::Decline> {
        let account = needed(&req.trader);
        if !matches!(accounts.get(&account), dad_venue::Held::Present(_)) {
            return Err(dad_venue::Decline::NotHeld(account));
        }
        self.0.leg(req, accounts, clock)
    }
    fn leg_shape(
        &self,
        req: &dad_venue::LegReq,
        accounts: &dyn dad_venue::Accounts,
        clock: &dad_venue::Clock,
    ) -> Result<dad_venue::Leg, dad_venue::Decline> {
        self.0.leg_shape(req, accounts, clock)
    }
    fn reopen(
        &self,
        accounts: &dyn dad_venue::Accounts,
    ) -> Option<Result<std::sync::Arc<dyn dad_venue::Pool>, dad_venue::Refusal>> {
        self.0.reopen(accounts).map(|reopened| {
            reopened.map(|pool| {
                std::sync::Arc::new(NeedyPool(pool)) as std::sync::Arc<dyn dad_venue::Pool>
            })
        })
    }
}

/// **An account a leg did not find is read in the one call, and the route
/// built on it**: the wallet's account the leg reads is on the node only;
/// a build with nothing said reads it with the wallet's token accounts in
/// one call and builds; with `userAccounts` nothing is read, and the leg's
/// decline is the answer, naming the account.
#[test]
fn an_account_a_leg_did_not_find_is_read_in_the_one_call() {
    let modules = vec![
        dad_router::Module::new(&dad_testkit::KIT_CURVE),
        dad_router::Module::new(&NEEDY),
        dad_router::Module::new(&dad_testkit::KIT_WALK),
    ];
    let one = coin_pool("one", [1_000 * E9, 1_000 * E9]);
    let mut more = Chain::new();
    more.put(
        needed(&WALLET),
        dad_testkit::accounts::account(dad_token::address::SYSTEM_PROGRAM, vec![1; 8], 1_000_000),
    );
    let w = world(modules, vec![one], &more);
    let asked = w.quote_ask(json!({
        "inputMint": SOL.to_string(),
        "outputMint": coin("one").to_string(),
        "amount": "1000000000",
    }));
    block_on(w.router.quote_request(&asked)).expect("quoted: the shape's wallet needs nothing");
    assert!(w.settled(&asked), "what the quote reads behind it landed");
    let before = w.node.calls().len();
    let ask = w.build_ask(pair_build(coin("one"), None)).expect("reads");
    let building = block_on(w.router.build(&ask)).expect("built on the account read");
    assert_eq!(building.reads, 1);
    let calls = w.node.calls();
    assert_eq!(calls.len(), before + 1, "{calls:?}");
    assert!(
        calls[before].contains(&needed(&WALLET)),
        "{:?}",
        calls[before]
    );
    assert!(
        calls[before].contains(&ata(&coin("one"))),
        "{:?}",
        calls[before]
    );

    let said = json!({ ata(&SOL).to_string(): "exists" });
    let ask = w
        .build_ask(pair_build(coin("one"), Some(said)))
        .expect("reads");
    let refused = block_on(w.router.build(&ask)).expect_err("not held");
    assert_eq!(refused.code, dad_api::Code::NotHeld);
    assert_eq!(refused.named.and_then(|n| n.account), Some(needed(&WALLET)));
    w.router.stop();
}

/// **The kit's vaults, which keep an account of each trader's own**
/// that their legs read without asking for it (as a venue that keeps a
/// trader's volume does): [`dad_venue::Pool::trader_reads`] names it.
struct Keeps;
static KEEPS: Keeps = Keeps;

struct KeepsPool(std::sync::Arc<dyn dad_venue::Pool>);

impl dad_venue::Venue for Keeps {
    fn info(&self) -> &'static dad_venue::Info {
        dad_testkit::KIT_VAULTS.info()
    }
    fn derive(&self, mint: &Address) -> Vec<dad_venue::Candidate> {
        dad_testkit::KIT_VAULTS.derive(mint)
    }
    fn pool_of(&self, role: dad_venue::Role, data: &[u8]) -> Option<Address> {
        dad_testkit::KIT_VAULTS.pool_of(role, data)
    }
    fn names(&self, role: dad_venue::Role, data: &[u8]) -> Option<dad_venue::Named> {
        dad_testkit::KIT_VAULTS.names(role, data)
    }
    fn trading(&self, role: dad_venue::Role, data: &[u8]) -> Option<bool> {
        dad_testkit::KIT_VAULTS.trading(role, data)
    }
    fn scan(&self, mint: &Address) -> Vec<dad_venue::Scan> {
        dad_testkit::KIT_VAULTS.scan(mint)
    }
    fn open(
        &self,
        at: &dad_venue::Candidate,
        accounts: &dyn dad_venue::Accounts,
    ) -> Result<std::sync::Arc<dyn dad_venue::Pool>, dad_venue::Refusal> {
        dad_testkit::KIT_VAULTS
            .open(at, accounts)
            .map(|pool| std::sync::Arc::new(KeepsPool(pool)) as std::sync::Arc<dyn dad_venue::Pool>)
    }
    fn row(&self) -> dad_venue::Row {
        dad_testkit::KIT_VAULTS.row()
    }
}

impl dad_venue::Pool for KeepsPool {
    fn info(&self) -> &'static dad_venue::Info {
        self.0.info()
    }
    fn key(&self) -> Address {
        self.0.key()
    }
    fn pair(&self) -> dad_venue::Pair {
        self.0.pair()
    }
    fn quotes_exact_out(&self, input: &Address) -> bool {
        self.0.quotes_exact_out(input)
    }
    fn reads(
        &self,
        input: &Address,
        walk: dad_venue::Walk,
        accounts: &dyn dad_venue::Accounts,
    ) -> Vec<Address> {
        self.0.reads(input, walk, accounts)
    }
    fn trader_reads(&self, trader: &Address) -> Vec<Address> {
        vec![needed(trader)]
    }
    fn quote(&self, q: &dad_venue::Query<'_>) -> Result<dad_venue::Quoted, dad_venue::Refusal> {
        self.0.quote(q)
    }
    fn at_spot(&self, q: &dad_venue::Query<'_>) -> Result<u64, dad_venue::Refusal> {
        self.0.at_spot(q)
    }
    fn small_trade_bound(&self, q: &dad_venue::Query<'_>) -> u64 {
        self.0.small_trade_bound(q)
    }
    fn quote_after(&self, q: &dad_venue::Query<'_>) -> Option<dad_venue::After> {
        self.0.quote_after(q)
    }
    fn leg(
        &self,
        req: &dad_venue::LegReq,
        accounts: &dyn dad_venue::Accounts,
        clock: &dad_venue::Clock,
    ) -> Result<dad_venue::Leg, dad_venue::Decline> {
        // What the build read of the trader's account reaches the leg.
        SEEN.lock()
            .unwrap()
            .push(accounts.get(&needed(&req.trader)));
        self.0.leg(req, accounts, clock)
    }
    fn leg_shape(
        &self,
        req: &dad_venue::LegReq,
        accounts: &dyn dad_venue::Accounts,
        clock: &dad_venue::Clock,
    ) -> Result<dad_venue::Leg, dad_venue::Decline> {
        self.0.leg_shape(req, accounts, clock)
    }
    fn reopen(
        &self,
        accounts: &dyn dad_venue::Accounts,
    ) -> Option<Result<std::sync::Arc<dyn dad_venue::Pool>, dad_venue::Refusal>> {
        self.0.reopen(accounts).map(|reopened| {
            reopened.map(|pool| {
                std::sync::Arc::new(KeepsPool(pool)) as std::sync::Arc<dyn dad_venue::Pool>
            })
        })
    }
}

/// What each leg of [`KEEPS`] built for a wallet found of its trader's
/// account.
static SEEN: std::sync::Mutex<Vec<dad_venue::Held>> = std::sync::Mutex::new(Vec::new());

/// **The trader's own account a leg reads is read in the one call**,
/// though no leg declines for it: a build with nothing said reads it with
/// the wallet's token accounts, and the leg is built on what was read,
/// there or not on chain, never on an account not held.
#[test]
fn the_traders_own_account_a_leg_reads_is_read_in_the_one_call() {
    let modules = vec![
        dad_router::Module::new(&dad_testkit::KIT_CURVE),
        dad_router::Module::new(&KEEPS),
        dad_router::Module::new(&dad_testkit::KIT_WALK),
    ];
    let one = coin_pool("one", [1_000 * E9, 1_000 * E9]);
    let mut more = Chain::new();
    more.put(
        needed(&WALLET),
        dad_testkit::accounts::account(dad_token::address::SYSTEM_PROGRAM, vec![1; 8], 1_000_000),
    );
    let w = world(modules, vec![one], &more);
    let asked = w.quote_ask(json!({
        "inputMint": SOL.to_string(),
        "outputMint": coin("one").to_string(),
        "amount": "1000000000",
    }));
    block_on(w.router.quote_request(&asked)).expect("quoted");
    assert!(w.settled(&asked), "what the quote reads behind it landed");
    let before = w.node.calls().len();
    SEEN.lock().unwrap().clear();
    let ask = w.build_ask(pair_build(coin("one"), None)).expect("reads");
    let building = block_on(w.router.build(&ask)).expect("built");
    assert_eq!(building.reads, 1);
    let calls = w.node.calls();
    assert_eq!(calls.len(), before + 1, "{calls:?}");
    assert!(
        calls[before].contains(&needed(&WALLET)),
        "{:?}",
        calls[before]
    );
    let seen = SEEN.lock().unwrap().clone();
    assert!(
        matches!(seen.last(), Some(dad_venue::Held::Present(_))),
        "the last leg built on the account read: {seen:?}"
    );
    w.router.stop();
}

/// **A route that declines keeps its decline with no blockhash**: a build
/// of its bytes on a node that gives no blockhash answers the leg's
/// `not_held`, not 503 `blockhash_unavailable`: a decline is answered
/// before a blockhash is looked for.
#[test]
fn a_route_that_declines_keeps_its_decline_with_no_blockhash() {
    let modules = vec![
        dad_router::Module::new(&dad_testkit::KIT_CURVE),
        dad_router::Module::new(&NEEDY),
        dad_router::Module::new(&dad_testkit::KIT_WALK),
    ];
    let one = coin_pool("one", [1_000 * E9, 1_000 * E9]);
    let rowed = modules.clone();
    let w = world_node(
        modules,
        vec![one],
        Vec::new(),
        &Chain::new(),
        settings(),
        &rowed,
        None,
        |node| *node.hash.lock().unwrap() = None,
    );
    assert!(w.until(|w| w.node.hashes.load(Ordering::Relaxed) > 0));
    assert_eq!(w.router.blockhash(), None);
    let asked = w.quote_ask(json!({
        "inputMint": SOL.to_string(),
        "outputMint": coin("one").to_string(),
        "amount": "1000000000",
    }));
    block_on(w.router.quote_request(&asked)).expect("quoted");
    let mut body = pair_build(
        coin("one"),
        Some(json!({ ata(&SOL).to_string(): "exists" })),
    );
    body["serialize"] = json!(true);
    let ask = w.build_ask(body).expect("reads");
    let refused = block_on(w.router.build(&ask)).expect_err("declined");
    assert_eq!(refused.code, dad_api::Code::NotHeld);
    assert_eq!(refused.named.and_then(|n| n.account), Some(needed(&WALLET)));
    w.router.stop();
}

/// Counts the quotes an observer is told of, and keeps their records.
#[derive(Default)]
struct Told {
    quoted: AtomicU64,
    records: Mutex<Vec<dad_router::Record>>,
    builds: Mutex<Vec<dad_router::BuildRecord>>,
}

/// The observer a router is given: the test keeps the other end.
struct Teller(Arc<Told>);

impl dad_router::Observer for Teller {
    fn quoted(&self, _: &Ask, _: Result<&Answer, &NoAnswer>) {
        self.0.quoted.fetch_add(1, Ordering::SeqCst);
    }

    fn recorded(&self, record: &dad_router::Record) {
        self.0.records.lock().unwrap().push(record.clone());
    }

    fn built(&self, build: &dad_router::BuildRecord) {
        self.0.builds.lock().unwrap().push(build.clone());
    }
}

/// **An observer is told of every build**: one made, by its quote, its size
/// and the accounts it names; one refused, by its code.
#[test]
fn an_observer_is_told_of_every_build() {
    let told = Arc::new(Told::default());
    let one = coin_pool("one", [1_000 * E9, 1_000 * E9]);
    let w = world_observed(kit(), vec![one], Box::new(Teller(told.clone())));
    let ask = |amount: &str, serialize: bool| {
        w.build_ask(json!({
            "userPublicKey": WALLET.to_string(),
            "inputMint": SOL.to_string(),
            "outputMint": coin("one").to_string(),
            "amount": amount,
            "serialize": serialize,
        }))
        .expect("reads")
    };
    assert!(w.until(|w| w.router.blockhash().is_some()));
    let made = block_on(w.router.build(&ask("1000000000", true))).expect("built");
    // One atom buys nothing.
    let refused = block_on(w.router.build(&ask("1", false))).expect_err("refused");
    assert!(
        w.until(|_| told.builds.lock().unwrap().len() == 2),
        "not told of both"
    );
    let builds = told.builds.lock().unwrap().clone();
    let of = |serialized: bool| builds.iter().find(|b| b.serialized == serialized);
    let (one, none) = (
        of(true).expect("the one made"),
        of(false).expect("the refused"),
    );
    assert_eq!(one.quote_id, Some(made.stamp.quote_id));
    let numbers = one.made.expect("made");
    let bytes = made.built.transaction.as_ref().map(|t| t.len() as u64);
    assert_eq!(numbers.bytes, bytes);
    assert_eq!(numbers.compute_units, made.built.compute_units);
    let named: std::collections::BTreeSet<Address> = (made.built.instructions.iter())
        .flat_map(|ix| ix.accounts.iter().map(|a| a.pubkey).chain([ix.program_id]))
        .collect();
    assert_eq!(numbers.accounts, named.len() as u64);
    assert_eq!((none.quote_id, none.made), (None, Err(refused.code)));
}

/// **An observer is told the record of every quote, a live one's too**:
/// `recorded` for a request's quote and for a live one priced again,
/// `quoted` for the request's alone, so that a build that counts its
/// callers' quotes counts none it was not asked.
#[test]
fn an_observer_is_told_the_record_of_every_quote() {
    let told = Arc::new(Told::default());
    let one = coin_pool("one", [1_000 * E9, 1_000 * E9]);
    let w = world_observed(kit(), vec![one], Box::new(Teller(told.clone())));
    let asked = w.quote_ask(json!({
        "inputMint": SOL.to_string(),
        "outputMint": coin("one").to_string(),
        "amount": "1000000000",
    }));
    let quoted = block_on(w.router.quote_request(&asked)).expect("served");
    let live = block_on(w.router.reprice(&asked)).expect("priced");
    assert!(
        w.until(|_| told.records.lock().unwrap().len() == 2),
        "not told of both"
    );
    let mut ids: Vec<u64> = told
        .records
        .lock()
        .unwrap()
        .iter()
        .map(|r| r.quote_id)
        .collect();
    ids.sort_unstable();
    let mut answered = vec![quoted.quote_id, live.quote_id];
    answered.sort_unstable();
    assert_eq!(ids, answered);
    assert_eq!(told.quoted.load(Ordering::SeqCst), 1);
}

/// **A live quote is never repriced through a venue held out**: under
/// `verify.on_unverified = stop`, with every venue's program running a
/// build the operator accepts, a watch starts on a route through the
/// coin's only pool; its venue's program is then written with a build
/// nobody accepts, the venue is held out, and the next reprice routes
/// through nothing of it.
#[test]
fn a_live_quote_is_not_repriced_through_a_venue_held_out() {
    let made = dad_testkit::deploy::Deploy::reference();
    let mut settings = settings();
    settings.verify.on_unverified = dad_router::settings::OnUnverified::Stop;
    settings.verify.accept = vec![dad_testkit::deploy::build()];
    let modules = kit();
    let mut more = Chain::new();
    for module in &modules {
        if let Some(data) = dad_verify::image::program_data(&module.venue().info().program) {
            more.put(data, made.kit_data(1));
        }
    }
    let one = coin_pool("one", [1_000 * E9, 1_000 * E9]);
    let w = world_with(modules, vec![one], Vec::new(), &more, settings);
    let asked = w.quote_ask(json!({
        "inputMint": SOL.to_string(),
        "outputMint": coin("one").to_string(),
        "amount": "1000000000",
    }));
    // Each venue's program data is read at the start, on the background,
    // and a venue is unverified until its read lands: readiness does not
    // wait for it (an unverified venue is a warning, never red). Nothing
    // held out is also what the guard says before its first look, so the
    // route itself is waited for: priced once every program is read.
    assert!(
        w.until(|w| w.router.held_out().is_empty()
            && block_on(w.router.reprice(&asked)).is_ok_and(|r| r.answer.is_ok())),
        "a venue still held out: {:?}",
        w.router.held()
    );
    let first = block_on(w.router.reprice(&asked)).expect("priced");
    let found = first.answer.expect("a route through the vaults' pool");
    let vaults = found.routes[0].steps[0].venue;
    let _watch = w.router.watch(&found.routes).expect("watched");

    // The vaults' program is upgraded to a build nobody accepts.
    let data =
        dad_verify::image::program_data(&dad_venue::Venue::info(&dad_testkit::KIT_VAULTS).program)
            .expect("its program data");
    w.router.post_reads(vec![dad_source::Read {
        key: data,
        // Later than the node's read of it at the start.
        slot: NODE_SLOT + 10,
        account: Some(made.data_account(
            &dad_testkit::deploy::executable(4_096, 0x77),
            NODE_SLOT + 10,
        )),
    }]);
    assert!(
        w.until(|w| w.router.held_out().has(vaults)),
        "not held out: {:?}",
        w.router.held()
    );
    let again = block_on(w.router.reprice(&asked)).expect("answered");
    if let Ok(found) = &again.answer {
        assert!(
            found
                .routes
                .iter()
                .all(|r| r.steps.iter().all(|s| s.venue != vaults)),
            "repriced through a venue held out: {found:?}"
        );
    }
    w.router.stop();
}

/// **A cycle is watched around its mint, a route or none**: two pools of
/// one coin against SOL agree, so no cycle pays; the pools around SOL
/// with the coin as its middle mint are both pools' accounts with their
/// vaults, and so are the pools around the coin, which the index lists
/// from it; SOL is a hub, which lists none, and a middle mint with no
/// pool names none; a watch of them with no route is rung by a write of
/// a vault of either, and the cycle that write made pay is then quoted
/// from memory (red: nothing around the mint, a cycle with no route
/// never rung).
#[test]
fn a_cycle_is_watched_around_its_mint_and_rung_by_a_write_that_makes_it_pay() {
    use dad_search::route::{NoAnswer, VenueSet};
    use dad_testkit::accounts::address;

    let middle = coin("around");
    let one = VaultsSpec::canonical(middle, [1_000 * E9, 1_000 * E9]);
    let other = VaultsSpec::new(
        address("around other"),
        middle,
        SOL,
        [1_000 * E9, 1_000 * E9],
    );
    let w = world(kit(), vec![one, other], &Chain::new());
    let asked = w.quote_ask(json!({
        "inputMint": SOL.to_string(), "outputMint": SOL.to_string(),
        "amount": "1000000000", "minProfit": "0",
    }));
    let first = block_on(w.router.quote_request(&asked)).expect("answered");
    assert!(
        matches!(first.answer, Err(NoAnswer::NoCycle)),
        "{:?}",
        first.answer
    );
    let around = w.router.around_cycle(&SOL, VenueSet::ALL, &[middle]);
    for key in [
        one.key,
        other.key,
        one.state.quote_vault,
        other.state.quote_vault,
    ] {
        assert!(around.contains(&key), "{key} not around SOL: {around:?}");
    }
    let mut of_coin = w.router.around_cycle(&middle, VenueSet::ALL, &[]);
    of_coin.retain(|key| [one.key, other.key].contains(key));
    assert_eq!(of_coin.len(), 2, "the coin's pools, listed from it");
    assert!(w.router.around_cycle(&SOL, VenueSet::ALL, &[]).is_empty());
    assert!(w
        .router
        .around_cycle(&SOL, VenueSet::ALL, &[coin("no pool")])
        .is_empty());
    let watch = w.router.watch_with(&[], &around).expect("watched");
    let mut chain = Chain::new();
    let mut moved = other;
    moved.reserves = [1_000 * E9, 1_100 * E9];
    moved.put(&mut chain);
    let dad_venue::Held::Present(vault) =
        dad_venue::Accounts::get(&chain, &moved.state.quote_vault)
    else {
        panic!("no vault");
    };
    w.post(vec![(moved.state.quote_vault, vault)], 20);
    assert!(w.until(|_| watch.rings() >= 1), "the cycle was not rung");
    let again = block_on(w.router.reprice(&asked)).expect("priced again");
    let found = again.answer.expect("the write made the cycle pay");
    assert!(found.amount_out > found.amount_in);
    w.router.stop();
}

/// **An instance that follows a set of mints** (the full profile's
/// `profile.mints`): a pool of two listed mints is quoted; one of a coin
/// not listed is never opened, so its pair has no route, though the node
/// holds it; a venue left out (`profile.exclude_venues`) is not in the
/// router (red: the allowlist not held at the opening, the venue kept).
#[test]
fn an_instance_follows_the_mints_and_venues_it_lists() {
    use dad_venue::Venue as _;

    let (yes, no) = (coin("listed"), coin("unlisted"));
    let mut settings = settings();
    settings.profile.mints = vec![SOL, yes];
    settings.profile.exclude_venues = vec!["Kit Curve".to_string()];
    // The pool of the coin not listed is on the node, not followed.
    let mut node = Chain::new();
    coin_pool("unlisted", [1_000 * E9, 1_000 * E9]).put(&mut node);
    let w = world_with(
        kit(),
        vec![coin_pool("listed", [1_000 * E9, 1_000 * E9])],
        Vec::new(),
        &node,
        settings,
    );
    let quoted = |output: Address| {
        let asked = w.quote_ask(json!({
            "inputMint": SOL.to_string(),
            "outputMint": output.to_string(),
            "amount": "1000000000",
        }));
        block_on(w.router.quote_request(&asked))
            .expect("answered")
            .answer
            .is_ok()
    };
    assert!(quoted(yes), "a pool of two listed mints");
    assert!(!quoted(no), "a pool of a coin not listed was quoted");
    let venues: Vec<&str> = w
        .router
        .registry()
        .venues()
        .iter()
        .map(|v| v.info().name)
        .collect();
    assert!(
        !venues.contains(&dad_testkit::KIT_CURVE.info().name),
        "{venues:?}"
    );
    w.router.stop();
}
