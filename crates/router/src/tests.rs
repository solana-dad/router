//! The faces the router's later tasks fill, each held with a stub task;
//! readiness's interval, its signal and what a panic does to it; the
//! blocking threads' cap.

use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use dad_api::{Code, ReadyView, Warning};
use dad_budget::{Bound, PartSpec, Tier};
use dad_ingest::{AccountWrite, TxSeen, Writer};
use dad_metrics::Text;
use dad_source::{
    Abilities, Blockhash, Event, Feed, FeedError, Lane, PoolNote, Pushed, Read, ReadError, Reader,
    Reading, ScanFilter, Sink, SlotStatus, Why, WriteOrder,
};
use dad_store::{Got, Put};
use dad_testkit::accounts;
use dad_testkit::deploy::{self, Deploy};
use dad_testkit::feed::Script;
use dad_testkit::{KIT_CURVE, KIT_VAULTS, KIT_WALK};
use dad_token::address::{CLOCK_SYSVAR, RENT_SYSVAR};
use dad_venue::{Address, Venue};

use crate::ctx::{Ctx, Task};
use crate::settings::{Builds, OnUnverified, ProfileKind};
use crate::start::{begin, Inside};
use crate::threads::{Signal, Threads, BLOCKING};
use crate::{Extras, Module, Router, Settings, StartError};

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

/// What a stub task was told, and what it does.
#[derive(Default)]
struct Told {
    feeds: Mutex<Vec<Vec<Abilities>>>,
    written: AtomicU64,
    transactions: AtomicU64,
    boundaries: AtomicU64,
    /// Refuse every feed that streams no transaction.
    refuse_without_transactions: bool,
    /// Push this write into the writer's queue from a thread of its own.
    push: Option<AccountWrite>,
    /// Panic when asked for readiness.
    panic: AtomicBool,
    keep_threads: Option<KeptThreads>,
    /// The load: on which thread, with how many accounts put and events
    /// pushed before it.
    loaded: Mutex<Option<(String, u64, u64)>>,
    /// The events the feed pushed, and how it ended.
    pushed: AtomicU64,
    ended: Mutex<Option<Result<(), FeedError>>>,
}

const THREAD_TEST_SLOT: u64 = 4;

/// Release the task's future after the start and hear where each job ran.
struct KeptThreads {
    started: Arc<Signal>,
    kept: Mutex<Option<Threads>>,
    from_future: Mutex<Option<mpsc::Sender<Option<String>>>>,
    from_writer: mpsc::Sender<String>,
}

/// The name of the thread it runs on.
fn here() -> String {
    std::thread::current().name().unwrap_or("").to_string()
}

/// A stub task, as a later part of the router writes one.
struct Stub(Arc<Told>);

const STUB_PART: PartSpec = PartSpec {
    name: "stub.part",
    tier: Tier::Fixed,
    bound: Bound::Bytes(1 << 20),
};

impl Task for Stub {
    fn parts(&self) -> Vec<PartSpec> {
        vec![STUB_PART]
    }

    fn feeds(&self, abilities: &[Abilities]) -> Result<(), StartError> {
        self.0.feeds.lock().unwrap().push(abilities.to_vec());
        if self.0.refuse_without_transactions && abilities.iter().any(|a| !a.transactions) {
            return Err(StartError::Unsupported(
                "a feed that streams no transaction",
            ));
        }
        Ok(())
    }

    fn spawn(&self, ctx: &Arc<Ctx>, threads: &Threads) -> Result<(), StartError> {
        if let Some(probe) = &self.0.keep_threads {
            let kept = ctx.threads.clone();
            let started = probe.started.clone();
            let report = probe.from_future.lock().unwrap().take().unwrap();
            ctx.threads.task(async move {
                started.after(0).await;
                let _ = report.send(kept.blocking(here).await);
            });
        }
        if let Some(write) = self.0.push.clone() {
            let queue = ctx.queue.clone();
            threads
                .spawn("stub-feed", move || {
                    let _ = queue.lock().unwrap().push(Event::Account(write));
                })
                .map_err(|e| StartError::Thread(e.to_string()))?;
        }
        Ok(())
    }

