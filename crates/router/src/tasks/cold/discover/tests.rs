//! **A coin never seen**, held on a router of the kit's made-up venues and
//! a provider that answers from a made-up chain, its scans and its lookup
//! of a mint's pools made to answer, fail or hang at will:
//!
//! - a scan that is not answered in time takes nothing from what the
//!   other scans of its round found: the pool they found is noted, listed
//!   and quoted;
//! - a mint no source finds anything for is told it is being discovered
//!   once, then remembered empty: "no route", with no scan asked again,
//!   until its time is over;
//! - a lookup that fails takes nothing from what a source of the build
//!   found, which is read and quoted within the request;
//! - a pool a lookup names that the router holds, unopened for its config,
//!   is opened within the request;
//! - a build and a provider with nothing to try say "no route" at once.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use dad_cold::{ColdSource, PoolNote};
use dad_search::guard::Limits;
use dad_search::market::Market;
use dad_search::route::{Ask, NoAnswer, VenueSet};
use dad_source::{Abilities, Blockhash, Lane, Read, ReadError, Reader, Reading, ScanFilter};
use dad_store::Got;
use dad_testkit::accounts::{address, Chain, Mint};
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::KIT_VAULTS;
use dad_token::address::{CLOCK_SYSVAR, WRAPPED_SOL_MINT};
use dad_venue::{Accounts, Address, Held, Mode, Venue};

use super::super::tests::{
    at_last, block_on, clock, keys_of, kit, own, pools, push, put_configured, wait, Builds,
    CONFIGURED, NODE_SLOT, USD,
};
use crate::start::{begin, Inside};
use crate::{Extras, Module, Router, Settings};

/// A scan that never answers.
struct Hang;

impl Future for Hang {
    type Output = Result<Vec<Address>, ReadError>;

    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
        Poll::Pending
    }
}

/// **A provider** of a made-up chain at [`NODE_SLOT`]: its scans answer
/// what the chain holds, but those it is told to hang; its lookup of a
/// mint's pools answers what it is told.
struct Prov {
    chain: Mutex<Chain>,
    abilities: Abilities,
    hang: Vec<Address>,
    scans: Mutex<Vec<ScanFilter>>,
    lookup: Mutex<Option<Result<Vec<PoolNote>, ReadError>>>,
    lookups: AtomicU64,
    own: Vec<Address>,
}

impl Prov {
    fn new(chain: Chain, abilities: Abilities) -> Prov {
        Prov {
            chain: Mutex::new(chain),
            abilities,
            hang: Vec::new(),
            scans: Mutex::new(Vec::new()),
            lookup: Mutex::new(None),
            lookups: AtomicU64::new(0),
            own: own(),
        }
    }

    fn scans(&self) -> usize {
        self.scans.lock().unwrap().len()
    }
}

fn not_offered<'a, T: Send + 'a>() -> Reading<'a, T> {
    Box::pin(async { Err(ReadError::NotOffered) })
}

impl Reader for Prov {
    fn abilities(&self) -> Abilities {
        self.abilities.clone()
    }

    fn accounts<'a>(&'a self, keys: &'a [Address], _lane: Lane) -> Reading<'a, Vec<Read>> {
        let chain = self.chain.lock().unwrap();
        let reads = keys
            .iter()
            .map(|key| Read {
                key: *key,
                slot: NODE_SLOT,
                account: match Accounts::get(&*chain, key) {
                    Held::Present(a) => Some(a),
                    _ => None,
                },
            })
            .collect();
        let _ = &self.own;
        Box::pin(async move { Ok(reads) })
    }

