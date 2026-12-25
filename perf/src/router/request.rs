//! **What a quote request costs**, the socket aside: the request read
//! (its query's pairs into the wire's request, and that into what the
//! search is asked, on the build's venues), the search on the search
//! area's made-up market ([`crate::router::search`]), and the answer
//! written as `/quote` writes it, its bytes; then the three in turn, a hot
//! quote request, its route answered from the route memo (the design's
//! hot request) and searched (what the router serves, which keeps no
//! memo yet).
//!
//! The ask is A to B in two steps at most, as `/quote?inputMint=…&
//! outputMint=…&amount=1000000000&slippageBps=50&maxHops=2` asks it, and
//! once more as a JSON body. What the service adds around them (its head
//! read, the record kept in its log's ring, the answer's head written) is
//! the service's, measured over its socket by its own tests, not here.

use std::future::Future;
use std::hint::black_box;
use std::pin::pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};

use dad_api::labels::Venues;
use dad_api::quote::{self, QuoteAsk, Stamp};
use dad_api::shapes::QuoteRequest;
use dad_api::English;
use dad_search::cache::RouteCache;
use dad_search::route::{Answer, Scratch};
use dad_testkit::accounts::address;
use dad_testkit::{KIT_CURVE, KIT_VAULTS, KIT_WALK};
use dad_venue::{Info, Venue};

use dad_router::settings::Builds as Accepted;
use dad_router::{Extras, Module, Router, Settings};
use dad_service::journal::Journal;
use dad_service::log::Log;
use dad_service::ops::{Answer as ServedAnswer, JSON};
use dad_source::{
    Abilities, Blockhash, Feed, Lane, PoolNote, Read, ReadError, Reader, Reading, ScanFilter,
    SlotStatus,
};
use dad_testkit::accounts::{account, Chain, Mint};
use dad_testkit::deploy::{self, Deploy};
use dad_testkit::feed::Script;
use dad_testkit::vaults::VaultsSpec;
use dad_token::address::{CLOCK_SYSVAR, RENT_SYSVAR, WRAPPED_SOL_MINT};
use dad_venue::{Account, Accounts, Address, Held};

use crate::ops::Op;
use crate::router::search::{market, Builds, Frozen};

/// The venues of the search area's market, in its registry's order.
fn infos() -> Vec<&'static Info> {
    [
        &KIT_CURVE as &'static dyn Venue,
        &KIT_VAULTS as &'static dyn Venue,
        &KIT_WALK as &'static dyn Venue,
    ]
    .iter()
    .map(|v| v.info())
    .collect()
}

/// **The hot quote's query**, as a client writes it.
pub fn query() -> String {
    format!(
        "inputMint={}&outputMint={}&amount=1000000000&slippageBps=50&maxHops=2",
        address("search perf mint a"),
        address("search perf mint b"),
    )
}

/// The same request as a JSON body.
pub fn body() -> String {
    format!(
        r#"{{"inputMint":"{}","outputMint":"{}","amount":"1000000000","slippageBps":50,"maxHops":2}}"#,
        address("search perf mint a"),
        address("search perf mint b"),
    )
}

/// A query's pairs, as the service decodes them (no escape in this one).
fn pairs(query: &str) -> impl Iterator<Item = (&str, &str)> {
    query
        .split('&')
        .map(|pair| pair.split_once('=').unwrap_or((pair, "")))
}

/// **The request read**: its query, into what the search is asked.
pub fn read(query: &str, venues: &Venues<'_>) -> Result<QuoteAsk, String> {
    let req = QuoteRequest::from_query(pairs(query)).map_err(|e| e.to_string())?;
    quote::read(&req, venues, 1_024).map_err(|r| r.detail)
}

/// **The answer written**: `/quote`'s body of `found`, its bytes.
pub fn write(found: &Answer, asked: &QuoteAsk, venues: &Venues<'_>) -> Vec<u8> {
    let stamp = Stamp {
        quote_id: 0x5f3c_2a10_0000_0007,
        ticket: None,
        time_taken: 0.000_042,
    };
    match quote::answer(found, asked, venues, &stamp) {
        Ok(answer) => serde_json::to_vec(&answer).unwrap_or_default(),
        Err(_) => Vec::new(),
    }
}

