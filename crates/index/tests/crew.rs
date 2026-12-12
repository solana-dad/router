//! **The crew that runs ahead of an index's asks**: the same answers with
//! it and without, whoever asks and whatever the writer does meanwhile; a
//! helper that panics; its sleep, its stop and its memory.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use dad_budget::{Bound, Ledger, Limit, PartSpec, Tier, GIB};
use dad_cold::memory::{MemoryDirectory, PART as NOTES};
use dad_index::{Index, IndexFollower, IndexSettings, AHEAD, HELPERS, HELPER_KEPT};
use dad_ingest::{AccountWrite, Follower, SlotSeen, SlotStatus, Store, WriteOrder, Writer};
use dad_search::guard::Limits;
use dad_search::market::Market;
use dad_search::route::{
    quote, Ahead, Answer, Ask, Buildable, NoAnswer, Route, Scratch, Shape, VenueSet,
};
use dad_store::{Class, Origin};
use dad_testkit::accounts::{account, address, Chain};
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::{CLOCK, KIT_VAULTS};
use dad_token::address::CLOCK_SYSVAR;
use dad_venue::{
    Account, Accounts, Address, Candidate, Clock, Decline, Held, Info, Leg, LegReq, Mode, Named,
    Pair, Pool, Query, Quoted, Refusal, Registry, Role, Row, Venue, Walk,
};

/// The quotes a helper makes before one panics; none does at the most.
static PANICS_AFTER: AtomicUsize = AtomicUsize::new(usize::MAX);

/// Where a helper's quote is kept: 1 asks that the next be, 2 says one is,
/// 3 lets it go.
static KEPT: AtomicUsize = AtomicUsize::new(0);

/// One test at a time: each has threads of its own to time.
static ALONE: Mutex<()> = Mutex::new(());

fn one_at_a_time() -> MutexGuard<'static, ()> {
    ALONE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// **The kit's venue of vaults, whose quotes panic on a helper's thread**
/// where a test says so ([`PANICS_AFTER`]).
struct Nervous;

static NERVOUS: Nervous = Nervous;

struct NervousPool(Arc<dyn Pool>);

impl NervousPool {
    fn of(inner: Arc<dyn Pool>) -> Arc<dyn Pool> {
        Arc::new(NervousPool(inner))
    }
}

impl Pool for NervousPool {
    fn info(&self) -> &'static Info {
        self.0.info()
    }
    fn key(&self) -> Address {
        self.0.key()
    }
    fn pair(&self) -> Pair {
        self.0.pair()
    }
    fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
        self.0.reads(input, walk, accounts)
    }
    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        if PANICS_AFTER.load(Ordering::SeqCst) != usize::MAX
            && std::thread::current().name() == Some("helper")
            && PANICS_AFTER.fetch_sub(1, Ordering::SeqCst) == 0
        {
            PANICS_AFTER.store(5, Ordering::SeqCst);
            panic!("a helper's quote");
        }
        let keeps = |from, to| KEPT.compare_exchange(from, to, Ordering::SeqCst, Ordering::SeqCst);
        if std::thread::current().name() == Some("helper") && keeps(1, 2).is_ok() {
            while KEPT.load(Ordering::SeqCst) == 2 {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        self.0.quote(q)
    }
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        self.0.at_spot(q)
    }
    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        self.0.leg(req, accounts, clock)
    }
}

impl Venue for Nervous {
    fn info(&self) -> &'static Info {
        KIT_VAULTS.info()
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
    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        KIT_VAULTS.open(at, accounts).map(NervousPool::of)
    }
    fn row(&self) -> Row {
        KIT_VAULTS.row()
    }
}

struct Builds;

impl Buildable for Builds {
    fn shape(&self, _routes: &[Route], _ask: &Ask) -> Result<Shape, &'static str> {
        Ok(Shape {
            keys: 20,
            compute_units: 100_000,
            loaded_bytes: 10_000,
            wire_bytes: 600,
            spend: None,
        })
    }
}

const COINS: usize = 8;

fn coin(n: usize) -> Address {
    address(&format!("crew coin {n}"))
}

fn hubs() -> [Address; 4] {
    ["u", "s", "t", "j"].map(|hub| address(&format!("crew hub {hub}")))
}

fn mints() -> Vec<Address> {
    hubs().into_iter().chain((0..COINS).map(coin)).collect()
}