    fn block_writes<'a>(&'a self, _slot: u64) -> Reading<'a, Option<Vec<Address>>> {
        not_offered()
    }

    fn scan<'a>(&'a self, f: &'a ScanFilter) -> Reading<'a, Vec<Address>> {
        self.scans.lock().unwrap().push(f.clone());
        if self.hang.contains(&f.program) {
            return Box::pin(Hang);
        }
        let chain = self.chain.lock().unwrap();
        let found: Vec<Address> = chain
            .iter()
            .filter(|(_, a)| f.takes(&a.owner, &a.data))
            .map(|(k, _)| *k)
            .collect();
        Box::pin(async move { Ok(found) })
    }

    fn pools_of<'a>(&'a self, _mint: &'a Address) -> Reading<'a, Option<Vec<PoolNote>>> {
        self.lookups.fetch_add(1, Ordering::Relaxed);
        let answer = self.lookup.lock().unwrap().clone();
        Box::pin(async move {
            match answer {
                None => Ok(None),
                Some(answer) => answer.map(Some),
            }
        })
    }

    fn blockhash<'a>(&'a self) -> Reading<'a, Blockhash> {
        not_offered()
    }

    fn priority_fees<'a>(&'a self, _accounts: &'a [Address]) -> Reading<'a, Vec<u64>> {
        not_offered()
    }
}

/// A source of the build that knows the pools it is given.
struct Known(Vec<PoolNote>);

impl ColdSource for Known {
    fn pools_of<'a>(&'a self, mint: &'a Address) -> Reading<'a, Vec<PoolNote>> {
        let notes = self
            .0
            .iter()
            .filter(|n| n.mints.contains(mint))
            .cloned()
            .collect();
        Box::pin(async move { Ok(notes) })
    }
}

/// The coin's only pool: against wrapped SOL, at an address no venue
/// derives, found by a scan of either mint.
fn pool_of(coin: Address) -> VaultsSpec {
    VaultsSpec::new(
        address("discovered pool"),
        coin,
        WRAPPED_SOL_MINT,
        [1 << 32, 1 << 32],
    )
}

/// A router of the kit on `prov` and `extras`, a scan waited for 200 ms
/// and a mint found empty remembered for `remembered`; the hubs' pool and
/// the clock written at slot 10.
fn router(prov: Arc<Prov>, extras: Extras, remembered: Duration) -> Router {
    router_of(kit(), prov, extras, remembered, Inside::default())
}

/// [`router`] of `modules`, with `inside`'s times.
fn router_of(
    modules: Vec<Module>,
    prov: Arc<Prov>,
    extras: Extras,
    remembered: Duration,
    inside: Inside,
) -> Router {
    let mut settings = Settings::default();
    settings.request.cold_ms = 10_000;
    // The kit's modules name no build of their programs: unverified
    // for good, they are quoted as an operator's `warn` has them.
    settings.verify.on_unverified = crate::settings::OnUnverified::Warn;
    let router = begin(
        modules,
        settings,
        Vec::new(),
        prov.clone(),
        None,
        extras,
        inside,
    )
    .expect("starts");
    let _ = router.ctx.tasks.cold.builds.set(Box::new(Builds));
    let _ = router
        .ctx
        .tasks
        .cold
        .discovery
        .times
        .set((remembered, Duration::from_millis(200)));
    let chain = prov.chain.lock().unwrap().clone();
    push(&router, &chain, &[CLOCK_SYSVAR], 10);
    let hub = hub();
    push(&router, &chain, &keys_of(&hub), 10);
    assert!(wait(&router, |r| matches!(
        r.store().get(&USD),
        Got::Present(..)
    )));
    router
}

fn hub() -> VaultsSpec {
    VaultsSpec::new(
        address("cold hub pool"),
        WRAPPED_SOL_MINT,
        USD,
        [1 << 40, 1 << 40],
    )
}

/// A chain of the hubs' pool, the clock and `pools`.
fn chain(pools: &[VaultsSpec]) -> Chain {
    let mut chain = Chain::new();
    chain
        .put(WRAPPED_SOL_MINT, Mint::spl(9).account())
        .put(USD, Mint::spl(6).account())
        .put(CLOCK_SYSVAR, clock(10));
    hub().put(&mut chain);
    for p in pools {
        p.put(&mut chain);
    }
    chain
}

