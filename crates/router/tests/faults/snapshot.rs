//! **Faults of the snapshot**: a stop that saves first and waits for it a
//! while at most; a file cut, bad, of other modules, or a disk full,
//! none of which stops a start.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use dad_api::{Code, Warning};
use dad_source::Event;
use dad_source_replay::{Pace, Replay};
use dad_testkit::{KIT_CURVE, KIT_VAULTS};

use super::node::{hand, Hands};
use super::*;
use crate::threads::STOP_WAIT;

/// Settings with the state in `dir`, a snapshot every `every_s` (0: only
/// at the stop).
fn kept(dir: &Path, every_s: u32) -> Settings {
    let mut s = settings();
    s.state.dir = Some(dir.to_path_buf());
    s.snapshot.every_s = every_s;
    s
}

/// A router of `modules` on a made-up feed, with `settings`.
fn with(modules: Vec<Module>, settings: Settings) -> (Router, Hands) {
    let (feed, hands) = hand(abilities());
    let router = begin(
        modules,
        settings,
        vec![Box::new(feed)],
        hands.node.clone(),
        None,
        Extras::default(),
        Inside {
            times: SHORT,
            ..Inside::default()
        },
    )
    .expect("the router starts");
    (router, hands)
}

/// The chain a saved router followed: the genesis and ten slots.
fn saved_chain() -> Vec<Event> {
    let mut events = genesis();
    events.extend(slots(FIRST + 1, FIRST + 10, |s| vec![(s % 8) as u8]));
    events
}

/// The chain after it, of a router that loaded its snapshot: a session
/// of its own, twenty slots later.
fn later_chain() -> Vec<Event> {
    let mut events = vec![opened(1, None)];
    events.extend(slots(FIRST + 31, FIRST + 50, |s| vec![(s % 2) as u8]));
    events
}

/// The file of the snapshot in `dir`.
fn file(dir: &Path) -> PathBuf {
    dir.join(crate::tasks::snapshot::FILE)
}

/// **Saves the snapshot of a router** that followed [`saved_chain`], at
/// its stop.
fn save(dir: &Path) {
    let (router, hands) = with(kit(), kept(dir, 0));
    hands.all(saved_chain());
    settles(&router, &hands.node, 10);
    router.stop();
    assert!(file(dir).exists());
}

/// What a router that loaded a snapshot then holds, settled once the feed
/// spoke, of `keys`: the loaded accounts read again.
fn follows_after(router: &Router, hands: &Hands, keys: &[Address]) {
    for e in saved_chain() {
        hands.lose(e);
    }
    hands.all(later_chain());
    settles_of(router, &hands.node, keys, 10);
}

/// **The stop saves first, and waits for it 15 s at most**: the last
/// write before the stop is in the file, which the next router loads
/// before its start returns, unverified and not warm, read again once its
/// feed speaks; a save that never ends holds the stop 15 s, then the
/// threads' own wait, no longer (here 150 ms and 5 s). Played too: a
/// router on a played provider saves, the next loads. Red where the stop
/// saves after the threads were told to stop (no file), and where it waits
/// for its save with no bound (the stop never returns) or longer than its
/// own (here 15 s). The stop is timed from its call to its return, at
/// least both waits; beyond them, the work of a stop, as long as a whole
/// stop of the same router takes on the machine then.
#[test]
fn the_stop_saves_first_and_waits_for_it_15_s_at_most() {
    let dir = folder("stop-saves");
    let (router, hands) = with(kit(), kept(&dir, 0));
    hands.all(saved_chain());
    settles(&router, &hands.node, 10);
    hands.chain(write(pool(0), &curve(0, 4_242), FIRST + 11));
    assert!(within(5, || held(&router, 0) == Some((4_242, FIRST + 11))));
    router.stop();
    assert!(file(&dir).exists(), "the stop saved");

    let (router, hands) = with(kit(), kept(&dir, 0));
    assert_eq!(
        held(&router, 0),
        Some((4_242, FIRST + 11)),
        "loaded at the start"
    );
    assert!(router.store().unverified(FIRST + 11));
    assert!(says(&router, Code::StoreCold));
    assert_eq!(
        counter(&router, "dad_router_snapshot_load{outcome=\"whole\"}"),
        1
    );
    hands.lose(write(pool(0), &curve(0, 4_242), FIRST + 11));
    follows_after(&router, &hands, &pools());
    router.stop();

    // A save that never ends: its file is a pipe nobody reads. The same
    // router with a save that ends first: how long a whole stop, its save
    // and its threads, takes on this machine now.
    let (router, hands) = with(kit(), kept(&folder("stop-whole"), 0));
    hands.all(saved_chain());
    settles(&router, &hands.node, 10);
    let began = Instant::now();
    let whole = router.stop();
    let work = began.elapsed();
    assert!(whole.left.is_empty(), "{:?}", whole.left);
    let dir = folder("stop-capped");
    let new = dir.join(format!("{}.new", crate::tasks::snapshot::FILE));
    let made = std::process::Command::new("mkfifo").arg(&new).status();
    assert!(made.is_ok_and(|s| s.success()), "a pipe at {new:?}");
    let (router, hands) = with(kit(), kept(&dir, 0));
    hands.all(saved_chain());
    settles(&router, &hands.node, 10);
    // The stop is timed on its own thread, from its call to its return:
    // neither the thread's start nor the answer's way back is counted.
    let (said, stopped) = mpsc::channel();
    std::thread::spawn(move || {
        let began = Instant::now();
        let stopped = router.stop();
        let _ = said.send((stopped, began.elapsed()));
    });
    let (stopped, took) = stopped.recv_timeout(AT_LAST).expect("the stop returns");
    assert!(
        stopped.left.iter().any(|t| t.starts_with("dad-blocking-")),
        "{:?}",
        stopped.left
    );
    // A thread left: the stop waited for the save, then the threads' own
    // wait whole, and returned then, within 3 s and twice the work of a
    // whole stop more: a slow machine widens both alike.
    let waits = SHORT.save_wait + STOP_WAIT;
    assert!(took >= waits, "{took:?}");
    let most = waits + Duration::from_secs(3) + 2 * work;
    assert!(took < most, "{took:?}, a whole stop {work:?}");

    // Played: a router saves at its stop, the next loads.
    let dir = folder("stop-played");
    let events = saved_chain();
    let rec = recording(
        "stop-played-rec",
        abilities(),
        &events,
        200,
        &BTreeMap::new(),
    );
    let (feed, reader) = Replay::new(rec).start();
    let router = start(Box::new(feed), Arc::new(reader), kept(&dir, 0));
    settles(&router, &truth(&events), 10);
    router.stop();
    let mut events = saved_chain();
    events.extend(later_chain().into_iter().skip(1));
    let rec = recording(
        "stop-played-again",
        abilities(),
        &events,
        200,
        &BTreeMap::new(),
    );
    let (feed, reader) = Replay::new(rec)
        .pace(Pace::Recorded {
            speed: NonZeroU32::MIN,
        })
        .start();
    let router = start(Box::new(feed), Arc::new(reader), kept(&dir, 0));
    assert_eq!(
        counter(&router, "dad_router_snapshot_load{outcome=\"whole\"}"),
        1
    );
    assert!(counter(&router, "dad_router_snapshot_loaded_accounts") >= u64::from(POOLS));
    settles(&router, &truth(&events), 10);
    router.stop();
}