/// **The pools**: three to nine of each two hubs, one to three of each
/// coin and each hub, each holding amounts of its own, `turn` of them
/// another.
fn pools(turn: u64) -> Vec<VaultsSpec> {
    let mut pools = Vec::new();
    let mut add = |a: Address, b: Address, many: usize| {
        for _ in 0..many {
            let n = pools.len() as u64;
            let held = |x: u64| 1_000_000_000_000 + 7_000_000_000 * ((n * x + turn * 13) % 89);
            let key = address(&format!("crew pool {n}"));
            let fee = [1, 25, 30, 100][n as usize % 4];
            pools.push(VaultsSpec::new(key, a, b, [held(17), held(31)]).fee(fee));
        }
    };
    let hubs = hubs();
    for (at, &a) in hubs.iter().enumerate() {
        for &b in &hubs[at + 1..] {
            add(a, b, 3 + 2 * at);
        }
    }
    for n in 0..COINS {
        for (at, &hub) in hubs.iter().enumerate() {
            add(coin(n), hub, 1 + (n + at) % 3);
        }
    }
    pools
}

fn chain_of(pools: &[VaultsSpec], slot: u64) -> Chain {
    let mut chain = Chain::new();
    for spec in pools {
        spec.put(&mut chain);
    }
    let mut bytes = vec![0u8; 40];
    bytes[..8].copy_from_slice(&slot.to_le_bytes());
    bytes[16..24].copy_from_slice(&CLOCK.epoch.to_le_bytes());
    bytes[32..40].copy_from_slice(&CLOCK.unix_timestamp.to_le_bytes());
    let sysvars = Address::from_str_const("Sysvar1111111111111111111111111111111111111");
    chain.put(CLOCK_SYSVAR, account(sysvars, bytes, 1));
    chain
}

fn written(key: Address, account: &Account, slot: u64) -> AccountWrite {
    AccountWrite {
        key,
        owner: account.owner,
        lamports: account.lamports,
        data: account.data.clone(),
        slot,
        order: WriteOrder::UNKNOWN,
        cause: None,
    }
}

/// Every account of `chain`, the pools' own first, then a boundary.
fn feed(w: &mut Writer<'_>, f: &mut IndexFollower, chain: &Chain, slot: u64) {
    w.slot(&SlotSeen {
        slot,
        parent: None,
        status: SlotStatus::Processed,
    });
    let program = KIT_VAULTS.info().program;
    let mut keys: Vec<(bool, Address)> = chain
        .iter()
        .map(|(key, account)| (account.owner != program, *key))
        .collect();
    keys.sort_unstable();
    for (_, key) in keys {
        if let Held::Present(account) = Accounts::get(chain, &key) {
            let write = written(key, &account, slot);
            let role = f.role(&write);
            let put = w.put(write.clone(), role, Origin::Feed);
            f.written(w, &put, &write);
        }
    }
    f.boundary(w);
}

fn parts() -> (Arc<Store>, Arc<Index>, Arc<Ledger>) {
    parts_of(None)
}