/// An exact-in quote of a hundredth of a SOL for `coin`.
fn ask(coin: Address) -> Ask {
    Ask {
        input: WRAPPED_SOL_MINT,
        output: coin,
        amount: 10_000_000,
        mode: Mode::ExactIn,
        slippage_bps: 50,
        max_steps: 3,
        venues: VenueSet::ALL,
        split: false,
        deposit: None,
        reserve_keys: 0,
        limits: Limits::DEFAULT,
        work: 1_024,
        until: None,
        sample_deep: false,
    }
}

fn discovering(answer: &Result<dad_search::route::Answer, NoAnswer>) -> bool {
    matches!(answer, Err(NoAnswer::Fetching(f)) if f.discovering)
}

fn stats(router: &Router) -> dad_cold::discover::DiscoveryStats {
    router
        .ctx
        .tasks
        .cold
        .discovery
        .discoveries()
        .expect("made")
        .stats()
}

fn noted(router: &Router, coin: &Address) -> Vec<Address> {
    let mut out = Vec::new();
    router.directory().pools_of(coin, None, &mut out).unwrap();
    out.iter().map(|n| n.pool).collect()
}

/// **A scan not answered in time keeps what the others found.** A coin
/// whose only pool no venue derives, on a provider that scans: the scans
/// of one venue find it, the scans of another hang past their wait. The
/// first request is told the coin is being discovered; once the round
/// ends, the pool is noted in the directory, listed by the index, and the
/// next request is priced through it.
///
/// Red (the round discarded on a failure): nothing noted, the round
/// failed, and the coin is still being discovered.
#[test]
fn a_scan_that_times_out_keeps_what_the_others_found() {
    let coin = address("discovered coin");
    let pool = pool_of(coin);
    let mut prov = Prov::new(
        chain(&[pool]),
        Abilities {
            program_scan: true,
            ..Abilities::baseline()
        },
    );
    prov.hang = vec![dad_testkit::walk::PROGRAM];
    let prov = Arc::new(prov);
    let router = router(prov.clone(), Extras::default(), Duration::from_secs(600));
    let means = router.discovery_means(&coin);
    assert_eq!(
        (means.scans, means.scan_offered, means.lookup),
        (4, true, false)
    );

    let first = block_on(router.quote_cold(&ask(coin)));
    assert!(discovering(&first), "{first:?}");
    assert!(
        wait(&router, |r| {
            let s = stats(r);
            s.found + s.failed + s.ended_empty > 0
        }),
        "the round ended"
    );
    let s = stats(&router);
    assert_eq!((s.found, s.failed, s.ended_empty), (1, 0, 0), "{s:?}");
    assert_eq!(prov.scans(), 4, "each venue's scans, once");
    assert_eq!(noted(&router, &coin), [pool.key]);
    assert!(wait(&router, |r| r
        .index()
        .mint(&coin)
        .is_some_and(|m| r.index().degree(m) > 0)));
    let answer = block_on(router.quote_cold(&ask(coin))).expect("priced");
    assert_eq!(pools(&answer), [pool.key]);
    router.stop();
}

/// **A lookup's pool held but not opened is opened.** The coin's only pool
/// came on the feed; its account names no mint and its config is not held,
/// and nobody reads behind the requests, so the index lists it under no
/// coin. The provider's lookup names it: the request reads the config the
/// pool waits for and is priced.
///
/// Red (a pool found passed over because its account is held): no route at
/// every request, for as long as the pool trades.
#[test]
fn a_pool_found_that_is_held_but_not_opened_is_opened() {
    let coin = address("coin of a pool not opened");
    let pool = pool_of(coin);
    let mut on_feed = chain(&[]);
    let mut on_node = Chain::new();
    put_configured(&pool, &mut on_feed, &mut on_node);
    let prov = Arc::new(Prov::new(
        on_node,
        Abilities {
            market_lookup: true,
            ..Abilities::baseline()
        },
    ));
    *prov.lookup.lock().unwrap() = Some(Ok(vec![PoolNote::new(
        pool.key,
        CONFIGURED.info().id,
        [coin, WRAPPED_SOL_MINT],
        [pool.state.base_vault, pool.state.quote_vault],
        NODE_SLOT,
    )]));
    let mut modules = kit();
    modules.push(Module::new(&CONFIGURED));
    let router = router_of(
        modules,
        prov.clone(),
        Extras::default(),
        Duration::from_secs(600),
        Inside::default(),
    );
    (router.ctx.tasks.cold.behind_off).store(true, Ordering::Relaxed);
    push(&router, &on_feed, &[pool.key], 20);
    assert!(wait(&router, |r| matches!(
        r.store().get(&pool.key),
        Got::Present(..)
    )));
    let answer = block_on(router.quote_cold(&ask(coin))).expect("priced");
    assert_eq!(pools(&answer), [pool.key]);
    assert_eq!(stats(&router).found, 1);
    router.stop();
}