/// **A snapshot cut, bad, of other modules, or a disk full**: none stops
/// a start. A file cut short or bad loads what is before the fault; one
/// of other modules is not read; each says how it loaded, and the router
/// follows its feed to the chain. A full disk fails the save, says
/// `snapshot_failing`, and leaves the snapshot before it whole; the next
/// save writes again. Red where a load's fault stops the start, or where
/// a failed save is not said.
#[test]
fn a_snapshot_cut_bad_foreign_or_unwritable_never_stops_a_start() {
    let dir = folder("faulty");
    save(&dir);
    let whole = std::fs::read(file(&dir)).expect("the snapshot");
    let mut bad = whole.clone();
    let middle = whole.len() / 2;
    bad[middle] ^= 0x5a;
    let cases: [(&str, Vec<u8>, Vec<Module>, &str); 3] = [
        ("cut", whole[..middle].to_vec(), kit(), "cut"),
        ("bad", bad, kit(), "bad"),
        (
            "foreign",
            whole.clone(),
            vec![Module::new(&KIT_CURVE), Module::new(&KIT_VAULTS)],
            "foreign",
        ),
    ];
    for (case, bytes, modules, outcome) in cases {
        let at = folder(&format!("faulty-{case}"));
        std::fs::write(file(&at), bytes).expect("written");
        let (router, hands) = with(modules, kept(&at, 0));
        let line = format!("dad_router_snapshot_load{{outcome=\"{outcome}\"}}");
        assert_eq!(counter(&router, &line), 1, "{case}");
        assert_eq!(counter(&router, "dad_router_snapshot_loaded_accounts"), 0);
        assert!(says(&router, Code::StoreCold), "{case}");
        // The pools the later chain writes; the others it never saw.
        follows_after(&router, &hands, &[pool(0), pool(1)]);
        assert_eq!(held(&router, 2), None, "{case}");
        router.stop();
    }

    // A full disk: the file a save writes is the device that is always
    // full.
    let at = folder("faulty-full");
    std::fs::write(file(&at), &whole).expect("written");
    let new = at.join(format!("{}.new", crate::tasks::snapshot::FILE));
    std::os::unix::fs::symlink("/dev/full", &new).expect("a link");
    let (router, hands) = with(kit(), kept(&at, 1));
    hands.all(saved_chain());
    let failing = |r: &Router| {
        r.ready()
            .warnings
            .iter()
            .any(|w| w.code == Warning::SnapshotFailing)
    };
    assert!(within(5, || failing(&router)), "{:?}", router.ready());
    assert_eq!(
        std::fs::read(file(&at)).expect("kept"),
        whole,
        "the snapshot before it stays"
    );
    assert!(
        counter(
            &router,
            "dad_router_snapshot_saves_total{outcome=\"failed\"}"
        ) >= 1
    );
    // The failed save took its link away: the next one writes.
    assert!(within(5, || !failing(&router)), "{:?}", router.ready());
    assert!(
        counter(
            &router,
            "dad_router_snapshot_saves_total{outcome=\"current\"}"
        ) >= 1
    );
    router.stop();
}

