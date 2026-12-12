//! **A pinned plan, built**: the routes a build answered, sent back as a
//! pinned plan, build the same transaction on the pool they name; and
//! the build is one ask of the index from the pools it finds to the
//! routes judged on them, so that no pool's number found is given to
//! another pool before the judging reads it.

mod world;

use std::sync::{Arc, Mutex, PoisonError};
use std::thread::ThreadId;

use dad_api::Plan;
use dad_router::Module;
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::{KIT_CURVE, KIT_VAULTS, KIT_WALK};
use dad_venue::{
    Accounts, Address, After, Candidate, Clock, Decline, Info, Leg, LegReq, Named, Pair, Pool,
    Query, Quoted, Refusal, Role, Row, Scan, Venue, Walk,
};
use serde_json::json;
use world::*;

/// What a test runs at each quote of a pool of [`Watching`], on the
/// quote's thread, before the pool prices: from inside whoever asked.
type AtQuote = Arc<dyn Fn() + Send + Sync>;

static AT_QUOTE: Mutex<Option<AtQuote>> = Mutex::new(None);

fn watch(at_quote: Option<AtQuote>) {
    *AT_QUOTE.lock().unwrap_or_else(PoisonError::into_inner) = at_quote;
}

/// **The kit's vaults venue, its pools telling the test of each quote.**
struct Watching;

static WATCHING: Watching = Watching;

struct WatchingPool(Arc<dyn Pool>);

impl WatchingPool {
    fn of(inner: Arc<dyn Pool>) -> Arc<dyn Pool> {
        Arc::new(WatchingPool(inner))
    }
}

impl Pool for WatchingPool {
    fn info(&self) -> &'static Info {
        self.0.info()
    }
    fn key(&self) -> Address {
        self.0.key()
    }
    fn pair(&self) -> Pair {
        self.0.pair()
    }
    fn quotes_exact_out(&self, input: &Address) -> bool {
        self.0.quotes_exact_out(input)
    }
    fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
        self.0.reads(input, walk, accounts)
    }
    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let at_quote = AT_QUOTE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(at_quote) = at_quote {
            at_quote();
        }
        self.0.quote(q)
    }
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        self.0.at_spot(q)
    }
    fn small_trade_bound(&self, q: &Query<'_>) -> u64 {
        self.0.small_trade_bound(q)
    }
    fn quote_after(&self, q: &Query<'_>) -> Option<After> {
        self.0.quote_after(q)
    }
    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        self.0.leg(req, accounts, clock)
    }
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        self.0.reopen(accounts).map(|p| p.map(WatchingPool::of))
    }
}

impl Venue for Watching {
    fn info(&self) -> &'static Info {
        KIT_VAULTS.info()
    }
    fn derive(&self, mint: &Address) -> Vec<Candidate> {
        KIT_VAULTS.derive(mint)
    }
    fn pool_of(&self, role: Role, data: &[u8]) -> Option<Address> {
        KIT_VAULTS.pool_of(role, data)
    }
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        KIT_VAULTS.names(role, data)
    }
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        KIT_VAULTS.trading(role, data)
    }
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        KIT_VAULTS.scan(mint)
    }
    fn swaps(&self) -> &'static [&'static [u8]] {
        KIT_VAULTS.swaps()
    }
    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        KIT_VAULTS.open(at, accounts).map(WatchingPool::of)
    }
    fn row(&self) -> Row {
        KIT_VAULTS.row()
    }
}

/// The wallet's associated account of `mint`.
fn ata(mint: &Address) -> Address {
    dad_token::pda::ata(&WALLET, &dad_token::address::TOKEN_PROGRAM, mint).unwrap()
}