/// **Nothing found: told it is being discovered once, then remembered.**
/// A coin with no pool anywhere, on a provider that scans: the first
/// request is told the coin is being discovered while its scans run; once
/// they found nothing, the next requests are told there is no route, and
/// no scan is asked again; once its time is over, it is discovered again.
///
/// Red (an empty round remembered by no one): the second request is told
/// the coin is being discovered, and scans again. Red (no discovery):
/// the first request is told there is no route.
#[test]
fn nothing_found_is_discovering_once_then_remembered() {
    let coin = address("coin with no pool");
    // The coin's mint is on chain: a mint not on chain is never asked for.
    let mut on_chain = chain(&[]);
    on_chain.put(coin, Mint::spl(6).account());
    let prov = Arc::new(Prov::new(
        on_chain,
        Abilities {
            program_scan: true,
            ..Abilities::baseline()
        },
    ));
    let remembered = Duration::from_millis(1_500);
    let router = router(prov.clone(), Extras::default(), remembered);
    let first = block_on(router.quote_cold(&ask(coin)));
    assert!(discovering(&first), "{first:?}");
    assert!(wait(&router, |r| stats(r).ended_empty == 1));
    let ended = Instant::now();
    assert_eq!(prov.scans(), 4);
    for _ in 0..3 {
        let again = block_on(router.quote_cold(&ask(coin)));
        assert!(matches!(again, Err(NoAnswer::NoRoute)), "{again:?}");
    }
    assert_eq!(prov.scans(), 4, "nothing asked again");
    assert_eq!(stats(&router).remembered, 3);
    // Its time over, it is discovered again.
    assert!(at_last(|| ended.elapsed() > remembered));
    let later = block_on(router.quote_cold(&ask(coin)));
    assert!(discovering(&later), "{later:?}");
    assert!(wait(&router, |r| stats(r).ended_empty == 2));
    assert_eq!(prov.scans(), 8);
    router.stop();
}

/// **A coin found empty before a hole is discovered again once it is
/// repaired.** The chain makes the coin's first pool in slots the feed
/// loses, at an address no venue derives: the repair reads again what the
/// router holds, and brings none of it. The next request discovers the coin,
/// and is priced through the pool once it is found.
///
/// Red (remembered whatever was lost): no route, and nothing asked, for the
/// ten minutes.
#[test]
fn a_coin_found_empty_before_a_hole_is_discovered_again_after_it() {
    let coin = address("coin with a pool made in a hole");
    let mut on_chain = chain(&[]);
    on_chain.put(coin, Mint::spl(6).account());
    let prov = Arc::new(Prov::new(
        on_chain,
        Abilities {
            program_scan: true,
            ..Abilities::baseline()
        },
    ));
    // Under ten minutes by more than the minute it is remembered for in any
    // case.
    let router = router(prov.clone(), Extras::default(), Duration::from_secs(500));
    let first = block_on(router.quote_cold(&ask(coin)));
    assert!(discovering(&first), "{first:?}");
    assert!(wait(&router, |r| stats(r).ended_empty == 1));
    let again = block_on(router.quote_cold(&ask(coin)));
    assert!(matches!(again, Err(NoAnswer::NoRoute)), "{again:?}");

    let made = pool_of(coin);
    made.put(&mut prov.chain.lock().unwrap());
    {
        let gap = dad_source::Gap {
            last: 100,
            resume: 110,
            cause: dad_source::GapCause::Announced,
        };
        let mut queue = router.ctx.queue.lock().unwrap();
        let _ = dad_source::Sink::push(&mut *queue, dad_source::Event::Gap(gap));
    }
    assert!(wait(&router, |r| {
        let c = r.store().coverage();
        c.covered_since == 110 && !c.repairing()
    }));
    assert!(matches!(router.store().get(&made.key), Got::NotHeld));
    let after = block_on(router.quote_cold(&ask(coin)));
    assert!(discovering(&after), "{after:?}");
    assert!(wait(&router, |r| noted(r, &coin) == [made.key]));
    let priced = || {
        let answer = block_on(router.quote_cold(&ask(coin)));
        answer.is_ok_and(|a| pools(&a) == [made.key])
    };
    assert!(at_last(priced));
    router.stop();
}