    /// Keeps the router's threads here, before the feed starts: the
    /// feed's first write is then given work whenever it comes.
    fn load(&self, ctx: &Ctx, _w: &mut Writer<'_>) {
        *self.0.loaded.lock().unwrap() = Some((
            here(),
            self.0.written.load(Ordering::Relaxed),
            self.0.pushed.load(Ordering::Relaxed),
        ));
        if let Some(probe) = &self.0.keep_threads {
            *probe.kept.lock().unwrap() = Some(ctx.threads.clone());
        }
    }

    fn pushed(&self, _e: &Event) {
        self.0.pushed.fetch_add(1, Ordering::Relaxed);
    }

    fn feed_ended(&self, ended: &Result<(), FeedError>) {
        *self.0.ended.lock().unwrap() = Some(ended.clone());
    }

    fn written(&self, _w: &mut Writer<'_>, _put: &Put, write: &AccountWrite) {
        self.0.written.fetch_add(1, Ordering::Relaxed);
        if let Some(probe) = self.0.keep_threads.as_ref().filter(|_| {
            write.slot == THREAD_TEST_SLOT
                && (write.key == CLOCK_SYSVAR || write.key == RENT_SYSVAR)
        }) {
            let report = probe.from_writer.clone();
            let kept = probe.kept.lock().unwrap();
            // Its future is let go: the work runs all the same.
            drop(kept.as_ref().expect("kept").blocking(move || {
                let _ = report.send(here());
            }));
        }
    }

    fn transaction(&self, _w: &mut Writer<'_>, _tx: &TxSeen) {
        self.0.transactions.fetch_add(1, Ordering::Relaxed);
    }

    fn boundary(&self, _w: &mut Writer<'_>) {
        self.0.boundaries.fetch_add(1, Ordering::Relaxed);
    }