/// **A pinned plan is built on the pool it names, in one ask.** A pair is
/// built; the routes of the answer, sent back as a pinned plan, build the
/// same instructions through the same pool. While the judging of the
/// pinned routes prices the pool, on the build's thread, the index counts
/// two asks running: the build's, begun before it looked the pools up,
/// and the judging's own (red: the build saying no ask, the judging's
/// alone counted, a pool's number found free to be given again before
/// the judging reads it). The counts here are of the judging's quotes:
/// that the build's ask begins before the pools are found is held in
/// `src/build.rs`, on a market that tells each number read of it
/// (`a_pinned_plan_is_found_and_judged_in_one_ask_begun_before_its_numbers`).
#[test]
fn a_pinned_plan_is_built_in_one_ask_from_pools_found_to_routes_judged() {
    let modules = vec![
        Module::new(&KIT_CURVE),
        Module::new(&WATCHING),
        Module::new(&KIT_WALK),
    ];
    let pool = VaultsSpec::canonical(coin("pinned"), [1_000 * E9, 1_000 * E9]);
    let w = world_chain(
        modules,
        vec![pool],
        Some(NODE_HASH),
        Some(vec![40_000; 150]),
    );
    let asked = w.quote_ask(json!({
        "inputMint": SOL.to_string(),
        "outputMint": coin("pinned").to_string(),
        "amount": "1000000000",
    }));
    block_on(w.router.quote_request(&asked)).expect("served");
    let ask = w
        .build_ask(json!({
            "userPublicKey": WALLET.to_string(),
            "inputMint": SOL.to_string(),
            "outputMint": coin("pinned").to_string(),
            "amount": "1000000000",
            "asLegacyTransaction": false,
            "userAccounts": {
                ata(&SOL).to_string(): "exists",
                ata(&coin("pinned")).to_string(): "absent",
            },
        }))
        .expect("reads");
    let paired = block_on(w.router.build(&ask)).expect("the pair is built");
    assert_eq!(paired.routes.routes[0].steps[0].pool, pool.key);
    let mut pinned = ask.clone();
    pinned.plan = Plan::Pinned(paired.routes.clone());
    pinned.pair_fee = None;
    pinned.requested = None;
    let seen: Arc<Mutex<Vec<(ThreadId, u64)>>> = Arc::default();
    watch(Some({
        let (index, seen) = (w.router.index().clone(), seen.clone());
        Arc::new(move || {
            let running = index.asks().running;
            seen.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((std::thread::current().id(), running));
        })
    }));
    let built = block_on(w.router.build(&pinned));
    watch(None);
    let built = built.expect("the pinned plan is built");
    assert_eq!(built.routes, paired.routes);
    assert_eq!(built.built.instructions, paired.built.instructions);
    let here = std::thread::current().id();
    let running: Vec<u64> = seen
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter(|(thread, _)| *thread == here)
        .map(|(_, running)| *running)
        .collect();
    assert!(!running.is_empty(), "the judging priced the pool here");
    assert!(
        running.iter().all(|running| *running >= 2),
        "asks running at the judging's quotes, the build's and its own: {running:?}"
    );
    w.router.stop();
}

/// A protected quote, returned either as JSON or as a signed route ticket,
/// or a pair built with its `minProfit` in one call, writes its profit
/// into the net claim in the unsigned transaction; a profit the cycle
/// does not pay is `no_cycle` either way.
#[test]
fn the_unsigned_cycle_holds_the_quoted_profit() {
    use dad_api::Code;
    use dad_search::route::NoAnswer;
    use dad_testkit::accounts::{address, Chain};
    use dad_wire::SwapView;

    let middle = coin("cycle");
    let modules = kit();
    let mut settings = settings();
    settings.ticket.secret = Some(dad_router::settings::Secret::new("a local test secret"));
    let w = world_node(
        modules.clone(),
        vec![
            VaultsSpec::canonical(middle, [1_000 * E9, 1_000 * E9]),
            VaultsSpec::new(
                address("another cycle pool"),
                middle,
                SOL,
                [1_000 * E9, 1_025 * E9],
            ),
        ],
        Vec::new(),
        &Chain::new(),
        settings,
        &modules,
        None,
        |node| *node.hash.lock().unwrap() = Some(NODE_HASH),
    );
    assert!(
        w.until(|w| w.router.blockhash().is_some()),
        "no blockhash held"
    );
    let quote = |profit: u64| {
        let asked = w.quote_ask(json!({
            "inputMint": SOL.to_string(), "outputMint": SOL.to_string(),
            "amount": E9.to_string(), "slippageBps": 1_000, "minProfit": profit.to_string(),
        }));
        block_on(w.router.quote_request(&asked)).unwrap()
    };
    let initial = quote(0);
    let out = initial.answer.expect("profitable cycle").amount_out;
    let profit = out.checked_sub(E9).filter(|&p| p > 0).unwrap();
    let too_much = quote(profit + 1);
    assert!(matches!(too_much.answer, Err(NoAnswer::NoCycle)));
    assert!(too_much.ticket.is_none());
    let at = quote(profit);
    let answered = dad_api::quote::answer(
        at.answer.as_ref().unwrap(),
        &at.asked,
        &w.router.wire_venues(),
        &at.stamp(),
    )
    .unwrap();
    assert_eq!(answered.other_amount_threshold, out.to_string());
    let ticket = at.ticket.unwrap();

    let pair = json!({
        "inputMint": SOL.to_string(), "outputMint": SOL.to_string(),
        "amount": E9.to_string(), "minProfit": profit.to_string(),
    });
    for plan in [
        json!({"quoteResponse": answered}),
        json!({"routeTicket": ticket}),
        pair.clone(),
    ] {
        let mut build = json!({
            "userPublicKey": WALLET.to_string(), "serialize": true, "userAccounts": {},
            "slippageBps": 10_000,
        });
        build
            .as_object_mut()
            .unwrap()
            .extend(plan.as_object().unwrap().clone());
        let ask = w.build_ask(build).unwrap();
        let building = block_on(w.router.build(&ask)).unwrap();
        let built = &building.built;
        let response = dad_api::build::answer(
            built,
            &ask,
            &building.routes,
            &w.router.wire_venues(),
            &building.stamp,
        )
        .unwrap();
        assert_eq!(response.other_amount_threshold, out.to_string());
        assert_eq!(built.min_return, out);
        // A pair is built on the quote it was served by, kept beside it.
        assert_eq!(
            building
                .quoted
                .as_ref()
                .map(|q| q.answer.clone().unwrap().amount_out),
            plan.get("amount").map(|_| out)
        );
        let tx = built.transaction.as_deref().unwrap();
        assert_eq!(tx[1], 1, "one signer");
        assert_eq!(&tx[tx.len() - 64..], &[0; 64], "not signed");
        let ix = &built.instructions[usize::from(*built.swaps.first().unwrap())];
        let data = tx
            .windows(ix.data.len())
            .find(|data| *data == ix.data.as_slice())
            .unwrap();
        let view = SwapView::parse(data, ix.accounts.len()).unwrap();
        let at = view.steps().last().unwrap().dst_ix;
        let net = view.claims().find(|claim| claim.acct_ix == at).unwrap();
        assert_eq!(ix.accounts[usize::from(at)].pubkey, ata(&SOL));
        assert_eq!(net.lo, i64::try_from(profit).unwrap());
    }
    let mut more = pair;
    more["minProfit"] = json!((profit + 1).to_string());
    more["userPublicKey"] = json!(WALLET.to_string());
    let ask = w.build_ask(more).unwrap();
    assert_eq!(
        block_on(w.router.build(&ask)).unwrap_err().code,
        Code::NoCycle
    );
    let mut bad = answered;
    bad.min_profit = Some((profit + 1).to_string());
    assert_eq!(
        w.build_ask(json!({"userPublicKey": WALLET.to_string(), "quoteResponse": bad}))
            .unwrap_err()
            .code,
        Code::NoCycle
    );
    w.router.stop();
}

