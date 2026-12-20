//! A router's start, its readiness and its stop, on made-up venues and
//! made-up feeds.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dad_api::{Code, ReadyView};
use dad_budget::{PartReport, Tier};
use dad_metrics::Text;
use dad_router::settings::{Builds, OnUnverified};
use dad_router::{Module, Router, Settings, StartError, Tap, MOST_MODULES};
use dad_source::{
    Abilities, AccountWrite, Blockhash, Feed, Lane, PoolNote, Read, ReadError, Reader, Reading,
    ScanFilter, TxSeen,
};
use dad_testkit::accounts::{self, Chain};
use dad_testkit::deploy::{self, Deploy};
use dad_testkit::feed::Script;
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::{KIT_CURVE, KIT_VAULTS, KIT_WALK};
use dad_token::address::{CLOCK_SYSVAR, RENT_SYSVAR};
use dad_venue::{Address, Info, Venue, VenueId};

/// A node that holds the reference deploy of the `swap` program, the
/// kit's ([`dad_testkit::deploy`]), and nothing else: any other account
/// it is asked for is not on chain. The router reads the deploy, and
/// its venues' programs, at its start.
struct NoNode;

fn none<'a, T: Send + 'a>() -> Reading<'a, T> {
    Box::pin(async { Err(ReadError::Failed("no node in this test".to_string())) })
}

impl Reader for NoNode {
    fn abilities(&self) -> Abilities {
        Abilities::baseline()
    }
    fn accounts<'a>(&'a self, keys: &'a [Address], _lane: Lane) -> Reading<'a, Vec<Read>> {
        let deploy = Deploy::reference().reads(1);
        let held: Vec<Read> = keys
            .iter()
            .map(|key| match deploy.iter().find(|r| r.key == *key) {
                Some(read) => read.clone(),
                None => Read {
                    key: *key,
                    slot: 1,
                    account: None,
                },
            })
            .collect();
        Box::pin(async move { Ok(held) })
    }
    fn block_writes<'a>(&'a self, _slot: u64) -> Reading<'a, Option<Vec<Address>>> {
        none()
    }
    fn scan<'a>(&'a self, _f: &'a ScanFilter) -> Reading<'a, Vec<Address>> {
        none()
    }
    fn pools_of<'a>(&'a self, _mint: &'a Address) -> Reading<'a, Option<Vec<PoolNote>>> {
        none()
    }
    fn blockhash<'a>(&'a self) -> Reading<'a, Blockhash> {
        none()
    }
    fn priority_fees<'a>(&'a self, _accounts: &'a [Address]) -> Reading<'a, Vec<u64>> {
        none()
    }
}

fn kit() -> Vec<Module> {
    vec![
        Module::new(&KIT_CURVE),
        Module::new(&KIT_VAULTS),
        Module::new(&KIT_WALK),
    ]
}

/// The settings of a router ready once its deploy is read: the kit's
/// build of the `swap` program accepted.
fn settings() -> Settings {
    let mut settings = Settings::default();
    settings.swap.accept_builds = Builds::These(vec![deploy::build()]);
    // The kit's modules name no build of their programs: unverified
    // for good, they are quoted as an operator's `warn` has them.
    settings.verify.on_unverified = OnUnverified::Warn;
    settings
}

fn start(modules: Vec<Module>, feeds: Vec<Box<dyn Feed>>) -> Result<Router, StartError> {
    Router::start(
        modules,
        settings(),
        feeds,
        Arc::new(NoNode),
        None,
        Default::default(),
    )
}

/// The `Clock` sysvar's account, which every router subscribes to.
fn clock() -> dad_venue::Account {
    accounts::account(
        Address::from_str_const("Sysvar1111111111111111111111111111111111111"),
        vec![0; 40],
        1_169_280,
    )
}

/// The `Rent` sysvar's account, at mainnet's rate: without one, readiness
/// is red `rent_unreadable`.
fn rent() -> dad_venue::Account {
    let mut data = 3_480u64.to_le_bytes().to_vec();
    data.extend_from_slice(&2.0f64.to_le_bytes());
    data.push(50);
    accounts::account(
        Address::from_str_const("Sysvar1111111111111111111111111111111111111"),
        data,
        1_009_200,
    )
}

/// What the made-up feed can do: the baseline, and transactions, which
/// a full profile follows its vaults through.
fn streams() -> Abilities {
    Abilities {
        transactions: true,
        ..Abilities::baseline()
    }
}

/// A feed that opens its session, writes what `then` says, and stays open.
fn feed(then: impl FnOnce(Script) -> Script) -> Box<dyn Feed> {
    Box::new(then(Script::new(streams())))
}