/// **A snapshot asked for is saved while the router runs**, with
/// `snapshot.every_s` at 0: a second router loads a copy of it whole and
/// follows the chain, the first still running. Asked for while a save is
/// under way, one more follows it, however many ask. Without `state.dir`
/// nothing is saved, and it says so.
#[test]
fn a_snapshot_asked_for_is_saved_and_another_router_starts_from_it() {
    let current = "dad_router_snapshot_saves_total{outcome=\"current\"}";
    let dir = folder("asked");
    let (first, hands) = with(kit(), kept(&dir, 0));
    hands.all(saved_chain());
    settles(&first, &hands.node, 10);
    assert!(!file(&dir).exists());
    assert!(first.save_snapshot());
    assert!(within(5, || counter(&first, current) == 1));

    let copy = folder("asked-copy");
    std::fs::copy(file(&dir), file(&copy)).expect("copied");
    let (second, hands) = with(kit(), kept(&copy, 0));
    assert_eq!(
        counter(&second, "dad_router_snapshot_load{outcome=\"whole\"}"),
        1
    );
    follows_after(&second, &hands, &pools());
    second.stop();

    // A save under way, held on a pipe until it is read: ten ask, and one
    // more save follows it.
    let new = dir.join(format!("{}.new", crate::tasks::snapshot::FILE));
    let made = std::process::Command::new("mkfifo").arg(&new).status();
    assert!(made.is_ok_and(|s| s.success()), "a pipe at {new:?}");
    assert!(first.save_snapshot());
    std::thread::sleep(Duration::from_millis(200));
    for _ in 0..10 {
        assert!(first.save_snapshot());
    }
    let _ = std::fs::read(&new).expect("the pipe is read");
    let saves = || {
        ["current", "suspect", "failed"]
            .map(|to| format!("dad_router_snapshot_saves_total{{outcome=\"{to}\"}}"))
            .iter()
            .map(|line| counter(&first, line))
            .sum::<u64>()
    };
    assert!(within(5, || saves() == 3), "{}", saves());
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(saves(), 3, "one save for the ten");
    first.stop();

    let (none, _hands) = with(kit(), settings());
    assert!(!none.save_snapshot());
    none.stop();
}

/// **A save that does not end holds nothing else**: readiness stays
/// green and a scrape answers at once while a save under way waits (here
/// a save into a pipe nobody reads for 2 s, longer than the 1 s a verdict
/// may be old). Red where a save holds what readiness and the scrape read:
/// `internal` after a second, and a scrape that waits for the save.
#[test]
fn a_save_that_does_not_end_leaves_readiness_and_the_scrape_alone() {
    let dir = folder("save-holds-nothing");
    let new = dir.join(format!("{}.new", crate::tasks::snapshot::FILE));
    let made = std::process::Command::new("mkfifo").arg(&new).status();
    assert!(made.is_ok_and(|s| s.success()), "a pipe at {new:?}");
    let (router, hands) = with(kit(), kept(&dir, 1));
    let router = Arc::new(router);
    hands.all(saved_chain());
    settles(&router, &hands.node, 10);
    // A verdict kept since the feed wrote: green.
    assert!(within(5, || router.ready().ready()), "{:?}", router.ready());
    // The first save comes a second after the start, and waits on the
    // pipe; the feed goes on. A scrape is asked on a thread of its own,
    // which a scrape that waits for the save leaves behind.
    let mut s = FIRST + 11;
    let began = Instant::now();
    let mut slowest = Duration::ZERO;
    let mut reds = Vec::new();
    while began.elapsed() < Duration::from_millis(3_200) {
        hands.all(slot_of(s, s - 1, &[0]));
        s += 1;
        let view = router.ready();
        if !view.ready() {
            reds.push((began.elapsed(), super::reds(&view)));
        }
        let (said, scraped) = mpsc::channel();
        let r = router.clone();
        std::thread::spawn(move || {
            let asked = Instant::now();
            let mut text = dad_metrics::Text::new("dad_router_");
            r.report(&mut text);
            let took = asked.elapsed();
            drop(r);
            let _ = said.send(took);
        });
        let took = scraped
            .recv_timeout(Duration::from_secs(2))
            .expect("the scrape answers while a save waits");
        slowest = slowest.max(took);
        std::thread::sleep(Duration::from_millis(40));
    }
    assert!(reds.is_empty(), "red while a save waited: {reds:?}");
    assert!(
        slowest < Duration::from_millis(500),
        "a scrape took {slowest:?}"
    );
    assert_eq!(
        counter(
            &router,
            "dad_router_snapshot_saves_total{outcome=\"current\"}"
        ),
        0,
        "the save never ended"
    );
    // The pipe read, the save ends, and the stop's own after it.
    let drained = std::thread::spawn(move || {
        let mut sink = Vec::new();
        std::fs::File::open(&new).and_then(|mut f| f.read_to_end(&mut sink))
    });
    match Arc::try_unwrap(router) {
        Ok(router) => {
            router.stop();
        }
        Err(_) => panic!("a scrape still holds the router"),
    }
    let _ = drained.join();
}