/// Adds the request's operations: the query read, the body read, the
/// answer written, and the hot quote request whole, its search's buffers
/// grown, answered from the route memo and searched.
pub fn ops(ops: &mut Vec<Op>) -> Result<(), String> {
    served_ops(ops)?;
    let (market, _) = market();
    let market: Arc<Frozen> = Arc::new(market);
    let infos = infos();
    let venues = Venues::new(&infos, &English);
    let asked = read(&query(), &venues)?;
    let found = dad_search::route::quote(&*market, &Builds, &asked.ask, None, &mut Scratch::new())
        .map_err(|no| format!("the hot quote: {no:?}"))?;
    if write(&found, &asked, &venues).is_empty() {
        return Err("the hot quote's answer did not write".to_string());
    }
    let req: QuoteRequest = serde_json::from_str(&body()).map_err(|e| e.to_string())?;
    if quote::read(&req, &venues, 1_024).map_err(|r| r.detail)? != asked {
        return Err("the body is read as another request than the query".to_string());
    }
    let (q, i) = (query(), infos.clone());
    ops.push(Op::new(
        "request.read.query",
        "a quote's query read into what the search is asked",
        move |_| {
            let venues = Venues::new(&i, &English);
            let _ = black_box(read(&q, &venues));
        },
    ));
    let (b, i) = (body(), infos.clone());
    ops.push(Op::new(
        "request.read.body",
        "the same, from a JSON body",
        move |_| {
            let venues = Venues::new(&i, &English);
            let req: Result<QuoteRequest, _> = serde_json::from_str(&b);
            if let Ok(req) = req {
                let _ = black_box(quote::read(&req, &venues, 1_024));
            }
        },
    ));
    let i = infos.clone();
    ops.push(Op::new(
        "request.write",
        "a route of two steps written as /quote answers it, its bytes",
        move |_| {
            let venues = Venues::new(&i, &English);
            let _ = black_box(write(&found, &asked, &venues));
        },
    ));
    let (q, i, shared) = (query(), infos.clone(), Arc::clone(&market));
    let memo = RouteCache::new(4);
    dad_search::route::quote(
        &*market,
        &Builds,
        &asked.ask,
        Some(&memo),
        &mut Scratch::new(),
    )
    .map_err(|no| format!("the hot quote, kept: {no:?}"))?;
    let mut scratch = Scratch::new();
    ops.push(Op::new(
        "request.quote.hot.memo-hit",
        "the same, its route answered from a memo that holds its question",
        move |_| {
            let venues = Venues::new(&i, &English);
            let Ok(asked) = read(&q, &venues) else {
                return;
            };
            if let Ok(found) =
                dad_search::route::quote(&*shared, &Builds, &asked.ask, Some(&memo), &mut scratch)
            {
                let _ = black_box(write(&found, &asked, &venues));
            }
        },
    ));
    let (q, i) = (query(), infos);
    let mut scratch = Scratch::new();
    ops.push(Op::new(
        "request.quote.hot",
        "a quote request read, searched in two steps at most and written, its buffers grown",
        move |_| {
            let venues = Venues::new(&i, &English);
            let Ok(asked) = read(&q, &venues) else {
                return;
            };
            if let Ok(found) =
                dad_search::route::quote(&*market, &Builds, &asked.ask, None, &mut scratch)
            {
                let _ = black_box(write(&found, &asked, &venues));
            }
        },
    ));
    Ok(())
}

// ------------------------------------------------------- served

/// The slot the node reads at: a few past the feed's own (13), as a node
/// is. Thousands past, the router is behind the chain (`store_behind`).
const NODE_SLOT: u64 = 20;

/// **A node of a made-up chain**: what it holds, at [`NODE_SLOT`].
struct Node(Chain, AtomicU64);

fn not_offered<'a, T: Send + 'a>() -> Reading<'a, T> {
    Box::pin(async { Err(ReadError::NotOffered) })
}

impl Reader for Node {
    fn abilities(&self) -> Abilities {
        Abilities::baseline()
    }

    fn accounts<'a>(&'a self, keys: &'a [Address], _lane: Lane) -> Reading<'a, Vec<Read>> {
        let reads: Vec<Read> = keys
            .iter()
            .map(|key| Read {
                key: *key,
                slot: NODE_SLOT,
                account: match Accounts::get(&self.0, key) {
                    Held::Present(a) => Some(a),
                    _ => None,
                },
            })
            .collect();
        Box::pin(async move { Ok(reads) })
    }