/// The verdict once `until` holds of it, or the last one after 5 s.
fn verdict(router: &Router, until: impl Fn(&ReadyView) -> bool) -> Arc<ReadyView> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let view = router.ready();
        if until(&view) || Instant::now() >= deadline {
            return view;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn codes(view: &ReadyView) -> Vec<(Code, Option<String>)> {
    view.reds.iter().map(|r| (r.code, r.name.clone())).collect()
}

/// Readiness while nothing came is red `store_cold` (and, with no clock
/// and no rent held, `clock_missing` and `rent_unreadable`), and stays so
/// through several verdicts, a read from the node and a feed that says
/// nothing: 503. The feed's first accounts turn it green: 200. (Its
/// deploy and its venues' programs, read from the node at the start, are
/// red until they are read.)
#[test]
fn the_store_is_cold_until_the_feed_wrote_it_and_a_read_does_not_warm_it() {
    let router = start(kit(), vec![feed(|s| s)]).expect("the router starts");
    let cold = [
        (Code::StoreCold, None),
        (Code::ClockMissing, None),
        (Code::RentUnreadable, None),
    ];
    let first = verdict(&router, |v| codes(v) == cold);
    assert_eq!(codes(&first), cold);
    assert_eq!(first.status(), 503);
    router.post_reads(vec![
        Read {
            key: CLOCK_SYSVAR,
            slot: 10,
            account: Some(clock()),
        },
        Read {
            key: RENT_SYSVAR,
            slot: 10,
            account: Some(rent()),
        },
    ]);
    std::thread::sleep(dad_router::ready::EVERY * 4);
    // The watched inputs read from the node are held; the store is cold.
    let later = router.ready();
    assert_eq!(codes(&later), cold[..1]);
    assert_eq!(later.status(), 503);
    let stopped = router.stop();
    assert!(stopped.left.is_empty(), "{:?}", stopped.left);

    let router = start(
        kit(),
        vec![feed(|s| {
            s.write(CLOCK_SYSVAR, &clock(), 11)
                .write(RENT_SYSVAR, &rent(), 11)
        })],
    )
    .expect("the router starts");
    let warm = verdict(&router, ReadyView::ready);
    assert!(warm.reds.is_empty(), "{:?}", warm.reds);
    assert_eq!(warm.status(), 200);
    let store = router.store().clone();
    let stopped = router.stop();
    assert!(stopped.writer.is_some_and(|w| w.told && w.events >= 1));
    assert!(matches!(stopped.feeds[..], [Some(Ok(()))]));
    assert!(stopped.left.is_empty(), "{:?}", stopped.left);
    // A stopped router lets go of everything it held: its tasks, waiting,
    // held it through their wakers.
    assert_eq!(Arc::strong_count(&store), 1);
}

/// A router of no module starts, holds no pool, and is ready once the
/// feed wrote what it subscribes to.
#[test]
fn a_router_of_no_module_at_all_starts() {
    let router = start(
        Vec::new(),
        vec![feed(|s| {
            s.write(CLOCK_SYSVAR, &clock(), 7)
                .write(RENT_SYSVAR, &rent(), 7)
        })],
    )
    .expect("a router of no module starts");
    assert!(router.registry().is_empty());
    assert!(router.venues().is_empty());
    let view = verdict(&router, ReadyView::ready);
    assert_eq!(view.status(), 200, "{:?}", view.reds);
    router.stop();
}

/// A refusal of any part turns readiness red, naming the part; with none
/// it is green.
#[test]
fn a_part_that_could_not_admit_turns_readiness_red_and_names_it() {
    let router = start(
        kit(),
        vec![feed(|s| {
            s.write(CLOCK_SYSVAR, &clock(), 3)
                .write(RENT_SYSVAR, &rent(), 3)
        })],
    )
    .expect("the router starts");
    let green = verdict(&router, ReadyView::ready);
    assert_eq!(green.status(), 200, "{:?}", green.reds);
    let ledger = router.ledger();
    let rows = ledger
        .part("store.rows")
        .expect("the store's rows are declared");
    ledger.refused(rows);
    let red = verdict(&router, |v| !v.ready());
    assert_eq!(
        codes(&red),
        [(Code::CannotAdmit, Some("store.rows".to_string()))]
    );
    assert_eq!(red.status(), 503);
    // And so a scrape says, part by part.
    let mut text = Text::new("dad_router_");
    router.report(&mut text);
    let text = text
        .finish()
        .expect("the router's metrics are a scrape's text");
    assert!(
        text.contains("\ndad_router_part_refused_total{part=\"store.rows\"} 1\n"),
        "{text}"
    );
    assert!(text.contains("\ndad_router_part_refused_total{part=\"store.data\"} 0\n"));
    assert!(text.contains("\ndad_router_ready 0\n"), "{text}");
    router.stop();
}

/// A tap that counts what it is told, and what it reports.
struct Counting {
    accounts: AtomicU64,
    refused: AtomicU64,
}

impl Tap for Counting {
    fn transaction(&self, _tx: &TxSeen) {}

    fn account(&self, _w: &AccountWrite) {
        self.accounts.fetch_add(1, Ordering::Relaxed);
    }

    fn report(&self) -> PartReport {
        let n = self.accounts.load(Ordering::Relaxed);
        PartReport {
            name: "kit.tap",
            tier: Tier::Fixed,
            entries: n,
            bytes: 64 * n,
            bound: 1 << 20,
            evicted: 0,
            evicted_bytes: 0,
            refused: self.refused.load(Ordering::Relaxed),
            oldest_slots: None,
            reported: true,
        }
    }

    fn shrink(&self, _to_bytes: u64) {}
}

/// A module's tap is told of its venue's accounts on the writer's thread;
/// what it reports is a part of the ledger, and a refusal it counts turns
/// readiness red, naming its part.
#[test]
fn a_tap_is_told_of_its_venues_accounts_and_is_a_part_of_the_ledger() {
    let tap: &'static Counting = Box::leak(Box::new(Counting {
        accounts: AtomicU64::new(0),
        refused: AtomicU64::new(0),
    }));
    let mut chain = Chain::new();
    let coin = Address::new_from_array([7; 32]);
    let pool = VaultsSpec::canonical(coin, [1_000_000, 2_000_000]);
    let at = pool.put(&mut chain);
    let modules = vec![
        Module::new(&KIT_CURVE),
        Module::new(&KIT_VAULTS).tap(Arc::new(tap)),
        Module::new(&KIT_WALK),
    ];
    let router = start(
        modules,
        vec![feed(|s| {
            s.write(at, &pool.account(), 5)
                .write(CLOCK_SYSVAR, &clock(), 5)
                .write(RENT_SYSVAR, &rent(), 5)
        })],
    )
    .expect("the router starts");
    let green = verdict(&router, ReadyView::ready);
    assert_eq!(green.status(), 200, "{:?}", green.reds);
    let told = verdict(&router, |_| {
        router
            .ledger()
            .report()
            .part("kit.tap")
            .is_some_and(|p| p.entries == 1)
    });
    assert!(told.ready());
    let part = router.ledger().report().part("kit.tap").copied();
    assert_eq!(
        part.map(|p| (p.entries, p.bytes, p.bound)),
        Some((1, 64, 1 << 20))
    );
    assert!(router
        .venues()
        .iter()
        .any(|v| v.tapped && v.info.id == KIT_VAULTS.info().id));
    tap.refused.store(1, Ordering::Relaxed);
    let red = verdict(&router, |v| !v.ready());
    assert_eq!(
        codes(&red),
        [(Code::CannotAdmit, Some("kit.tap".to_string()))]
    );
    router.stop();
}