/// **A lookup that fails keeps what a source of the build found, and the
/// pool is quoted within the request.** The provider's lookup of a mint's
/// pools fails; a source of the build knows the coin's pool, and a pool
/// of another coin. The one request reads the coin's pool and its vaults
/// and is priced through it; only the coin's pool is noted; nothing is
/// scanned (the provider does not).
#[test]
fn a_failed_lookup_keeps_what_a_source_found_and_the_request_is_priced() {
    let coin = address("looked up coin");
    let pool = pool_of(coin);
    let other = VaultsSpec::new(
        address("another coin's pool"),
        address("another coin"),
        WRAPPED_SOL_MINT,
        [1 << 20, 1 << 20],
    );
    let prov = Prov::new(
        chain(&[pool, other]),
        Abilities {
            market_lookup: true,
            ..Abilities::baseline()
        },
    );
    *prov.lookup.lock().unwrap() = Some(Err(ReadError::Transient("down".to_string())));
    let prov = Arc::new(prov);
    let note = |p: &VaultsSpec| {
        PoolNote::new(
            p.key,
            KIT_VAULTS.info().id,
            [p.state.base, p.state.quote],
            [p.state.base_vault, p.state.quote_vault],
            1,
        )
    };
    let mut extras = Extras::default();
    extras
        .cold
        .push(Box::new(Known(vec![note(&pool), note(&other)])));
    let router = router(prov.clone(), extras, Duration::from_secs(600));
    let answer = block_on(router.quote_cold(&ask(coin))).expect("priced within the request");
    assert_eq!(pools(&answer), [pool.key]);
    assert_eq!(prov.lookups.load(Ordering::Relaxed), 1);
    assert_eq!(prov.scans(), 0);
    assert_eq!(noted(&router, &coin), [pool.key]);
    let s = stats(&router);
    assert_eq!((s.found, s.failed, s.ended_empty), (1, 0, 0), "{s:?}");
    router.stop();
}

/// **Nothing to try: "no route" at once.** A provider that neither looks
/// up nor scans, and a build with no source: a coin never seen is told
/// there is no route, and the means say why.
#[test]
fn with_nothing_to_try_a_coin_never_seen_has_no_route() {
    let coin = address("coin nobody can find");
    let prov = Arc::new(Prov::new(chain(&[]), Abilities::baseline()));
    let router = router(prov, Extras::default(), Duration::from_secs(600));
    let answer = block_on(router.quote_cold(&ask(coin)));
    assert!(matches!(answer, Err(NoAnswer::NoRoute)), "{answer:?}");
    let means = router.discovery_means(&coin);
    assert!(!means.asks());
    assert_eq!(
        means.to_string(),
        "derived on 2 venues; directory read; provider lookup not offered; \
         0 sources of the build; 4 scans the provider does not run"
    );
    assert_eq!(stats(&router).begun, 0);
    router.stop();
}

/// A provider that scans, of `chain`, its scans of `hang`'s programs
/// never answered.
fn scanning(chain: Chain, hang: Vec<Address>) -> Arc<Prov> {
    let mut prov = Prov::new(
        chain,
        Abilities {
            program_scan: true,
            ..Abilities::baseline()
        },
    );
    prov.hang = hang;
    Arc::new(prov)
}