/// A pool beside the made-up chain's: a curve of a coin of its own.
fn extra(i: u8) -> Address {
    let mut coin = [0x63; 32];
    coin[0] = i;
    CurveSpec::new(Address::new_from_array(coin)).key()
}

/// **A save that left accounts out, or held too little, is said**: one at
/// a bound too small for the store says `snapshot_left_out` with what it
/// left out; one holding under a tenth of the records of the snapshot it
/// would replace, from a store under a tenth of its bound, says
/// `snapshot_failing` and replaces nothing (it is `snapshot.suspect`). Red
/// where either is not said.
#[test]
fn a_save_that_left_accounts_out_or_held_too_little_is_said() {
    // A bound that holds a block of one account, of the eight.
    let dir = folder("left-out");
    let mut bounded = kept(&dir, 1);
    bounded.snapshot.max_bytes = Some(400);
    let (router, hands) = with(kit(), bounded);
    hands.all(saved_chain());
    let left_out = |r: &Router| {
        r.ready()
            .warnings
            .iter()
            .find(|w| w.code == Warning::SnapshotLeftOut)
            .map(|w| w.detail.clone())
    };
    assert!(
        within(5, || left_out(&router).is_some()),
        "{:?}",
        router.ready()
    );
    assert!(
        left_out(&router).is_some_and(|d| d.contains("records")),
        "{:?}",
        left_out(&router)
    );
    assert!(counter(&router, "dad_router_snapshot_left_out_records") >= 1);
    router.stop();

    // A snapshot of the eight pools and a hundred more, then a router
    // that holds the eight alone saving against it.
    let full = folder("suspect-full");
    let (router, hands) = with(kit(), kept(&full, 0));
    let mut chain = saved_chain();
    let at = chain.len() - 2;
    let more: Vec<Event> = (0..100u8)
        .map(|i| write(extra(i), &curve(0, u64::from(i)), FIRST))
        .collect();
    chain.splice(at..at, more);
    hands.all(chain);
    // Every one of the 108 held before the stop saves them.
    let mut all = pools();
    all.extend((0..100u8).map(extra));
    settles_of(&router, &hands.node, &all, 10);
    router.stop();
    let last = std::fs::read(file(&full)).expect("the snapshot");
    let (check, _hands) = with(kit(), kept(&full, 0));
    assert_eq!(
        counter(&check, "dad_router_snapshot_loaded_accounts"),
        108,
        "the full snapshot holds them all"
    );
    check.stop();
    let dir = folder("suspect");
    let (router, hands) = with(kit(), kept(&dir, 1));
    std::fs::write(file(&dir), &last).expect("written");
    hands.all(saved_chain());
    let suspect = |r: &Router| {
        r.ready()
            .warnings
            .iter()
            .find(|w| w.code == Warning::SnapshotFailing)
            .map(|w| w.detail.clone())
    };
    assert!(
        within(5, || suspect(&router).is_some()),
        "{:?}",
        router.ready()
    );
    assert!(
        suspect(&router).is_some_and(|d| d.contains("suspect")),
        "{:?}",
        suspect(&router)
    );
    assert!(
        counter(
            &router,
            "dad_router_snapshot_saves_total{outcome=\"suspect\"}"
        ) >= 1
    );
    assert_eq!(
        std::fs::read(file(&dir)).expect("kept"),
        last,
        "it replaced nothing"
    );
    router.stop();
}

/// **A snapshot that is not a plain file is not read**: a pipe at its
/// place, which a read would wait on for ever, leaves the start to return
/// at once, saying the file was not read, and the router follows its feed.
/// Red where it is read: the start never returns.
#[test]
fn a_snapshot_that_is_no_plain_file_does_not_hold_the_start() {
    let dir = folder("not-plain");
    let made = std::process::Command::new("mkfifo")
        .arg(file(&dir))
        .status();
    assert!(
        made.is_ok_and(|s| s.success()),
        "a pipe at {:?}",
        file(&dir)
    );
    let (said, started) = mpsc::channel();
    let settings = kept(&dir, 0);
    std::thread::spawn(move || {
        let _ = said.send(with(kit(), settings));
    });
    let (router, hands) = started
        .recv_timeout(Duration::from_secs(5))
        .expect("the start returns");
    assert_eq!(
        counter(&router, "dad_router_snapshot_load{outcome=\"unreadable\"}"),
        1
    );
    hands.all(saved_chain());
    settles(&router, &hands.node, 10);
    let _ = std::fs::remove_file(file(&dir));
    router.stop();
}