    fn block_writes<'a>(&'a self, _slot: u64) -> Reading<'a, Option<Vec<Address>>> {
        not_offered()
    }

    fn scan<'a>(&'a self, _f: &'a ScanFilter) -> Reading<'a, Vec<Address>> {
        not_offered()
    }

    fn pools_of<'a>(&'a self, _mint: &'a Address) -> Reading<'a, Option<Vec<PoolNote>>> {
        not_offered()
    }

    fn blockhash<'a>(&'a self) -> Reading<'a, Blockhash> {
        let height = self.1.fetch_add(1, Ordering::Relaxed);
        Box::pin(async move {
            Ok(Blockhash {
                hash: [0xb1; 32],
                slot: NODE_SLOT,
                last_valid_block_height: height + 5_150,
            })
        })
    }

    fn priority_fees<'a>(&'a self, _accounts: &'a [Address]) -> Reading<'a, Vec<u64>> {
        not_offered()
    }
}

/// Runs `f` to its end on this thread.
fn block_on<F: Future>(f: F) -> F::Output {
    struct Unpark(std::thread::Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut f = pin!(f);
    loop {
        if let Poll::Ready(out) = f.as_mut().poll(&mut cx) {
            return out;
        }
        std::thread::park_timeout(Duration::from_millis(5));
    }
}

/// The `Clock` sysvar at `slot`, of the kit's epoch and time.
fn clock(slot: u64) -> Account {
    let mut bytes = vec![0u8; 40];
    bytes[..8].copy_from_slice(&slot.to_le_bytes());
    bytes[16..24].copy_from_slice(&dad_testkit::CLOCK.epoch.to_le_bytes());
    bytes[32..40].copy_from_slice(&dad_testkit::CLOCK.unix_timestamp.to_le_bytes());
    account(SYSVAR, bytes, 1_169_280)
}

/// The `Rent` sysvar at mainnet's rate.
fn rent() -> Account {
    let mut data = 3_480u64.to_le_bytes().to_vec();
    data.extend_from_slice(&2.0f64.to_le_bytes());
    data.push(50);
    account(SYSVAR, data, 1_009_200)
}

const SYSVAR: Address = Address::from_str_const("Sysvar1111111111111111111111111111111111111");

/// The dollar coin of the served market.
pub fn dollar() -> Address {
    address("request perf dollar")
}

/// The coin of the served market, one step from SOL, two from the dollar.
pub fn coin() -> Address {
    address("request perf coin")
}

/// How often the served router's feed says a slot after its first ones,
/// and how many it says: an hour of them.
const HEARTBEAT: Duration = Duration::from_secs(10);
const HEARTBEATS: u64 = 360;

/// **A router of the kit's venues, as the service starts one**, its log's
/// ring its quote journal, holding two pools (SOL to the dollar, the coin
/// to SOL), ready and each pool quoted before it is handed over.
fn served_router(log: &Log) -> Result<Router, String> {
    let modules = vec![
        Module::new(&KIT_CURVE),
        Module::new(&KIT_VAULTS),
        Module::new(&KIT_WALK),
    ];
    let pools = [
        VaultsSpec::new(
            address("request perf sol pool"),
            WRAPPED_SOL_MINT,
            dollar(),
            [100_000_000_000, 10_000_000_000],
        ),
        VaultsSpec::new(
            address("request perf coin pool"),
            coin(),
            WRAPPED_SOL_MINT,
            [1_000_000_000_000, 1_000_000_000_000],
        ),
    ];
    let mut chain = Chain::new();
    chain.put(WRAPPED_SOL_MINT, Mint::spl(9).account());
    for spec in &pools {
        spec.put(&mut chain);
    }
    let made = Deploy::reference();
    let rows: Vec<_> = modules
        .iter()
        .filter_map(|m| m.venue().row().of(m.venue().info()).ok())
        .collect();
    let mut node = chain.clone();
    node.put(made.config, made.config_account(&rows, false))
        .put(made.data, made.kit_data(1))
        .put(CLOCK_SYSVAR, clock(NODE_SLOT))
        .put(RENT_SYSVAR, rent());
    let mut script = Script::new(Abilities {
        transactions: true,
        ..Abilities::baseline()
    });
    for spec in &pools {
        script = script.write(spec.key, &spec.account(), 11);
    }
    script = script
        .slot(11, None, SlotStatus::Processed)
        .write(CLOCK_SYSVAR, &clock(13), 13)
        .write(RENT_SYSVAR, &rent(), 13)
        .slot(13, Some(11), SlotStatus::Processed);
    // A slot every few seconds after, as a live feed says them, for longer
    // than a timing run lasts: a feed silent for a minute is one the
    // router stops serving on (`feed_silent`). Slots alone, so what is
    // served stays as it was.
    for slot in 14..14 + HEARTBEATS {
        script = script
            .silent(HEARTBEAT)
            .slot(slot, Some(slot - 1), SlotStatus::Processed);
    }
    let mut settings = quoting();
    settings.build.read_wallet = false;
    settings.swap.accept_builds = Accepted::These(vec![deploy::build()]);
    // The kit's modules name no build of their programs: unverified
    // for good, they are quoted as an operator's `warn` has them.
    settings.verify.on_unverified = dad_router::settings::OnUnverified::Warn;
    let names = modules.iter().map(|m| m.venue().info().name).collect();
    let mut extras = Extras::default();
    extras.journal = Some(Box::new(Journal::new(log.clone(), names)));
    extras.parts.push(dad_service::log::PART);
    let router = Router::start(
        modules,
        settings,
        vec![Box::new(script) as Box<dyn Feed>],
        Arc::new(Node(node, AtomicU64::default())),
        None,
        extras,
    )
    .map_err(|e| e.to_string())?;
    log.attach(router.ledger().clone());
    let until = Instant::now() + Duration::from_secs(20);
    let venues = router.wire_venues();
    for (input, output) in [(WRAPPED_SOL_MINT, dollar()), (coin(), dollar())] {
        let query = format!("inputMint={input}&outputMint={output}&amount=1000000000");
        loop {
            let asked = served_read(&query, &venues)?;
            if let Ok(quoted) = block_on(router.quote_request(&asked)) {
                // Served, every pool of its coins looked for, and no read
                // of them under way: a route in memory is answered at
                // once, and what its coins miss is read behind it, which
                // the requests counted are not to run beside.
                if quoted.answer.is_ok_and(|found| {
                    found.routes[0].steps.len() == usize::from(input == coin()) + 1
                        && found.looked == dad_search::market::Looked::Complete
                }) && !router.in_flight(&input)
                    && !router.in_flight(&output)
                {
                    break;
                }
            }
            if Instant::now() >= until {
                return Err(format!("{input} to {output} is not served"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    while router.blockhash().is_none() {
        if Instant::now() >= until {
            return Err("the served router has no blockhash".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(router)
}

/// **The request read as the service reads it**: its query decoded by the
/// service's own decoder, into the wire's request, into what is asked.
pub fn served_read(query: &str, venues: &Venues<'_>) -> Result<QuoteAsk, String> {
    let pairs = dad_service::query_pairs(query);
    let req = dad_api::parse::from_query(pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .map_err(|r| r.detail)?;
    quote::read(&req, venues, 1_024).map_err(|r| r.detail)
}

/// **A quote request as the service serves it**: read, quoted by
/// `Router::quote_request` (its id, its record put in the log's ring), its
/// answer written and its response's bytes made; where it is not served,
/// why.
fn served(router: &Router, query: &str) -> Result<Vec<u8>, String> {
    let venues = router.wire_venues();
    let asked = served_read(query, &venues)?;
    let quoted = block_on(router.quote_request(&asked)).map_err(|no| format!("refused: {no:?}"))?;
    let found = quoted
        .answer
        .as_ref()
        .map_err(|no| format!("no answer: {no:?}"))?;
    let written = quote::answer(found, &quoted.asked, &venues, &quoted.stamp())
        .map_err(|why| format!("not written: {}", why.detail))?;
    let body = dad_service::ops::quote_json(&written);
    Ok(dad_service::ops::response(
        &ServedAnswer::new(200, JSON, body),
        true,
        false,
    ))
}

/// The settings the served requests run on: the defaults, and the log's
/// record of every quote (`log.quotes = all`), whose cost each request
/// counted here carries.
fn quoting() -> Settings {
    let mut settings = Settings::default();
    settings.log.quotes = dad_router::settings::LogQuotes::All;
    settings
}

/// **A build request as the service serves it**, with blockhash held and
/// no request-time wallet read. The response includes the v1 transaction.
fn served_build(router: &Router, body: &[u8]) -> Result<Vec<u8>, String> {
    use dad_api::build::{self, Context, NoTickets};
    let req = dad_api::parse::from_body(body).map_err(|why| why.detail)?;
    let settings = router.settings();
    let ask = build::read(
        &req,
        &Context {
            venues: router.wire_venues(),
            tickets: &NoTickets,
            tip_account: settings.build.tip_account.unwrap_or_default(),
            work: settings.route.work,
            limits: settings.guard.limits(),
        },
    )
    .map_err(|why| why.detail)?;
    let building = block_on(Box::pin(router.build(&ask))).map_err(|why| why.detail)?;
    assert_eq!(building.reads, 0);
    let written = build::answer(
        &building.built,
        &ask,
        &building.routes,
        &router.wire_venues(),
        &building.stamp,
    )
    .map_err(|why| why.detail)?;
    assert!(written
        .swap_transaction
        .as_ref()
        .is_some_and(|tx| !tx.is_empty()));
    let body = dad_service::ops::build_json(&written);
    Ok(dad_service::ops::response(
        &ServedAnswer::new(200, JSON, body),
        true,
        false,
    ))
}

/// Adds the served quote and build request operations.
pub fn served_ops(ops: &mut Vec<Op>) -> Result<(), String> {
    let log = Log::start(&quoting(), Box::new(std::io::sink())).map_err(|e| e.to_string())?;
    let router = Arc::new(served_router(&log)?);
    let one = format!(
        "inputMint={WRAPPED_SOL_MINT}&outputMint={}&amount=1000000000&slippageBps=50&maxHops=1",
        dollar()
    );
    let two = format!(
        "inputMint={}&outputMint={}&amount=1000000000&slippageBps=50&maxHops=2",
        coin(),
        dollar()
    );
    served(&router, &one)?;
    served(&router, &two)?;
    // The log's ring grown to what it holds when records come one by one:
    // what one more request costs, not the ring's first growth.
    for _ in 0..256 {
        let _ = served(&router, &one);
    }
    let (r, q) = (Arc::clone(&router), one.clone());
    ops.push(Op::new(
        "request.served.read",
        "a quote's query read as the service reads it, its own decoder first",
        move |_| {
            let venues = r.wire_venues();
            let _ = black_box(served_read(&q, &venues));
        },
    ));
    let encoded = served(&router, &one)?;
    let body_at = encoded
        .windows(4)
        .position(|bytes| bytes == b"\r\n\r\n")
        .ok_or("the quote response has no body")?
        + 4;
    let quote: serde_json::Value =
        serde_json::from_slice(&encoded[body_at..]).map_err(|why| why.to_string())?;
    let (r, q) = (Arc::clone(&router), one);
    ops.push(Op::new(
        "request.served.one-step",
        "a quote request served whole: read, quoted with its record in the log's ring, written, its response's bytes",
        move |_| {
            if let Err(why) = black_box(served(&r, &q)) {
                panic!("the hot quote must be served: {why}");
            }
        },
    ));
    let body = serde_json::to_vec(&serde_json::json!({
        "inputMint": WRAPPED_SOL_MINT.to_string(), "outputMint": dollar().to_string(),
        "amount": "1000000000", "slippageBps": 50, "maxHops": 1,
        "userPublicKey": address("request perf trader").to_string(), "serialize": true,
    }))
    .map_err(|why| why.to_string())?;
    served_build(&router, &body)?;
    let build_router = Arc::clone(&router);
    ops.push(Op::new(
        "request.build.pair",
        "a build request that also asks for a fresh search, written with v1 base64",
        move |_| {
            black_box(served_build(&build_router, &body).expect("a build served from memory"));
        },
    ));
    let body = serde_json::to_vec(&serde_json::json!({
        "quoteResponse": quote, "userPublicKey": address("request perf trader").to_string(),
        "serialize": true,
    }))
    .map_err(|why| why.to_string())?;
    served_build(&router, &body)?;
    let build_router = Arc::clone(&router);
    ops.push(Op::new(
        "request.build.hot",
        "a quoted route read, judged, built and written with v1 base64",
        move |_| {
            black_box(served_build(&build_router, &body).expect("a build served from memory"));
        },
    ));
    let (r, l) = (router, log);
    ops.push(Op::new(
        "request.served.two-steps",
        "the same, its route two steps",
        move |_| {
            if let Err(why) = black_box(served(&r, &two)) {
                panic!("the hot quote must be served: {why}");
            }
            let _ = &l;
        },
    ));
    Ok(())
}