    fn said(&self, _ctx: &Ctx, _view: &mut ReadyView) {
        if self.0.panic.load(Ordering::Relaxed) {
            panic!("a stub task panics when asked for readiness");
        }
    }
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

fn kit() -> Vec<Module> {
    vec![
        Module::new(&KIT_CURVE),
        Module::new(&KIT_VAULTS),
        Module::new(&KIT_WALK),
    ]
}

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

fn with(
    told: &Arc<Told>,
    feeds: Vec<Box<dyn Feed>>,
    extras: Extras,
    every: Duration,
) -> Result<Router, StartError> {
    with_settings(settings(), told, feeds, extras, every)
}

/// [`with`], under `settings`.
fn with_settings(
    settings: Settings,
    told: &Arc<Told>,
    feeds: Vec<Box<dyn Feed>>,
    extras: Extras,
    every: Duration,
) -> Result<Router, StartError> {
    begin(
        kit(),
        settings,
        feeds,
        Arc::new(NoNode),
        None,
        extras,
        Inside {
            every,
            tasks: vec![Box::new(Stub(told.clone()))],
            ..Inside::default()
        },
    )
}

/// `until` of the router, waited for 5 s at most.
fn wait(router: &Router, until: impl Fn(&Router) -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !until(router) {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    true
}

fn transactions() -> Abilities {
    Abilities {
        transactions: true,
        ..Abilities::baseline()
    }
}

/// A task's parts and a build's own are in the router's ledger from the
/// start, found by name.
#[test]
fn a_task_declares_its_parts_and_a_build_its_own() {
    let told = Arc::new(Told::default());
    let mut extras = Extras::default();
    extras.parts.push(PartSpec {
        name: "build.part",
        tier: Tier::Memo,
        bound: Bound::Share { bps: 10, max: None },
    });
    let router = with(&told, Vec::new(), extras, crate::ready::EVERY).expect("starts");
    let report = router.ledger().report();
    assert_eq!(report.part("stub.part").map(|p| p.bound), Some(1 << 20));
    assert!(report.part("build.part").is_some());
    router.stop();
}

/// **The wallets' addresses the threads that answer keep are a fixed
/// part of the ledger, charged whole from the start**: bounded and
/// charged at a memory (`dad_token::pda::Atas::BYTES`) for each worker
/// the service answers on (the cores less two, one at least) and each
/// background worker, and one for the writer, an entry each; on 16 cores
/// 17, the 36,208,640 bytes the metrics' and the settings' pages give.
#[test]
fn the_addresses_the_threads_keep_are_a_fixed_part_charged_from_the_start() {
    use crate::addresses::{threads, PART};
    use dad_token::pda::Atas;
    for (cores, want) in [(1, 4), (2, 4), (3, 4), (4, 5), (8, 9), (16, 17)] {
        assert_eq!(threads(cores), want, "{cores} cores");
    }
    assert_eq!(threads(16) * Atas::BYTES, 36_208_640);
    let docs = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs");
    for page in ["metrics.md", "settings.md"] {
        let text = std::fs::read_to_string(docs.join(page)).expect("the page");
        assert!(text.contains("36,208,640"), "docs/{page}");
    }
    let told = Arc::new(Told::default());
    let router = with(&told, Vec::new(), Extras::default(), crate::ready::EVERY).expect("starts");
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let part = router.ledger().report().part(PART).copied();
    let bytes = (threads(cores) * Atas::BYTES) as u64;
    let held = part.map(|p| (p.tier, p.bound, p.bytes, p.entries));
    assert_eq!(
        held,
        Some((Tier::Fixed, bytes, bytes, threads(cores) as u64)),
        "{cores} cores"
    );
    router.stop();
}

/// A task is told the feeds' abilities, the feed of record first, before
/// any thread runs, and may refuse one, saying why. The feed refused
/// streams no transaction, which a light profile runs on: the refusal is
/// the task's.
#[test]
fn a_task_is_told_the_feeds_abilities_and_may_refuse_a_feed() {
    let told = Arc::new(Told {
        refuse_without_transactions: true,
        ..Told::default()
    });
    let baseline: Box<dyn Feed> = Box::new(Script::new(Abilities::baseline()));
    let mut light = settings();
    light.profile.kind = ProfileKind::Light;
    light.profile.mints = vec![Address::new_from_array([7; 32])];
    match with_settings(
        light,
        &told,
        vec![baseline],
        Extras::default(),
        crate::ready::EVERY,
    ) {
        Err(StartError::Unsupported(why)) => assert!(why.contains("no transaction")),
        Err(e) => panic!("refused for another reason: {e}"),
        Ok(_) => panic!("a feed with no transactions started"),
    }
    let record: Box<dyn Feed> = Box::new(Script::new(transactions()));
    let standby: Box<dyn Feed> = Box::new(Script::new(Abilities::baseline()));
    let told = Arc::new(Told::default());
    // The standby is refused by this router, after the tasks saw both.
    assert!(with(
        &told,
        vec![record, standby],
        Extras::default(),
        crate::ready::EVERY
    )
    .is_err());
    let seen = told.feeds.lock().unwrap().clone();
    assert_eq!(seen, [vec![transactions(), Abilities::baseline()]]);
}

/// **A task is told what the start gives it beside the writer**: the
/// load, on the writer's thread before its loop, nothing put and nothing
/// pushed before it, and before the start returns; each event the feed
/// pushes; how the feed ended.
#[test]
fn a_task_is_told_its_load_each_event_pushed_and_the_feeds_end() {
    let told = Arc::new(Told::default());
    let script = Script::new(transactions())
        .write(CLOCK_SYSVAR, &clock(), 4)
        .slot(4, None, SlotStatus::Processed)
        .close(Why::Ended);
    let router = with(
        &told,
        vec![Box::new(script)],
        Extras::default(),
        crate::ready::EVERY,
    )
    .expect("starts");
    assert_eq!(
        *told.loaded.lock().unwrap(),
        Some(("dad-writer".to_string(), 0, 0)),
        "loaded on the writer's thread before anything was pushed or put"
    );
    assert!(wait(&router, |_| told.ended.lock().unwrap().is_some()));
    // The session's opening, the account, the slot, the session's end.
    assert_eq!(told.pushed.load(Ordering::Relaxed), 4);
    assert_eq!(*told.ended.lock().unwrap(), Some(Ok(())));
    router.stop();
}

/// A task is told, on the writer's thread, of each account put, each
/// transaction and each boundary.
#[test]
fn a_task_follows_the_writer() {
    let told = Arc::new(Told::default());
    let tx = TxSeen {
        signature: [8; 64],
        slot: 9,
        index: 0,
        ok: true,
        keys: vec![KIT_VAULTS.info().program],
        writable: vec![false],
        signers: None,
        instructions: Vec::new(),
        balances: Vec::new(),
    };
    let script = Script::new(transactions())
        .write(CLOCK_SYSVAR, &clock(), 9)
        .write(RENT_SYSVAR, &rent(), 9)
        .transaction(tx);
    let router = with(
        &told,
        vec![Box::new(script)],
        Extras::default(),
        crate::ready::EVERY,
    )
    .expect("starts");
    let all = |_: &Router| {
        told.written.load(Ordering::Relaxed) >= 1
            && told.transactions.load(Ordering::Relaxed) >= 1
            && told.boundaries.load(Ordering::Relaxed) >= 1
    };
    assert!(wait(&router, all), "written, transactions, boundaries");
    router.stop();
}

/// A task reaches the writer's queue, as a feed it follows itself would
/// (the standby): what it pushes is put into the store.
#[test]
fn a_task_reaches_the_writers_queue() {
    let told = Arc::new(Told {
        push: Some(AccountWrite {
            key: CLOCK_SYSVAR,
            owner: clock().owner,
            lamports: clock().lamports,
            data: clock().data,
            slot: 77,
            order: WriteOrder::UNKNOWN,
            cause: None,
        }),
        ..Told::default()
    });
    let router = with(&told, Vec::new(), Extras::default(), crate::ready::EVERY).expect("starts");
    let held = |r: &Router| matches!(r.store().get(&CLOCK_SYSVAR), Got::Present(_, 77, _));
    assert!(wait(&router, held), "the task's write reached the store");
    router.stop();
}

/// The feed's first write turns readiness green at once, not at the
/// next turn of its interval: here an hour.
#[test]
fn the_feeds_first_write_turns_readiness_green_at_once() {
    let told = Arc::new(Told::default());
    // Written after the first verdict, which is red.
    let script = Script::new(transactions())
        .silent(Duration::from_millis(200))
        .write(CLOCK_SYSVAR, &clock(), 4)
        .write(RENT_SYSVAR, &rent(), 4);
    let hour = Duration::from_secs(3_600);
    let router = with(&told, vec![Box::new(script)], Extras::default(), hour).expect("starts");
    assert!(!router.ready().ready());
    assert!(
        wait(&router, |r| r.ready().ready()),
        "{:?}",
        router.ready().reds
    );
    router.stop();
}

/// A panic of the task that keeps readiness, which leaves its last verdict
/// as it was, reads red, `internal`, with the panic counted.
#[test]
fn readiness_reads_red_once_its_task_panicked() {
    let told = Arc::new(Told::default());
    let script = Script::new(transactions())
        .write(CLOCK_SYSVAR, &clock(), 4)
        .write(RENT_SYSVAR, &rent(), 4);
    let every = Duration::from_millis(50);
    let router = with(&told, vec![Box::new(script)], Extras::default(), every).expect("starts");
    assert!(wait(&router, |r| r.ready().ready()));
    told.panic.store(true, Ordering::Relaxed);
    // The panic waited for, with the red: a verdict stale on a loaded
    // machine is red too, before the task ever panicked.
    let red = |r: &Router| {
        r.ready().reds.iter().any(|s| s.code == Code::Internal)
            && r.ctx.panics.load(Ordering::Relaxed) > 0
    };
    assert!(wait(&router, red), "{:?}", router.ready().reds);
    told.panic.store(false, Ordering::Relaxed);
    assert_eq!(router.ready().status(), 503);
    let mut text = Text::new("dad_router_");
    router.report(&mut text);
    let text = text.finish().expect("a scrape's text");
    assert!(
        text.contains("\ndad_router_task_panics_total 1\n"),
        "{text}"
    );
    router.stop();
}

/// Blocking work that panics turns readiness red, `internal`, and its
/// future ends with nothing.
#[test]
fn blocking_work_that_panics_turns_readiness_red() {
    let told = Arc::new(Told::default());
    let script = Script::new(transactions())
        .write(CLOCK_SYSVAR, &clock(), 4)
        .write(RENT_SYSVAR, &rent(), 4);
    let router = with(
        &told,
        vec![Box::new(script)],
        Extras::default(),
        crate::ready::EVERY,
    )
    .expect("starts");
    assert!(wait(&router, |r| r.ready().ready()));
    let threads = &router.running.as_ref().expect("running").threads;
    let ended: Arc<Mutex<Option<Option<()>>>> = Arc::default();
    let (work, end) = (
        threads.blocking(|| panic!("blocking work panics")),
        ended.clone(),
    );
    threads.task(async move {
        let got = work.await;
        *end.lock().unwrap() = Some(got);
    });
    assert!(wait(&router, |_| ended.lock().unwrap().is_some()));
    assert_eq!(*ended.lock().unwrap(), Some(None));
    let red = |r: &Router| r.ready().reds.iter().any(|s| s.code == Code::Internal);
    assert!(wait(&router, red), "{:?}", router.ready().reds);
    router.stop();
}

/// Six pieces of blocking work run on four threads at most, and each
/// gives its future what it returned.
#[test]
fn blocking_work_runs_on_four_threads_at_most() {
    let threads = Threads::new(Arc::new(AtomicU64::new(0))).expect("threads");
    let (now, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let results = Arc::new(Mutex::new(Vec::new()));
    for i in 0..6usize {
        let (now, most, gate) = (now.clone(), most.clone(), gate.clone());
        let work = threads.blocking(move || {
            let n = now.fetch_add(1, Ordering::SeqCst) + 1;
            most.fetch_max(n, Ordering::SeqCst);
            let (open, wake) = &*gate;
            let mut open = open.lock().unwrap();
            while !*open {
                open = wake.wait(open).unwrap();
            }
            now.fetch_sub(1, Ordering::SeqCst);
            i
        });
        let results = results.clone();
        threads.task(async move {
            let got = work.await;
            results.lock().unwrap().push(got);
        });
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while now.load(Ordering::SeqCst) < BLOCKING && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
    // Long enough for a fifth to start if anything let it.
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(most.load(Ordering::SeqCst), BLOCKING);
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    while results.lock().unwrap().len() < 6 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
    let mut got: Vec<Option<usize>> = results.lock().unwrap().clone();
    got.sort();
    assert_eq!(got, (0..6).map(Some).collect::<Vec<_>>());
}

/// Any account the feed pushed warms the store once applied, the first
/// applied only: one the writer's loop dropped leaves no red behind.
#[test]
fn any_account_the_feed_pushed_warms_the_store_once_applied() {
    let write = |k: u8, slot: u64| AccountWrite {
        key: Address::new_from_array([k; 32]),
        owner: Address::new_from_array([9; 32]),
        lamports: 1,
        data: Arc::from(vec![0u8; 8]),
        slot,
        order: WriteOrder::UNKNOWN,
        cause: None,
    };
    let warm = crate::ready::Warm::default();
    assert!(!warm.written(&write(1, 1)), "nothing pushed yet");
    warm.take(write(1, 1).key, 1);
    warm.take(write(2, 2).key, 2);
    assert!(!warm.written(&write(3, 1)), "never pushed");
    assert!(!warm.written(&write(1, 2)), "pushed at another slot");
    assert!(
        warm.written(&write(2, 2)),
        "the second pushed, the first dropped"
    );
    assert!(warm.is_warm());
    assert!(!warm.written(&write(1, 1)), "warm once");
    // More pushed than are remembered, none applied: the latest warms.
    let warm = crate::ready::Warm::default();
    for slot in 0..=crate::ready::WARMING as u64 {
        warm.take(write(1, slot).key, slot);
    }
    assert!(!warm.written(&write(1, 0)), "forgotten, the oldest");
    assert!(warm.written(&write(1, crate::ready::WARMING as u64)));
}

/// A task keeps the router's threads: after its start it gives them
/// blocking work from a future and from the writer's thread, which run on
/// the blocking threads; once the router stopped, the handle it kept gives
/// nothing.
#[test]
fn a_task_keeps_the_routers_threads_after_its_start() {
    let (report_future, from_future) = mpsc::channel();
    let (report_writer, from_writer) = mpsc::channel();
    let told = Arc::new(Told {
        keep_threads: Some(KeptThreads {
            started: Arc::default(),
            kept: Mutex::default(),
            from_future: Mutex::new(Some(report_future)),
            from_writer: report_writer,
        }),
        ..Told::default()
    });
    let router = with(
        &told,
        vec![Box::new(Script::new(transactions()))],
        Extras::default(),
        crate::ready::EVERY,
    )
    .expect("starts");
    let probe = told.keep_threads.as_ref().unwrap();
    // Neither path can submit work before start returns. Wait for the
    // jobs' reports, not for the machine to schedule them by a deadline.
    probe.started.give();
    for (key, account) in [(CLOCK_SYSVAR, clock()), (RENT_SYSVAR, rent())] {
        let write = AccountWrite {
            key,
            owner: account.owner,
            lamports: account.lamports,
            data: account.data,
            slot: THREAD_TEST_SLOT,
            order: WriteOrder::UNKNOWN,
            cause: None,
        };
        assert_eq!(
            router.ctx.queue.lock().unwrap().push(Event::Account(write)),
            Pushed::Taken
        );
    }
    let ran = from_future.recv().expect("work from the future reported");
    assert!(
        ran.as_deref()
            .is_some_and(|n| n.starts_with("dad-blocking-")),
        "{ran:?}"
    );
    for _ in 0..2 {
        let ran = from_writer.recv().expect("work from the writer reported");
        assert!(ran.starts_with("dad-blocking-"), "{ran}");
    }
    let kept = probe.kept.lock().unwrap().take().expect("kept");
    let stopped = router.stop();
    assert!(stopped.left.is_empty(), "{:?}", stopped.left);
    let mut after = kept.blocking(|| 1);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    let polled = std::pin::Pin::new(&mut after).poll(&mut cx);
    assert_eq!(
        polled,
        std::task::Poll::Ready(None),
        "a stopped router's threads take no work"
    );
}

/// **A pool the index gives no number turns readiness red, named**: the
/// index counts such a pool a refusal of its part of the pools (its
/// places spent, held in `dad_index`), and readiness is red,
/// `cannot_admit` named `index.pools` (red: the index's part's refusals
/// read as green).
#[test]
fn a_pool_the_index_gives_no_number_turns_readiness_red_named() {
    let script = Script::new(transactions())
        .write(CLOCK_SYSVAR, &clock(), 4)
        .write(RENT_SYSVAR, &rent(), 4);
    let router = Router::start(
        kit(),
        settings(),
        vec![Box::new(script)],
        Arc::new(NoNode),
        None,
        Extras::default(),
    )
    .expect("starts");
    assert!(
        wait(&router, |r| r.ready().ready()),
        "{:?}",
        router.ready().reds
    );
    let part = router
        .ctx
        .ledger
        .part(dad_index::POOLS.name)
        .expect("the index's part");
    router.ctx.ledger.refused(part);
    assert!(
        wait(&router, |r| r.ready().reds.iter().any(|red| {
            red.code == Code::CannotAdmit && red.name.as_deref() == Some(dad_index::POOLS.name)
        })),
        "{:?}",
        router.ready().reds
    );
}

/// A dropped write is named by its venue, not by an arbitrary owner;
/// filling a named part is a warning, not a refusal, until room is made.
#[test]
fn readiness_names_unclaimed_venue_writes_and_near_bounds() {
    let venue = KIT_CURVE.info();
    let unmatched = accounts::account(venue.program, vec![], 1);
    assert!(!venue
        .watch
        .iter()
        .any(|w| w.matches(&unmatched.owner, &unmatched.data)));
    let other = accounts::account(Address::new_from_array([202; 32]), vec![], 1);
    let script = Script::new(transactions())
        .write(CLOCK_SYSVAR, &clock(), 4)
        .write(RENT_SYSVAR, &rent(), 4);
    let router = Router::start(
        kit(),
        settings(),
        vec![Box::new(script)],
        Arc::new(NoNode),
        None,
        Extras::default(),
    )
    .expect("starts");
    // Script applies the feed filters. Push unclaimed accounts straight
    // to the writer, as a feed that sends a broader slice might do.
    for (byte, account) in [(203, &other), (204, &unmatched)] {
        let write = AccountWrite {
            key: Address::new_from_array([byte; 32]),
            owner: account.owner,
            lamports: account.lamports,
            data: account.data.clone(),
            slot: 5,
            order: WriteOrder::UNKNOWN,
            cause: None,
        };
        assert_eq!(
            router.ctx.queue.lock().unwrap().push(Event::Account(write)),
            Pushed::Taken
        );
    }
    let spec = dad_cold::flight::PART;
    let part = router.ctx.ledger.part(spec.name).expect("flight part");
    let bound = router.ctx.ledger.bound(part);
    let threshold = (bound * 90).div_ceil(100);
    let is_near = |v: &ReadyView| {
        v.warnings
            .iter()
            .any(|w| w.code == Warning::BoundNear && w.name.as_deref() == Some(spec.name))
    };
    assert!(wait(&router, |r| r
        .ready()
        .warnings
        .iter()
        .any(|w| w.code == Warning::Unclaimed)));
    let view = router.ready();
    let unclaimed: Vec<_> = view
        .warnings
        .iter()
        .filter(|w| w.code == Warning::Unclaimed)
        .collect();
    assert_eq!(unclaimed.len(), 1);
    assert_eq!(unclaimed[0].name.as_deref(), Some(venue.name));
    assert_eq!(unclaimed[0].detail, "dropped writes since start: 1");
    assert_eq!(
        router.ctx.store.counts().dropped.get(&other.owner),
        Some(&1)
    );
    assert!(!is_near(&view));
    router.ctx.ledger.charge(part, 1, threshold - 1);
    assert!(!is_near(&crate::ready::verdict(&router.ctx)));
    router.ctx.ledger.charge(part, 0, 1);
    assert!(wait(&router, |r| r.ready().ready() && is_near(&r.ready())));
    router.ctx.ledger.credit(part, 1, threshold);
    assert!(wait(&router, |r| !is_near(&r.ready())));
}

/// **`memory_cap_too_small` is read from the store, both ways**: once the
/// kernel's figure takes the state tier's bound to nothing and the writer
/// sweeps, the store forgets what is fresh and readiness is red, named;
/// once 150 slots pass with nothing more forgotten, it is not.
#[test]
fn readiness_is_red_while_the_store_forgets_what_is_fresh() {
    use dad_ingest::{Ask, SlotSeen, SlotStatus};
    let mut settings = settings();
    settings.memory.max_gb = dad_budget::Limit::from_bytes(1 << 30);
    let script = Script::new(transactions())
        .write(CLOCK_SYSVAR, &clock(), 4)
        .write(RENT_SYSVAR, &rent(), 4);
    let router = Router::start(
        kit(),
        settings,
        vec![Box::new(script)],
        Arc::new(NoNode),
        None,
        Extras::default(),
    )
    .expect("starts");
    let small = |r: &Router| {
        r.ready()
            .reds
            .iter()
            .any(|red| red.code == Code::MemoryCapTooSmall)
    };
    assert!(
        wait(&router, |r| r.ready().ready()),
        "{:?}",
        router.ready().reds
    );
    // The kernel says twice the limit, on the writer's thread, and the
    // writer sweeps; again, if the kernel's own figure came between.
    for _ in 0..20 {
        let ledger = router.ctx.ledger.clone();
        router.ctx.poster.post(Ask::Opened(Box::new(
            move |w: &mut Writer<'_>, f: &mut dyn dad_ingest::Follower| {
                ledger.resident(2 << 30);
                let store = w.store();
                w.sweep(4_096, &mut |v| f.forget(store, v));
            },
        )));
        if wait(&router, small) {
            break;
        }
    }
    assert!(small(&router), "{:?}", router.ready().reds);
    router.ctx.poster.post(Ask::Opened(Box::new(
        |w: &mut Writer<'_>, _: &mut dyn dad_ingest::Follower| {
            let head = w.store().head();
            w.slot(&SlotSeen {
                slot: head + 150,
                parent: None,
                status: SlotStatus::Processed,
            });
        },
    )));
    assert!(wait(&router, |r| !small(r)), "{:?}", router.ready().reds);
    router.stop();
}

/// **The index's ranker runs on the router's background**: a pair of
/// enough pools for ranks, put by the writer, is ranked with no call of
/// anyone's (red: no pass started).
#[test]
fn the_ranks_of_a_pair_of_many_pools_are_kept_on_the_background() {
    use dad_ingest::{Ask, SlotSeen, SlotStatus};
    use dad_search::market::{Market, PoolId, RANKED, TOP};
    use dad_store::Origin;
    use dad_testkit::vaults::VaultsSpec;
    let told = Arc::new(Told::default());
    let (a, b) = (accounts::address("ranked a"), accounts::address("ranked b"));
    let mut chain = accounts::Chain::new();
    let mut keys = vec![CLOCK_SYSVAR];
    chain.put(CLOCK_SYSVAR, clock());
    for n in 0..RANKED as u64 {
        let spec = VaultsSpec::new(
            accounts::address(&format!("ranked pool {n}")),
            a,
            b,
            [1_000_000_000 + n, 1_000_000_000],
        );
        spec.put(&mut chain);
        let s = spec.state;
        keys.extend([spec.key, s.base, s.quote, s.base_vault, s.quote_vault]);
    }
    let router = with(&told, Vec::new(), Extras::default(), crate::ready::EVERY).expect("starts");
    router.ctx.poster.post(Ask::Opened(Box::new(
        move |w: &mut Writer<'_>, f: &mut dyn dad_ingest::Follower| {
            w.slot(&SlotSeen {
                slot: 9,
                parent: None,
                status: SlotStatus::Processed,
            });
            for key in &keys {
                if let dad_venue::Held::Present(account) = dad_venue::Accounts::get(&chain, key) {
                    let write = AccountWrite {
                        key: *key,
                        owner: account.owner,
                        lamports: account.lamports,
                        data: account.data.clone(),
                        slot: 9,
                        order: WriteOrder::UNKNOWN,
                        cause: None,
                    };
                    let role = f.role(&write);
                    let put = w.put(write.clone(), role, Origin::Feed);
                    f.written(w, &put, &write);
                }
            }
            f.boundary(w);
        },
    )));
    let ranked = |r: &Router| {
        let index = &r.ctx.index;
        let (Some(a), Some(b)) = (index.mint(&a), index.mint(&b)) else {
            return false;
        };
        index.top(a, b, a, 3, &mut [PoolId::default(); TOP]) == TOP
    };
    assert!(wait(&router, ranked), "ranked");
    router.stop();
}