/// **What a snapshot loaded is the index's at once**: a router that
/// followed a pool and its vaults saves them at its stop; the next loads
/// them, and before its feed says anything its index holds every pool a
/// rebuild of its store holds (red: the loaded accounts are told to
/// nobody, and the index holds no pool until the feed or the repair writes
/// each again; meanwhile a balance of a loaded vault, which no pool wants,
/// waits two slots and goes, and the vault read again by the repair is
/// held as verified while its amount is no longer the chain's).
#[test]
fn what_a_snapshot_loaded_is_the_indexs_at_once() {
    use dad_testkit::accounts::Chain;
    use dad_testkit::vaults::VaultsSpec;
    let dir = folder("loaded-index");
    let mut chain = Chain::new();
    VaultsSpec::canonical(coin(1), [1_000_000, 2_000_000]).put(&mut chain);
    let (router, hands) = with(kit(), kept(&dir, 0));
    let mut events = genesis();
    for (key, account) in chain.iter() {
        events.push(write(*key, account, FIRST));
    }
    events.extend(slots(FIRST + 1, FIRST + 10, |_| Vec::new()));
    hands.all(events);
    settles(&router, &hands.node, 10);
    assert!(
        within(5, || !router.index().census().pools.is_empty()),
        "the first router opens the pool"
    );
    router.stop();

    let (router, _hands) = with(kit(), kept(&dir, 0));
    let rebuilt = dad_index::Index::from_store(router.store(), router.registry().clone());
    let rebuilt: Vec<Address> = rebuilt.census().pools.iter().map(|p| p.key).collect();
    assert!(!rebuilt.is_empty(), "the snapshot holds the pool");
    let held = || -> Vec<Address> {
        router
            .index()
            .census()
            .pools
            .iter()
            .map(|p| p.key)
            .collect()
    };
    // Told on the writer once the start returned, before the feed starts.
    assert!(
        within(5, || held() == rebuilt),
        "the index at the start {:?} against a rebuild of its store {rebuilt:?}",
        held()
    );
    router.stop();
}

/// The coin of the `n`-th of many pools.
fn many(n: u32) -> Address {
    let mut a = [0x61; 32];
    a[..4].copy_from_slice(&n.to_le_bytes());
    Address::new_from_array(a)
}

/// **A stop cuts the telling of what was loaded short**: a router saved
/// 5,000 pools and their vaults; the next is told to stop as its start
/// returns, while its writer tells the index what the snapshot loaded,
/// which takes seconds on a debug build: the writer's loop and the feed
/// end, and the index was told a share of the pools at most (red: the pass
/// goes on to the last account whatever the stop says, and the index holds
/// every pool once the stop returns).
#[test]
fn a_stop_cuts_the_telling_of_what_was_loaded_short() {
    use dad_testkit::accounts::Chain;
    use dad_testkit::vaults::VaultsSpec;
    let dir = folder("told-stop");
    let n = 5_000u32;
    let mut chain = Chain::new();
    for i in 0..n {
        VaultsSpec::canonical(many(i), [1_000_000, 2_000_000]).put(&mut chain);
    }
    let (router, hands) = with(kit(), kept(&dir, 0));
    let mut events = genesis();
    for (key, account) in chain.iter() {
        events.push(write(*key, account, FIRST));
    }
    events.extend(slots(FIRST + 1, FIRST + 10, |_| Vec::new()));
    hands.all(events);
    assert!(within(60, || router.index().census().pools.len() == n as usize));
    router.stop();

    let (router, _hands) = with(kit(), kept(&dir, 0));
    router.ctx.stop.stop();
    let index = router.index().clone();
    let stopped = router.stop();
    let held = index.census().pools.len();
    eprintln!("told {held} of {n} pools");
    // The stop's own save may outlast the wait on a debug build: only
    // the writer and the feed are looked at.
    let ours = |t: &String| t.starts_with("dad-writer") || t.starts_with("dad-feed");
    assert!(!stopped.left.iter().any(ours), "left {:?}", stopped.left);
    assert!(stopped.writer.is_some(), "the writer's loop ended");
    assert!(held < n as usize, "the index was told all {held} pools");
}

/// The kit's vaults, which wait to name a pool's pair while [`HOLD`] is
/// set: a test holds the writer there, in its pass over what a snapshot
/// loaded.
struct HeldVaults;

static HOLD: AtomicBool = AtomicBool::new(false);
static HELD_VAULTS: HeldVaults = HeldVaults;