/// **Two routers in one process, each with a tap of its own**, both alive
/// at once: each tap is told of its own router's feed alone, and each
/// router's ledger reports its own tap, at what its own feed brought.
#[test]
fn two_routers_in_one_process_keep_their_own_taps_and_ledgers() {
    let coin = Address::new_from_array([7; 32]);
    let pool = VaultsSpec::canonical(coin, [1_000_000, 2_000_000]);
    let made = |writes: u64| {
        let tap = Arc::new(Counting {
            accounts: AtomicU64::new(0),
            refused: AtomicU64::new(0),
        });
        let modules = vec![
            Module::new(&KIT_CURVE),
            Module::new(&KIT_VAULTS).tap(tap.clone()),
            Module::new(&KIT_WALK),
        ];
        let script = feed(|mut s| {
            for slot in 0..writes {
                s = s.write(pool.key, &pool.account(), 5 + slot);
            }
            s.write(CLOCK_SYSVAR, &clock(), 5 + writes)
                .write(RENT_SYSVAR, &rent(), 5 + writes)
        });
        let router = start(modules, vec![script]).expect("the router starts");
        (router, tap)
    };
    let (one, one_tap) = made(1);
    let (two, two_tap) = made(3);
    for (router, tap, writes) in [(&one, &one_tap, 1), (&two, &two_tap, 3)] {
        // Green and told: the verdict in hand may be older than the
        // ledger's report, taken after it.
        let told = verdict(router, |v| {
            v.ready()
                && router
                    .ledger()
                    .report()
                    .part("kit.tap")
                    .is_some_and(|p| p.entries == writes)
        });
        assert!(told.ready(), "{:?}", told.reds);
        assert_eq!(tap.accounts.load(Ordering::Relaxed), writes);
    }
    let entries = |r: &Router| r.ledger().report().part("kit.tap").map(|p| p.entries);
    assert_eq!((entries(&one), entries(&two)), (Some(1), Some(3)));
    one.stop();
    two.stop();
}