/// A chain of the hubs' pool and the clock, and the mint `coin`.
fn with_mint(coin: Address) -> Chain {
    let mut on_chain = chain(&[]);
    on_chain.put(coin, Mint::spl(6).account());
    on_chain
}

/// **With every place for a discovery waiting on scans taken, a coin is
/// told it is being discovered and nothing is remembered**: no scan ran,
/// so "nothing found" is no answer, and the next request is not told
/// there is no route.
///
/// Red (the round ended empty): the second request is told there is no
/// route, for ten minutes, though the coin's pool is on chain.
#[test]
fn with_no_place_for_its_scans_a_coin_is_remembered_by_no_one() {
    let coin = address("discovered coin");
    let pool = pool_of(coin);
    let prov = scanning(chain(&[pool]), Vec::new());
    let router = router(prov.clone(), Extras::default(), Duration::from_secs(600));
    let discovery = &router.ctx.tasks.cold.discovery;
    discovery
        .scanning
        .store(super::SCANNING_MOST, Ordering::Relaxed);
    let first = block_on(router.quote_cold(&ask(coin)));
    let second = block_on(router.quote_cold(&ask(coin)));
    assert!(discovering(&first), "{first:?}");
    assert!(discovering(&second), "{second:?}");
    assert_eq!(prov.scans(), 0, "no scan ran");
    let s = stats(&router);
    assert_eq!((s.ended_empty, s.remembered, s.failed), (0, 0, 2), "{s:?}");
    router.stop();
}

/// **A mint not on chain is not discovered**: its absence read, a quote is
/// told there is no route, and nothing is scanned.
///
/// Red (a mint known absent discovered): every venue's scan runs for it.
#[test]
fn a_mint_known_absent_is_not_discovered() {
    let coin = address("no such mint");
    let prov = scanning(chain(&[]), Vec::new());
    let router = router(prov.clone(), Extras::default(), Duration::from_secs(600));
    let answer = block_on(router.quote_cold(&ask(coin)));
    assert!(matches!(answer, Err(NoAnswer::NoRoute)), "{answer:?}");
    let known = router.ctx.tasks.cold.absent().and_then(|a| a.get(&coin));
    assert!(
        known.is_some() || matches!(router.store().get(&coin), Got::Absent(..)),
        "the mint is known absent"
    );
    assert_eq!(prov.scans(), 0);
    assert_eq!(stats(&router).begun, 0);
    router.stop();
}

/// **Scans that all time out are a failure, not "nothing found"**: the
/// coin is not remembered, and the next request discovers it again.
///
/// Red (a scan not answered in time read as an empty answer): the coin
/// remembered empty, the next request told there is no route.
#[test]
fn scans_that_all_time_out_are_remembered_by_no_one() {
    let coin = address("coin of slow scans");
    let prov = scanning(
        with_mint(coin),
        vec![KIT_VAULTS.info().program, dad_testkit::walk::PROGRAM],
    );
    let router = router(prov, Extras::default(), Duration::from_secs(600));
    let first = block_on(router.quote_cold(&ask(coin)));
    assert!(discovering(&first), "{first:?}");
    assert!(wait(&router, |r| stats(r).failed == 1));
    let s = stats(&router);
    assert_eq!((s.ended_empty, s.found), (0, 0), "{s:?}");
    let again = block_on(router.quote_cold(&ask(coin)));
    assert!(discovering(&again), "{again:?}");
    assert_eq!(stats(&router).begun, 2, "discovered again");
    router.stop();
}