impl dad_venue::Venue for HeldVaults {
    fn info(&self) -> &'static dad_venue::Info {
        KIT_VAULTS.info()
    }

    fn derive(&self, mint: &Address) -> Vec<dad_venue::Candidate> {
        KIT_VAULTS.derive(mint)
    }

    fn pool_of(&self, role: dad_venue::Role, data: &[u8]) -> Option<Address> {
        KIT_VAULTS.pool_of(role, data)
    }

    fn names(&self, role: dad_venue::Role, data: &[u8]) -> Option<dad_venue::Named> {
        while HOLD.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(1));
        }
        KIT_VAULTS.names(role, data)
    }

    fn trading(&self, role: dad_venue::Role, data: &[u8]) -> Option<bool> {
        KIT_VAULTS.trading(role, data)
    }

    fn scan(&self, mint: &Address) -> Vec<dad_venue::Scan> {
        KIT_VAULTS.scan(mint)
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        KIT_VAULTS.swaps()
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

/// **A feed that gives no slot is silent from its own start, not the
/// router's**: a router saved a pool; the next loads it, and its writer is
/// held in the pass that tells the index what was loaded, for longer than
/// the silence a feed is given (600 ms here). The feed waits for the pass:
/// meanwhile the router is `store_cold` and not `feed_silent` (red: the
/// silence counted from the router's start). The pass let go, the feed
/// starts, and writes accounts and never a slot: the router says
/// `feed_silent`, and no sooner than the silence after the pass was let go
/// (red: the feed's start noted by no one, a feed that never gives a slot
/// never said silent).
#[test]
fn a_feed_that_gives_no_slot_is_silent_from_its_own_start() {
    use dad_testkit::accounts::Chain;
    use dad_testkit::vaults::VaultsSpec;
    let dir = folder("loaded-silent");
    let held = || {
        vec![
            Module::new(&KIT_CURVE),
            Module::new(&HELD_VAULTS),
            Module::new(&KIT_WALK),
        ]
    };
    let mut chain = Chain::new();
    VaultsSpec::canonical(coin(1), [1_000_000, 2_000_000]).put(&mut chain);
    let (router, hands) = with(held(), kept(&dir, 0));
    let mut events = genesis();
    for (key, account) in chain.iter() {
        events.push(write(*key, account, FIRST));
    }
    events.extend(slots(FIRST + 1, FIRST + 10, |_| Vec::new()));
    hands.all(events);
    settles(&router, &hands.node, 10);
    assert!(within(5, || !router.index().census().pools.is_empty()));
    router.stop();

    HOLD.store(true, Ordering::Release);
    let (router, hands) = with(held(), kept(&dir, 0));
    std::thread::sleep(SHORT.silent + Duration::from_millis(300));
    let meanwhile = reds(&router.ready());
    assert!(
        router.index().census().pools.is_empty(),
        "the pass was not held: the index holds the loaded pool"
    );
    assert!(
        !meanwhile.contains(&Code::FeedSilent),
        "silent while the index is told what was loaded: {meanwhile:?}"
    );
    assert!(meanwhile.contains(&Code::StoreCold), "{meanwhile:?}");

    let let_go = Instant::now();
    HOLD.store(false, Ordering::Release);
    hands.say(opened(1, None));
    for (key, account) in chain.iter() {
        hands.chain(write(*key, account, FIRST + 20));
    }
    let mut silent_after = None;
    while silent_after.is_none() && let_go.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(10));
        if reds(&router.ready()).contains(&Code::FeedSilent) {
            silent_after = Some(let_go.elapsed());
        }
    }
    let silent_after = silent_after.expect("a feed that gave no slot was never said silent");
    assert!(
        silent_after >= SHORT.silent,
        "silent {silent_after:?} after the feed could first start"
    );
    assert!(
        !router.index().census().pools.is_empty(),
        "told once let go"
    );
    router.stop();
}