/// A dialect that writes the label of each venue of `of` as `label`.
struct Relabel {
    of: &'static [VenueId],
    label: &'static str,
}

impl dad_api::Dialect for Relabel {
    fn venue_label(&self, info: &Info) -> &'static str {
        if self.of.contains(&info.id) {
            self.label
        } else {
            info.label
        }
    }
}

/// **A dialect's label names its venue alone**: a label that is another
/// venue's spelling (its identifier, its label, an alias, compared as a
/// request's names are) or another venue's label stops the start, the
/// venue, the label and the other named; a label of its own starts.
#[test]
fn a_dialect_label_that_names_another_venue_stops_the_start() {
    let with = |of: &'static [VenueId], label: &'static str| {
        let mut extras = dad_router::Extras::default();
        extras.dialect = Some(Box::new(Relabel { of, label }));
        Router::start(
            kit(),
            settings(),
            Vec::new(),
            Arc::new(NoNode),
            None,
            extras,
        )
    };
    const VAULTS: &[VenueId] = &[dad_testkit::VAULTS_ID];
    const BOTH: &[VenueId] = &[dad_testkit::VAULTS_ID, dad_testkit::WALK_ID];
    for label in ["Kit Walk", "kit-walk", "KITWALK"] {
        match with(VAULTS, label) {
            Err(StartError::Label {
                venue,
                label: said,
                other,
            }) => assert_eq!((venue, said, other), ("KitVaults", label, "KitWalk")),
            other => panic!("{label}: {:?}", other.map(|_| "started")),
        }
    }
    // The curve's own label, written for the vaults: two venues, one label.
    match with(VAULTS, "Kit Curve") {
        Err(StartError::Label { venue, other, .. }) => {
            assert_eq!((venue, other), ("KitVaults", "KitCurve"))
        }
        other => panic!("{:?}", other.map(|_| "started")),
    }
    // Two venues written with one label of their own.
    match with(BOTH, "Twin") {
        Err(StartError::Label { venue, other, .. }) => {
            assert_eq!((venue, other), ("KitWalk", "KitVaults"))
        }
        other => panic!("{:?}", other.map(|_| "started")),
    }
    let router = with(VAULTS, "Kit Vaults Renamed").expect("a label of its own starts");
    router.stop();
}

/// A made-up venue of its own number, identifier and program, priced as
/// the kit's pool of two vaults.
struct Made(&'static Info);

impl Venue for Made {
    fn info(&self) -> &'static Info {
        self.0
    }

    fn open(
        &self,
        at: &dad_venue::Candidate,
        accounts: &dyn dad_venue::Accounts,
    ) -> Result<Arc<dyn dad_venue::Pool>, dad_venue::Refusal> {
        KIT_VAULTS.open(at, accounts)
    }

    fn row(&self) -> dad_venue::Row {
        KIT_VAULTS.row()
    }
}

/// `n` modules of made-up venues, each its own number, name and program.
fn made(n: usize) -> Vec<Module> {
    (0..n)
        .map(|i| {
            let name: &'static str = Box::leak(format!("Made{i}").into_boxed_str());
            let mut program = [9u8; 32];
            program[..2].copy_from_slice(&(i as u16).to_le_bytes());
            let info: &'static Info = Box::leak(Box::new(Info {
                id: VenueId(i as u16),
                name,
                label: name,
                aliases: &[],
                program: Address::new_from_array(program),
                watch: &[],
                ..*KIT_VAULTS.info()
            }));
            let venue: &'static Made = Box::leak(Box::new(Made(info)));
            Module::new(venue)
        })
        .collect()
}

/// A router registers as many modules as a search's set of venues has
/// places, and refuses one more, by its count.
#[test]
fn two_hundred_fifty_six_modules_start_and_two_hundred_fifty_seven_are_refused() {
    assert_eq!(MOST_MODULES, 256);
    let router = start(made(MOST_MODULES), Vec::new()).expect("256 modules start");
    assert_eq!(router.registry().len(), MOST_MODULES);
    router.stop();
    match start(made(MOST_MODULES + 1), Vec::new()) {
        Err(StartError::Modules(n)) => assert_eq!(n, MOST_MODULES + 1),
        Err(e) => panic!("257 modules refused for another reason: {e}"),
        Ok(_) => panic!("257 modules started"),
    }
}