/// **A lookup that fails with nothing found never answers "no route"**: a
/// provider that looks up a mint's pools and does not scan, its lookup
/// failing; the request is told the coin is being discovered, nothing is
/// remembered, and the next request asks again.
///
/// Red (a failed lookup with nothing found answers no route).
#[test]
fn a_failed_lookup_with_nothing_found_is_no_answer() {
    let coin = address("coin of a failed lookup");
    let prov = Prov::new(
        with_mint(coin),
        Abilities {
            market_lookup: true,
            ..Abilities::baseline()
        },
    );
    *prov.lookup.lock().unwrap() = Some(Err(ReadError::Transient("down".to_string())));
    let prov = Arc::new(prov);
    let router = router(prov.clone(), Extras::default(), Duration::from_secs(600));
    for n in 1..=2u64 {
        let answer = block_on(router.quote_cold(&ask(coin)));
        assert!(discovering(&answer), "{answer:?}");
        assert_eq!(prov.lookups.load(Ordering::Relaxed), n);
    }
    let s = stats(&router);
    assert_eq!((s.failed, s.ended_empty), (2, 0), "{s:?}");
    router.stop();
}

/// **A request for a mint another request discovers is told it is being
/// discovered**, and asks nothing.
///
/// Red (told there is no route).
#[test]
fn a_request_while_a_discovery_runs_is_told_discovering() {
    let coin = address("coin being discovered");
    let prov = scanning(
        with_mint(coin),
        vec![KIT_VAULTS.info().program, dad_testkit::walk::PROGRAM],
    );
    let router = router(prov, Extras::default(), Duration::from_secs(600));
    let _ = router
        .ctx
        .tasks
        .cold
        .discovery
        .times
        .set((Duration::from_secs(600), Duration::from_secs(30)));
    let first = block_on(router.quote_cold(&ask(coin)));
    let second = block_on(router.quote_cold(&ask(coin)));
    assert!(discovering(&first), "{first:?}");
    assert!(discovering(&second), "{second:?}");
    let s = stats(&router);
    assert_eq!((s.begun, s.joined), (1, 1), "{s:?}");
    router.stop();
}

/// **A mint the index numbers and holds no pool of is never seen**: its
/// only pool on chain is one its module refuses (the index numbers its
/// mints, and lists it nowhere); a quote for it is told the coin is being
/// discovered, and its scans run.
///
/// Red (only a mint the index does not number is discovered): "no route".
#[test]
fn a_mint_numbered_with_no_pool_is_discovered() {
    let coin = address("numbered coin");
    let refused = VaultsSpec::new(
        address("refused pool"),
        coin,
        WRAPPED_SOL_MINT,
        [1 << 30, 1 << 30],
    )
    .fee(10_000);
    let on_chain = chain(&[refused]);
    let prov = scanning(on_chain.clone(), Vec::new());
    let router = router(prov.clone(), Extras::default(), Duration::from_secs(600));
    push(&router, &on_chain, &keys_of(&refused), 12);
    assert!(wait(&router, |r| r
        .index()
        .mint(&coin)
        .is_some_and(|m| r.index().degree(m) == 0)));
    let answer = block_on(router.quote_cold(&ask(coin)));
    assert!(discovering(&answer), "{answer:?}");
    assert!(at_last(|| prov.scans() == 4));
    router.stop();
}

/// The kit's vaults venue, asking for a census.
struct Censused;

static CENSUSED: Censused = Censused;

impl Venue for Censused {
    fn info(&self) -> &'static dad_venue::Info {
        KIT_VAULTS.info()
    }
    fn derive(&self, mint: &Address) -> Vec<dad_venue::Candidate> {
        KIT_VAULTS.derive(mint)
    }
    fn successors(&self, coin: &Address) -> Vec<dad_venue::Candidate> {
        KIT_VAULTS.successors(coin)
    }
    fn successors_in(&self, coin: &Address, quote: &Address) -> Vec<dad_venue::Candidate> {
        KIT_VAULTS.successors_in(coin, quote)
    }
    fn tiers(&self, a: &Address, b: &Address) -> Vec<dad_venue::Candidate> {
        KIT_VAULTS.tiers(a, b)
    }
    fn pool_of(&self, role: dad_venue::Role, data: &[u8]) -> Option<Address> {
        KIT_VAULTS.pool_of(role, data)
    }
    fn names(&self, role: dad_venue::Role, data: &[u8]) -> Option<dad_venue::Named> {
        KIT_VAULTS.names(role, data)
    }
    fn trading(&self, role: dad_venue::Role, data: &[u8]) -> Option<bool> {
        KIT_VAULTS.trading(role, data)
    }
    fn scan(&self, mint: &Address) -> Vec<dad_venue::Scan> {
        KIT_VAULTS.scan(mint)
    }
    fn census(&self) -> bool {
        true
    }
    fn swaps(&self) -> &'static [&'static [u8]] {
        KIT_VAULTS.swaps()
    }
    fn unwritten(&self) -> Option<[usize; 3]> {
        KIT_VAULTS.unwritten()
    }
    fn open(
        &self,
        at: &dad_venue::Candidate,
        accounts: &dyn Accounts,
    ) -> Result<Arc<dyn dad_venue::Pool>, dad_venue::Refusal> {
        KIT_VAULTS.open(at, accounts)
    }
    fn row(&self) -> dad_venue::Row {
        KIT_VAULTS.row()
    }
}