/// **A loaded pool is behind the gate, and quotes nothing, until it is
/// read again**: a router saved 3,000 pools and their vaults; the next
/// loads them on a node that fails every read and a feed that says
/// nothing. From the moment its start returns, while its writer tells the
/// index what was loaded and after, every look at the index's pools finds
/// none that trades, and no quote is answered; told whole, every pool is
/// `Gated` (red: the gate raised after the pools of the boundary were
/// published, some thousands seen `Trades` meanwhile; and red where what
/// was loaded is no hole, every pool trading on the file's bytes). Once
/// the feed speaks, the node still failing, the pools stay `Gated`, the
/// router says it warms, is not ready (`store_unread`) and quotes nothing.
/// Once the node answers, the repair reads the pools, which trade and
/// quote, and the router is ready again.
#[test]
fn a_loaded_pool_is_gated_and_quotes_nothing_until_read_again() {
    use dad_search::market::Status;
    use dad_testkit::accounts::Chain;
    use dad_testkit::vaults::VaultsSpec;
    let dir = folder("loaded-gated");
    let n = 3_000u32;
    let mut chain = Chain::new();
    let mut keys = Vec::new();
    for i in 0..n {
        keys.push(VaultsSpec::canonical(many(i), [1_000_000_000, 2_000_000_000]).put(&mut chain));
    }
    let (router, hands) = with(kit(), kept(&dir, 0));
    let mut events = genesis();
    // The pools first: the store admits a vault once a pool wants it.
    let mut accounts: Vec<_> = chain.iter().collect();
    accounts.sort_by_key(|(k, _)| !keys.contains(k));
    for (key, account) in accounts {
        events.push(write(*key, account, FIRST));
    }
    events.extend(slots(FIRST + 1, FIRST + 10, |_| Vec::new()));
    hands.all(events.clone());
    let all = |r: &Router, status: Status| {
        let pools = r.index().census().pools;
        pools.len() == n as usize && pools.iter().all(|p| p.status == status)
    };
    assert!(
        within(120, || all(&router, Status::Trades)),
        "the first router trades every pool"
    );
    // The next loads what this one saved at its stop: a save that outlived
    // the stop would leave it cold.
    let stopped = router.stop();
    assert!(stopped.left.is_empty(), "left running {:?}", stopped.left);

    let (feed, hands) = hand(abilities());
    for e in &events {
        hands.node.apply(e);
    }
    hands.node.fail_next(u32::MAX);
    let router = begin(
        kit(),
        kept(&dir, 0),
        vec![Box::new(feed)],
        hands.node.clone(),
        None,
        Extras::default(),
        Inside {
            times: SHORT,
            ..Inside::default()
        },
    )
    .expect("the router starts");
    let ask = |i: u32| dad_search::route::Ask {
        input: dad_token::address::WRAPPED_SOL_MINT,
        output: many(i),
        amount: 1_000_000,
        mode: dad_venue::Mode::ExactIn,
        slippage_bps: 50,
        max_steps: 3,
        venues: dad_search::route::VenueSet::ALL,
        split: false,
        deposit: None,
        reserve_keys: 0,
        limits: dad_search::guard::Limits::DEFAULT,
        work: 1_024,
        until: None,
        sample_deep: false,
    };
    let mut scratch = dad_search::route::Scratch::new();

    // The feed says nothing yet: the gate alone holds the loaded pools.
    let (began, mut looks, mut most_trading, mut quoted, mut i) =
        (Instant::now(), 0u64, 0, 0u64, 0);
    let mut told_at = None;
    while told_at.is_none_or(|at: Instant| at.elapsed() < Duration::from_millis(500)) {
        assert!(
            began.elapsed() < Duration::from_secs(120),
            "the loaded pools are open, each behind the gate"
        );
        let pools = router.index().census().pools;
        let trading = pools.iter().filter(|p| p.status != Status::Gated).count();
        looks += 1;
        most_trading = most_trading.max(trading);
        for _ in 0..8 {
            i = (i + 1) % n;
            quoted += u64::from(router.quote(&ask(i), &mut scratch).is_ok());
        }
        if told_at.is_none() && pools.len() == n as usize {
            told_at = Some(Instant::now());
        }
    }
    eprintln!("{looks} looks while the index was told, {most_trading} pools not gated at most");
    assert_eq!(most_trading, 0, "loaded pools seen not behind the gate");
    assert_eq!(quoted, 0, "quoted from the snapshot before the feed spoke");
    assert!(all(&router, Status::Gated));

    hands.all(later_chain());
    std::thread::sleep(Duration::from_millis(500));
    assert!(all(&router, Status::Gated), "still behind the gate");
    assert!(router.ready().warming.is_some(), "the router says it warms");
    // And it is not ready: what it loaded is not read again.
    assert!(
        says(&router, Code::StoreUnread),
        "ready on unread pools: {:?}",
        router.ready()
    );
    let quoted = router.quote(&ask(0), &mut scratch);
    assert!(quoted.is_err(), "quoted from the snapshot: {quoted:?}");

    hands.node.fail_next(0);
    assert!(within(120, || all(&router, Status::Trades)), "read again");
    assert!(within(5, || router.quote(&ask(0), &mut scratch).is_ok()));
    assert!(
        within(5, || !says(&router, Code::StoreUnread)),
        "read again and still not ready: {:?}",
        router.ready()
    );
    router.stop();
}

/// A tap that counts the writes it is told of.
struct Told(std::sync::atomic::AtomicU64);

impl crate::Tap for Told {
    fn transaction(&self, _tx: &TxSeen) {}