/// **A module merged is experimental, off by default**: a router started
/// with one does not register it unless `profile.experimental` names it,
/// by any spelling; the stable ones it registers either way; a name of no
/// venue there, or an experimental venue `profile.venues` names that is
/// not turned on, stops the start, named (red: the state not read, every
/// module registered; a name not checked).
#[test]
fn an_experimental_module_is_registered_only_where_it_is_turned_on() {
    let with = |text: &str| {
        let mut s = settings();
        s.profile = Settings::read(text, Vec::<(String, String)>::new())
            .expect("settings")
            .profile;
        let modules = vec![
            Module::new(&KIT_CURVE),
            Module::new(&KIT_VAULTS).experimental(),
            Module::new(&KIT_WALK),
        ];
        Router::start(
            modules,
            s,
            Vec::new(),
            Arc::new(NoNode),
            None,
            Default::default(),
        )
    };
    let registered = |text: &str| {
        let router = with(text).expect("started");
        let names: Vec<&str> = router
            .registry()
            .venues()
            .iter()
            .map(|v| v.info().name)
            .collect();
        router.stop();
        let mut names = names;
        names.sort_unstable();
        names
    };
    let mut stable = vec![KIT_CURVE.info().name, KIT_WALK.info().name];
    stable.sort_unstable();
    assert_eq!(
        registered(""),
        stable,
        "an experimental module on by default"
    );
    assert_eq!(registered("[profile]\nexperimental = none"), stable);
    let mut all = vec![
        KIT_CURVE.info().name,
        KIT_VAULTS.info().name,
        KIT_WALK.info().name,
    ];
    all.sort_unstable();
    assert_eq!(
        registered("[profile]\nexperimental = kit vaults"),
        all,
        "the experimental module turned on"
    );
    let refused = |text: &str| match with(text) {
        Err(e) => e.to_string(),
        Ok(r) => {
            r.stop();
            panic!("{text} started")
        }
    };
    let unknown = refused("[profile]\nexperimental = Nowhere");
    assert!(unknown.starts_with("profile.experimental"), "{unknown}");
    assert!(unknown.contains("Nowhere"), "{unknown}");
    let off = refused("[profile]\nvenues = KitVaults");
    assert!(off.starts_with("profile.venues"), "{off}");
    assert!(off.contains("experimental"), "{off}");
}

/// Settings a router cannot run with stop its start, named.
#[test]
fn the_settings_of_a_profile_this_router_does_not_have_stop_the_start() {
    let refused = |text: &str| {
        let settings = Settings::read(text, Vec::<(String, String)>::new()).expect("settings");
        match Router::start(
            kit(),
            settings,
            Vec::new(),
            Arc::new(NoNode),
            None,
            Default::default(),
        ) {
            Err(e) => e.to_string(),
            Ok(_) => panic!("{text} started"),
        }
    };
    assert!(refused("[profile]\nkind = light").contains("profile.kind = light"));
    assert!(refused("[profile]\nvenues = Nowhere").starts_with("profile.venues"));
    assert!(refused("[profile]\nexclude_venues = Nowhere").starts_with("profile.exclude_venues"));
    assert!(refused(&format!(
        "[profile]\nkind = light\nmints = {}\npools = {}",
        Address::new_from_array([3; 32]),
        Address::new_from_array([4; 32])
    ))
    .starts_with("profile.pools"));
}

/// A service shares one router between its threads, and awaits its calls
/// on any of them.
#[test]
fn a_router_and_its_calls_go_between_threads() {
    fn shared<T: Send + Sync>(_: &T) {}
    fn sent<F: Send>(_: F) {}
    let router = start(kit(), Vec::new()).expect("the router starts");
    shared(&router);
    let ask = dad_search::route::Ask {
        input: Address::new_from_array([1; 32]),
        output: Address::new_from_array([2; 32]),
        amount: 1,
        mode: dad_venue::Mode::ExactIn,
        slippage_bps: 50,
        max_steps: 4,
        venues: dad_search::route::VenueSet::ALL,
        split: false,
        deposit: None,
        reserve_keys: 0,
        limits: dad_search::guard::Limits::DEFAULT,
        work: 1_024,
        until: None,
        sample_deep: false,
    };
    sent(router.quote_cold(&ask));
    sent(router.quote_request(&dad_api::quote::QuoteAsk {
        ask,
        fee: None,
        requested: 1,
        min_profit: None,
        most: None,
        tip: false,
    }));
    sent(router.reprice(&dad_api::quote::QuoteAsk {
        ask,
        fee: None,
        requested: 1,
        min_profit: None,
        most: None,
        tip: false,
    }));
    let wallet = Address::new_from_array([3; 32]);
    sent(router.build(&dad_router::build::BuildAsk {
        plan: dad_api::Plan::Pair(ask),
        trader: wallet,
        recipient: wallet,
        fee_wallet: None,
        fee_bps: None,
        quoted_fee_bps: None,
        fee_on_input: None,
        pair_fee: None,
        requested: None,
        tip: None,
        priority: Default::default(),
        wrap_sol: true,
        serialize: false,
        slippage_bps: None,
        min_profit: None,
        most: None,
        acknowledged: dad_search::route::Flags::NONE,
        user_accounts: Vec::new(),
        limits: dad_search::guard::Limits::DEFAULT,
        jit_routing: None,
    }));
    router.stop();
}