/// A router of the kit whose vaults venue asks for a census when
/// `census`, on `prov`, its census run 300 ms past the start.
fn censused(prov: Arc<Prov>, census: bool) -> Router {
    let vaults: &'static dyn Venue = if census { &CENSUSED } else { &KIT_VAULTS };
    let modules = vec![
        Module::new(&dad_testkit::curve::KIT_CURVE),
        Module::new(vaults),
        Module::new(&dad_testkit::walk::KIT_WALK),
    ];
    let mut inside = Inside::default();
    inside.times.census_after = Duration::from_millis(300);
    router_of(
        modules,
        prov,
        Extras::default(),
        Duration::from_secs(600),
        inside,
    )
}

fn listed(router: &Router, coin: &Address) -> bool {
    router
        .index()
        .mint(coin)
        .is_some_and(|m| router.index().degree(m) > 0)
}

/// **A quiet venue's pools are listed at the start, before their next
/// trade.** A pool no venue derives, which no feed has written: with its
/// venue asking for a census, on a provider that scans, the census scans
/// the venue's program by its watch of pools, once, notes the pool and
/// hands it to the writer; the index lists it between its mints, and a
/// request is priced through it with no discovery.
///
/// Red (no census): the pool is not listed, and the request has to
/// discover the coin.
#[test]
fn a_census_lists_a_quiet_venues_pools_before_their_next_trade() {
    let coin = address("quiet coin");
    let pool = pool_of(coin);
    let prov = Arc::new(Prov::new(
        chain(&[pool]),
        Abilities {
            program_scan: true,
            ..Abilities::baseline()
        },
    ));
    let router = censused(prov.clone(), true);
    assert!(wait(&router, |r| listed(r, &coin)), "listed by the census");
    assert_eq!(noted(&router, &coin), [pool.key]);
    let scans = prov.scans.lock().unwrap().clone();
    assert_eq!(scans.len(), 1, "one scan, by the watch of pools: {scans:?}");
    assert_eq!(scans[0].program, dad_testkit::vaults::PROGRAM);
    assert!(scans[0].data_len.is_some() && !scans[0].at.is_empty());
    let answer = block_on(router.quote_cold(&ask(coin))).expect("priced");
    assert_eq!(pools(&answer), [pool.key]);
    let s = stats(&router);
    assert_eq!(s.found + s.failed + s.ended_empty, 0, "no discovery: {s:?}");
    router.stop();
}

/// **No census where the provider does not scan, nor of a venue that
/// does not ask for one**: nothing is scanned at the start, and the quiet
/// pool waits for a request or its next trade.
#[test]
fn no_census_without_a_scan_or_a_venue_that_asks() {
    let coin = address("quiet coin");
    let pool = pool_of(coin);
    for (scans, census) in [(false, true), (true, false)] {
        let prov = Arc::new(Prov::new(
            chain(&[pool]),
            Abilities {
                program_scan: scans,
                ..Abilities::baseline()
            },
        ));
        let router = censused(prov.clone(), census);
        std::thread::sleep(Duration::from_millis(900));
        assert_eq!(prov.scans(), 0, "{scans} {census}");
        assert!(!listed(&router, &coin), "{scans} {census}");
        router.stop();
    }
}