/// A store and its index, the state tier of `state` bytes where given.
fn parts_of(state: Option<u64>) -> (Arc<Store>, Arc<Index>, Arc<Ledger>) {
    let limit = Limit::from_bytes(GIB).unwrap();
    let mut specs = dad_store::PARTS.to_vec();
    specs.extend(dad_index::PARTS);
    let fixed: u64 = specs
        .iter()
        .filter_map(|s| match s.bound {
            Bound::Bytes(b) => Some(b),
            Bound::Share { bps, max } => {
                let share = limit.budget() * u64::from(bps) / 10_000;
                Some(max.map_or(share, |max| share.min(max)))
            }
            _ => None,
        })
        .sum();
    if let Some(state) = state {
        specs.push(PartSpec {
            name: "test.filler",
            tier: Tier::Fixed,
            bound: Bound::Bytes(limit.budget() - fixed - state),
        });
    }
    let ledger = Arc::new(Ledger::new(Some(limit), &specs).unwrap().0);
    let (notes, ids) = Ledger::new(None, &[NOTES]).unwrap();
    let dir = Arc::new(MemoryDirectory::new(Arc::new(notes), ids[0]));
    let store = Arc::new(Store::new(ledger.clone(), &[], 4));
    let registry = Arc::new(Registry::new([&NERVOUS as &'static dyn Venue]).unwrap());
    let settings = IndexSettings {
        hubs: hubs().to_vec(),
        ..IndexSettings::default()
    };
    let index = Index::new(registry, store.clone(), ledger.clone(), dir, &settings);
    (store, index, ledger)
}

/// `helpers` of a crew of `index`, each on a thread named `helper`, for
/// asks while `most_asks` run; how many run, counted down as they end.
fn crew(index: &Arc<Index>, helpers: usize, most_asks: u64) -> Arc<AtomicUsize> {
    let run = Arc::new(AtomicUsize::new(0));
    for helper in index.crew(helpers, most_asks) {
        let ended = run.clone();
        run.fetch_add(1, Ordering::SeqCst);
        std::thread::Builder::new()
            .name("helper".to_string())
            .spawn(move || {
                helper.run();
                ended.fetch_sub(1, Ordering::SeqCst);
            })
            .unwrap();
    }
    run
}

/// Waits until `so`, a minute at most: whether it came to be.
fn until(mut so: impl FnMut() -> bool) -> bool {
    let from = Instant::now();
    while !so() {
        if from.elapsed() > Duration::from_secs(60) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    true
}

fn ask(input: Address, output: Address, case: usize) -> Ask {
    Ask {
        input,
        output,
        amount: [1_000_000, 30_000_000_000][case % 2],
        mode: if case % 4 == 3 {
            Mode::ExactOut
        } else {
            Mode::ExactIn
        },
        slippage_bps: 50,
        max_steps: [3, 4, 2][case % 3],
        venues: VenueSet::ALL,
        split: case.is_multiple_of(5),
        deposit: None,
        reserve_keys: 0,
        limits: Limits::NONE,
        work: [1_024, 150, 1_000_000][case % 3],
        until: None,
        sample_deep: false,
    }
}

type Answered = Result<Answer, NoAnswer>;

fn asked(index: &Index) -> Vec<Answered> {
    let mut s = Scratch::new();
    let mut answers = Vec::new();
    for input in mints() {
        for output in mints() {
            for case in 0..4 {
                let ask = ask(input, output, case);
                answers.push(quote(index, &Builds, &ask, None, &mut s));
            }
        }
    }
    answers
}

/// **The same answers with a crew and without**, on, off and on again: a
/// market that does not move, asked by one thread and by four; the prices
/// told taken, none where it is off; the crew asked for once; each helper
/// runs a job once at most.
#[test]
fn an_index_answers_the_same_with_a_crew_and_without() {
    let _alone = one_at_a_time();
    let (store, index, _) = parts();
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    feed(&mut w, &mut f, &chain_of(&pools(0), 100), 100);
    let alone = asked(&index);
    assert!(alone.iter().filter(|a| a.is_ok()).count() > 300);
    assert!(index.ahead().is_none());
    let run = crew(&index, 3, 64);
    assert_eq!(index.crew_counts().helpers, 3);
    assert!(index.crew(3, 64).is_empty(), "once");
    for _ in 0..3 {
        assert!(asked(&index) == alone);
    }
    let crew = index.crew_counts();
    let counts = crew.ahead;
    assert!(counts.asks > 200 && counts.taken > 0, "{counts:?}");
    assert!(crew.runs > 0 && crew.runs <= 3 * counts.asks, "{crew:?}");
    index.crew_most_asks(0);
    let off = index.crew_counts().ahead.asks;
    assert!(asked(&index) == alone);
    assert_eq!(index.crew_counts().ahead.asks, off);
    index.crew_most_asks(64);
    std::thread::scope(|threads| {
        let askers: Vec<_> = (0..4).map(|_| threads.spawn(|| asked(&index))).collect();
        assert!(askers.into_iter().all(|a| a.join().unwrap() == alone));
    });
    assert!(index.crew_counts().ahead.asks > off);
    index.crew_stop();
    assert!(until(|| run.load(Ordering::SeqCst) == 0), "stopped");
    // Nobody comes: the same.
    assert!(asked(&index) == alone);
}

/// **No ask is run ahead of while more run than the crew leaves cores
/// for**, itself among them.
#[test]
fn a_busy_index_s_asks_run_alone() {
    let _alone = one_at_a_time();
    let (store, index, _) = parts();
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    feed(&mut w, &mut f, &chain_of(&pools(0), 100), 100);
    crew(&index, 1, 2);
    let hold = |n: usize| -> Vec<u64> { (0..n).map(|_| index.read_begin()).collect() };
    // As one that asks sees it: itself counted.
    for (others, may) in [(0, true), (1, true), (2, true), (3, false)] {
        let held = hold(others);
        assert_eq!(index.ahead().is_some(), may, "{others}");
        held.into_iter().for_each(|begun| index.read_done(begun));
    }
    let (first, second) = (hold(1), hold(1));
    let asks = index.crew_counts().ahead.asks;
    let answers = asked(&index);
    assert_eq!(index.crew_counts().ahead.asks, asks, "three run");
    for begun in first.into_iter().chain(second) {
        index.read_done(begun);
    }
    // Its own threads' asks are asks: the helper may still be in one.
    assert!(until(|| index.asks().running == 0));
    assert!(asked(&index) == answers);
    assert!(index.crew_counts().ahead.asks > asks);
    index.crew_stop();
}

/// **A helper is an ask of its own while it prices, and nobody waits for
/// it**: kept inside a quote, the ask it ran ahead of is answered as alone,
/// and the asks after it; it is still one that runs, so that no place it
/// read a number of is given again under it.
#[test]
fn a_helper_kept_in_a_quote_is_an_ask_that_runs_and_holds_nobody_up() {
    let _alone = one_at_a_time();
    let (store, index, _) = parts();
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    feed(&mut w, &mut f, &chain_of(&pools(0), 100), 100);
    let alone = asked(&index);
    crew(&index, 1, 64);
    KEPT.store(1, Ordering::SeqCst);
    let kept = || KEPT.load(Ordering::SeqCst) == 2;
    assert!(until(|| {
        assert!(asked(&index) == alone);
        kept()
    }));
    assert_eq!(index.asks().running, 1, "the helper");
    assert!(asked(&index) == alone);
    assert!(kept());
    KEPT.store(3, Ordering::SeqCst);
    assert!(until(|| index.asks().running == 0));
    assert!(asked(&index) == alone);
    index.crew_stop();
}

/// **A panic of a module on a helper ends its run and nothing else**: the
/// answers are those of no crew, the helper lives and runs ahead of the
/// next ask, its panics counted.
#[test]
fn a_helper_that_panics_lives_and_changes_no_answer() {
    let _alone = one_at_a_time();
    let (store, index, _) = parts();
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    feed(&mut w, &mut f, &chain_of(&pools(3), 100), 100);
    let alone = asked(&index);
    let run = crew(&index, 2, 64);
    PANICS_AFTER.store(0, Ordering::SeqCst);
    for _ in 0..3 {
        assert!(asked(&index) == alone);
    }
    PANICS_AFTER.store(usize::MAX, Ordering::SeqCst);
    let counts = index.crew_counts();
    assert!(counts.panics > 10, "{counts:?}");
    assert_eq!(run.load(Ordering::SeqCst), 2, "both live");
    assert!(asked(&index) == alone);
    assert!(index.crew_counts().ahead.told > counts.ahead.told);
    index.crew_stop();
    assert!(until(|| run.load(Ordering::SeqCst) == 0));
}

/// **An index nobody asks burns nothing**: its helpers park once, and stay
/// parked; an ask wakes them all, and each parks again; a stop ends those
/// parked, and so does the index dropped.
#[test]
fn helpers_sleep_until_an_ask_or_the_end() {
    let _alone = one_at_a_time();
    let (store, index, ledger) = parts();
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    feed(&mut w, &mut f, &chain_of(&pools(0), 100), 100);
    let run = crew(&index, 2, 64);
    assert!(until(|| index.crew_counts().parks == 2));
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(index.crew_counts().parks, 2, "parked once");
    let told = index.crew_counts().ahead.told;
    let (mut s, mut n) = (Scratch::new(), 0usize);
    let mints = mints();
    for _ in 0..20 {
        let (parks, jobs) = (index.crew_counts().parks, index.crew_counts().ahead.asks);
        // Asks one at a time until one is run ahead of: it wakes both, and
        // each parks again.
        assert!(until(|| {
            n += 1;
            let (input, output) = (mints[n % mints.len()], mints[n / 3 % mints.len()]);
            let _ = quote(&*index, &Builds, &ask(input, output, 0), None, &mut s);
            index.crew_counts().ahead.asks > jobs
        }));
        assert!(
            until(|| index.crew_counts().parks >= parks + 2),
            "both woken: {:?}",
            index.crew_counts()
        );
    }
    assert!(index.crew_counts().ahead.told > told, "they helped");
    // What it holds, in its part, under its bound.
    let report = ledger.report();
    let part = report.part(AHEAD.name).unwrap();
    assert_eq!(part.bytes, (Ahead::held() + 2 * HELPER_KEPT) as u64);
    let most = (Ahead::held() + HELPERS * HELPER_KEPT) as u64;
    assert!(part.bytes <= part.bound && part.bound == most);
    assert_eq!(index.crew(99, 1).len(), 0);
    drop((w, f));
    drop(index);
    assert!(until(|| run.load(Ordering::SeqCst) == 0), "dropped");
    // More than the most: the most.
    let (_store, index, _) = parts();
    assert_eq!(index.crew(99, 1).len(), HELPERS);
    assert!(parts().1.crew(0, 1).is_empty());
}

/// What the module quotes for `amount` of `input` on the pool at `key`.
fn priced(chain: &Chain, key: Address, input: Address, amount: u64) -> Option<u64> {
    let pool = KIT_VAULTS.open(&Candidate::account(key), chain).ok()?;
    let query = Query {
        accounts: chain,
        clock: &CLOCK,
        input,
        amount,
        mode: Mode::ExactIn,
        walk: Walk::WIDEST,
    };
    pool.quote(&query).ok().map(|quoted| quoted.amount)
}

/// **Readers with a crew against a writer that publishes, forgets and
/// gives places again**: every step of every answer is a pool of its own
/// pair, at what its module pays on one of the moments written, never a
/// mix of two, never another pool's.
#[test]
fn a_crew_under_a_writer_tells_no_price_of_another_moment_or_pool() {
    let _alone = one_at_a_time();
    let (store, index, _) = parts_of(Some(1));
    const TURNS: u64 = 3;
    let moments: Vec<Vec<VaultsSpec>> = (0..TURNS).map(pools).collect();
    let chains: Vec<Chain> = moments.iter().map(|m| chain_of(m, 100)).collect();
    let pairs: BTreeMap<Address, [Address; 2]> = moments[0]
        .iter()
        .map(|spec| (spec.key, [spec.state.base, spec.state.quote]))
        .collect();
    let writer = store.clone();
    {
        let mut w = writer.writer().unwrap();
        let mut f = index.follower().unwrap();
        feed(&mut w, &mut f, &chains[0], 100);
        let run = crew(&index, 3, 64);
        let stop = AtomicBool::new(false);
        let (index, chains, pairs, stop) = (&*index, &chains, &pairs, &stop);
        std::thread::scope(|threads| {
            let askers: Vec<_> = (0..2usize)
                .map(|asker| {
                    threads.spawn(move || {
                        let (mut s, mut steps, mut n) = (Scratch::new(), 0u64, asker);
                        let mints = mints();
                        while !stop.load(Ordering::SeqCst) {
                            n += 7;
                            let (input, output) =
                                (mints[n % mints.len()], mints[n / 5 % mints.len()]);
                            let asked = ask(input, output, n);
                            let Ok(answer) = quote(index, &Builds, &asked, None, &mut s) else {
                                continue;
                            };
                            for step in answer.routes.iter().flat_map(|r| r.steps.iter()) {
                                let mut pair = [step.input, step.output];
                                let mut of = pairs[&step.pool];
                                pair.sort_unstable();
                                of.sort_unstable();
                                assert_eq!(pair, of, "a pool of its own pair");
                                let paid =
                                    |chain| priced(chain, step.pool, step.input, step.amount_in);
                                // An exact-out step is of its output.
                                if asked.mode == Mode::ExactOut {
                                    continue;
                                }
                                assert!(
                                    chains
                                        .iter()
                                        .any(|chain| paid(chain) == Some(step.amount_out)),
                                    "{step:?}"
                                );
                                steps += 1;
                            }
                        }
                        steps
                    })
                })
                .collect();
            let from = Instant::now();
            let (mut slot, mut turn, mut forgotten) = (100u64, 0usize, 0u64);
            while from.elapsed() < Duration::from_secs(6) {
                turn += 1;
                slot += 1;
                feed(&mut w, &mut f, &chains[turn % chains.len()], slot);
                if turn % 8 == 0 {
                    // The store forgets whole what nobody asked for lately,
                    // and the boundaries give the places again.
                    slot += 64;
                    let store = w.store();
                    w.sweep(4_096, &mut |victim| {
                        forgotten += u64::from(victim.class == Class::Own);
                        f.forget(store, victim)
                    });
                    f.boundary(&mut w);
                }
            }
            stop.store(true, Ordering::SeqCst);
            let steps: u64 = askers.into_iter().map(|a| a.join().unwrap()).sum();
            assert!(
                steps > 100 && forgotten > 10,
                "{steps} steps, {forgotten} forgotten"
            );
        });
        let counts = index.crew_counts();
        assert!(counts.ahead.taken > 100, "{counts:?}");
        assert_eq!(counts.panics, 0);
        index.crew_stop();
        assert!(until(|| run.load(Ordering::SeqCst) == 0));
    }
}