/// A balance a transaction left for an account the store does not hold
/// waits in the store's ring, a part of the router's ledger: the ring is
/// counted.
#[test]
fn the_balances_that_wait_for_their_account_are_counted_in_the_ledger() {
    let program = KIT_VAULTS.info().program;
    let balance = dad_source::BalanceWrite {
        account: Address::new_from_array([4; 32]),
        mint: Address::new_from_array([5; 32]),
        wallet: Address::new_from_array([6; 32]),
        token_program: dad_token::address::TOKEN_PROGRAM,
        amount: 900,
        before: Some(1_000),
        slot: 9,
        tx_index: 0,
    };
    let tx = TxSeen {
        signature: [8; 64],
        slot: 9,
        index: 0,
        ok: true,
        keys: vec![Address::new_from_array([6; 32]), program],
        writable: vec![true, false],
        signers: None,
        instructions: Vec::new(),
        balances: vec![balance],
    };
    let abilities = Abilities {
        transactions: true,
        ..Abilities::baseline()
    };
    let script = Script::new(abilities)
        .write(CLOCK_SYSVAR, &clock(), 9)
        .write(RENT_SYSVAR, &rent(), 9)
        .transaction(tx);
    let router = start(kit(), vec![Box::new(script)]).expect("the router starts");
    let waiting = |r: &Router| {
        r.ledger()
            .report()
            .part("store.balances")
            .map(|p| p.entries)
    };
    verdict(&router, |_| waiting(&router) == Some(1));
    assert_eq!(waiting(&router), Some(1));
    router.stop();
}

/// A tap that counts the transactions it is told of, its report over its
/// bound once armed, and what it is told to shrink to.
struct Watching {
    transactions: AtomicU64,
    over: std::sync::atomic::AtomicBool,
    shrunk: AtomicU64,
    /// Once armed, its report takes this long.
    slow: std::sync::atomic::AtomicBool,
    block: Duration,
    calls: AtomicU64,
}

impl Watching {
    fn leaked(block: Duration) -> &'static Watching {
        Box::leak(Box::new(Watching {
            transactions: AtomicU64::new(0),
            over: Default::default(),
            shrunk: AtomicU64::new(0),
            slow: Default::default(),
            block,
            calls: AtomicU64::new(0),
        }))
    }
}

impl Tap for Watching {
    fn transaction(&self, _tx: &TxSeen) {
        self.transactions.fetch_add(1, Ordering::Relaxed);
    }

    fn account(&self, _w: &AccountWrite) {}

    fn report(&self) -> PartReport {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if self.slow.load(Ordering::Relaxed) {
            std::thread::sleep(self.block);
        }
        let bytes = if self.over.load(Ordering::Relaxed) {
            300
        } else {
            0
        };
        PartReport {
            name: "kit.watching",
            tier: Tier::Fixed,
            entries: u64::from(bytes > 0),
            bytes,
            bound: 200,
            evicted: 0,
            evicted_bytes: 0,
            refused: 0,
            oldest_slots: None,
            reported: true,
        }
    }

    fn shrink(&self, to_bytes: u64) {
        self.shrunk.store(to_bytes, Ordering::Relaxed);
    }
}

fn watched(tap: &'static Watching) -> Vec<Module> {
    vec![
        Module::new(&KIT_CURVE),
        Module::new(&KIT_VAULTS).tap(Arc::new(tap)),
        Module::new(&KIT_WALK),
    ]
}

/// A transaction naming the program `program`, at `slot`.
fn naming(program: Address, slot: u64, n: u8) -> TxSeen {
    TxSeen {
        signature: [n; 64],
        slot,
        index: 0,
        ok: true,
        keys: vec![Address::new_from_array([n; 32]), program],
        writable: vec![true, false],
        signers: None,
        instructions: Vec::new(),
        balances: Vec::new(),
    }
}