    fn account(&self, _w: &AccountWrite) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }

    fn report(&self) -> dad_budget::PartReport {
        dad_budget::PartReport {
            name: "kit.told",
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

/// **What a snapshot loaded is no write of a tap's**: a router saved a
/// pool of the kit's vaults; the next, whose vaults module has a tap,
/// loads it on a node that fails every read and a feed that writes
/// nothing: its index opens the pool, and the tap is told of nothing
/// (red: the loaded accounts told to every follower, the tap told of the
/// pool's account as if the chain had written it). Once the node answers
/// and the feed speaks, the repair reads the pool's account again, and
/// the tap is told of that read: a tap is not left without its accounts.
#[test]
fn what_a_snapshot_loaded_is_told_to_no_tap() {
    use dad_testkit::accounts::Chain;
    use dad_testkit::vaults::VaultsSpec;
    let dir = folder("loaded-tap");
    let mut chain = Chain::new();
    VaultsSpec::canonical(coin(1), [1_000_000, 2_000_000]).put(&mut chain);
    let (router, hands) = with(kit(), kept(&dir, 0));
    let mut events = genesis();
    for (key, account) in chain.iter() {
        events.push(write(*key, account, FIRST));
    }
    events.extend(slots(FIRST + 1, FIRST + 10, |_| Vec::new()));
    hands.all(events.clone());
    settles(&router, &hands.node, 10);
    assert!(within(5, || !router.index().census().pools.is_empty()));
    router.stop();

    let tap = Arc::new(Told(Default::default()));
    let tapped = vec![
        Module::new(&KIT_CURVE),
        Module::new(&KIT_VAULTS).tap(tap.clone()),
        Module::new(&KIT_WALK),
    ];
    let (feed, hands) = hand(abilities());
    for e in &events {
        hands.node.apply(e);
    }
    hands.node.fail_next(u32::MAX);
    let router = begin(
        tapped,
        kept(&dir, 0),
        vec![Box::new(feed)],
        hands.node.clone(),
        None,
        Extras::default(),
        Inside {
            times: SHORT,
            ..Inside::default()
        },
    )
    .expect("the router starts");
    assert!(
        within(5, || !router.index().census().pools.is_empty()),
        "the loaded pool is the index's"
    );
    assert_eq!(
        tap.0.load(Ordering::Relaxed),
        0,
        "the tap was told of loaded accounts"
    );
    hands.node.fail_next(0);
    hands.all(later_chain());
    assert!(
        within(10, || tap.0.load(Ordering::Relaxed) > 0),
        "the tap was never told of its account read again"
    );
    router.stop();
}

/// A task that counts the writes it is told of, and notes the count as
/// the feed starts.
#[derive(Default)]
struct Counts {
    written: std::sync::atomic::AtomicU64,
    before_the_feed: std::sync::Mutex<Option<u64>>,
}

impl crate::ctx::Task for Arc<Counts> {
    fn written(
        &self,
        _w: &mut dad_store::Writer<'_>,
        _put: &dad_store::Put,
        _write: &AccountWrite,
    ) {
        self.written.fetch_add(1, Ordering::Relaxed);
    }

    fn feed_started(&self) {
        *self.before_the_feed.lock().unwrap() = Some(self.written.load(Ordering::Relaxed));
    }
}

/// **What a snapshot loaded is no write of a task's**: a router saved a
/// pool of the kit's vaults; the next, with a task that counts the writes
/// it is told of, loads it on a node that fails every read and a feed
/// that writes nothing: its index holds the pool, and as the feed starts,
/// which is once the index was told what was loaded, and after, the task
/// was told of nothing (red: every task told of each loaded account as if
/// the chain had written it). Once the node answers and the feed speaks,
/// the task is told of what they write.
#[test]
fn what_a_snapshot_loaded_is_told_to_no_task() {
    use dad_testkit::accounts::Chain;
    use dad_testkit::vaults::VaultsSpec;
    let dir = folder("loaded-task");
    let mut chain = Chain::new();
    VaultsSpec::canonical(coin(1), [1_000_000, 2_000_000]).put(&mut chain);
    let (router, hands) = with(kit(), kept(&dir, 0));
    let mut events = genesis();
    for (key, account) in chain.iter() {
        events.push(write(*key, account, FIRST));
    }
    events.extend(slots(FIRST + 1, FIRST + 10, |_| Vec::new()));
    hands.all(events.clone());
    settles(&router, &hands.node, 10);
    assert!(within(5, || !router.index().census().pools.is_empty()));
    router.stop();

    let counts = Arc::new(Counts::default());
    let (feed, hands) = hand(abilities());
    for e in &events {
        hands.node.apply(e);
    }
    hands.node.fail_next(u32::MAX);
    let router = begin(
        kit(),
        kept(&dir, 0),
        vec![Box::new(feed)],
        hands.node.clone(),
        None,
        Extras::default(),
        Inside {
            times: SHORT,
            tasks: vec![Box::new(counts.clone())],
            ..Inside::default()
        },
    )
    .expect("the router starts");
    let before_the_feed = || *counts.before_the_feed.lock().unwrap();
    assert!(
        within(5, || before_the_feed().is_some()),
        "the feed starts once the index was told"
    );
    assert!(
        !router.index().census().pools.is_empty(),
        "the loaded pool is the index's"
    );
    assert_eq!(
        before_the_feed(),
        Some(0),
        "the task was told of loaded accounts"
    );
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(counts.written.load(Ordering::Relaxed), 0);
    hands.node.fail_next(0);
    hands.all(later_chain());
    assert!(
        within(10, || counts.written.load(Ordering::Relaxed) > 0),
        "the task was never told of what the feed and the reads write"
    );
    router.stop();
}

/// **The deploy of `swap` is never a snapshot's**: a router restarted
/// from its file on a node that fails every read still says the config and
/// the program of `swap` unread: what the deploy follows is read, never
/// loaded (red where the node answers the deploy: neither is said).
#[test]
fn the_deploy_is_never_a_snapshots() {
    let dir = folder("loaded-deploy");
    let (router, hands) = with(kit(), kept(&dir, 0));
    hands.all(saved_chain());
    settles(&router, &hands.node, 10);
    router.stop();
    let (feed, hands) = hand(abilities());
    hands.node.fail_next(u32::MAX);
    let router = begin(
        kit(),
        kept(&dir, 0),
        vec![Box::new(feed)],
        hands.node.clone(),
        None,
        Extras::default(),
        Inside {
            times: SHORT,
            ..Inside::default()
        },
    )
    .expect("the router starts");
    hands.all(later_chain());
    std::thread::sleep(Duration::from_millis(800));
    let r = reds(&router.ready());
    for code in [Code::SwapConfigUnusable, Code::SwapProgramUnverified] {
        assert!(r.contains(&code), "{code:?} not said: {r:?}");
    }
    router.stop();
}