/// **The router picks a cycle's size** in its range (`maxAmount`): on a
/// cycle across two pools that disagree, whose profit peaks inside the
/// range, the input answered pays more than the range's two ends and more
/// than a size beside it, and its ticket and threshold are of that size;
/// a pair built with the range builds that size (red: the range's lower
/// end answered as it is).
#[test]
fn the_router_picks_the_size_of_a_cycle_that_pays_most() {
    use dad_testkit::accounts::{address, Chain};

    let middle = coin("sized");
    let modules = kit();
    let mut settings = settings();
    settings.ticket.secret = Some(dad_router::settings::Secret::new("a local test secret"));
    let w = world_node(
        modules.clone(),
        vec![
            VaultsSpec::canonical(middle, [1_000 * E9, 1_000 * E9]),
            VaultsSpec::new(
                address("another sized pool"),
                middle,
                SOL,
                [1_000 * E9, 1_025 * E9],
            ),
        ],
        Vec::new(),
        &Chain::new(),
        settings,
        &modules,
        None,
        |node| *node.hash.lock().unwrap() = Some(NODE_HASH),
    );
    let quote = |amount: u64, most: Option<u64>| {
        let mut body = json!({
            "inputMint": SOL.to_string(), "outputMint": SOL.to_string(),
            "amount": amount.to_string(), "slippageBps": 100,
        });
        if let Some(most) = most {
            body["maxAmount"] = json!(most.to_string());
        }
        block_on(w.router.quote_request(&w.quote_ask(body))).unwrap()
    };
    // What a size pays; a cycle that loses there is no_cycle, the worst.
    let paid = |amount: u64| {
        quote(amount, None).answer.map_or(i128::MIN, |found| {
            i128::from(found.amount_out) - i128::from(found.amount_in)
        })
    };
    let (least, most) = (E9 / 10, 100 * E9);
    let sized = quote(least, Some(most));
    let found = sized.answer.as_ref().expect("a sized cycle");
    let best = sized.asked.requested;
    assert_eq!(found.amount_in, best);
    assert!(least < best && best < most, "{best}");
    let at_best = i128::from(found.amount_out) - i128::from(best);
    for other in [least, most, best - best / 50, best + best / 50] {
        assert!(
            at_best >= paid(other),
            "{best} pays {at_best}, {other} pays more"
        );
    }
    assert!(at_best > paid(least) && at_best > paid(most));
    assert!(sized.ticket.is_some(), "a ticket of the size answered");
    let answered =
        dad_api::quote::answer(found, &sized.asked, &w.router.wire_venues(), &sized.stamp())
            .unwrap();
    assert_eq!(answered.in_amount, best.to_string());
    let ask = w
        .build_ask(json!({
            "userPublicKey": WALLET.to_string(), "userAccounts": {},
            "inputMint": SOL.to_string(), "outputMint": SOL.to_string(),
            "amount": least.to_string(), "maxAmount": most.to_string(),
        }))
        .unwrap();
    let building = block_on(w.router.build(&ask)).expect("the sized pair is built");
    assert!(building.routes.amount_in > least && building.routes.amount_in < most);
    w.router.stop();
}