/// A tap is told of the transactions that name its venue's program, and
/// of no other: here one of two.
#[test]
fn a_tap_is_told_only_of_the_transactions_of_its_venue() {
    let tap = Watching::leaked(Duration::ZERO);
    let abilities = Abilities {
        transactions: true,
        ..Abilities::baseline()
    };
    let script = Script::new(abilities)
        .transaction(naming(KIT_WALK.info().program, 6, 1))
        .transaction(naming(KIT_VAULTS.info().program, 6, 2))
        .write(CLOCK_SYSVAR, &clock(), 7)
        .write(RENT_SYSVAR, &rent(), 7);
    let router = start(watched(tap), vec![Box::new(script)]).expect("the router starts");
    let warm = verdict(&router, ReadyView::ready);
    assert!(warm.ready(), "{:?}", warm.reds);
    assert_eq!(tap.transactions.load(Ordering::Relaxed), 1);
    router.stop();
}

/// A tap that holds more than its bound is told to shrink to it.
#[test]
fn a_tap_over_its_bound_is_told_to_shrink_to_it() {
    let tap = Watching::leaked(Duration::ZERO);
    let router = start(watched(tap), Vec::new()).expect("the router starts");
    assert_eq!(tap.shrunk.load(Ordering::Relaxed), 0);
    tap.over.store(true, Ordering::Relaxed);
    verdict(&router, |_| tap.shrunk.load(Ordering::Relaxed) > 0);
    assert_eq!(tap.shrunk.load(Ordering::Relaxed), 200);
    router.stop();
}

/// The verdict is kept every 250 ms when nothing wakes it: a refusal,
/// which wakes nothing, is red within a second.
#[test]
fn the_verdict_is_kept_every_quarter_second() {
    assert_eq!(dad_router::ready::EVERY, Duration::from_millis(250));
    let router = start(
        kit(),
        vec![feed(|s| {
            s.write(CLOCK_SYSVAR, &clock(), 3)
                .write(RENT_SYSVAR, &rent(), 3)
        })],
    )
    .expect("the router starts");
    assert!(verdict(&router, ReadyView::ready).ready());
    let rows = router.ledger().part("store.rows").expect("declared");
    let refused = Instant::now();
    router.ledger().refused(rows);
    verdict(&router, |v| !v.ready());
    assert!(!router.ready().ready());
    assert!(
        refused.elapsed() < Duration::from_secs(1),
        "{:?}",
        refused.elapsed()
    );
    router.stop();
}

/// Arms `tap`'s slow report and waits until the readiness task is inside
/// it.
fn inside_a_slow_report(tap: &Watching) {
    let calls = tap.calls.load(Ordering::Relaxed);
    tap.slow.store(true, Ordering::Relaxed);
    let deadline = Instant::now() + Duration::from_secs(5);
    while tap.calls.load(Ordering::Relaxed) == calls && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
    std::thread::sleep(Duration::from_millis(20));
}

/// A stop waits five seconds at most, whatever a worker is doing: one
/// inside a nine-second poll is left, and named.
#[test]
fn a_stop_waits_five_seconds_at_most_while_a_worker_is_in_a_poll() {
    let tap = Watching::leaked(Duration::from_secs(9));
    let router = start(watched(tap), Vec::new()).expect("the router starts");
    inside_a_slow_report(tap);
    let t = Instant::now();
    let stopped = router.stop();
    let took = t.elapsed();
    tap.slow.store(false, Ordering::Relaxed);
    assert!(
        took < dad_router::threads::STOP_WAIT + Duration::from_secs(1),
        "{took:?}"
    );
    assert!(
        stopped
            .left
            .iter()
            .any(|n| n.starts_with("dad-background-")),
        "{:?}",
        stopped.left
    );
    assert!(
        !stopped.left.iter().any(|n| n == "dad-timer"),
        "{:?}",
        stopped.left
    );
}

/// A router dropped while a worker is in a poll waits for nothing.
#[test]
fn a_router_dropped_while_a_worker_is_in_a_poll_waits_for_nothing() {
    let tap = Watching::leaked(Duration::from_secs(4));
    let router = start(watched(tap), Vec::new()).expect("the router starts");
    inside_a_slow_report(tap);
    let t = Instant::now();
    drop(router);
    let took = t.elapsed();
    tap.slow.store(false, Ordering::Relaxed);
    assert!(took < Duration::from_millis(500), "{took:?}");
}

/// A router dropped without its stop tells its threads to stop: they end,
/// and let go of what they held.
#[test]
fn a_dropped_router_stops_its_threads() {
    let router = start(
        kit(),
        vec![feed(|s| {
            s.write(CLOCK_SYSVAR, &clock(), 3)
                .write(RENT_SYSVAR, &rent(), 3)
        })],
    )
    .expect("the router starts");
    let store = router.store().clone();
    drop(router);
    let deadline = Instant::now() + Duration::from_secs(5);
    while Arc::strong_count(&store) > 1 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(Arc::strong_count(&store), 1);
}

/// A feed that says when it was told to stop.
struct Stopping(Arc<std::sync::atomic::AtomicBool>);

impl Feed for Stopping {
    fn abilities(&self) -> Abilities {
        streams()
    }

    fn run(
        self: Box<Self>,
        _want: Arc<dad_source::WantCell>,
        _sink: Box<dyn dad_source::Sink>,
        stop: dad_source::Stop,
    ) -> Result<(), dad_source::FeedError> {
        stop.sleep(Duration::MAX);
        self.0.store(true, Ordering::Release);
        Ok(())
    }
}

/// A tap whose first report as the router starts its readiness panics.
struct Panicking(AtomicU64);

impl Tap for Panicking {
    fn transaction(&self, _tx: &TxSeen) {}
    fn account(&self, _w: &AccountWrite) {}
    fn report(&self) -> PartReport {
        // The first report declares the part; the second is the first
        // verdict's, after the threads started.
        if self.0.fetch_add(1, Ordering::Relaxed) == 1 {
            panic!("a tap's report panics as the router starts");
        }
        PartReport {
            name: "kit.panicking",
            tier: Tier::Fixed,
            entries: 0,
            bytes: 0,
            bound: 1 << 10,
            evicted: 0,
            evicted_bytes: 0,
            refused: 0,
            oldest_slots: None,
            reported: true,
        }
    }
    fn shrink(&self, _to_bytes: u64) {}
}

/// A start that unwinds once its threads run stops them.
#[test]
fn a_start_that_unwinds_stops_the_threads_it_started() {
    let tap: &'static Panicking = Box::leak(Box::new(Panicking(AtomicU64::new(0))));
    let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let feed: Box<dyn Feed> = Box::new(Stopping(stopped.clone()));
    let modules = vec![Module::new(&KIT_VAULTS).tap(Arc::new(tap))];
    let unwound =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| start(modules, vec![feed])));
    assert!(unwound.is_err(), "the start unwound");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !stopped.load(Ordering::Acquire) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(stopped.load(Ordering::Acquire), "the feed was told to stop");
}

/// The warnings of `view`, by code.
fn warnings(view: &ReadyView) -> Vec<dad_api::Warning> {
    view.warnings.iter().map(|w| w.code).collect()
}

/// **An unset limit warns, a set one does not; the kernel's figure is
/// read**: with no `memory.max_gb` readiness warns `memory_unlimited`, and
/// within a second or two of the start the kernel's figure of what the
/// process holds is in the ledger, so that `memory_accounted_only` is not
/// said; with a limit of 4 GiB, neither is, and the ledger has the limit.
#[test]
fn an_unset_limit_warns_a_set_one_does_not_and_the_kernels_figure_is_read() {
    use dad_api::Warning::{MemoryAccountedOnly, MemoryUnlimited};
    let feeds = || {
        vec![feed(|s| {
            s.write(CLOCK_SYSVAR, &clock(), 3)
                .write(RENT_SYSVAR, &rent(), 3)
        })]
    };
    let router = start(kit(), feeds()).expect("the router starts");
    let view = verdict(&router, |v| !warnings(v).contains(&MemoryAccountedOnly));
    assert!(
        warnings(&view).contains(&MemoryUnlimited),
        "{:?}",
        view.warnings
    );
    assert!(!warnings(&view).contains(&MemoryAccountedOnly));
    let memory = router.ledger().report().memory;
    assert_eq!(memory.limit, None);
    assert!(memory.resident.is_some_and(|bytes| bytes > 1 << 20));
    router.stop();

    let mut settings = settings();
    settings.memory.max_gb = dad_budget::Limit::from_bytes(4 << 30);
    let router = Router::start(
        kit(),
        settings,
        feeds(),
        Arc::new(NoNode),
        None,
        Default::default(),
    )
    .expect("the router starts under a limit");
    let view = verdict(&router, |v| !warnings(v).contains(&MemoryAccountedOnly));
    let said = warnings(&view);
    assert!(
        !said.contains(&MemoryUnlimited) && !said.contains(&MemoryAccountedOnly),
        "{said:?}"
    );
    assert_eq!(router.ledger().report().memory.limit, Some(4 << 30));
    router.stop();
}
