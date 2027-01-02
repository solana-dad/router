//! **The cold path**, held on a router of the kit's made-up venues, a
//! node that answers from a made-up chain (counting its calls, gated and
//! made to fail at will) and writes pushed into the writer's queue:
//!
//! - a pool not in memory, which the store forgot, is read in one call
//!   with the accounts its note names and its coin's derived pools, of
//!   one slot, admitted, and answered at the slot read; the
//!   next quote reads nothing; the same from a directory on disk after a
//!   restart;
//! - one flight a mint: a second request waits for the first's read;
//! - a read that fails is no answer: nothing is kept absent, and the
//!   request is told it is being read, never that there is no route;
//! - a request dropped mid-read gives back its flight and its read;
//! - a quote with a route in memory is answered at once, as memory says
//!   it, with no read, no plan and no word of the writer awaited,
//!   whatever its coin misses (a pool it derives, a pool the directory
//!   lists, the pool of the ask's own pair): the fetch runs behind it, a
//!   pool's vaults asked for in one call, and the next ask quotes on what
//!   it brought; counted `behind` only once its plan named something,
//!   `empty` where it named nothing;
//! - a build never takes that answer: it waits for the read and pays what
//!   the read brings, and where its wait stops before the read lands it
//!   is answered `fetching`, never memory's route;
//! - a decline on memory alone, while a mint was not looked for in full,
//!   waits for the read, and is answered `fetching`, never the decline,
//!   where the wait stops before the read lands;
//! - fetches behind answers hold at most half the flights: a request that
//!   needs a read finds one;
//! - where a coin's pools could be and are not is not in the snapshot:
//!   after a restart the coin's first request reads it again, once, and a
//!   write of the account lets it go;
//! - an absence `cold.absent` kept from before a hole is read again
//!   once the hole is repaired: a pool created in it is found;
//! - a pool the index lists that misses accounts is asked for all its
//!   own account names, in one call;
//! - with no folder, a pool forgotten is found through `cold.notes`, and
//!   once its note went too the coin is being discovered, not "no route".

use std::future::Future;
use std::path::PathBuf;
use std::pin::{pin, Pin};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};

use dad_budget::{Bound, Ledger, Limit, PartSpec, Tier, GIB};
use dad_cold::disk::{self, DiskDirectory, FOLDER, RECENT};
use dad_cold::{Directory, PoolNote};
use dad_ingest::{AccountWrite, Event, Gap, GapCause, WriteOrder};
use dad_search::guard::Limits;
use dad_search::market::{Looked, Market};
use dad_search::route::{Answer, Ask, Buildable, NoAnswer, Route, Shape, VenueSet};
use dad_source::{Abilities, Blockhash, Lane, Read, ReadError, Reader, Reading, ScanFilter};
use dad_store::Got;
use dad_testkit::accounts::{account, address, Chain, Mint};
use dad_testkit::curve::{curve_of, CurveSpec};
use dad_testkit::vaults::{canonical, VaultsSpec};
use dad_testkit::{KIT_CURVE, KIT_VAULTS, KIT_WALK};
use dad_token::address::{CLOCK_SYSVAR, WRAPPED_SOL_MINT};
use dad_venue::{Account, Accounts, Address, Held, Mode, Venue};

use crate::quote::{Facts, Kind};
use crate::start::{begin, Inside};
use crate::{Extras, Module, Router, Settings};

const SYSVAR: Address = Address::from_str_const("Sysvar1111111111111111111111111111111111111");
pub(crate) const USD: Address = address("cold usd");
const COIN: Address = address("cold coin");
/// The slot the node reads at: later than anything the queue wrote.
pub(crate) const NODE_SLOT: u64 = 5_000;
/// The state tier of a router made to forget: the least a router starts
/// with (the ring of ages at its most and a mebibyte), and room for some
/// hundreds of pools, of a budget of 2 GiB, whose half a percent of notes
/// in memory (`cold.recent`) holds every pool the fill makes it forget.
const STATE: u64 = dad_store::STATE_LEAST + (1 << 20);
/// Pools of other coins that make it forget the least fresh, four a
/// slot.
const FILL: u64 = 12_000;

/// A build that takes every route.
pub(crate) struct Builds;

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

/// **A node**: what its chain holds at its slot ([`NODE_SLOT`] until a
/// test moves it), each call counted with its keys; behind a gate while
/// it is shut, failing while told to.
struct Node {
    chain: Mutex<Chain>,
    slot: AtomicU64,
    calls: Mutex<Vec<Vec<Address>>>,
    /// The lane of each call counted.
    lanes: Mutex<Vec<Lane>>,
    shut: Mutex<(bool, Vec<Waker>)>,
    /// Whether the background lane's calls are held, as a pacer that
    /// gives way to immediate calls holds them.
    slow_background: AtomicBool,
    /// Whether the immediate lane's calls are refused at once, as a
    /// pacer with no call left to lend refuses them.
    busy: AtomicBool,
    fail: AtomicBool,
    answered: AtomicU64,
    /// Reads dropped before their answer: their pacer debt given back.
    dropped: AtomicU64,
    /// What the router's own tasks read: the `Clock`, the `Rent`, the
    /// deploy of the `swap` program, the kit's venues' programs and the
    /// token programs.
    own: Vec<Address>,
    /// Where set, its slot is one below the store's copy of this account:
    /// a node one slot behind the feed's newest write of it.
    behind_of: OnceLock<(Arc<dad_store::Store>, Address)>,
    /// Accounts made at a slot: not on chain at the node below it.
    born: Mutex<Vec<(Address, u64)>>,
    /// Whether it gives a block's writes ([`with_blocks`]): each slot's
    /// keys as `block_writes` holds them, none where it holds nothing.
    blocks: bool,
    block_writes: Mutex<std::collections::BTreeMap<u64, Vec<Address>>>,
}

std::thread_local! {
    /// Whether a node made on this thread gives a block's writes.
    static BLOCKS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// **`f`, its nodes giving a block's writes**: a hole short enough is then
/// repaired by its blocks, and an account no block of it wrote is not
/// read again.
fn with_blocks<T>(f: impl FnOnce() -> T) -> T {
    BLOCKS.set(true);
    let made = f();
    BLOCKS.set(false);
    made
}

impl Node {
    fn new(chain: Chain) -> Arc<Node> {
        Arc::new(Node {
            chain: Mutex::new(chain),
            slot: AtomicU64::new(NODE_SLOT),
            calls: Mutex::new(Vec::new()),
            lanes: Mutex::new(Vec::new()),
            shut: Mutex::new((false, Vec::new())),
            slow_background: AtomicBool::new(false),
            busy: AtomicBool::new(false),
            fail: AtomicBool::new(false),
            answered: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            own: own(),
            behind_of: OnceLock::new(),
            born: Mutex::new(Vec::new()),
            blocks: BLOCKS.get(),
            block_writes: Mutex::new(std::collections::BTreeMap::new()),
        })
    }

    /// The slot it reads at now.
    fn slot_now(&self) -> u64 {
        let slot = self.slot.load(Ordering::Relaxed);
        match self.behind_of.get() {
            Some((store, key)) => match store.get(key) {
                Got::Present(_, at, _) => at.saturating_sub(1),
                _ => slot,
            },
            None => slot,
        }
    }

    fn calls(&self) -> Vec<Vec<Address>> {
        self.calls.lock().unwrap().clone()
    }

    /// The calls on the immediate lane: those of a request that waits
    /// for its read, never those behind the requests.
    fn immediate(&self) -> Vec<Vec<Address>> {
        let calls = self.calls.lock().unwrap();
        let lanes = self.lanes.lock().unwrap();
        calls
            .iter()
            .zip(lanes.iter())
            .filter(|(_, lane)| **lane == Lane::Immediate)
            .map(|(call, _)| call.clone())
            .collect()
    }

    fn shut(&self, shut: bool) {
        let mut gate = self.shut.lock().unwrap();
        gate.0 = shut;
        if !shut {
            gate.1.drain(..).for_each(Waker::wake);
        }
    }
}

/// The keys the router's own tasks read, beside the cold path's.
pub(crate) fn own() -> Vec<Address> {
    let mut own = vec![CLOCK_SYSVAR, dad_token::address::RENT_SYSVAR];
    own.extend(
        dad_testkit::deploy::Deploy::reference()
            .reads(1)
            .into_iter()
            .map(|r| r.key),
    );
    own.extend(
        kit()
            .iter()
            .filter_map(|m| dad_verify::image::program_data(&m.venue().info().program)),
    );
    own.extend(dad_verify::image::program_data(&CONFIGURED_PROGRAM));
    // The token programs, which the guard follows as it follows the
    // venues'.
    own.extend(
        dad_verify::TOKEN_BUILDS
            .iter()
            .filter_map(|b| dad_verify::image::program_data(&b.program)),
    );
    own
}

/// Counts a read dropped before its answer.
struct Dropped<'a>(&'a AtomicU64, bool);

impl Drop for Dropped<'_> {
    fn drop(&mut self) {
        if self.1 {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
}

fn none<'a, T: Send + 'a>() -> Reading<'a, T> {
    Box::pin(async { Err(ReadError::NotOffered) })
}

impl Reader for Node {
    fn abilities(&self) -> Abilities {
        Abilities {
            blocks: self.blocks,
            ..Abilities::baseline()
        }
    }

    /// What the router's own tasks read ([`own`]) is answered at once,
    /// from the chain, and neither counted, shut nor failed: the calls
    /// counted are the cold path's.
    fn accounts<'a>(&'a self, keys: &'a [Address], lane: Lane) -> Reading<'a, Vec<Read>> {
        let sysvars = keys.iter().all(|k| self.own.contains(k));
        if !sysvars {
            // One lock over both: the lane of a call is at its place.
            let mut calls = self.calls.lock().unwrap();
            calls.push(keys.to_vec());
            self.lanes.lock().unwrap().push(lane);
        }
        if !sysvars && lane == Lane::Immediate && self.busy.load(Ordering::Relaxed) {
            return Box::pin(async { Err(ReadError::Busy) });
        }
        Box::pin(async move {
            let mut armed = Dropped(&self.dropped, !sysvars);
            std::future::poll_fn(|cx| {
                let mut gate = self.shut.lock().unwrap();
                let held = gate.0
                    || (lane == Lane::Background && self.slow_background.load(Ordering::Relaxed));
                if sysvars || !held {
                    return Poll::Ready(());
                }
                gate.1.push(cx.waker().clone());
                Poll::Pending
            })
            .await;
            armed.1 = false;
            if !sysvars {
                self.answered.fetch_add(1, Ordering::Relaxed);
                if self.fail.load(Ordering::Relaxed) {
                    return Err(ReadError::Transient("the node failed".to_string()));
                }
            }
            let chain = self.chain.lock().unwrap();
            let slot = self.slot_now();
            let born = self.born.lock().unwrap();
            let made = |key: &Address| !born.iter().any(|(k, at)| k == key && *at > slot);
            Ok(keys
                .iter()
                .map(|key| Read {
                    key: *key,
                    slot,
                    account: match Accounts::get(&*chain, key) {
                        Held::Present(a) if made(key) => Some(a),
                        _ => None,
                    },
                })
                .collect())
        })
    }

    fn block_writes<'a>(&'a self, slot: u64) -> Reading<'a, Option<Vec<Address>>> {
        if !self.blocks {
            return none();
        }
        let keys = self.block_writes.lock().unwrap().get(&slot).cloned();
        Box::pin(async move { Ok(Some(keys.unwrap_or_default())) })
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

/// The time a test waits for what must come at last, however slowly the
/// machine runs it: only what never comes takes so long.
const AT_LAST: Duration = Duration::from_secs(60);

/// Runs `f` on this thread to its end, or for `most`: its output, or
/// `None` if it was still pending then.
fn block_within<F: Future>(f: F, most: Duration) -> Option<F::Output> {
    let began = Instant::now();
    let mut f = pin!(f);
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    loop {
        if let Poll::Ready(out) = f.as_mut().poll(&mut cx) {
            return Some(out);
        }
        if began.elapsed() >= most {
            return None;
        }
        std::thread::park_timeout(Duration::from_millis(20));
    }
}

/// Wakes the thread that polls.
struct Unpark(std::thread::Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// Runs `f` to its end on this thread, for [`AT_LAST`] at most: a
/// request that never ends fails there instead of holding the test.
pub(crate) fn block_on<F: Future>(f: F) -> F::Output {
    block_within(f, AT_LAST).expect("ended within AT_LAST")
}

/// **This thread's time on a core, and kept off one while it could run**
/// (`schedstat` of `/proc/thread-self`), and when it was read; `None`
/// where the kernel keeps no such times: not Linux, the file missing, or
/// all its times zero.
fn thread_times() -> Option<(Duration, Duration, Instant)> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let stat = std::fs::read_to_string("/proc/thread-self/schedstat").ok()?;
    let at = Instant::now();
    let times: Vec<u64> = stat
        .split_whitespace()
        .map(|n| n.parse().ok())
        .collect::<Option<_>>()?;
    let (on, off) = (*times.first()?, *times.get(1)?);
    if times.iter().all(|&t| t == 0) {
        return None;
    }
    Some((Duration::from_nanos(on), Duration::from_nanos(off), at))
}

/// **`f` run on this thread, and what it took of it**: its time on a
/// core, and its sleep of its own (waiting for a lock, a disk, a timer),
/// which is the rest of its time less what a busy machine kept it off its
/// cores; `None` where the kernel keeps no such times.
fn run_counted<T>(f: impl FnOnce() -> T) -> (T, Option<(Duration, Duration)>) {
    let before = thread_times();
    let out = f();
    let took = before
        .zip(thread_times())
        .map(|((on, off, at), (on2, off2, at2))| {
            let (on, off) = (on2.saturating_sub(on), off2.saturating_sub(off));
            (on, at2.duration_since(at).saturating_sub(on + off))
        });
    (out, took)
}

/// The time between two looks of a wait.
const LOOK: Duration = Duration::from_millis(2);

/// Whether `until` holds within [`AT_LAST`], looked at every [`LOOK`]: a
/// wait for one event (a call to the node, a fetch landed), which comes
/// at last however slowly the machine runs, and a defect that keeps it
/// from coming is red at [`AT_LAST`].
pub(crate) fn at_last(until: impl Fn() -> bool) -> bool {
    let began = Instant::now();
    while !until() {
        if began.elapsed() >= AT_LAST {
            return false;
        }
        std::thread::sleep(LOOK);
    }
    true
}

std::thread_local! {
    /// The last write [`push`] put in a queue from this thread: its key
    /// and slot, and whether a [`wait`] saw it applied.
    static PUSHED: std::cell::Cell<Option<(Address, u64, bool)>> =
        const { std::cell::Cell::new(None) };
}

/// Whether the writer applied the last write this thread pushed (or none
/// was pushed): it is held at its slot. The queue is applied in order,
/// so all pushed before it are applied too.
fn pushed_applied(router: &Router) -> bool {
    let Some((key, slot, seen)) = PUSHED.get() else {
        return true;
    };
    let applied = seen || matches!(router.store().get(&key), Got::Present(_, at, _) if at == slot);
    if applied && !seen {
        PUSHED.set(Some((key, slot, true)));
    }
    applied
}

/// How long a [`wait`] lasts at most, the writer done or not.
const WAIT_MOST: Duration = Duration::from_secs(600);

/// `until` of the router, waited for while the writer applies what this
/// thread pushed, and [`AT_LAST`] more once it did: a writer that
/// applies tens of thousands of pools on a loaded machine takes its time
/// and is still at work, and once all is applied what `until` waits for
/// comes at last or never. The writer's progress is seen in the last
/// write pushed, held at its slot, and not in the store's count of
/// writes, which the router's own tasks move with nothing pushed. Where
/// that write is never seen held (a write the store does not keep at its
/// slot, or one let go before a look), the wait gives up at [`WAIT_MOST`]:
/// far past what the largest fill here takes on a loaded machine.
pub(crate) fn wait(router: &Router, until: impl Fn(&Router) -> bool) -> bool {
    let began = Instant::now();
    let mut applied = None;
    while !until(router) {
        if applied.is_none() && pushed_applied(router) {
            applied = Some(Instant::now());
        }
        if applied.is_some_and(|at| at.elapsed() >= AT_LAST) || began.elapsed() >= WAIT_MOST {
            return false;
        }
        std::thread::sleep(LOOK);
    }
    true
}

/// The `Clock` sysvar at `slot`.
pub(crate) fn clock(slot: u64) -> Account {
    let mut bytes = vec![0u8; 40];
    bytes[..8].copy_from_slice(&slot.to_le_bytes());
    bytes[16..24].copy_from_slice(&dad_testkit::CLOCK.epoch.to_le_bytes());
    bytes[32..40].copy_from_slice(&dad_testkit::CLOCK.unix_timestamp.to_le_bytes());
    account(SYSVAR, bytes, 1)
}

/// Pushes the accounts at `keys` of `chain` into the router's queue at
/// `slot`, in their order, as a feed that names no transaction does.
pub(crate) fn push(router: &Router, chain: &Chain, keys: &[Address], slot: u64) {
    let mut queue = router.ctx.queue.lock().unwrap();
    for key in keys {
        let Held::Present(a) = Accounts::get(chain, key) else {
            panic!("{key} is not on the chain");
        };
        let write = AccountWrite {
            key: *key,
            owner: a.owner,
            lamports: a.lamports,
            data: a.data,
            slot,
            order: WriteOrder::UNKNOWN,
            cause: None,
        };
        let _ = dad_source::Sink::push(&mut *queue, Event::Account(write));
        PUSHED.set(Some((*key, slot, false)));
    }
}

/// The keys of a pool of the kit's vaults, in the order a feed writes
/// them: the pool, then its vaults and mints, which it wants once opened.
pub(crate) fn keys_of(spec: &VaultsSpec) -> Vec<Address> {
    vec![
        spec.key,
        spec.state.base_vault,
        spec.state.quote_vault,
        spec.state.base,
        spec.state.quote,
    ]
}

/// What a test's router runs on.
struct World {
    router: Router,
    node: Arc<Node>,
    chain: Chain,
    /// The hubs' pool.
    hub: VaultsSpec,
    /// The pool of the coin no venue derives: noted in the directory.
    pool: VaultsSpec,
}

pub(crate) fn kit() -> Vec<Module> {
    vec![
        Module::new(&KIT_CURVE),
        Module::new(&KIT_VAULTS),
        Module::new(&KIT_WALK),
    ]
}

/// The hubs' pool, and the coin's pool no venue derives, on one chain;
/// a router of `settings` whose state tier takes `state` bytes where
/// given, its directory `dir` where given; the hubs' pool and the clock
/// written at slot 10.
fn world(settings: Settings, state: Option<u64>, dir: Option<Box<dyn Directory>>) -> World {
    world_of(settings, state, dir, dad_index::FORGOT)
}

/// [`world`], its index keeping the addresses of `forgot` pools forgotten
/// at most.
fn world_of(
    settings: Settings,
    state: Option<u64>,
    dir: Option<Box<dyn Directory>>,
    forgot: usize,
) -> World {
    world_with(kit(), settings, state, dir, forgot)
}

/// [`world_of`] on the modules `modules`.
fn world_with(
    modules: Vec<Module>,
    mut settings: Settings,
    state: Option<u64>,
    dir: Option<Box<dyn Directory>>,
    forgot: usize,
) -> World {
    // The kit's modules name no build of their programs: unverified
    // for good, they are quoted as an operator's `warn` has them.
    settings.verify.on_unverified = crate::settings::OnUnverified::Warn;
    let mut chain = Chain::new();
    chain
        .put(WRAPPED_SOL_MINT, Mint::spl(9).account())
        .put(USD, Mint::spl(6).account())
        .put(CLOCK_SYSVAR, clock(10));
    let hub = VaultsSpec::new(
        address("cold hub pool"),
        WRAPPED_SOL_MINT,
        USD,
        [1 << 40, 1 << 40],
    );
    hub.put(&mut chain);
    let pool = VaultsSpec::new(
        address("cold coin pool"),
        COIN,
        WRAPPED_SOL_MINT,
        [1 << 32, 1 << 32],
    );
    pool.put(&mut chain);
    let mut extras = Extras::default();
    if let Some(state) = state {
        settings.memory.max_gb = Limit::from_bytes(2 * GIB);
        // A router of the same parts, the directory given or not.
        let given = dir.is_some().then(|| {
            let (ledger, ids) = Ledger::new(None, &[dad_cold::memory::PART]).unwrap();
            Box::new(dad_cold::memory::MemoryDirectory::new(
                Arc::new(ledger),
                ids[0],
            )) as Box<dyn Directory>
        });
        let probe = begin(
            modules.clone(),
            settings.clone(),
            Vec::new(),
            Node::new(Chain::new()),
            given,
            Extras::default(),
            Inside::default(),
        )
        .expect("starts");
        let bound = probe.ledger().report().memory.state_bound;
        probe.stop();
        extras.parts.push(PartSpec {
            name: "test.filler",
            tier: Tier::Fixed,
            bound: Bound::Bytes(bound - state),
        });
    }
    let node = Node::new(chain.clone());
    let router = begin(
        modules,
        settings,
        Vec::new(),
        node.clone(),
        dir,
        extras,
        Inside {
            forgot,
            ..Inside::default()
        },
    )
    .expect("starts");
    let _ = router.ctx.tasks.cold.builds.set(Box::new(Builds));
    let w = World {
        router,
        node,
        chain,
        hub,
        pool,
    };
    // The reader behind the requests off until the hubs' pool is held: on
    // a busy machine it read the mints between the pool's write and
    // theirs, one call more than a test counts, at the node's slot, past
    // every slot a test then writes at.
    behind(&w, false);
    push(&w.router, &w.chain, &[CLOCK_SYSVAR], 10);
    push(&w.router, &w.chain, &keys_of(&w.hub), 10);
    assert!(
        wait(&w.router, |r| matches!(
            r.store().get(&USD),
            Got::Present(..)
        )),
        "the hubs' pool and its mints held: {:?} {:?}",
        w.router.store().get(&w.hub.key),
        w.router.ledger().report()
    );
    behind(&w, true);
    w
}

/// **The reader behind the requests off**, for a test whose proof the
/// reader changes, not its counts: a test that counts a request's calls
/// counts those of the immediate lane ([`Node::immediate`]), and one that
/// counts a fetch behind an answer, the calls that name what it reads.
/// Where it is used, the test says why.
fn behind_off(w: &World) {
    behind(w, false);
}

/// The reader behind the requests, `on` or off.
fn behind(w: &World, on: bool) {
    let off = &w.router.ctx.tasks.cold.behind_off;
    off.store(!on, Ordering::Relaxed);
}

/// An exact-in quote of a hundredth of a SOL for the coin.
pub(crate) fn ask() -> Ask {
    Ask {
        input: WRAPPED_SOL_MINT,
        output: COIN,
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

pub(crate) fn pools(answer: &Answer) -> Vec<Address> {
    answer.routes[0].steps.iter().map(|s| s.pool).collect()
}

/// The note of the coin's pool, as the index writes one.
fn note(pool: &VaultsSpec, slot: u64) -> PoolNote {
    PoolNote::new(
        pool.key,
        KIT_VAULTS.info().id,
        [pool.state.base, pool.state.quote],
        [pool.state.base_vault, pool.state.quote_vault],
        slot,
    )
}

/// A folder of the build's own, made empty.
fn folder(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/test-state/cold")
        .join(name);
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    path
}

/// The pools the coin derives on the kit's venues.
fn derived() -> Vec<Address> {
    derived_of(&COIN)
}

/// The pools `coin` derives on the kit's venues.
fn derived_of(coin: &Address) -> Vec<Address> {
    let mut out = vec![
        curve_of(coin).unwrap(),
        canonical(coin, &WRAPPED_SOL_MINT).unwrap(),
    ];
    out.extend(KIT_WALK.derive(coin).iter().map(|c| c.pool));
    out
}

/// Fills the store with `n` pools of other coins, four a slot, at slots
/// from `from`: what makes it forget the least fresh. The hubs' pool and
/// its mints are written again after them, as a feed writes them at every
/// slot.
fn fill(w: &World, n: u64, from: u64) {
    let mut chain = Chain::new();
    for i in 0..n {
        let other = address(&format!("cold filler coin {from} {i}"));
        let spec = VaultsSpec::new(
            address(&format!("cold filler pool {from} {i}")),
            other,
            USD,
            [1 << 30, 1 << 30],
        );
        spec.put(&mut chain);
        push(&w.router, &chain, &keys_of(&spec), from + i / 4);
    }
    let last = from + n / 4;
    push(&w.router, &w.chain, &keys_of(&w.hub), last);
    let usd = w.hub.state.quote_vault;
    assert!(
        wait(
            &w.router,
            |r| matches!(r.store().get(&usd), Got::Present(_, slot, _) if slot == last)
        ),
        "the hubs' pool written again"
    );
}

/// **A pool the store forgot is read in one call and answered at the
/// slot read.** The coin's pool, written at slot 20, is forgotten as
/// fifty pools of other coins come (its note written when it left); the
/// quote reads, in one call, the pool and its two vaults with the coin's
/// derived pools and its mint (what a quote reads together is of one
/// slot), and is answered through the pool at the node's slot. A
/// second quote reads nothing. With the directory on disk, a router
/// started again on the same folder finds the pool the same way (the
/// same pools after a restart).
///
/// Red (a note's accounts left to the pool's open to name): three
/// calls, the pool's two vaults each read apart.
#[test]
fn a_pool_the_store_forgot_is_read_in_one_call_and_answered_at_the_slot_read() {
    let root = folder("forgot");
    let mut settings = patient();
    settings.state.dir = Some(root.clone());
    let w = world(settings.clone(), Some(STATE), None);
    // The reader behind the requests off: on a busy machine it reads what
    // the pool misses, between the pool's own write and its accounts', at
    // the node's slot, past the fill's, and the store never forgets it.
    behind_off(&w);
    push(&w.router, &w.chain, &keys_of(&w.pool), 20);
    fill(&w, FILL, 1_000);
    assert!(
        wait(&w.router, |r| matches!(
            r.store().get(&w.pool.key),
            Got::NotHeld
        )),
        "the store forgot the coin's pool"
    );
    let index = w.router.index().clone();
    assert!(
        wait(&w.router, |_| index
            .mint(&COIN)
            .is_some_and(|m| !index.is_listed(m))),
        "its coin is not listed"
    );
    let answer = block_on(w.router.quote_cold(&ask())).expect("priced");
    assert_eq!(pools(&answer), [w.pool.key]);
    assert_eq!(
        answer.routes[0].steps[0].state_slot, NODE_SLOT,
        "at the slot read"
    );
    let calls = w.node.immediate();
    assert_eq!(calls.len(), 1, "one call: {calls:?}");
    for key in keys_of(&w.pool).into_iter().take(3).chain(derived()) {
        assert!(calls[0].contains(&key), "{key} read in the call");
    }
    let again = block_on(w.router.quote_cold(&ask())).expect("priced");
    assert_eq!(pools(&again), [w.pool.key]);
    assert_eq!(w.node.immediate().len(), 1, "from memory");
    w.router.stop();

    // Started again on the same folder, with nothing in memory: the
    // snapshot of the store let go, the directory kept.
    let _ = std::fs::remove_file(root.join("snapshot"));
    let _ = std::fs::remove_file(root.join("snapshot.prev"));
    let w = world(settings, None, None);
    let answer = block_on(w.router.quote_cold(&ask())).expect("priced after a restart");
    assert_eq!(pools(&answer), [w.pool.key]);
    assert_eq!(w.node.calls().len(), 1);
    w.router.stop();
}

/// A directory in memory holding the note of `pool`, shared with the
/// test.
struct Shared(Arc<dyn Directory>);

impl Directory for Shared {
    fn pools_of(
        &self,
        mint: &Address,
        pair: Option<&Address>,
        out: &mut Vec<PoolNote>,
    ) -> Result<(), dad_cold::DirectoryError> {
        self.0.pools_of(mint, pair, out)
    }
    fn note(&self, n: &PoolNote) -> Result<(), dad_cold::DirectoryError> {
        self.0.note(n)
    }
    fn pools_of_whole(
        &self,
        mint: &Address,
        out: &mut Vec<PoolNote>,
    ) -> Result<bool, dad_cold::DirectoryError> {
        self.0.pools_of_whole(mint, out)
    }
    fn forget(&self, pool: &Address) -> Result<(), dad_cold::DirectoryError> {
        self.0.forget(pool)
    }
    fn stats(&self) -> dad_cold::DirectoryStats {
        self.0.stats()
    }
}

/// **A directory in memory a test turns**: made to fail, or to answer
/// not whole, and saying which mints it was asked for.
struct Knobs {
    inner: dad_cold::memory::MemoryDirectory,
    fail: AtomicBool,
    partial: AtomicBool,
    asked: Mutex<Vec<Address>>,
}

impl Knobs {
    fn new() -> Arc<Knobs> {
        let (ledger, ids) = Ledger::new(None, &[dad_cold::memory::PART]).unwrap();
        Arc::new(Knobs {
            inner: dad_cold::memory::MemoryDirectory::new(Arc::new(ledger), ids[0]),
            fail: AtomicBool::new(false),
            partial: AtomicBool::new(false),
            asked: Mutex::new(Vec::new()),
        })
    }

    fn asked(&self, mint: &Address) -> Result<(), dad_cold::DirectoryError> {
        self.asked.lock().unwrap().push(*mint);
        if self.fail.load(Ordering::Relaxed) {
            return Err(dad_cold::DirectoryError::Failed(
                "turned to fail".to_string(),
            ));
        }
        Ok(())
    }
}

struct Turned(Arc<Knobs>);

impl Directory for Turned {
    fn pools_of(
        &self,
        mint: &Address,
        pair: Option<&Address>,
        out: &mut Vec<PoolNote>,
    ) -> Result<(), dad_cold::DirectoryError> {
        self.0.asked(mint)?;
        self.0.inner.pools_of(mint, pair, out)
    }
    fn pools_of_whole(
        &self,
        mint: &Address,
        out: &mut Vec<PoolNote>,
    ) -> Result<bool, dad_cold::DirectoryError> {
        self.0.asked(mint)?;
        let whole = self.0.inner.pools_of_whole(mint, out)?;
        Ok(whole && !self.0.partial.load(Ordering::Relaxed))
    }
    fn note(&self, n: &PoolNote) -> Result<(), dad_cold::DirectoryError> {
        self.0.inner.note(n)
    }
    fn forget(&self, pool: &Address) -> Result<(), dad_cold::DirectoryError> {
        self.0.inner.forget(pool)
    }
    fn stats(&self) -> dad_cold::DirectoryStats {
        self.0.inner.stats()
    }
}

/// A router whose directory notes the coin's pool, which memory does not
/// hold.
fn noted() -> World {
    let (ledger, ids) = Ledger::new(None, &[dad_cold::memory::PART]).unwrap();
    let dir = Arc::new(dad_cold::memory::MemoryDirectory::new(
        Arc::new(ledger),
        ids[0],
    ));
    let world = world(
        Settings::default(),
        None,
        Some(Box::new(Shared(dir.clone()))),
    );
    dir.note(&note(&world.pool, 5)).unwrap();
    world
}

/// **A coin traded only against another coin is quoted through that
/// coin's pools on the first request.** The directory notes the coin's
/// pool, which pairs it with a mint that is no hub, and that mint's pool
/// with USD; memory holds neither. The request reads the coin's pool,
/// then, as it pairs the coin with no hub, the other mint's pools, and is
/// priced through the hubs' pool, the other mint's and the coin's: three
/// steps.
///
/// Red (only the ask's coins read): no route, the middle pool never read.
#[test]
fn a_coin_paired_only_with_another_coin_is_routed_through_that_coins_pools() {
    let (ledger, ids) = Ledger::new(None, &[dad_cold::memory::PART]).unwrap();
    let dir = Arc::new(dad_cold::memory::MemoryDirectory::new(
        Arc::new(ledger),
        ids[0],
    ));
    // USD a core hub, as USDC is.
    let mut settings = Settings::default();
    settings.route.hubs.insert(1, USD);
    let w = world(settings, None, Some(Box::new(Shared(dir.clone()))));
    let middle = address("cold middle mint");
    let paired = VaultsSpec::new(
        address("cold coin middle pool"),
        COIN,
        middle,
        [1 << 36, 1 << 36],
    );
    let across = VaultsSpec::new(
        address("cold middle usd pool"),
        middle,
        USD,
        [1 << 40, 1 << 40],
    );
    {
        let mut chain = w.node.chain.lock().unwrap();
        chain.put(middle, Mint::spl(6).account());
        paired.put(&mut chain);
        across.put(&mut chain);
    }
    dir.note(&note(&paired, 5)).unwrap();
    dir.note(&note(&across, 5)).unwrap();
    let answer = block_on(w.router.cold(&ask(), Facts::default(), Kind::Build))
        .expect("priced through the middle mint");
    assert_eq!(pools(&answer), [w.hub.key, across.key, paired.key]);
    w.router.stop();
}

/// **A coin with a pool of a hub is quoted through another coin's pools
/// too, where they pay more.** The directory notes the coin's pool with
/// SOL, shallow, its pool with a mint that is no hub, deep, and that
/// mint's pool with USD; memory holds none. The request reads the coin's
/// pools, then, though one pairs the coin with a hub, the other mint's
/// pools, and is priced through the hubs' pool, the other mint's and the
/// coin's: three steps that pay more than the hub's own pool of the coin,
/// as a router that holds every pool quotes it.
///
/// Red (only a coin with no hub pool reads across): the coin's SOL pool,
/// the middle pool never read.
#[test]
fn a_coin_with_a_hub_pool_is_routed_through_another_coins_pools_that_pay_more() {
    let (ledger, ids) = Ledger::new(None, &[dad_cold::memory::PART]).unwrap();
    let dir = Arc::new(dad_cold::memory::MemoryDirectory::new(
        Arc::new(ledger),
        ids[0],
    ));
    // USD a core hub, as USDC is.
    let mut settings = Settings::default();
    settings.route.hubs.insert(1, USD);
    let w = world(settings, None, Some(Box::new(Shared(dir.clone()))));
    let middle = address("cold middle mint");
    // 10_000_000 of SOL in moves this pool by about 4%.
    let shallow = VaultsSpec::new(
        address("cold coin shallow sol pool"),
        COIN,
        WRAPPED_SOL_MINT,
        [1 << 28, 1 << 28],
    );
    let paired = VaultsSpec::new(
        address("cold coin middle pool"),
        COIN,
        middle,
        [1 << 40, 1 << 40],
    );
    let across = VaultsSpec::new(
        address("cold middle usd pool"),
        middle,
        USD,
        [1 << 40, 1 << 40],
    );
    {
        let mut chain = w.node.chain.lock().unwrap();
        chain.put(middle, Mint::spl(6).account());
        for pool in [&shallow, &paired, &across] {
            pool.put(&mut chain);
        }
    }
    for pool in [&shallow, &paired, &across] {
        dir.note(&note(pool, 5)).unwrap();
    }
    let answer = block_on(w.router.cold(&ask(), Facts::default(), Kind::Build)).expect("priced");
    assert_eq!(pools(&answer), [w.hub.key, across.key, paired.key]);
    // What the hub's own pool of the coin pays, the middle left out.
    let mut direct = ask();
    direct.max_steps = 1;
    let alone = block_on(w.router.cold(&direct, Facts::default(), Kind::Build))
        .expect("the coin's SOL pool");
    assert_eq!(pools(&alone), [shallow.key]);
    assert!(
        answer.amount_out > alone.amount_out,
        "{} {}",
        answer.amount_out,
        alone.amount_out
    );
    w.router.stop();
}

/// **A coin is quoted through the fifth coin across its pools, where it
/// pays most.** As above, but the coin has five pools with mints that are
/// no hub, each with a pool with USD, all only in the directory. The four
/// deepest towards the coin pay half on their USD pool; the fifth, the
/// shallowest, pays the price. The request reads every mint across the
/// coin's pools, not the four deepest, and is priced through the fifth.
///
/// Red (four mints across a fetch at most): the coin's SOL pool, the
/// fifth middle never read.
#[test]
fn a_coin_is_routed_through_the_fifth_coin_across_its_pools() {
    let (ledger, ids) = Ledger::new(None, &[dad_cold::memory::PART]).unwrap();
    let dir = Arc::new(dad_cold::memory::MemoryDirectory::new(
        Arc::new(ledger),
        ids[0],
    ));
    let mut settings = Settings::default();
    settings.route.hubs.insert(1, USD);
    let w = world(settings, None, Some(Box::new(Shared(dir.clone()))));
    let shallow = VaultsSpec::new(
        address("cold five coin shallow sol pool"),
        COIN,
        WRAPPED_SOL_MINT,
        [1 << 28, 1 << 28],
    );
    let mut specs = vec![shallow];
    let mut best = None;
    for at in 0..5u64 {
        let middle = address(&format!("cold five middle {at}"));
        // The four first deep towards the coin, half a mint for a USD; the
        // fifth shallower, at the price.
        let (towards_coin, middle_per_usd) = if at < 4 {
            (1 << 40, 1 << 39)
        } else {
            (1 << 36, 1 << 40)
        };
        let paired = VaultsSpec::new(
            address(&format!("cold five coin pool {at}")),
            COIN,
            middle,
            [towards_coin, towards_coin],
        );
        let across = VaultsSpec::new(
            address(&format!("cold five usd pool {at}")),
            middle,
            USD,
            [middle_per_usd, 1 << 40],
        );
        w.node
            .chain
            .lock()
            .unwrap()
            .put(middle, Mint::spl(6).account());
        if at == 4 {
            best = Some((paired.key, across.key));
        }
        specs.push(paired);
        specs.push(across);
    }
    {
        let mut chain = w.node.chain.lock().unwrap();
        for pool in &specs {
            pool.put(&mut chain);
        }
    }
    for pool in &specs {
        dir.note(&note(pool, 5)).unwrap();
    }
    let (paired, across) = best.unwrap();
    let answer = block_on(w.router.cold(&ask(), Facts::default(), Kind::Build)).expect("priced");
    assert_eq!(pools(&answer), [w.hub.key, across, paired]);
    w.router.stop();
}

/// **One flight a mint.** The node is shut: a first request's read waits
/// on it; a second request for the coin takes no flight and reads
/// nothing, it waits for the first. Once the node answers, both are
/// priced through the pool, from one call.
///
/// Red (a second request leads a fetch of its own): two calls.
#[test]
fn one_flight_a_mint_a_second_request_waits_for_the_first() {
    let w = noted();
    w.node.shut(true);
    std::thread::scope(|s| {
        let first = s.spawn(|| {
            block_on(w.router.quote_cold(&ask()))
                .map(|a| pools(&a))
                .ok()
        });
        assert!(at_last(|| w.node.calls().len() == 1));
        let second = s.spawn(|| {
            block_on(w.router.quote_cold(&ask()))
                .map(|a| pools(&a))
                .ok()
        });
        let flights = w.router.ctx.tasks.cold.flights.get().unwrap().clone();
        assert!(at_last(|| flights.stats().waited == 1), "the second waits");
        assert_eq!(w.node.calls().len(), 1);
        w.node.shut(false);
        for request in [first, second] {
            assert_eq!(request.join().unwrap(), Some(vec![w.pool.key]), "priced");
        }
    });
    assert_eq!(w.node.calls().len(), 1, "one fetch");
    w.router.stop();
}

/// **A read that fails is no answer.** The node fails: the request is told
/// the coin is being read (`fetching`), not that there is no route, and
/// nothing is kept absent, neither by the cold path nor in the store.
/// Once the node answers, the next request is priced.
///
/// Red (a failed read kept as the absence of what it asked): "no route".
#[test]
fn a_read_that_fails_is_not_an_absence() {
    let w = noted();
    w.node.fail.store(true, Ordering::Relaxed);
    let refused = block_on(w.router.quote_cold(&ask())).unwrap_err();
    assert!(matches!(refused, NoAnswer::Fetching(_)), "{refused:?}");
    // Nothing it asked is kept absent (the router's own read of the
    // `Rent`, absent from this chain, is another's).
    let absent = w.router.ctx.tasks.cold.absent().unwrap();
    for key in derived().into_iter().chain([w.pool.key]) {
        assert_eq!(absent.get(&key), None, "{key} kept absent");
        assert!(matches!(w.router.store().get(&key), Got::NotHeld), "{key}");
    }
    w.node.fail.store(false, Ordering::Relaxed);
    let answer = block_on(w.router.quote_cold(&ask())).expect("priced");
    assert_eq!(pools(&answer), [w.pool.key]);
    assert_eq!(w.node.calls().len(), 2);
    w.router.stop();
}

/// **A read the pacer has no call for waits its turn behind.** A
/// provider of a few calls a second (the free endpoint's one) has none
/// to lend a request once the lookup before took it: the read is asked
/// again on the background lane, which waits its turn, and the request
/// is priced by it.
///
/// Red (the refusal ends the fetch): the request is answered `fetching`
/// with nothing read, and so is every request after it for as long as
/// the provider's calls are taken.
#[test]
fn a_read_the_pacer_has_no_call_for_waits_its_turn_behind() {
    let w = noted();
    w.node.busy.store(true, Ordering::Relaxed);
    let answer = block_on(w.router.quote_cold(&ask())).expect("priced");
    assert_eq!(pools(&answer), [w.pool.key]);
    assert_eq!(
        *w.node.lanes.lock().unwrap(),
        [Lane::Immediate, Lane::Background],
        "refused at once, then read behind"
    );
    w.router.stop();
}

/// **A request dropped mid-read gives back its flight**: its read is
/// dropped with it (its pacer debt given back), the coin is in flight no
/// more, and the next request leads a fetch of its own and is priced.
///
/// Red (a flight kept past its request): the next request waits for a
/// flight that never lands, and is answered late with nothing read.
#[test]
fn a_dropped_request_gives_back_its_flight() {
    let w = noted();
    w.node.shut(true);
    let flights = w.router.ctx.tasks.cold.flights.get().unwrap().clone();
    {
        let ask = ask();
        let mut request: Pin<Box<dyn Future<Output = _>>> = Box::pin(w.router.quote_cold(&ask));
        let mut cx = Context::from_waker(Waker::noop());
        // Polled until it reads: its plan is made on a blocking thread.
        let started = Instant::now();
        while w.node.calls().is_empty() && started.elapsed() < AT_LAST {
            assert!(request.as_mut().poll(&mut cx).is_pending());
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(w.node.calls().len(), 1);
        assert!(flights.in_flight(&COIN));
    }
    assert!(!flights.in_flight(&COIN), "given back");
    assert_eq!(
        w.node.dropped.load(Ordering::Relaxed),
        1,
        "its read dropped"
    );
    w.node.shut(false);
    let answer = block_on(w.router.quote_cold(&ask())).expect("priced");
    assert_eq!(pools(&answer), [w.pool.key]);
    assert_eq!(w.node.calls().len(), 2);
    w.router.stop();
}

/// An evicted lead stops an in-progress read, giving back its reader
/// resources; its answer cannot claim that there is no pool on chain.
#[test]
fn an_evicted_flight_drops_its_in_progress_read() {
    let w = noted();
    w.node.shut(true);
    let flights = w.router.ctx.tasks.cold.flights.get().unwrap();
    let ask = ask();
    let mut request = Box::pin(w.router.quote_cold(&ask));
    let mut cx = Context::from_waker(Waker::noop());
    let started = Instant::now();
    while w.node.calls().is_empty() && started.elapsed() < AT_LAST {
        assert!(request.as_mut().poll(&mut cx).is_pending());
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(w.node.calls().len(), 1);
    assert!(flights.in_flight(&COIN));
    let others: Vec<_> = (0..dad_cold::flight::MOST as u64)
        .map(|n| {
            let mut key = [0xfe; 32];
            key[..8].copy_from_slice(&n.to_le_bytes());
            Address::new_from_array(key)
        })
        .collect();
    let held = flights.take(&others);
    assert!(matches!(held, dad_cold::flight::Taken::Lead(_)));
    assert!(!flights.in_flight(&COIN));
    assert!(matches!(
        request.as_mut().poll(&mut cx),
        Poll::Ready(Err(NoAnswer::Fetching(_)))
    ));
    assert_eq!(
        w.node.dropped.load(Ordering::Relaxed),
        1,
        "its read dropped"
    );
    drop((held, request));
    w.router.stop();
}

/// **A pair that prices in memory is answered from memory** (a pool the
/// directory lists is missing, none the coin derives): the coin's derived
/// pool and its curve are held; the node is shut, and the answer comes at
/// once, through the derived pool, its `looked` as memory says it (the
/// coin not looked for yet), while the read waits. Once the node answers,
/// the pool the directory lists is admitted behind the request.
///
/// At once is at its first poll, with no clock: a request that waits
/// for anything (its fetch, a timer, a blocking thread) is pending there,
/// however fast the machine, and one answered from memory is ready,
/// however slow. And that poll takes little of this thread, on a core or
/// asleep of its own (on Linux, as the kernel counts it), which a busy
/// machine does not change: one that blocks it is ready but not at once.
///
/// The reader behind the requests is off: what the index asks of it
/// (the coin's mint) would be read and answered whenever its timer
/// came, before the node is shut or beside the fetch behind, and the
/// node's counts are the request's.
///
/// Red (the request waits for its fetch): answered only at its deadline,
/// its fetch counted late; red (a wait of 400 ms before the answer from
/// memory): pending at its first poll; red (this thread asleep 400 ms
/// before it): slept 400 ms of its own.
#[test]
fn a_pair_that_prices_in_memory_is_answered_at_once_and_fetched_behind() {
    let mut w = noted();
    behind_off(&w);
    let derived = VaultsSpec::canonical(COIN, [1 << 31, 1 << 31]);
    derived.put(&mut w.chain);
    let curve = CurveSpec::new(COIN).put(&mut w.chain);
    push(&w.router, &w.chain, &keys_of(&derived), 30);
    push(&w.router, &w.chain, &[curve], 30);
    assert!(wait(&w.router, |r| matches!(
        r.store().get(&curve),
        Got::Present(..)
    )));
    w.node.shut(true);
    // Polled once, not timed: ready then, with no fetch of its own late,
    // fetched or failed (one that waits for its fetch is answered at its
    // deadline, `request.cold_ms`, and counted late).
    let asked = ask();
    let (polled, took) = run_counted(|| {
        pin!(w.router.quote_cold(&asked))
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
    });
    let answer = match polled {
        Poll::Ready(answer) => answer.expect("priced from memory"),
        Poll::Pending => panic!("pending at its first poll: not answered at once"),
    };
    // Nor does the poll stand still on this thread: a request that
    // blocks it (a lock, a disk, a sleep) is ready all the same. Its time
    // on a core and asleep of its own are a few milliseconds here, and a
    // busy machine adds to neither (Linux only).
    if let Some((on_core, asleep)) = took {
        let most = Duration::from_millis(100);
        assert!(
            on_core <= most && asleep <= most,
            "the poll took {on_core:?} on a core and slept {asleep:?} of its own"
        );
    }
    let counts = &w.router.ctx.tasks.cold.counts;
    let own = [&counts.late, &counts.fetched, &counts.failed];
    assert_eq!(
        own.map(|c| c.load(Ordering::Relaxed)),
        [0; 3],
        "the request's own fetch, late, fetched or failed"
    );
    assert_eq!(answer.looked, Looked::Unknown);
    assert!(!pools(&answer).contains(&w.pool.key));
    assert_eq!(
        w.node.answered.load(Ordering::Relaxed),
        0,
        "before the node answered"
    );
    assert!(at_last(|| w.node.calls().len() == 1), "the fetch behind");
    w.node.shut(false);
    assert!(
        at_last(|| matches!(w.router.store().get(&w.pool.key), Got::Present(..))),
        "admitted behind"
    );
    assert_eq!(counts.behind.load(Ordering::Relaxed), 1, "fetched behind");
    w.router.stop();
}

/// **With no folder, a pool forgotten is found through `cold.notes`;
/// once its note went too, its coin is being discovered.** The store
/// forgets the coin's pool, whose note is in the notes in memory: the
/// quote reads it and is priced. The store forgets it again, and the
/// notes, filled with fresher ones, let its note go: the quote reads
/// what the coin derives and says the coin is being discovered
/// (`discovering`), never that there is no route.
///
/// Red (the index's count of a mint's forgotten pools not read): the
/// coin listed, and "no route".
#[test]
fn with_no_folder_a_pool_is_found_via_the_notes_then_discovered_once_forgotten() {
    let w = world(patient(), Some(STATE), None);
    assert!(w.router.ctx.tasks.cold.disk().is_none());
    // Off: it may read what the pool misses at the node's slot, past the
    // fill's, and the store never forgets it.
    behind_off(&w);
    push(&w.router, &w.chain, &keys_of(&w.pool), 20);
    fill(&w, FILL, 1_000);
    assert!(wait(&w.router, |r| matches!(
        r.store().get(&w.pool.key),
        Got::NotHeld
    )));
    let answer = block_on(w.router.quote_cold(&ask())).expect("found through the notes");
    assert_eq!(pools(&answer), [w.pool.key]);

    // Forgotten again, then its note.
    fill(&w, FILL, 10_000);
    assert!(wait(&w.router, |r| matches!(
        r.store().get(&w.pool.key),
        Got::NotHeld
    )));
    let notes = w.router.directory().clone();
    let bound = notes.stats().bound;
    assert!(bound < u64::MAX, "the notes in memory are bounded");
    // A note is counted at its bytes and more: the notes held are let go
    // whole by this many fresher ones, and the coin's with them.
    let most = 2 * (bound / dad_cold::memory::NOTE_BYTES) + 1;
    let mut n = 0u64;
    while notes.stats().evicted == 0 || {
        let mut out = Vec::new();
        notes.pools_of(&COIN, None, &mut out).unwrap();
        !out.is_empty()
    } {
        let other = Address::new_from_array({
            let mut b = [7u8; 32];
            b[..8].copy_from_slice(&n.to_le_bytes());
            b
        });
        notes
            .note(&PoolNote::new(
                other,
                KIT_VAULTS.info().id,
                [other, USD],
                [other],
                1 << 40,
            ))
            .unwrap();
        n += 1;
        assert!(n <= most, "the notes let go of the least fresh");
    }
    let refused = block_on(w.router.quote_cold(&ask())).unwrap_err();
    assert!(
        matches!(refused, NoAnswer::Fetching(f) if f.discovering),
        "{refused:?}"
    );
    w.router.stop();
}

/// The directory on disk is the router's own where a folder is set: its
/// parts are declared, and a note written before the start is read.
#[test]
fn a_folder_set_gives_the_router_its_directory_on_disk() {
    let root = folder("own");
    {
        let (ledger, ids) = Ledger::new(None, &[RECENT, disk::fences(GIB)]).unwrap();
        let parts = disk::Parts {
            recent: ids[0],
            fences: Some(ids[1]),
            merge: None,
        };
        let dir = DiskDirectory::open(&root.join(FOLDER), Arc::new(ledger), parts, GIB).unwrap();
        let mut chain = Chain::new();
        let spec = VaultsSpec::new(address("cold coin pool"), COIN, WRAPPED_SOL_MINT, [1, 1]);
        spec.put(&mut chain);
        dir.note(&note(&spec, 3)).unwrap();
    }
    let mut settings = Settings::default();
    settings.state.dir = Some(root);
    let w = world(settings, None, None);
    let report = w.router.ledger().report();
    for part in [
        "cold.recent",
        "cold.fences",
        "cold.merge",
        "cold.absent",
        "cold.flights",
    ] {
        assert!(report.part(part).is_some(), "{part}");
    }
    assert!(report.part("cold.notes").is_none());
    let mut out = Vec::new();
    w.router
        .directory()
        .pools_of(&COIN, None, &mut out)
        .unwrap();
    assert_eq!(out.len(), 1);
    let answer = block_on(w.router.quote_cold(&ask())).expect("priced");
    assert_eq!(pools(&answer), [w.pool.key]);
    let view = w.router.ready();
    assert!(!view
        .warnings
        .iter()
        .any(|s| s.code == dad_api::Warning::DirectoryInMemory));
    w.router.stop();
}

/// **A coin of more notes than a list by mint holds is read by pair**:
/// 300 pools of the coin against other mints are noted beside its pool
/// against the hub; the quote reads the pair's alone and is priced.
///
/// Red (the pair left unread where the mint has too many): no price.
#[test]
fn a_coin_of_more_notes_than_a_list_holds_is_read_by_pair() {
    let w = noted();
    for n in 0..300 {
        let other = address(&format!("cold busy other {n}"));
        let spec = VaultsSpec::new(address(&format!("cold busy pool {n}")), COIN, other, [1, 1]);
        w.router.directory().note(&note(&spec, 6)).unwrap();
    }
    let mut out = Vec::new();
    assert!(w
        .router
        .directory()
        .pools_of(&COIN, None, &mut out)
        .is_err());
    let answer = block_on(w.router.quote_cold(&ask())).expect("priced");
    assert_eq!(pools(&answer), [w.pool.key]);
    let calls = w.node.calls();
    assert_eq!(calls.len(), 1);
    assert!(calls[0].contains(&w.pool.key));
    assert!(
        calls[0].len() < 20,
        "the pair's pools alone: {}",
        calls[0].len()
    );
    w.router.stop();
}

/// An exact-in quote of a hundredth of a SOL for `coin`.
fn ask_for(coin: Address) -> Ask {
    Ask {
        output: coin,
        ..ask()
    }
}

/// Whether the index lists `coin`: every pool of it in memory.
fn listed(w: &World, coin: &Address) -> bool {
    let index = w.router.index();
    index.mint(coin).is_some_and(|m| index.is_listed(m))
}

/// **A coin whose forgotten pool the index let go is listed again only
/// on a whole read of its directory.** Five coins, each with a pool no
/// venue derives, noted and forgotten by the store; the index keeps the
/// address of one pool forgotten at most, so each coin is marked left.
/// A request lists its coin again only where it read the directory whole
/// and every pool listed is held after the fetch: not where the fetch
/// failed, the directory failed, the coin was read by pair, or the
/// directory said its answer was not whole; where all holds, it is.
///
/// Red (never listed again): the last coin unlisted. Red (listed again
/// whatever was read: after a failed fetch, a failed directory, a read
/// by pair, a read not whole): one of the first four listed.
#[test]
fn a_coin_left_is_listed_again_only_on_a_whole_read() {
    let knobs = Knobs::new();
    let mut w = world_of(
        Settings::default(),
        Some(STATE),
        Some(Box::new(Turned(knobs.clone()))),
        1,
    );
    // Off: it may read what the pool misses at the node's slot, past the
    // fill's, and the store never forgets it.
    behind_off(&w);
    let coins: Vec<Address> = (1..=5)
        .map(|n| address(&format!("cold relist coin {n}")))
        .collect();
    let mut specs = Vec::new();
    for (n, coin) in coins.iter().enumerate() {
        let spec = VaultsSpec::new(
            address(&format!("cold relist pool {n}")),
            *coin,
            WRAPPED_SOL_MINT,
            [1 << 32, 1 << 32],
        );
        spec.put(&mut w.chain);
        spec.put(&mut w.node.chain.lock().unwrap());
        push(&w.router, &w.chain, &keys_of(&spec), 20);
        specs.push(spec);
    }
    // The third coin has more pools noted than a list holds.
    for n in 0..300 {
        let other = address(&format!("cold relist other {n}"));
        let spec = VaultsSpec::new(
            address(&format!("cold relist busy {n}")),
            coins[2],
            other,
            [1, 1],
        );
        knobs.inner.note(&note(&spec, 6)).unwrap();
    }
    assert!(wait_most(&w.router, SETTLED, |r| specs
        .iter()
        .all(|s| matches!(r.store().get(&s.key), Got::Present(..)))));
    fill(&w, FILL, 1_000);
    assert!(wait_most(&w.router, SETTLED, |r| specs
        .iter()
        .all(|s| matches!(r.store().get(&s.key), Got::NotHeld))));
    assert!(wait_most(&w.router, SETTLED, |_| coins
        .iter()
        .all(|c| !listed(&w, c))));
    assert!(w.router.index().forgot().evicted > 0, "addresses let go");
    for coin in &coins {
        assert!(w.router.index().left(coin) > 0, "{coin} marked left");
    }

    // A fetch that fails.
    w.node.fail.store(true, Ordering::Relaxed);
    let refused = block_on(w.router.quote_cold(&ask_for(coins[0]))).unwrap_err();
    assert!(matches!(refused, NoAnswer::Fetching(_)), "{refused:?}");
    assert!(!listed(&w, &coins[0]), "a failed fetch lists nothing");
    w.node.fail.store(false, Ordering::Relaxed);

    // A directory that fails.
    knobs.fail.store(true, Ordering::Relaxed);
    let _ = block_on(w.router.quote_cold(&ask_for(coins[1])));
    assert!(!listed(&w, &coins[1]), "a failed directory lists nothing");
    knobs.fail.store(false, Ordering::Relaxed);

    // A coin read by pair.
    let answer = block_on(w.router.quote_cold(&ask_for(coins[2]))).expect("priced by pair");
    assert_eq!(pools(&answer), [specs[2].key]);
    assert!(!listed(&w, &coins[2]), "a read by pair lists nothing");

    // A read the directory says is not whole.
    knobs.partial.store(true, Ordering::Relaxed);
    let answer = block_on(w.router.quote_cold(&ask_for(coins[3]))).expect("priced");
    assert_eq!(pools(&answer), [specs[3].key]);
    assert!(!listed(&w, &coins[3]), "a read not whole lists nothing");
    knobs.partial.store(false, Ordering::Relaxed);

    // A whole read, every pool listed held after the fetch.
    let left = w.router.index().forgot().coins_left;
    let answer = block_on(w.router.quote_cold(&ask_for(coins[4]))).expect("priced");
    assert_eq!(pools(&answer), [specs[4].key]);
    assert!(listed(&w, &coins[4]), "listed again");
    assert_eq!(w.router.index().left(&coins[4]), 0);
    assert_eq!(
        w.router.index().forgot().coins_left,
        left - 1,
        "one coin left fewer"
    );
    w.router.stop();
}

/// **A route through another pair is a route in memory**: the coin's pool
/// against SOL, which the store forgot and the directory notes, and its
/// pool against a dollar hub, held. The quote of SOL for the coin is
/// answered at once, two steps through the dollar, said not looked for in
/// full, while the node's reads are held; the pool of its own pair is read
/// behind it, and the next ask goes through that pool and pays more.
///
/// Red (a request that waits where nothing of its pair is held): no
/// answer while the node is shut, then the first answer through the
/// pair's pool.
#[test]
fn a_route_through_another_pair_is_answered_at_once_and_the_pairs_pool_read_behind() {
    let mut settings = Settings::default();
    settings.route.hubs.push(USD);
    let knobs = Knobs::new();
    let w = world(settings, Some(STATE), Some(Box::new(Turned(knobs))));
    let mut side = Chain::new();
    let usd_pool = VaultsSpec::new(address("cold coin usd pool"), COIN, USD, [1 << 34, 1 << 34]);
    usd_pool.put(&mut side);
    // Off: it may read what the pool misses at the node's slot, past the
    // fill's, and the store never forgets it.
    behind_off(&w);
    push(&w.router, &w.chain, &keys_of(&w.pool), 20);
    push(&w.router, &side, &keys_of(&usd_pool), 20);
    assert!(wait(&w.router, |r| matches!(
        r.store().get(&w.pool.key),
        Got::Present(..)
    )));
    // The store forgets the coin's pool of the pair (its note written as
    // it leaves); its pool against the dollar is written again between.
    let mut last = 0;
    for i in 0..5u64 {
        let from = 1_000 + i * 1_100;
        fill(&w, FILL / 5, from);
        last = from + FILL / 20 + 50;
        push(&w.router, &side, &keys_of(&usd_pool), last);
    }
    assert!(wait(&w.router, |r| matches!(
        r.store().get(&w.pool.key),
        Got::NotHeld
    )));
    // The last write pushed applied: the writer has applied everything
    // before it, and nothing it applies later changes what memory holds
    // (a loaded machine's writer still at the fill evicts as it goes).
    assert!(wait(&w.router, |r| matches!(
        r.store().get(&usd_pool.state.quote_vault),
        Got::Present(_, slot, _) if slot == last
    )));
    assert!(wait(&w.router, |r| from_memory(r).is_ok()));
    w.node.shut(true);
    // The reader's calls name the fill's mints; the fetch behind names
    // the pool of the pair.
    let answered = w.node.answered.load(Ordering::Relaxed);
    let behind = |w: &World| {
        let calls = w.node.calls();
        calls
            .into_iter()
            .filter(|c| c.contains(&w.pool.key))
            .count()
    };
    let first = block_on(w.router.quote_cold(&ask())).expect("priced from memory");
    assert_eq!(
        pools(&first),
        [w.hub.key, usd_pool.key],
        "through the dollar"
    );
    assert_eq!(first.looked, Looked::Unknown);
    assert_eq!(w.node.answered.load(Ordering::Relaxed), answered);
    assert!(at_last(|| behind(&w) == 1), "the fetch behind");
    assert_eq!(outcomes(&w), [1, 0, 0, 0, 0, 0], "behind, nothing awaited");
    assert!(w.node.immediate().is_empty(), "nothing awaited");
    w.node.shut(false);
    assert!(at_last(|| landed(&w)), "the fetch landed");
    let next = block_on(w.router.quote_cold(&ask())).expect("priced");
    assert_eq!(pools(&next), [w.pool.key], "through the pair's own pool");
    assert!(next.amount_out > first.amount_out);
    w.router.stop();
}

/// **An absence read is kept past its landing, and used again** (defect
/// 66 through the router): the coin's derived pools read `null` are kept
/// in `cold.absent` once the writer applied them; the store forgets
/// their rows, and the next request hands their absence over instead of
/// reading them again.
///
/// Red (an absence landed lets itself go): nothing kept, and the derived
/// pools read again.
///
/// Each request waits for its read to land however slowly the machine
/// runs it (`request.cold_ms` of a minute): one answered at its deadline,
/// its read still to land, would keep nothing yet.
#[test]
fn an_absence_read_is_kept_past_its_landing_and_used_again() {
    let (ledger, ids) = Ledger::new(None, &[dad_cold::memory::PART]).unwrap();
    let dir = Arc::new(dad_cold::memory::MemoryDirectory::new(
        Arc::new(ledger),
        ids[0],
    ));
    let mut settings = Settings::default();
    settings.request.cold_ms = 60_000;
    let w = world(settings, Some(STATE), Some(Box::new(Shared(dir.clone()))));
    dir.note(&note(&w.pool, 5)).unwrap();
    let answer = block_on(w.router.quote_cold(&ask())).expect("priced");
    assert_eq!(pools(&answer), [w.pool.key]);
    let kept = w.router.ctx.tasks.cold.absent().unwrap().stats();
    assert!(kept.held >= derived().len() as u64, "kept: {kept:?}");
    fill(&w, FILL, 10_000);
    assert!(wait(&w.router, |r| derived()
        .iter()
        .chain([&w.pool.key])
        .all(|k| matches!(r.store().get(k), Got::NotHeld))));
    let answer = block_on(w.router.quote_cold(&ask())).expect("priced again");
    assert_eq!(pools(&answer), [w.pool.key]);
    let calls = w.node.immediate();
    assert_eq!(calls.len(), 2);
    for key in derived() {
        assert!(!calls[1].contains(&key), "{key} read again");
    }
    let reused = w
        .router
        .ctx
        .tasks
        .cold
        .counts
        .absences_reused
        .load(Ordering::Relaxed);
    assert!(reused >= derived().len() as u64);
    w.router.stop();
}

/// **An absence older than a write the feed applied is kept by no one**:
/// the node, a slot behind the feed, reads the coin's derived pool `null`
/// while the feed has already written the pool, created a slot later.
/// Nothing keeps that absence; once the node knows the pool and the store
/// forgot it, the next request reads it again and is priced through it.
///
/// Red (a `null` kept whatever its landing did): the stale absence handed
/// back, the coin looked at in full, and the pool on chain not quoted.
#[test]
fn an_absence_older_than_a_write_applied_is_kept_by_no_one() {
    let w = world(Settings::default(), Some(STATE), None);
    let pool = VaultsSpec::canonical(COIN, [1 << 31, 1 << 31]);
    let mut side = w.chain.clone();
    pool.put(&mut side);
    w.node.shut(true);
    std::thread::scope(|s| {
        let first = s.spawn(|| block_on(w.router.quote_cold(&ask())).is_ok());
        assert!(at_last(|| w.node.calls().len() == 1), "the read asked");
        assert!(
            w.node.calls()[0].contains(&pool.key),
            "the derived pool asked"
        );
        // Created at the slot after the node's read; the feed brings it
        // before the node answers.
        push(&w.router, &side, &keys_of(&pool), NODE_SLOT + 1);
        assert!(wait(&w.router, |r| matches!(
            r.store().get(&pool.key),
            Got::Present(..)
        )));
        w.node.shut(false);
        let _ = first.join().unwrap();
    });
    let kept = w.router.ctx.tasks.cold.absent().unwrap();
    assert_eq!(
        kept.get(&pool.key),
        None,
        "a null older than the write kept"
    );
    pool.put(&mut w.node.chain.lock().unwrap());
    fill(&w, FILL, 10_000);
    assert!(wait(&w.router, |r| matches!(
        r.store().get(&pool.key),
        Got::NotHeld
    )));
    let answer = block_on(w.router.quote_cold(&ask())).expect("the pool on chain quoted");
    assert_eq!(pools(&answer), [pool.key]);
    w.router.stop();
}

/// **An absence at a slot the store does not verify is not known**: the
/// coin's derived pools are held absent at the node's slot, known; once a
/// hole in the feed covers that slot and its repair runs, they are not.
///
/// Red (any absence known): known below the hole's end.
#[test]
fn an_absence_at_a_slot_not_verified_is_not_known() {
    let w = noted();
    block_on(w.router.quote_cold(&ask())).expect("priced");
    let curve = derived()[0];
    assert!(matches!(
        w.router.store().get(&curve),
        Got::Absent(NODE_SLOT)
    ));
    assert!(super::known(w.router.store(), &curve));
    {
        let mut queue = w.router.ctx.queue.lock().unwrap();
        let _ = dad_source::Sink::push(
            &mut *queue,
            Event::Gap(Gap {
                last: NODE_SLOT - 1_000,
                resume: NODE_SLOT + 1_000,
                cause: GapCause::Detached,
            }),
        );
    }
    assert!(wait(&w.router, |r| r.store().unverified(NODE_SLOT)));
    assert!(!super::known(w.router.store(), &curve));
    w.router.stop();
}

/// **A hub is never read by coin**: a quote of SOL for the coin asks the
/// directory for the coin alone.
///
/// Red (the hub one of the coins): the directory asked for SOL.
#[test]
fn a_hub_is_never_read_by_coin() {
    let knobs = Knobs::new();
    let w = world(
        Settings::default(),
        None,
        Some(Box::new(Turned(knobs.clone()))),
    );
    knobs.inner.note(&note(&w.pool, 5)).unwrap();
    block_on(w.router.quote_cold(&ask())).expect("priced");
    let asked = knobs.asked.lock().unwrap().clone();
    assert!(asked.contains(&COIN));
    assert!(!asked.contains(&WRAPPED_SOL_MINT), "{asked:?}");
    w.router.stop();
}

/// **A coin whose only pool lacks an account not on chain is told so**:
/// the coin's pool is noted, and its base vault is not on chain. The
/// first ask reads the pool, its vaults and its mint in one call, and is
/// answered with the pool's refusal, `absent` with the vault, not
/// `fetching`; the second is answered the same at once, with no flight,
/// no plan and no read. Once a write of the feed brings the vault, the
/// pool, which wants it, is opened again and the next ask is priced
/// through it.
///
/// Red (an account not on chain said as one not held): `fetching` at
/// every ask, each taking a flight to hand the absence over again.
#[test]
fn a_pool_that_lacks_an_account_not_on_chain_is_refused_with_no_flight() {
    let w = noted();
    let vault = w.pool.state.base_vault;
    w.node.chain.lock().unwrap().gone(vault);
    let absent = || {
        let refused = block_on(w.router.quote_cold(&ask())).unwrap_err();
        let NoAnswer::Refused(pool) = &refused else {
            panic!("{refused:?}");
        };
        assert_eq!(pool.pool, w.pool.key);
        assert_eq!(
            pool.why,
            dad_search::route::Unpriced::Refused(dad_venue::Refusal::Absent(vault))
        );
    };
    absent();
    assert_eq!(w.node.calls().len(), 1, "one call");
    let flights = w.router.ctx.tasks.cold.flights.get().unwrap().clone();
    let (led, asked) = (flights.stats().led, outcomes(&w));
    let wanted = w.router.ctx.tasks.cold.counts.asked.load(Ordering::Relaxed);
    absent();
    assert_eq!(w.node.calls().len(), 1, "nothing read again");
    assert_eq!(flights.stats().led, led, "no flight");
    assert_eq!(outcomes(&w), asked);
    assert_eq!(
        w.router.ctx.tasks.cold.counts.asked.load(Ordering::Relaxed),
        wanted,
        "no read wanted"
    );
    push(&w.router, &w.chain, &[vault], NODE_SLOT + 1);
    // The vault's write lands in the store before the boundary that
    // opens the pool again publishes it: wait for the pool to price.
    assert!(
        at_last(|| from_memory(&w.router).is_ok()),
        "opened again: {:?}",
        from_memory(&w.router)
    );
    let answer = block_on(w.router.quote_cold(&ask())).expect("priced once it came");
    assert_eq!(pools(&answer), [w.pool.key]);
    w.router.stop();
}

/// **A note whose pool reads `null` is forgotten**: a second pool of the
/// coin is noted and is not on chain; once read, the directory lists it
/// no more.
///
/// Red (kept): the directory still lists it.
#[test]
fn a_note_whose_pool_is_not_on_chain_is_forgotten() {
    let w = noted();
    let gone = VaultsSpec::new(address("cold gone pool"), COIN, WRAPPED_SOL_MINT, [1, 1]);
    w.router.directory().note(&note(&gone, 5)).unwrap();
    block_on(w.router.quote_cold(&ask())).expect("priced");
    let listed = |r: &Router| {
        let mut out = Vec::new();
        r.directory().pools_of(&COIN, None, &mut out).unwrap();
        out.iter().map(|n| n.pool).collect::<Vec<_>>()
    };
    assert!(
        wait(&w.router, |r| !listed(r).contains(&gone.key)),
        "forgotten"
    );
    assert!(listed(&w.router).contains(&w.pool.key));
    w.router.stop();
}

/// **A pool whose accounts only its bytes name is read in more rounds**:
/// its note names no account; round 1 reads the pool, the rounds after
/// it the vaults its opened state misses, and the quote is priced
/// through it.
///
/// Red (one round only): no price.
#[test]
fn a_pool_whose_accounts_only_its_bytes_name_is_read_in_more_rounds() {
    let (ledger, ids) = Ledger::new(None, &[dad_cold::memory::PART]).unwrap();
    let dir = Arc::new(dad_cold::memory::MemoryDirectory::new(
        Arc::new(ledger),
        ids[0],
    ));
    let w = world(
        Settings::default(),
        None,
        Some(Box::new(Shared(dir.clone()))),
    );
    let bare = PoolNote::new(
        w.pool.key,
        KIT_VAULTS.info().id,
        [w.pool.state.base, w.pool.state.quote],
        [],
        5,
    );
    dir.note(&bare).unwrap();
    let answer = block_on(w.router.quote_cold(&ask())).expect("priced");
    assert_eq!(pools(&answer), [w.pool.key]);
    let calls = w.node.calls();
    assert!(calls.len() >= 2, "{calls:?}");
    assert!(
        !calls[0].contains(&w.pool.state.base_vault),
        "not named in round 1"
    );
    assert!(calls[1..]
        .iter()
        .any(|c| c.contains(&w.pool.state.base_vault)));
    w.router.stop();
}

/// The quote of [`ask`] from what the router holds, as the cold path
/// asks it.
#[expect(
    clippy::result_large_err,
    reason = "the search's own answer, carried in place with no allocation"
)]
fn from_memory(router: &Router) -> Result<Answer, NoAnswer> {
    super::memory(
        &router.ctx,
        &crate::quote::Asked {
            ask: ask(),
            facts: Facts::default(),
        },
    )
}

/// How the cold path answered: behind (a read planned behind the
/// answer), joined (another's fetch behind), empty (nothing to read),
/// fetched, waited for another's flight, late.
fn outcomes(w: &World) -> [u64; 6] {
    let c = &w.router.ctx.tasks.cold.counts;
    [
        &c.behind, &c.joined, &c.empty, &c.fetched, &c.waited, &c.late,
    ]
    .map(|n| n.load(Ordering::Relaxed))
}

/// Whether the coin's fetch landed: its flight given back.
fn landed(w: &World) -> bool {
    let flights = w.router.ctx.tasks.cold.flights.get().unwrap();
    !flights.in_flight(&COIN)
}

/// **A route in memory is answered with no read awaited, and what its
/// coin misses is read behind it.** The coin's pool against SOL is held
/// and prices; the pool the coin derives, deeper, is on chain and was
/// never read. The node holds its reads: the answer comes all the same,
/// through the pool held, as memory says it (the coin not looked for
/// yet), with no call answered, counted `behind` once its plan named the
/// pool; a second ask is answered the same way and starts no fetch of its
/// own (`joined`). Once the node answers, the derived pool is read in
/// two calls, the second its two vaults together, which its account
/// names; the next ask goes through it, pays more, and reads nothing.
///
/// Red (a request that waits where a pool its coin derives is neither
/// held nor known absent): answered late, after `request.cold_ms`, not
/// said to be fetching. Red (a pool's missing accounts asked for one a
/// round): three calls.
#[test]
fn a_route_in_memory_is_answered_with_no_read_awaited_and_its_pool_read_behind() {
    let w = world(Settings::default(), None, None);
    push(&w.router, &w.chain, &keys_of(&w.pool), 20);
    assert!(wait(&w.router, |r| from_memory(r).is_ok()), "held, priced");
    let deep = VaultsSpec::canonical(COIN, [1 << 40, 1 << 40]);
    deep.put(&mut w.node.chain.lock().unwrap());
    w.node.shut(true);
    let first = block_on(w.router.quote_cold(&ask())).expect("priced from memory");
    assert_eq!(pools(&first), [w.pool.key]);
    assert_eq!(first.looked, Looked::Unknown);
    assert_eq!(w.node.answered.load(Ordering::Relaxed), 0);
    assert!(at_last(|| w.node.calls().len() == 1), "the fetch behind");
    assert_eq!(outcomes(&w), [1, 0, 0, 0, 0, 0], "behind, nothing awaited");
    assert!(w.node.calls()[0].contains(&deep.key));
    let second = block_on(w.router.quote_cold(&ask())).expect("priced from memory");
    assert_eq!(pools(&second), [w.pool.key]);
    assert_eq!(outcomes(&w), [1, 1, 0, 0, 0, 0], "joined the fetch behind");
    w.node.shut(false);
    assert!(at_last(|| landed(&w)), "the fetch landed");
    let calls = w.node.calls();
    assert_eq!(calls.len(), 2, "its vaults in one call: {calls:?}");
    assert_eq!(
        calls[1],
        [deep.state.base_vault, deep.state.quote_vault],
        "the two vaults together"
    );
    let next = block_on(w.router.quote_cold(&ask())).expect("priced");
    assert_eq!(pools(&next), [deep.key], "through the pool read behind");
    assert!(next.amount_out > first.amount_out);
    assert_eq!(w.node.calls().len(), 2, "from memory");
    w.router.stop();
}

/// **A pool whose read failed is read by a later ask**, its coin looked
/// for in full. The coin is priced through the pool held, and looked for
/// in full; then its deeper pool, which it does not derive, is noted, and
/// the read of it fails behind an answer. Once the node answers, the next
/// asks read it and go through it.
///
/// Red (the mark of the note lifted by a fetch that read nothing): every
/// later ask is answered on the pool held, with nothing read.
#[test]
fn a_noted_pool_whose_read_failed_is_read_by_a_later_ask() {
    let w = world(Settings::default(), None, None);
    push(&w.router, &w.chain, &keys_of(&w.pool), 20);
    assert!(wait(&w.router, |r| from_memory(r).is_ok()), "held, priced");
    let through = |pool: Address| {
        let answer = block_on(w.router.quote_cold(&ask())).expect("priced");
        answer.looked == Looked::Complete && pools(&answer) == [pool]
    };
    assert!(at_last(|| through(w.pool.key)), "looked for in full");
    // A lookup an ask left behind, done before the note: the ask below
    // would join it and read nothing.
    assert!(at_last(|| landed(&w)), "no lookup left");
    let deep = VaultsSpec::new(
        address("cold noted deep"),
        COIN,
        WRAPPED_SOL_MINT,
        [1 << 40, 1 << 40],
    );
    deep.put(&mut w.node.chain.lock().unwrap());
    let mints = [COIN, WRAPPED_SOL_MINT];
    let note = PoolNote::new(deep.key, KIT_VAULTS.info().id, mints, Vec::new(), 21);
    w.router.directory().note(&note).unwrap();
    w.router.index().noted(&COIN);
    w.node.fail.store(true, Ordering::Relaxed);
    let asked = |w: &World| w.node.calls().iter().flatten().any(|k| *k == deep.key);
    let failed = block_on(w.router.quote_cold(&ask())).expect("priced from memory");
    assert_eq!(pools(&failed), [w.pool.key]);
    assert!(at_last(|| asked(&w) && landed(&w)), "its read failed");
    w.node.fail.store(false, Ordering::Relaxed);
    assert!(at_last(|| through(deep.key)), "read again");
    w.router.stop();
}

/// **A pool listed without its vaults is read in one call.** The feed
/// brought the pool's account alone: the index lists it, missing its
/// first vault, and says that one account. The request has no route and
/// waits; its one call asks for both vaults, which the pool's account
/// names, and it is priced through the pool. The calls counted are the
/// request's own, on the immediate lane: the reader behind the requests
/// may read what the index asks (the coin's mint) on its own lane,
/// whenever its timer comes.
///
/// Red (what a pool misses asked for as its status says it, one account
/// a round): two calls, a vault each.
#[test]
fn a_pool_listed_without_its_vaults_is_read_in_one_call() {
    let w = world(Settings::default(), None, None);
    behind_off(&w);
    push(&w.router, &w.chain, &[w.pool.key], 20);
    let reading =
        |r: &Router| matches!(from_memory(r), Err(NoAnswer::Fetching(f)) if !f.accounts.is_empty());
    assert!(wait(&w.router, reading), "{:?}", from_memory(&w.router));
    let answer = block_on(w.router.quote_cold(&ask())).expect("priced");
    assert_eq!(pools(&answer), [w.pool.key]);
    assert_eq!(outcomes(&w), [0, 0, 0, 1, 0, 0], "waited for its own fetch");
    let calls = w.node.calls();
    assert_eq!(calls.len(), 1, "one call: {calls:?}");
    for vault in [w.pool.state.base_vault, w.pool.state.quote_vault] {
        assert!(calls[0].contains(&vault), "{vault} read in the call");
    }
    w.router.stop();
}

/// **A decline on memory alone waits for what a read brings.** The
/// coin's pool against SOL holds dust, and the search from memory
/// declines the ask on it; the pool the coin derives, deep, is on chain
/// and was never read. The request waits for the read and is served
/// through the deep pool. Once every pool of the coin was looked for, an
/// ask memory declines is answered at once, with nothing read.
///
/// Red (a decline answered as memory says it, whatever was looked for):
/// the first ask declined, with no call to the node.
#[test]
fn a_decline_on_memory_alone_waits_for_what_a_read_brings() {
    let w = world(Settings::default(), None, None);
    let mut side = Chain::new();
    let dust = VaultsSpec::new(
        address("cold dust pool"),
        COIN,
        WRAPPED_SOL_MINT,
        [1 << 12, 1 << 12],
    );
    dust.put(&mut side);
    push(&w.router, &side, &keys_of(&dust), 20);
    let declined = |r: &Router| {
        matches!(
            from_memory(r),
            Err(NoAnswer::LowLiquidity(_) | NoAnswer::Declined(..))
        )
    };
    assert!(wait(&w.router, declined), "{:?}", from_memory(&w.router));
    let deep = VaultsSpec::canonical(COIN, [1 << 40, 1 << 40]);
    deep.put(&mut w.node.chain.lock().unwrap());
    let answer = block_on(w.router.quote_cold(&ask())).expect("served by what was read");
    assert_eq!(pools(&answer), [deep.key]);
    assert_eq!(outcomes(&w), [0, 0, 0, 1, 0, 0], "waited for its own fetch");
    let calls = w.node.calls().len();
    assert!(calls > 0);
    // Every pool looked for: a decline is memory's to give.
    let large = Ask {
        amount: 1 << 50,
        ..ask()
    };
    let refused = block_on(w.router.quote_cold(&large)).unwrap_err();
    assert!(!matches!(refused, NoAnswer::Fetching(_)), "{refused:?}");
    assert_eq!(w.node.calls().len(), calls, "nothing read");
    assert_eq!(outcomes(&w), [0, 0, 0, 1, 0, 0]);
    w.router.stop();
}

/// **Where a coin's pools could be and are not is read again after a
/// restart, once, and known by the rule of any hole.** The coin's derived
/// pools are read `null` behind its first quote and held absent, and those
/// of a second coin, of which no pool is on chain; the router stops, its
/// snapshot saved, and starts again on the same folder. No unit holds those
/// absences: they are not in the file. While the hole is being repaired, an
/// ask of the second coin reads its derived pools and is answered by what
/// was read (the first coin's pool, loaded, waits behind the repair's gate).
/// Once the feed speaks and the hole is repaired (each account held read
/// again past its end), they are known. The first coin's first ask then
/// reads its own, and another ask of either coin reads nothing. A write of
/// the account lets its absence go: the pool created since is quoted.
///
/// Red (every absence saved): held after the restart, before any request.
#[test]
fn a_restart_reads_where_a_coins_pools_are_not_again_once() {
    let root = folder("absent-restart");
    let mut settings = Settings::default();
    settings.state.dir = Some(root);
    let w = world(settings.clone(), None, None);
    push(&w.router, &w.chain, &keys_of(&w.pool), 20);
    assert!(wait(&w.router, |r| from_memory(r).is_ok()), "held, priced");
    block_on(w.router.quote_cold(&ask())).expect("priced");
    assert!(wait(&w.router, |r| derived()
        .iter()
        .all(|k| matches!(r.store().get(k), Got::Absent(NODE_SLOT)))));
    assert!(at_last(|| landed(&w)));
    let other = address("cold restart coin");
    let _ = block_on(w.router.quote_cold(&ask_for(other)));
    assert!(wait(&w.router, |r| derived_of(&other)
        .iter()
        .all(|k| matches!(r.store().get(k), Got::Absent(NODE_SLOT)))));
    w.router.stop();

    let mut w = world(settings, None, None);
    let store = w.router.store();
    for key in derived().into_iter().chain(derived_of(&other)) {
        assert_eq!(store.get(&key), Got::NotHeld, "{key}");
    }
    // While the hole is being repaired: what the second coin derives is
    // read, past everything loaded, and the answer is of that read.
    let during = block_on(w.router.quote_cold(&ask_for(other)));
    assert!(matches!(during, Err(NoAnswer::NoRoute)), "{during:?}");
    let read: Vec<Address> = w.node.calls().concat();
    for key in derived_of(&other) {
        assert!(read.contains(&key), "{key} read during the repair");
    }
    assert!(store.coverage().repairing(), "still repairing");
    // The feed speaks: a hole from what was loaded to where it resumes,
    // which the repair reads again, the node past its end.
    let resume = NODE_SLOT + 50;
    w.node.slot.store(resume + 50, Ordering::Relaxed);
    {
        let mut queue = w.router.ctx.queue.lock().unwrap();
        let _ = dad_source::Sink::push(
            &mut *queue,
            Event::Gap(Gap {
                last: NODE_SLOT,
                resume,
                cause: GapCause::Detached,
            }),
        );
    }
    assert!(
        wait(&w.router, |r| !r.store().coverage().repairing()),
        "the restart's hole repaired: {:?}",
        w.router.store().coverage()
    );
    for key in derived_of(&other) {
        assert!(super::known(store, &key), "{key} known once repaired");
    }
    assert!(wait(&w.router, |r| from_memory(r).is_ok()), "priced again");
    // The first coin's first ask reads its own, and the next reads nothing.
    let answer = block_on(w.router.quote_cold(&ask())).expect("priced after the restart");
    assert_eq!(pools(&answer), [w.pool.key]);
    assert!(wait(&w.router, |r| landed(&w)
        && from_memory(r).is_ok_and(|a| a.looked == Looked::Complete)));
    for key in derived() {
        assert!(super::known(store, &key), "{key} read again");
    }
    let calls = w.node.calls().len();
    let _ = block_on(w.router.quote_cold(&ask_for(other)));
    let answer = block_on(w.router.quote_cold(&ask())).expect("priced from memory");
    assert_eq!(pools(&answer), [w.pool.key]);
    assert_eq!(w.node.calls().len(), calls, "nothing read again");

    // Created since: the feed's write lets the absence go.
    let pool = VaultsSpec::canonical(COIN, [1 << 40, 1 << 40]);
    pool.put(&mut w.chain);
    push(&w.router, &w.chain, &keys_of(&pool), resume + 100);
    assert!(wait(&w.router, |r| from_memory(r)
        .is_ok_and(|a| pools(&a) == [pool.key])));
    assert_eq!(
        w.router.ctx.tasks.cold.absent().unwrap().get(&pool.key),
        None
    );
    w.router.stop();
}

/// A thin pool of the coin against SOL held, priced far off the coin's
/// market (a coin for 64 SOL), and the pool the coin derives on chain,
/// deep and at the market (a coin for a SOL), not read.
fn off_market(w: &World) -> VaultsSpec {
    let mut side = Chain::new();
    let thin = VaultsSpec::new(
        address("cold thin pool"),
        COIN,
        WRAPPED_SOL_MINT,
        [1 << 28, 1 << 34],
    );
    thin.put(&mut side);
    push(&w.router, &side, &keys_of(&thin), 20);
    assert!(
        wait(&w.router, |r| from_memory(r).is_ok()),
        "{:?}",
        from_memory(&w.router)
    );
    let deep = VaultsSpec::canonical(COIN, [1 << 40, 1 << 40]);
    deep.put(&mut w.node.chain.lock().unwrap());
    deep
}

/// **A build waits for what a read brings.** A thin pool of the pair,
/// priced far off the coin's market, is held; the pool the coin derives,
/// deep and at the market, is on chain and not read. The quote a build
/// of the pair makes ([`Kind::Build`]) is not the answer memory gives at
/// once: it waits for its own read and pays what the deep pool pays, the
/// same as the next ask, which reads nothing.
///
/// Red (a build takes the answer given at once, as a quote does): the
/// thin pool's answer, under a fiftieth of what the read brings.
#[test]
fn a_build_waits_for_what_a_read_brings() {
    let w = world(Settings::default(), None, None);
    let deep = off_market(&w);
    let built = block_on(w.router.cold(&ask(), Facts::default(), Kind::Build)).expect("priced");
    assert!(at_last(|| landed(&w)));
    let calls = w.node.calls().len();
    let next = block_on(w.router.quote_cold(&ask())).expect("priced");
    eprintln!(
        "build {:?} out {} | next {:?} out {} | build/next = {:.4}",
        pools(&built),
        built.amount_out,
        pools(&next),
        next.amount_out,
        built.amount_out as f64 / next.amount_out as f64
    );
    assert_eq!(
        built.amount_out, next.amount_out,
        "the build pays what the read brings"
    );
    assert_eq!(pools(&built), [deep.key]);
    assert_eq!(built.looked, Looked::Complete);
    assert_eq!(outcomes(&w), [0, 0, 0, 1, 0, 0], "waited for its own fetch");
    assert_eq!(w.node.calls().len(), calls, "the next ask reads nothing");
    w.router.stop();
}

/// **A quote is answered at once all the same.** The state of
/// [`a_build_waits_for_what_a_read_brings`], the node holding its reads:
/// the quote is answered through the thin pool with no call answered,
/// counted `behind` once its plan named the deep pool. Once the read
/// lands, the next ask goes through the deep pool and pays more.
///
/// Red (every request waits, as a build does): counted `late`, not
/// `behind`, answered after `request.cold_ms`.
#[test]
fn a_quote_with_a_thin_route_is_answered_at_once_and_the_next_ask_has_the_deep_pool() {
    let w = world(Settings::default(), None, None);
    let deep = off_market(&w);
    w.node.shut(true);
    let first = block_on(w.router.quote_cold(&ask())).expect("priced from memory");
    assert_eq!(pools(&first), [address("cold thin pool")]);
    assert_eq!(w.node.answered.load(Ordering::Relaxed), 0);
    assert!(at_last(|| w.node.calls().len() == 1), "the fetch behind");
    assert_eq!(outcomes(&w), [1, 0, 0, 0, 0, 0], "answered at once");
    w.node.shut(false);
    assert!(at_last(|| landed(&w)));
    let next = block_on(w.router.quote_cold(&ask())).expect("priced");
    assert_eq!(pools(&next), [deep.key]);
    assert!(next.amount_out > first.amount_out);
    w.router.stop();
}

/// **A decline that stops waiting before its read lands is no "no".** A
/// dust pool of the pair is held, and memory declines the ask; the deep
/// pool the coin derives is on chain, and the node holds its reads past
/// `request.cold_ms`. The request is answered `fetching`, not the
/// decline; once the node answers, the same ask is served through the
/// deep pool. The same where the read fails, and where every flight is
/// taken by another's fetch past the deadline.
///
/// Red (a decline given as memory says it once the wait stops): the
/// first ask declined for its dust.
#[test]
fn a_decline_past_the_deadline_is_answered_fetching_not_no() {
    let w = world(Settings::default(), None, None);
    let mut side = Chain::new();
    let dust = VaultsSpec::new(
        address("cold dust pool"),
        COIN,
        WRAPPED_SOL_MINT,
        [1 << 12, 1 << 12],
    );
    dust.put(&mut side);
    push(&w.router, &side, &keys_of(&dust), 20);
    assert!(wait(&w.router, |r| matches!(
        from_memory(r),
        Err(NoAnswer::LowLiquidity(_) | NoAnswer::Declined(..))
    )));
    let deep = VaultsSpec::canonical(COIN, [1 << 40, 1 << 40]);
    deep.put(&mut w.node.chain.lock().unwrap());
    let fetching = |answer: &Result<Answer, NoAnswer>| matches!(answer, Err(NoAnswer::Fetching(f)) if f.discovering);
    // Past the deadline: its own read held by the node.
    w.node.shut(true);
    let late = block_on(w.router.quote_cold(&ask()));
    assert!(fetching(&late), "told no while its read ran: {late:?}");
    // Past the deadline again: another's flight, not landed.
    let joined = block_on(w.router.quote_cold(&ask()));
    assert!(fetching(&joined), "told no while a read ran: {joined:?}");
    assert_eq!(outcomes(&w), [0, 0, 0, 0, 1, 2], "late twice, once waiting");
    // The read fails.
    w.node.fail.store(true, Ordering::Relaxed);
    w.node.shut(false);
    assert!(at_last(|| landed(&w)));
    let failed = block_on(w.router.quote_cold(&ask()));
    assert!(fetching(&failed), "told no on a failed read: {failed:?}");
    w.node.fail.store(false, Ordering::Relaxed);
    let next = block_on(w.router.quote_cold(&ask())).expect("served by what was read");
    assert_eq!(pools(&next), [deep.key]);
    w.router.stop();
}

/// **A build that stops waiting before its read lands is not built.**
/// The state of [`a_build_waits_for_what_a_read_brings`]: memory prices
/// the pair through the thin pool while the deep pool the coin derives is
/// on chain and not read. Where the quote of a build stops waiting before
/// the read lands, it is answered `fetching`, never the thin route: past
/// the deadline on its own read, past it on another's flight, on a read
/// that fails, and with every flight taken. A quote is answered at once
/// through the thin pool all the same. Once the read lands, the build
/// pays what the deep pool pays, and goes on doing so with the node
/// failing: its coin was looked for in full, and it waits for nothing.
///
/// Red (a build's route given as memory says it once the wait stops):
/// the thin pool's route, past the deadline.
#[test]
fn a_build_that_stops_waiting_before_its_read_lands_is_answered_fetching() {
    let w = world(Settings::default(), None, None);
    let deep = off_market(&w);
    #[expect(
        clippy::result_large_err,
        reason = "the search's own answer, carried in place with no allocation"
    )]
    let build = || block_on(w.router.cold(&ask(), Facts::default(), Kind::Build));
    let fetching = |answer: &Result<Answer, NoAnswer>| matches!(answer, Err(NoAnswer::Fetching(f)) if f.discovering);
    // Past the deadline: its own read held by the node.
    w.node.shut(true);
    let late = build();
    assert!(fetching(&late), "built while its read ran: {late:?}");
    // Past the deadline again: another's flight, not landed.
    let joined = build();
    assert!(fetching(&joined), "built while a read ran: {joined:?}");
    assert_eq!(outcomes(&w), [0, 0, 0, 0, 1, 2], "late twice, once waiting");
    let quote = block_on(w.router.quote_cold(&ask())).expect("priced from memory");
    assert_eq!(
        pools(&quote),
        [address("cold thin pool")],
        "a quote at once"
    );
    // The read fails.
    w.node.fail.store(true, Ordering::Relaxed);
    w.node.shut(false);
    assert!(at_last(|| landed(&w)));
    let failed = build();
    assert!(fetching(&failed), "built on a failed read: {failed:?}");
    // Every flight taken by another's fetch.
    w.node.fail.store(false, Ordering::Relaxed);
    let flights = w.router.ctx.tasks.cold.flights.get().unwrap();
    let others: Vec<Address> = (0..dad_cold::flight::MOST as u64)
        .map(|n| {
            let mut key = [0xfe; 32];
            key[..8].copy_from_slice(&n.to_le_bytes());
            Address::new_from_array(key)
        })
        .collect();
    let taken = flights.take(&others);
    assert!(matches!(taken, dad_cold::flight::Taken::Lead(_)));
    let built = build().expect("priced on the first read even at the flight bound");
    assert!(!flights.in_flight(&others[0]), "the old lead was forgotten");
    drop(taken);
    assert_eq!(pools(&built), [deep.key]);
    // Its coin looked for in full: no wait, the node failing or not.
    w.node.fail.store(true, Ordering::Relaxed);
    let again = build().expect("priced from memory");
    assert_eq!(pools(&again), [deep.key]);
    w.router.stop();
}

/// **Fetches behind answers hold at most half the flights.** A burst of
/// first asks of pairs of two coins, as many coins as there are flights,
/// each pair with a pool in memory, the node holding every read: those
/// whose coins fill half the flights start a fetch behind their answer,
/// the rest are answered from memory with nothing fetched (`busy`; the
/// next ask of such a pair asks again). Then a coin with no route in
/// memory: its request takes a flight and reads (the pool its coin
/// derives is in the call), it is not `busy`; once the node answers, it
/// is served.
///
/// Red (behind fetches take every flight): the coin with no route
/// answered `busy`, nothing read.
#[test]
fn behind_fetches_leave_half_the_flights_to_requests_that_need_a_read() {
    let w = world(Settings::default(), None, None);
    // The flights and the half behind answers are counted to the one:
    // the burst's own. The node holds none of the burst's accounts: a
    // mint the index asks for, read by the reader behind the requests
    // before the feed's write of it lands, is told absent at the node's
    // later slot, and its pool never trades. The reader is off.
    behind_off(&w);
    let most = dad_cold::flight::MOST;
    let mut asks = Vec::new();
    for n in 0..most / 2 {
        let mut side = Chain::new();
        let spec = VaultsSpec::new(
            address(&format!("cold burst pool {n}")),
            address(&format!("cold burst coin {n}")),
            address(&format!("cold burst other {n}")),
            [1 << 32, 1 << 32],
        );
        spec.put(&mut side);
        push(&w.router, &side, &keys_of(&spec), 20);
        asks.push(Ask {
            input: spec.state.quote,
            output: spec.state.base,
            ..ask()
        });
    }
    let held = |r: &Router, ask: &Ask| {
        super::memory(
            &r.ctx,
            &crate::quote::Asked {
                ask: *ask,
                facts: Facts::default(),
            },
        )
        .is_ok()
    };
    assert!(
        wait_most(&w.router, SETTLED, |r| asks.iter().all(|a| held(r, a))),
        "the burst's pools held"
    );
    w.node.shut(true);
    for ask in &asks {
        block_on(w.router.quote_cold(ask)).expect("priced from memory");
    }
    let c = &w.router.ctx.tasks.cold.counts;
    let busy = c.busy.load(Ordering::Relaxed);
    let flights = w.router.ctx.tasks.cold.flights.get().unwrap();
    let in_flight = flights.stats().held;
    // A coin with no route in memory: it needs a read to answer at all.
    let deep = VaultsSpec::canonical(COIN, [1 << 40, 1 << 40]);
    deep.put(&mut w.node.chain.lock().unwrap());
    let late = block_on(w.router.quote_cold(&ask()));
    assert!(matches!(late, Err(NoAnswer::Fetching(_))), "{late:?}");
    assert_eq!(c.busy.load(Ordering::Relaxed), busy, "not busy");
    assert!(
        w.node.calls().iter().any(|call| call.contains(&deep.key)),
        "read"
    );
    assert_eq!(
        in_flight,
        super::BEHIND_MOST as u64,
        "half the flights behind"
    );
    assert_eq!(
        busy,
        (most - super::BEHIND_MOST) as u64 / 2,
        "past half: busy"
    );
    w.node.shut(false);
    assert!(at_last(|| flights.stats().held == 0));
    // What it read landed, then the coin is served from it: a request
    // that read again would be answered at its deadline on a loaded
    // machine, its read still to land.
    assert!(at_last(|| from_memory(&w.router).is_ok()), "landed");
    let answer = block_on(w.router.quote_cold(&ask())).expect("priced");
    assert_eq!(pools(&answer), [deep.key]);
    w.router.stop();
}

/// **A plan that names nothing is counted as that.** A coin whose
/// forgotten pool the index let go is marked left, and stays so while the
/// directory's answer is not whole. Its first ask reads its pool and its
/// derived pools; the second has a route in memory, not looked for in
/// full (the coin left), and its plan names nothing to read: it is
/// answered as memory says it, `unknown`, counted `empty`, not `behind`,
/// and nothing is read.
///
/// Red (`behind` and `fetching` said before the plan ran): counted
/// `behind`, said `fetching`.
#[test]
fn an_answer_whose_plan_names_nothing_is_counted_empty_not_behind() {
    let knobs = Knobs::new();
    let w = world_of(
        Settings::default(),
        Some(STATE),
        Some(Box::new(Turned(knobs.clone()))),
        1,
    );
    // Off: it may read what the pool misses at the node's slot, past the
    // fill's, and the store never forgets it.
    behind_off(&w);
    push(&w.router, &w.chain, &keys_of(&w.pool), 20);
    assert!(wait(&w.router, |r| from_memory(r).is_ok()));
    fill(&w, FILL, 1_000);
    assert!(wait(&w.router, |r| matches!(
        r.store().get(&w.pool.key),
        Got::NotHeld
    )));
    assert!(
        wait(&w.router, |r| r.index().left(&COIN) > 0),
        "marked left"
    );
    knobs.partial.store(true, Ordering::Relaxed);
    let first = block_on(w.router.quote_cold(&ask())).expect("priced by its read");
    assert_eq!(pools(&first), [w.pool.key]);
    assert!(at_last(|| landed(&w)));
    assert!(w.router.index().left(&COIN) > 0, "still left");
    let calls = w.node.calls().len();
    let before = outcomes(&w);
    let second = block_on(w.router.quote_cold(&ask())).expect("priced from memory");
    assert_eq!(pools(&second), [w.pool.key]);
    assert_eq!(second.looked, Looked::Unknown);
    assert!(at_last(|| outcomes(&w) != before && landed(&w)));
    let after = outcomes(&w);
    assert_eq!(after[0], before[0], "not counted behind");
    assert_eq!(after[2], before[2] + 1, "counted empty");
    assert_eq!(w.node.calls().len(), calls, "nothing read");
    w.router.stop();
}

/// **An absence the memo kept from before a hole is read again.** The
/// pool the coin derives was read not on chain at slot 30, its absence
/// kept in `cold.absent` and its row let go by the store (the memo holds
/// it alone, as the store's sweep leaves it). A hole in the feed follows,
/// from slot 30 to 60, and is repaired: the repair reads again what the
/// store holds, never the memo. The pool was created in the hole. The
/// coin's first ask reads the pool again, its absence older than the
/// hole's end, and is priced through it.
///
/// Red (a memo absence believed once any repair is done): handed over as
/// an absence, the pool never read, no price.
#[test]
fn an_absence_the_memo_kept_from_before_a_hole_is_read_again() {
    let w = world(Settings::default(), None, None);
    let memo = w.router.ctx.tasks.cold.absent().unwrap();
    let deep = VaultsSpec::canonical(COIN, [1 << 40, 1 << 40]);
    memo.put(deep.key, 30);
    {
        let mut queue = w.router.ctx.queue.lock().unwrap();
        let _ = dad_source::Sink::push(
            &mut *queue,
            Event::Gap(Gap {
                last: 30,
                resume: 60,
                cause: GapCause::Detached,
            }),
        );
    }
    assert!(
        wait(&w.router, |r| {
            let c = r.store().coverage();
            c.covered_since == 60 && !c.repairing()
        }),
        "the hole repaired: {:?}",
        w.router.store().coverage()
    );
    assert!(!w.router.store().unverified(30), "no slot unverified");
    deep.put(&mut w.node.chain.lock().unwrap());
    let reused = w
        .router
        .ctx
        .tasks
        .cold
        .counts
        .absences_reused
        .load(Ordering::Relaxed);
    let answer = block_on(w.router.quote_cold(&ask()));
    let calls = w.node.calls().concat();
    assert!(calls.contains(&deep.key), "read again: {answer:?}");
    assert_eq!(pools(&answer.expect("priced")), [deep.key]);
    assert_eq!(
        w.router
            .ctx
            .tasks
            .cold
            .counts
            .absences_reused
            .load(Ordering::Relaxed),
        reused,
        "nothing handed over from before the hole"
    );
    w.router.stop();
}

/// The quote that may read is a future a runtime of any thread can poll.
#[test]
fn the_cold_quote_is_send() {
    fn send<T: Send>(_: &T) {}
    let w = noted();
    let ask = ask();
    let request = w.router.quote_cold(&ask);
    send(&request);
    drop(request);
    w.router.stop();
}

/// **`cold-path`, this router's own part**: a quote of a coin whose one
/// pool memory never held, noted in the directory on disk, the node
/// answering at once: the plan (derivation and the directory, on
/// blocking work), one read, the writer's landing and the search again.
/// The median and the 99th of 300 coins, each asked once; what a node's
/// round adds is its own (`--ignored --nocapture`).
#[test]
#[ignore]
fn cold_path_own_part() {
    let root = folder("cold-path");
    let mut settings = Settings::default();
    settings.state.dir = Some(root);
    let w = world(settings, None, None);
    let coins: Vec<Address> = (0..300)
        .map(|n| address(&format!("cold path coin {n}")))
        .collect();
    for (n, coin) in coins.iter().enumerate() {
        let spec = VaultsSpec::new(
            address(&format!("cold path pool {n}")),
            *coin,
            WRAPPED_SOL_MINT,
            [1 << 32, 1 << 32],
        );
        spec.put(&mut w.node.chain.lock().unwrap());
        w.router.directory().note(&note(&spec, 7)).unwrap();
    }
    let mut times = Vec::new();
    for coin in &coins {
        let ask = Ask {
            output: *coin,
            ..ask()
        };
        let started = Instant::now();
        let answer = block_on(w.router.quote_cold(&ask)).expect("priced");
        times.push(started.elapsed());
        assert_eq!(answer.routes[0].steps[0].state_slot, NODE_SLOT);
    }
    times.sort_unstable();
    println!(
        "cold path, own part: median {:?}, p99 {:?}, of {} quotes, {} calls",
        times[times.len() / 2],
        times[times.len() * 99 / 100],
        times.len(),
        w.node.calls().len()
    );
    w.router.stop();
}

/// [`wait`], given up past `most` whatever the store does: what a test
/// waits for that never comes is a failure, not a test that spins while
/// the router writes on.
fn wait_most(router: &Router, most: Duration, until: impl Fn(&Router) -> bool) -> bool {
    let start = Instant::now();
    wait(router, |r| until(r) || start.elapsed() >= most) && until(router)
}

/// How long a test waits for the reader behind the requests.
const BEHIND: Duration = Duration::from_secs(20);

/// **`until` of the router, `most` counted from the store's last write**,
/// not from the call: what can come only once the writer is still (a pool
/// asleep opened by a reader of a moment, which it is only while the
/// store holds what the writer last published) waits while the writer
/// works, however slowly the machine runs it, and `most` more once the
/// store stops moving. A writer that never stops is given up at the
/// [`wait`]'s own most.
fn wait_still(router: &Router, most: Duration, until: impl Fn(&Router) -> bool) -> bool {
    let began = Instant::now();
    let mut writes = router.store().writes();
    let mut still = Instant::now();
    while !until(router) {
        let now = router.store().writes();
        if now != writes {
            writes = now;
            still = Instant::now();
        }
        if still.elapsed() >= most || began.elapsed() >= WAIT_MOST {
            return until(router);
        }
        std::thread::sleep(LOOK);
    }
    true
}

/// `keys` asked of the reader behind the requests at no slot.
fn asks(keys: &[Address]) -> Vec<dad_index::ReadAsk> {
    keys.iter()
        .map(|k| dad_index::ReadAsk::new(*k, 0))
        .collect()
}

/// The most a test waits for the writer to settle what it was fed, the
/// fill of the store among it: past it the test fails, it does not spin
/// on while the reader behind the requests keeps the store moving.
const SETTLED: Duration = Duration::from_secs(300);

/// What the index says of the pool at `key`, as a census reads it.
fn status_of(router: &Router, key: &Address) -> Option<dad_search::market::Status> {
    router
        .ctx
        .index
        .census()
        .pool(key)
        .map(|p| p.status.clone())
}

/// **What the index asks is read behind the requests**: the coin's pool
/// against SOL comes on the feed with its vaults, the coin's mint not
/// held, and no request is made. The index asks for the mint; the reader
/// behind the requests reads it, alone, in one call on the background
/// lane, and the pool routes from memory.
///
/// Red (nobody reads what the index asks): the mint is never held, and
/// no route moves it.
#[test]
fn a_pool_born_on_the_feed_trades_once_its_mint_is_read_behind() {
    let w = world(Settings::default(), None, None);
    let s = w.pool.state;
    push(
        &w.router,
        &w.chain,
        &[w.pool.key, s.base_vault, s.quote_vault, WRAPPED_SOL_MINT],
        20,
    );
    assert!(
        wait_most(&w.router, BEHIND, |r| matches!(
            r.store().get(&COIN),
            Got::Present(..)
        )),
        "the mint read: {:?}",
        status_of(&w.router, &w.pool.key)
    );
    assert_eq!(w.node.calls(), [vec![COIN]], "the mint alone, once");
    let cold = &w.router.ctx.tasks.cold;
    assert_eq!(cold.counts.asked.load(Ordering::Relaxed), 0, "no request");
    assert!(
        wait_most(&w.router, BEHIND, |r| from_memory(r).is_ok()),
        "routes from memory"
    );
    assert_eq!(pools(&from_memory(&w.router).unwrap()), [w.pool.key]);
    assert_eq!(w.node.calls().len(), 1);
    w.router.stop();
}

/// **An image a balance made is read in full behind the requests**: the
/// coin's pool is held, missing its base vault, which the store never
/// held, and a transaction's balance of that vault makes an image of it;
/// the reader behind the requests reads the vault, and the store holds it
/// in full.
///
/// Red (nobody reads an image): the image stays partial.
#[test]
fn an_image_a_balance_made_is_read_in_full_behind() {
    let w = world(Settings::default(), None, None);
    let s = w.pool.state;
    let mut keys = keys_of(&w.pool);
    keys.retain(|k| *k != s.base_vault);
    push(&w.router, &w.chain, &keys, 20);
    use dad_search::market::Status;
    assert!(wait_most(&w.router, BEHIND, |r| matches!(
        status_of(r, &w.pool.key),
        Some(Status::Missing(k)) if k == s.base_vault
    )));
    let tx = dad_ingest::TxSeen {
        signature: [7; 64],
        slot: 21,
        index: 0,
        ok: true,
        keys: vec![s.base_vault],
        writable: vec![true],
        signers: None,
        instructions: Vec::new(),
        balances: vec![dad_source::BalanceWrite {
            account: s.base_vault,
            mint: s.base,
            wallet: w.pool.key,
            token_program: dad_token::address::TOKEN_PROGRAM,
            amount: 1 << 32,
            before: Some(1),
            slot: 21,
            tx_index: 0,
        }],
    };
    let _ = dad_source::Sink::push(
        &mut *w.router.ctx.queue.lock().unwrap(),
        Event::Transaction(tx),
    );
    assert!(
        wait_most(&w.router, BEHIND, |r| matches!(
            r.store().get(&s.base_vault),
            Got::Present(..)
        ) && !r
            .store()
            .partial(&s.base_vault)),
        "read in full: {:?}",
        w.router.store().partial(&s.base_vault)
    );
    assert!(w.node.calls().iter().any(|c| c.contains(&s.base_vault)));
    w.router.stop();
}

/// The program of [`Configured`].
pub(crate) const CONFIGURED_PROGRAM: Address = address("cold configured program");
/// The config every pool of [`Configured`] opens through.
pub(crate) const CONFIG: Address = address("cold configured config");

static CONFIGURED_WATCH: [dad_venue::Watch; 2] = [
    dad_venue::Watch {
        owner: CONFIGURED_PROGRAM,
        role: dad_venue::Role::Pool,
        prefix: &[],
        len: Some(dad_testkit::vaults::LEN),
    },
    dad_venue::Watch {
        owner: CONFIGURED_PROGRAM,
        role: dad_venue::Role::Config,
        prefix: b"config",
        len: Some(6),
    },
];

/// **A made-up venue that names no pair and opens through a config**: the
/// kit's pools of vaults under a program of its own, opened again through
/// it, whose `open` reads
/// [`CONFIG`], an account none of its quotes read, and whose `names`
/// says nothing: its pair is learned only by opening it.
pub(crate) struct Configured(OnceLock<&'static dad_venue::Info>);

pub(crate) static CONFIGURED: Configured = Configured(OnceLock::new());

/// The accounts the kit's module opens a pool of [`Configured`] on: its
/// account as the kit's program's.
struct AsKit<'a> {
    accounts: &'a dyn Accounts,
    pool: Address,
}

impl Accounts for AsKit<'_> {
    fn get(&self, key: &Address) -> Held {
        match self.accounts.get(key) {
            Held::Present(account) if *key == self.pool => Held::Present(Account {
                owner: dad_testkit::vaults::PROGRAM,
                ..account
            }),
            held => held,
        }
    }
}

/// A pool of [`Configured`]: the kit's pool, opened again through its
/// venue, and its accounts read as the kit's program's.
struct ConfiguredPool(Arc<dyn dad_venue::Pool>);

impl dad_venue::Pool for ConfiguredPool {
    fn info(&self) -> &'static dad_venue::Info {
        CONFIGURED.info()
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
        accounts: &dyn Accounts,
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

    fn leg(
        &self,
        req: &dad_venue::LegReq,
        accounts: &dyn Accounts,
        clock: &dad_venue::Clock,
    ) -> Result<dad_venue::Leg, dad_venue::Decline> {
        let pool = self.0.key();
        self.0.leg(req, &AsKit { accounts, pool }, clock)
    }

    fn reopen(
        &self,
        accounts: &dyn Accounts,
    ) -> Option<Result<Arc<dyn dad_venue::Pool>, dad_venue::Refusal>> {
        Some(CONFIGURED.open(&dad_venue::Candidate::account(self.0.key()), accounts))
    }

    fn work_out(&mut self, accounts: &dyn Accounts) {
        if let Some(pool) = Arc::get_mut(&mut self.0) {
            pool.work_out(accounts);
        }
    }
}

impl Venue for Configured {
    fn info(&self) -> &'static dad_venue::Info {
        self.0.get_or_init(|| {
            Box::leak(Box::new(dad_venue::Info {
                id: dad_venue::VenueId(200),
                name: "ColdConfigured",
                label: "Cold Configured",
                aliases: &[],
                program: CONFIGURED_PROGRAM,
                watch: &CONFIGURED_WATCH,
                ..*KIT_VAULTS.info()
            }))
        })
    }

    fn trading(&self, role: dad_venue::Role, data: &[u8]) -> Option<bool> {
        KIT_VAULTS.trading(role, data)
    }

    fn open(
        &self,
        at: &dad_venue::Candidate,
        accounts: &dyn Accounts,
    ) -> Result<Arc<dyn dad_venue::Pool>, dad_venue::Refusal> {
        accounts.owned(&CONFIG, &CONFIGURED_PROGRAM)?;
        let pool = KIT_VAULTS.open(
            at,
            &AsKit {
                accounts,
                pool: at.pool,
            },
        )?;
        Ok(Arc::new(ConfiguredPool(pool)))
    }

    fn row(&self) -> dad_venue::Row {
        KIT_VAULTS.row()
    }
}

/// **A pool that opens through an account none of its quotes read is
/// opened, from the feed and from its note.** A pool of [`Configured`]
/// for the coin comes on the feed with its mints; its venue names no pair
/// and the store does not hold the config. With no request, the config is
/// asked for, wanted and read behind the requests, in one call, and the
/// pool is opened: in the index, and priced once a quote reads its
/// vaults. Then the store forgets the pool and the config; the next quote
/// finds the pool's note, which names the config, and reads the pool, its
/// vaults and the config in one call, and is priced through it.
///
/// Red (an unopened pool's wait asked for by no one): the pool never in
/// the index. Red (a note that names what its quotes read, not what its
/// open reads): the note lacks the config. Red (what a hand let go not
/// handed again): the quote after the store forgot both is `fetching` a
/// vault.
#[test]
fn a_pool_that_opens_through_a_config_is_opened_from_the_feed_and_its_note() {
    let mut modules = kit();
    modules.push(Module::new(&CONFIGURED));
    let w = world_with(
        modules,
        Settings::default(),
        Some(STATE),
        None,
        dad_index::FORGOT,
    );
    let spec = VaultsSpec::new(
        address("cold configured pool"),
        COIN,
        WRAPPED_SOL_MINT,
        [1 << 33, 1 << 33],
    );
    let mut chain = w.chain.clone();
    spec.put(&mut chain);
    let Held::Present(own) = Accounts::get(&chain, &spec.key) else {
        unreachable!()
    };
    chain.put(
        spec.key,
        Account {
            owner: CONFIGURED_PROGRAM,
            ..own
        },
    );
    {
        let mut node = w.node.chain.lock().unwrap();
        *node = chain.clone();
        node.put(CONFIG, account(CONFIGURED_PROGRAM, b"config".to_vec(), 1));
    }
    push(&w.router, &chain, &[spec.key, COIN, WRAPPED_SOL_MINT], 20);
    assert!(
        wait_most(&w.router, BEHIND, |r| status_of(r, &spec.key).is_some()),
        "opened: {:?}",
        w.node.calls()
    );
    assert_eq!(w.node.calls(), [vec![CONFIG]], "the config alone, once");
    let answer = block_on(w.router.quote_cold(&ask()));
    let answer = answer.unwrap_or_else(|no| {
        panic!(
            "{no:?}: {:?} {:?}",
            status_of(&w.router, &spec.key),
            w.node.calls()
        )
    });
    assert_eq!(pools(&answer), [spec.key]);

    // Its note names what its open read, beside what its quotes read.
    let mut notes = Vec::new();
    w.router
        .directory()
        .pools_of(&COIN, None, &mut notes)
        .unwrap();
    let noted = notes.iter().find(|n| n.pool == spec.key).expect("noted");
    for key in [CONFIG, spec.state.base_vault, spec.state.quote_vault] {
        assert!(noted.reads.contains(&key), "{key} noted: {:?}", noted.reads);
    }
    // From here the calls counted are the request's: the immediate ones.
    fill(&w, FILL, 10_000);
    assert!(wait_most(&w.router, BEHIND, |r| [spec.key, CONFIG]
        .iter()
        .all(|k| matches!(r.store().get(k), Got::NotHeld))));
    let before = w.node.immediate().len();
    let answer = block_on(w.router.quote_cold(&ask()));
    let answer = answer.unwrap_or_else(|no| {
        panic!(
            "{no:?}: {:?} {:?} {:?}",
            spec,
            CONFIG,
            &w.node.immediate()[before..]
        )
    });
    assert_eq!(pools(&answer), [spec.key]);
    let calls = w.node.immediate();
    assert_eq!(calls.len(), before + 1, "one round: {:?}", &calls[before..]);
    for key in [
        spec.key,
        CONFIG,
        spec.state.base_vault,
        spec.state.quote_vault,
    ] {
        assert!(calls[before].contains(&key), "{key} in the round");
    }
    w.router.stop();
}

/// `chain` with the pool `spec` made as [`Configured`]'s, and its config
/// on `node` alone.
pub(crate) fn put_configured(spec: &VaultsSpec, chain: &mut Chain, node: &mut Chain) {
    spec.put(chain);
    let Held::Present(own) = Accounts::get(chain, &spec.key) else {
        unreachable!()
    };
    chain.put(
        spec.key,
        Account {
            owner: CONFIGURED_PROGRAM,
            ..own
        },
    );
    *node = chain.clone();
    node.put(CONFIG, account(CONFIGURED_PROGRAM, b"config".to_vec(), 1));
}

/// A router of the kit and [`Configured`], whose node holds the pool
/// returned, of the coin against SOL, and its config; and a chain of them
/// but the config.
fn configured_world(name: &str) -> (World, VaultsSpec, Chain) {
    let mut modules = kit();
    modules.push(Module::new(&CONFIGURED));
    let w = world_with(modules, patient(), Some(STATE), None, dad_index::FORGOT);
    let spec = VaultsSpec::new(address(name), COIN, WRAPPED_SOL_MINT, [1 << 33, 1 << 33]);
    let mut chain = w.chain.clone();
    put_configured(&spec, &mut chain, &mut w.node.chain.lock().unwrap());
    (w, spec, chain)
}

/// **A router held at its state bound opens a pool that names no mint**:
/// at 95 % of it, between two sweeps, the config such a pool of the feed
/// waits for is read with no request, as a mint is: no search reaches the
/// pool to name it.
///
/// Red (the mints alone read past the mark a sweep cuts to): never read,
/// the pool never in the index.
#[test]
fn between_two_sweeps_the_config_a_nameless_pool_waits_for_is_read() {
    let (w, spec, chain) = configured_world("cold configured pool at the bound");
    no_room(&w);
    push(&w.router, &chain, &[spec.key, COIN, WRAPPED_SOL_MINT], 20);
    assert!(
        wait_most(&w.router, BEHIND, |r| status_of(r, &spec.key).is_some()),
        "opened: {:?}",
        w.node.calls()
    );
    w.router.stop();
}

/// **A request opens a pool held that names no mint, by its note**: the
/// pool is held and its config is not, and nobody reads behind the
/// requests. Its note leads the request to the pool, and the pool's module
/// says what it waits for: the config is read and the request is priced.
///
/// Red (a noted pool passed over because its account is held): no route,
/// the config never read.
#[test]
fn a_request_opens_a_held_pool_that_names_no_mint_by_its_note() {
    let (w, spec, chain) = configured_world("cold configured pool held");
    behind_off(&w);
    push(&w.router, &chain, &[spec.key, COIN, WRAPPED_SOL_MINT], 20);
    assert!(wait(&w.router, |r| matches!(
        r.store().get(&spec.key),
        Got::Present(..)
    )));
    let noted = PoolNote {
        venue: CONFIGURED.info().id,
        ..note(&spec, 20)
    };
    w.router.directory().note(&noted).unwrap();
    let answer = block_on(w.router.quote_cold(&ask()));
    let answer = answer.unwrap_or_else(|no| panic!("{no:?}: {:?}", w.node.calls()));
    assert_eq!(pools(&answer), [spec.key]);
    w.router.stop();
}

/// The coin's pool against SOL pushed with its vaults and not its mint:
/// the index asks for the mint, which only the reader behind the
/// requests reads.
fn push_born(w: &World) {
    let s = w.pool.state;
    push(
        &w.router,
        &w.chain,
        &[w.pool.key, s.base_vault, s.quote_vault, WRAPPED_SOL_MINT],
        20,
    );
}

/// Whether the store holds the coin's mint.
fn coin_held(r: &Router) -> bool {
    matches!(r.store().get(&COIN), Got::Present(..))
}

/// **The reader behind the requests reads within the half of the flights
/// fetches behind answers may hold**: while they hold all of it, what
/// the index asks is not read, look after look; once they let it go, it
/// is, in one call, on the background lane.
///
/// Red (the reader takes none of that half): the mint read while the
/// half is held. Red (the immediate lane): the lane.
#[test]
fn the_reader_behind_the_requests_reads_within_the_half_behind_answers_hold() {
    let w = world(Settings::default(), None, None);
    let cold = &w.router.ctx.tasks.cold;
    cold.behind_held
        .fetch_add(super::BEHIND_MOST, Ordering::AcqRel);
    push_born(&w);
    assert!(wait_most(&w.router, BEHIND, |r| status_of(r, &w.pool.key).is_some()));
    let held = Instant::now();
    while held.elapsed() < super::asked::LOOK * 15 {
        assert!(
            w.node.calls().is_empty(),
            "read while the half is held: {:?}",
            w.node.calls()
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    cold.behind_held
        .fetch_sub(super::BEHIND_MOST, Ordering::AcqRel);
    assert!(wait_most(&w.router, BEHIND, coin_held), "read once let go");
    assert_eq!(w.node.calls(), [vec![COIN]]);
    assert_eq!(*w.node.lanes.lock().unwrap(), [Lane::Background]);
    w.router.stop();
}

/// **While a fetch holds a flight, the reader reads nothing**, ten looks
/// in a row at most, then reads all the same: a flight held all along
/// (a lead the test takes) delays what the index asks by those looks,
/// and does not stop it.
///
/// Red (no holding off): the mint read at the first look.
#[test]
fn the_reader_behind_the_requests_holds_off_while_a_fetch_holds_a_flight() {
    let w = world(Settings::default(), None, None);
    let flights = w.router.ctx.tasks.cold.flights.get().unwrap().clone();
    let dad_cold::flight::Taken::Lead(lead) = flights.take(&[address("a fetch's mint")]) else {
        panic!("a flight");
    };
    let pushed = Instant::now();
    push_born(&w);
    assert!(wait_most(&w.router, BEHIND, coin_held), "read all the same");
    let waited = pushed.elapsed();
    assert!(
        waited >= super::asked::LOOK * super::asked::YIELDS,
        "read after {waited:?}"
    );
    assert_eq!(w.node.calls(), [vec![COIN]]);
    drop(lead);
    w.router.stop();
}

/// **What the reader failed to read is asked again**: its reads of the
/// pool's mint fail while the node fails; once the node answers, the
/// mint is read.
///
/// Red (a key taken and let go): the mint never read.
#[test]
fn what_the_reader_behind_the_requests_failed_to_read_is_read_again() {
    let w = world(Settings::default(), None, None);
    w.node.fail.store(true, Ordering::Relaxed);
    push_born(&w);
    assert!(
        wait_most(&w.router, BEHIND, |_| w
            .node
            .answered
            .load(Ordering::Relaxed)
            >= 1),
        "a read failed"
    );
    assert!(!coin_held(&w.router));
    w.node.fail.store(false, Ordering::Relaxed);
    assert!(wait_most(&w.router, BEHIND, coin_held), "read again");
    assert!(
        w.node.calls().iter().all(|c| c == &[COIN]),
        "{:?}",
        w.node.calls()
    );
    w.router.stop();
}

/// [`Configured`], whose pool's account names its pair (as the kit's
/// does): a pool whose config is not held stands in, missing it.
struct NamedConfigured;

static NAMED_CONFIGURED: NamedConfigured = NamedConfigured;

impl Venue for NamedConfigured {
    fn info(&self) -> &'static dad_venue::Info {
        CONFIGURED.info()
    }

    fn names(&self, role: dad_venue::Role, data: &[u8]) -> Option<dad_venue::Named> {
        KIT_VAULTS.names(role, data)
    }

    fn trading(&self, role: dad_venue::Role, data: &[u8]) -> Option<bool> {
        CONFIGURED.trading(role, data)
    }

    fn open(
        &self,
        at: &dad_venue::Candidate,
        accounts: &dyn Accounts,
    ) -> Result<Arc<dyn dad_venue::Pool>, dad_venue::Refusal> {
        CONFIGURED.open(at, accounts)
    }

    fn row(&self) -> dad_venue::Row {
        CONFIGURED.row()
    }
}

/// **A pool that stands in for a config not held has its config read
/// with no request**: a pool of [`NamedConfigured`] comes on the feed
/// with its vaults and mints, its config not held; it stands in missing
/// the config, which the reader behind the requests reads, alone, and the
/// pool is opened and routes from memory.
///
/// Red (a stand-in's wait asked for by no one): missing the config for
/// ever.
#[test]
fn a_pool_that_stands_in_for_its_config_is_opened_with_no_request() {
    let mut modules = kit();
    modules.push(Module::new(&NAMED_CONFIGURED));
    let w = world_with(modules, Settings::default(), None, None, dad_index::FORGOT);
    let spec = VaultsSpec::new(
        address("cold named configured pool"),
        COIN,
        WRAPPED_SOL_MINT,
        [1 << 33, 1 << 33],
    );
    let mut chain = w.chain.clone();
    spec.put(&mut chain);
    let Held::Present(own) = Accounts::get(&chain, &spec.key) else {
        unreachable!()
    };
    chain.put(
        spec.key,
        Account {
            owner: CONFIGURED_PROGRAM,
            ..own
        },
    );
    {
        let mut node = w.node.chain.lock().unwrap();
        *node = chain.clone();
        node.put(CONFIG, account(CONFIGURED_PROGRAM, b"config".to_vec(), 1));
    }
    let s = spec.state;
    push(
        &w.router,
        &chain,
        &[
            spec.key,
            s.base_vault,
            s.quote_vault,
            COIN,
            WRAPPED_SOL_MINT,
        ],
        20,
    );
    use dad_search::market::Status;
    assert!(
        wait_most(&w.router, BEHIND, |r| status_of(r, &spec.key)
            .is_some_and(|s| s != Status::Missing(CONFIG))),
        "opened: {:?} {:?}",
        status_of(&w.router, &spec.key),
        w.node.calls()
    );
    assert_eq!(w.node.calls(), [vec![CONFIG]], "the config alone, once");
    assert!(
        wait_most(&w.router, BEHIND, |r| from_memory(r).is_ok()),
        "routes from memory"
    );
    w.router.stop();
}

/// An account of [`Configured`]'s program that none of its watches
/// claims: read by a pool's open beside the config, as a map an order
/// book's swaps read that a feed is not asked to stream.
const MAP: Address = address("cold configured map");

/// [`NamedConfigured`], whose open reads [`MAP`] once it holds the
/// config.
struct NamedMapped;

static NAMED_MAPPED: NamedMapped = NamedMapped;

impl Venue for NamedMapped {
    fn info(&self) -> &'static dad_venue::Info {
        CONFIGURED.info()
    }

    fn names(&self, role: dad_venue::Role, data: &[u8]) -> Option<dad_venue::Named> {
        KIT_VAULTS.names(role, data)
    }

    fn trading(&self, role: dad_venue::Role, data: &[u8]) -> Option<bool> {
        CONFIGURED.trading(role, data)
    }

    fn open(
        &self,
        at: &dad_venue::Candidate,
        accounts: &dyn Accounts,
    ) -> Result<Arc<dyn dad_venue::Pool>, dad_venue::Refusal> {
        accounts.owned(&CONFIG, &CONFIGURED_PROGRAM)?;
        accounts.owned(&MAP, &CONFIGURED_PROGRAM)?;
        CONFIGURED.open(at, accounts)
    }

    fn row(&self) -> dad_venue::Row {
        CONFIGURED.row()
    }
}

/// **A pool that stands in for an account no venue claims has it read
/// and kept, and is opened**: a pool of [`NamedMapped`] comes on the feed
/// with its vaults and mints, the config and the map not held. It stands
/// in missing the config, which is read; then, opened again from that
/// state, missing the map, which is wanted in its unit, read and kept, and
/// the pool is opened and routes from memory. No write is dropped.
///
/// Red (the wait of a pool opened again from a state not wanted): the
/// map's read is dropped, as an account no venue claims and no row
/// holds, read again and dropped again, the pool missing it for ever.
#[test]
fn a_pool_that_waits_for_an_account_no_venue_claims_is_opened() {
    let mut modules = kit();
    modules.push(Module::new(&NAMED_MAPPED));
    let w = world_with(modules, Settings::default(), None, None, dad_index::FORGOT);
    let spec = VaultsSpec::new(
        address("cold named mapped pool"),
        COIN,
        WRAPPED_SOL_MINT,
        [1 << 33, 1 << 33],
    );
    let mut chain = w.chain.clone();
    spec.put(&mut chain);
    let Held::Present(own) = Accounts::get(&chain, &spec.key) else {
        unreachable!()
    };
    chain.put(
        spec.key,
        Account {
            owner: CONFIGURED_PROGRAM,
            ..own
        },
    );
    {
        let mut node = w.node.chain.lock().unwrap();
        *node = chain.clone();
        node.put(CONFIG, account(CONFIGURED_PROGRAM, b"config".to_vec(), 1));
        node.put(
            MAP,
            account(CONFIGURED_PROGRAM, b"an unclaimed map".to_vec(), 1),
        );
    }
    let s = spec.state;
    push(
        &w.router,
        &chain,
        &[
            spec.key,
            s.base_vault,
            s.quote_vault,
            COIN,
            WRAPPED_SOL_MINT,
        ],
        20,
    );
    use dad_search::market::Status;
    assert!(
        wait_most(&w.router, BEHIND, |r| status_of(r, &spec.key).is_some_and(
            |s| s != Status::Missing(CONFIG) && s != Status::Missing(MAP)
        )),
        "opened: {:?} {:?}",
        status_of(&w.router, &spec.key),
        w.node.calls()
    );
    assert!(matches!(w.router.store().get(&MAP), Got::Present(..)));
    assert!(
        w.router
            .store()
            .known_drops()
            .all(|(_, dropped)| dropped == 0),
        "dropped: {:?}",
        w.router.store().known_drops().collect::<Vec<_>>()
    );
    assert!(
        wait_most(&w.router, BEHIND, |r| from_memory(r).is_ok()),
        "routes from memory"
    );
    w.router.stop();
}

/// **A router held at its state bound reads what the index asks between
/// two sweeps**: a sweep cuts the tier to 90 % of its bound and the next
/// comes at the bound, so the tier is past 90 % nearly all the time. At
/// 95 % the mint of a pool the feed brought is read with no request.
///
/// Red (the reader stops at the mark a sweep cuts to): never read, and
/// the pool is missing its mint until a request comes for it.
#[test]
fn between_two_sweeps_the_mint_of_a_pool_the_feed_brings_is_read_with_no_request() {
    let w = world(Settings::default(), Some(STATE), None);
    no_room(&w);
    push_born(&w);
    assert!(
        wait_most(&w.router, BEHIND, coin_held),
        "the mint held: {:?}, calls {:?}",
        w.router.store().get(&COIN),
        w.node.calls()
    );
    w.router.stop();
}

/// **The reader behind the requests reads nothing while the state tier
/// is about to be swept**: from 99 % of its bound, an account the index
/// asks is neither read nor taken, look after look; once the tier is
/// under it again, it is read.
///
/// Red (the tier not asked): read at the bound.
#[test]
fn the_reader_behind_the_requests_reads_nothing_while_the_store_is_at_its_bound() {
    let w = world(Settings::default(), Some(STATE), None);
    let ledger = w.router.ledger();
    let part = ledger.part("index.pools").unwrap();
    let fill = at_bound(&w);
    w.router.ctx.index.fetch_again(&asks(&[COIN]));
    let waiting = w.router.ctx.index.fetch_waiting();
    assert_eq!(
        block_on(super::asked::look(&w.router.ctx)),
        super::asked::Looked::NoRoom
    );
    assert_eq!(w.router.ctx.index.fetch_waiting(), waiting, "nothing taken");
    let looked = Instant::now();
    while looked.elapsed() < super::asked::LOOK * 5 {
        assert!(w.node.calls().is_empty(), "read: {:?}", w.node.calls());
        std::thread::sleep(Duration::from_millis(5));
    }
    ledger.credit(part, 1, fill);
    assert!(
        wait_most(&w.router, BEHIND, |_| w
            .node
            .calls()
            .iter()
            .any(|c| c.contains(&COIN))),
        "read once there is room: {:?}",
        w.node.calls()
    );
    w.router.stop();
}

/// **One call of the reader behind the requests reads a round at most**:
/// a hundred accounts asked are read in calls of
/// [`ROUND`](super::asked::ROUND) keys at most, the oldest first.
///
/// Red (no cap): one call of a hundred.
#[test]
fn the_reader_behind_the_requests_reads_a_round_at_most_a_call() {
    let w = world(Settings::default(), None, None);
    let keys: Vec<Address> = (0..100)
        .map(|n| address(&format!("cold asked {n}")))
        .collect();
    w.router.ctx.index.fetch_again(&asks(&keys));
    let read = |w: &World| w.node.calls().iter().map(Vec::len).sum::<usize>();
    assert!(
        wait_most(&w.router, BEHIND, |_| read(&w) >= keys.len()),
        "{:?}",
        w.node.calls()
    );
    let calls = w.node.calls();
    let most = super::asked::ROUND;
    assert!(calls.iter().all(|c| c.len() <= most), "{calls:?}");
    assert!(calls.len() >= keys.len().div_ceil(most), "{calls:?}");
    // Among these keys (the index asks too for what the world's own
    // pools miss, read before them), the oldest first.
    let order: Vec<Address> = calls
        .iter()
        .flatten()
        .filter(|k| keys.contains(k))
        .copied()
        .collect();
    assert!(
        keys[..most - 2].iter().all(|k| order[..most].contains(k)),
        "the oldest first"
    );
    w.router.stop();
}

/// **What a pool's open read is kept with the pool**: a pool of
/// [`Configured`], opened once the reader behind the requests read its
/// config, is written again while the store forgets other pools; the
/// config, wanted in the pool's unit, stays held as long as the pool, and
/// the pool trades.
///
/// Red (what the open read not wanted in the pool's unit): the config,
/// an account alone, forgotten before the pool.
#[test]
fn what_a_pools_open_read_is_kept_with_the_pool() {
    let mut modules = kit();
    modules.push(Module::new(&CONFIGURED));
    let w = world_with(
        modules,
        Settings::default(),
        Some(STATE),
        None,
        dad_index::FORGOT,
    );
    let spec = VaultsSpec::new(
        address("cold configured kept pool"),
        COIN,
        WRAPPED_SOL_MINT,
        [1 << 33, 1 << 33],
    );
    let mut chain = w.chain.clone();
    spec.put(&mut chain);
    let Held::Present(own) = Accounts::get(&chain, &spec.key) else {
        unreachable!()
    };
    chain.put(
        spec.key,
        Account {
            owner: CONFIGURED_PROGRAM,
            ..own
        },
    );
    {
        let mut node = w.node.chain.lock().unwrap();
        *node = chain.clone();
        node.put(CONFIG, account(CONFIGURED_PROGRAM, b"config".to_vec(), 1));
    }
    let s = spec.state;
    let keys = [spec.key, s.base_vault, s.quote_vault];
    push(&w.router, &chain, &[spec.key, COIN, WRAPPED_SOL_MINT], 20);
    assert!(wait_most(&w.router, BEHIND, |r| status_of(r, &spec.key).is_some()));
    push(&w.router, &chain, &keys, 21);
    use dad_search::market::Status;
    assert!(
        wait_most(&w.router, BEHIND, |r| status_of(r, &spec.key)
            == Some(Status::Trades)),
        "opened: {:?}",
        status_of(&w.router, &spec.key)
    );
    // The fill's mints are not read: what goes is the store's choice
    // among what the feed wrote, which the reader's reads would change.
    behind_off(&w);
    for i in 0..5u64 {
        let from = 6_000 + i * 1_100;
        fill(&w, FILL / 5, from);
        push(&w.router, &chain, &keys, from + FILL / 20 + 50);
    }
    assert!(matches!(w.router.store().get(&spec.key), Got::Present(..)));
    assert!(
        matches!(w.router.store().get(&CONFIG), Got::Present(..)),
        "the config kept with its pool"
    );
    // A pool asleep is woken by a reader of a moment, as the census is,
    // only while the store holds what the writer last published: asked
    // again until the writer is still. It is not when the last write is
    // applied: it goes on forgetting the fills' states, a step of rows
    // a turn, each a write of the store.
    assert!(
        wait_still(&w.router, BEHIND, |r| status_of(r, &spec.key)
            == Some(Status::Trades)),
        "{:?}",
        status_of(&w.router, &spec.key)
    );
    w.router.stop();
}

/// **A first quote does not wait on the reader behind the requests**:
/// while the background lane's calls are held (a pacer giving way to
/// immediate calls, a background read asked again), the reader reads the
/// mint of a pool the feed brought; a quote of its coin then reads on its
/// own lane and is priced within its deadline.
///
/// Red (the reader under the requests' flights): the quote waits for
/// the reader's flight of the mint and is answered `fetching` past its
/// deadline.
#[test]
fn a_first_quote_does_not_wait_on_the_reader_behind_the_requests() {
    let w = world(Settings::default(), None, None);
    w.node.slow_background.store(true, Ordering::Relaxed);
    push_born(&w);
    assert!(
        wait_most(&w.router, BEHIND, |_| w.node.calls() == [vec![COIN]]),
        "the reader reads the mint: {:?}",
        w.node.calls()
    );
    let answer = block_on(w.router.quote_cold(&ask()));
    w.node.slow_background.store(false, Ordering::Relaxed);
    w.node.shut(false);
    let answer = answer.expect("priced on its own read");
    assert_eq!(pools(&answer), [w.pool.key]);
    w.router.stop();
}

/// **An absence kept is handed over by a reader that reads nothing**:
/// while the fetches behind answers hold their half of the flights, the
/// coin's pool comes on the feed without its mint, whose absence
/// `cold.absent` keeps and the store does not hold. The index asks for
/// the mint and for an account to read; the reader's look finds no room
/// to read that account, and hands the mint's absence over all the same,
/// with no call: it needs no read and no flight.
///
/// Red (the absences a look gathered dropped where it reads nothing):
/// the store never holds it.
#[test]
fn an_absence_kept_is_handed_over_by_a_reader_that_reads_nothing() {
    let w = world(Settings::default(), None, None);
    let cold = &w.router.ctx.tasks.cold;
    cold.behind_held
        .fetch_add(super::BEHIND_MOST, Ordering::AcqRel);
    let slot = NODE_SLOT.max(w.router.store().coverage().covered_since);
    cold.absent().unwrap().put(COIN, slot);
    assert!(matches!(w.router.store().get(&COIN), Got::NotHeld));
    w.router
        .ctx
        .index
        .fetch_again(&asks(&[address("cold an account to read")]));
    push_born(&w);
    assert!(
        wait_most(&w.router, BEHIND, |r| matches!(
            r.store().get(&COIN),
            Got::Absent(s) if s == slot
        )),
        "handed over: {:?}",
        w.router.store().get(&COIN)
    );
    assert!(w.node.calls().is_empty(), "{:?}", w.node.calls());
    cold.behind_held
        .fetch_sub(super::BEHIND_MOST, Ordering::AcqRel);
    w.router.stop();
}

/// The answers the reader behind the requests took as a node behind the
/// feed's: not on chain below the slot of their ask.
fn stale(r: &Router) -> u64 {
    r.ctx.tasks.cold.counts.stale_behind.load(Ordering::Relaxed)
}

/// The answers of requests' reads counted from a node behind the feed.
fn stale_read(r: &Router) -> u64 {
    r.ctx.tasks.cold.counts.stale.load(Ordering::Relaxed)
}

/// Whether the index lists the pool at `pool` under the coin: its state
/// is published before the coin's lists are, and a request reads what
/// the lists hold.
fn coin_lists(r: &Router, pool: &Address) -> bool {
    use dad_search::market::Pinned as _;
    let index = &r.ctx.index;
    let Some(mint) = index.mint(&COIN) else {
        return false;
    };
    let mut edges = dad_search::market::Edges::new();
    index.edges(mint, &mut edges);
    edges
        .iter()
        .any(|e| index.pool(e.pool).is_some_and(|p| p.held().key == *pool))
}

/// Whether the reader behind the requests makes `n` looks more, each
/// awaited at last: what a test reads over its looks is counted in looks,
/// not in the time they took.
fn looks_pass(w: &World, n: u64) -> bool {
    let looks = || w.router.ctx.tasks.cold.asked.looks();
    let from = looks();
    at_last(|| looks() >= from + n)
}

/// The node's calls that read the coin's mint.
fn coin_reads(w: &World) -> usize {
    w.node.calls().iter().filter(|c| c.contains(&COIN)).count()
}

/// **A mint read from a node behind the feed is no absence**: the coin's
/// pool comes on the feed at slot 20 with its vaults, its mint made in
/// that slot and never written again (a coin's mint is followed by key
/// once wanted, and a fixed supply writes nothing). The node the reader
/// asks is a few slots behind: it answers the mint `null` at slot 15,
/// below the slot of the pool's account that asked for it. That is no
/// absence: the store never holds the mint absent, the answer is counted
/// and the mint asked again. Once the node has caught up, a request for
/// the coin is priced through the pool.
///
/// Red (an answer below the ask's slot taken as an absence): the mint
/// held absent at 15, the coin `no_route` for good.
#[test]
fn a_mint_read_from_a_node_behind_the_feed_is_read_again() {
    let w = world(Settings::default(), None, None);
    {
        let mut node = w.node.chain.lock().unwrap();
        node.gone(COIN);
    }
    w.node.slot.store(15, Ordering::Relaxed);
    push_born(&w);
    let answered = wait_most(&w.router, BEHIND, |r| {
        stale(r) > 0 || matches!(r.store().get(&COIN), Got::Absent(_))
    });
    let mint = w.router.store().get(&COIN);
    assert!(answered, "the node behind read: {:?}", w.node.calls());
    assert!(
        !matches!(mint, Got::Absent(_)),
        "no absence from a node behind: {mint:?}, pool {:?}",
        status_of(&w.router, &w.pool.key)
    );
    // The node catches up.
    {
        let mut node = w.node.chain.lock().unwrap();
        let Held::Present(mint) = Accounts::get(&w.chain, &COIN) else {
            panic!("the coin's mint")
        };
        node.put(COIN, mint);
    }
    w.node.slot.store(30, Ordering::Relaxed);
    let first = block_on(w.router.quote_cold(&ask()));
    let second = block_on(w.router.quote_cold(&ask()));
    eprintln!(
        "first {:?}\nsecond {:?}\nmint {:?}, pool {:?}, calls {:?}",
        first.as_ref().map(pools),
        second.as_ref().map(pools),
        w.router.store().get(&COIN),
        status_of(&w.router, &w.pool.key),
        w.node.calls()
    );
    let answer = second.expect("priced once the node has caught up");
    assert_eq!(pools(&answer), [w.pool.key]);
    assert!(coin_held(&w.router));
    w.router.stop();
}

/// **A mint a node behind never answers stays asked, read with a backoff
/// and counted**: the node stays at slot 15, below the pool's account
/// that asked for the mint. Over forty looks the mint is read a few
/// times, each answer counted, the looks between them twice as many each
/// time; never held absent, and still asked. A true absence, answered at
/// the slot of the ask, is then kept.
///
/// Red (no backoff): the mint read every look.
#[test]
fn a_mint_a_node_behind_never_answers_stays_asked_with_a_backoff() {
    let w = world(Settings::default(), None, None);
    {
        let mut node = w.node.chain.lock().unwrap();
        node.gone(COIN);
    }
    w.node.slot.store(15, Ordering::Relaxed);
    push_born(&w);
    assert!(
        wait_most(&w.router, BEHIND, |r| stale(r) > 0),
        "{:?}",
        w.node.calls()
    );
    let from = coin_reads(&w);
    assert!(looks_pass(&w, 40), "forty looks");
    let reads = coin_reads(&w) - from;
    assert!(
        (1..=10).contains(&reads),
        "read again {reads} times in forty looks"
    );
    assert!(
        wait_most(&w.router, BEHIND, |r| stale(r) as usize == coin_reads(&w)),
        "each counted: {} of {}",
        stale(&w.router),
        coin_reads(&w)
    );
    assert!(matches!(w.router.store().get(&COIN), Got::NotHeld));
    assert!(
        wait_most(&w.router, BEHIND, |r| r.ctx.index.fetch_waiting() == 1),
        "still asked"
    );
    // At the slot of its ask, the node's `null` is an absence.
    w.node.slot.store(20, Ordering::Relaxed);
    assert!(
        wait_most(&w.router, BEHIND, |r| matches!(
            r.store().get(&COIN),
            Got::Absent(20)
        )),
        "a true absence kept: {:?}",
        w.router.store().get(&COIN)
    );
    w.router.stop();
}

/// **What the reader always fails to read is read with a backoff**: while
/// the node fails, the pool's mint is read a few times in forty looks,
/// not every look, each round counted failed; once the node answers, the
/// mint is read.
///
/// Red (no backoff): the mint read every look.
#[test]
fn what_the_reader_behind_the_requests_always_fails_to_read_is_read_with_a_backoff() {
    let w = world(Settings::default(), None, None);
    w.node.fail.store(true, Ordering::Relaxed);
    push_born(&w);
    assert!(
        wait_most(&w.router, BEHIND, |_| w
            .node
            .answered
            .load(Ordering::Relaxed)
            >= 1),
        "a read failed"
    );
    let from = coin_reads(&w);
    assert!(looks_pass(&w, 40), "forty looks");
    let reads = coin_reads(&w) - from;
    assert!(
        (1..=10).contains(&reads),
        "read again {reads} times in forty looks"
    );
    let failed = |r: &Router| r.ctx.tasks.cold.asked.failed() as usize;
    assert!(
        wait_most(&w.router, BEHIND, |r| failed(r) == coin_reads(&w)),
        "each counted: {} of {}",
        failed(&w.router),
        coin_reads(&w)
    );
    w.node.fail.store(false, Ordering::Relaxed);
    assert!(wait_most(&w.router, BEHIND, coin_held), "read again");
    w.router.stop();
}

/// **A mint a request reads from a node behind the feed is no absence**:
/// with the reader behind the requests off, a request for the coin reads
/// its pool's mint itself; the node, at slot 15, answers it `null`, below
/// the pool's account that names it (20). The answer is not handed over
/// but counted, and the mint asked of the reader again; once the node
/// has caught up, the next request reads it and is priced through the
/// pool.
///
/// Red (a request's `null` taken as an absence whatever its slot): the
/// mint held absent at 15.
#[test]
fn a_mint_a_request_reads_from_a_node_behind_is_no_absence() {
    let w = world(Settings::default(), None, None);
    behind_off(&w);
    {
        let mut node = w.node.chain.lock().unwrap();
        node.gone(COIN);
    }
    w.node.slot.store(15, Ordering::Relaxed);
    push_born(&w);
    assert!(
        wait_most(&w.router, BEHIND, |r| coin_lists(r, &w.pool.key)),
        "the pool listed under its coin"
    );
    let first = block_on(w.router.quote_cold(&ask()));
    let mint = w.router.store().get(&COIN);
    let stale = w.router.ctx.tasks.cold.counts.stale.load(Ordering::Relaxed);
    eprintln!(
        "first {:?}, mint {mint:?}, calls {:?}",
        first.as_ref().map(pools),
        w.node.calls()
    );
    assert!(
        w.node.immediate().iter().any(|c| c.contains(&COIN)),
        "the request read the mint"
    );
    assert!(!matches!(mint, Got::Absent(_)), "no absence: {mint:?}");
    assert!(stale >= 1, "counted");
    assert!(w.router.ctx.index.fetch_waiting() >= 1, "asked again");
    {
        let mut node = w.node.chain.lock().unwrap();
        let Held::Present(mint) = Accounts::get(&w.chain, &COIN) else {
            panic!("the coin's mint")
        };
        node.put(COIN, mint);
    }
    w.node.slot.store(30, Ordering::Relaxed);
    let _ = block_on(w.router.quote_cold(&ask()));
    let answer = block_on(w.router.quote_cold(&ask())).expect("priced");
    assert_eq!(pools(&answer), [w.pool.key]);
    w.router.stop();
}

/// **A mint held absent from before its pool came is read again**: a
/// request for the coin, before any pool of it is held, reads its mint
/// from a node behind the feed, at slot 15: `null`, which nothing held
/// says is too old, is the mint's absence. The pool comes on the feed at
/// 20; its first open asks for its mint at 20, an absence older than its
/// own account, and the reader behind the requests reads it from the
/// node, now caught up: the mint is held.
///
/// Red (only a mint not held asked for): the mint never read again.
#[test]
fn a_mint_held_absent_from_before_its_pool_is_read_again() {
    let w = world(Settings::default(), None, None);
    {
        let mut node = w.node.chain.lock().unwrap();
        node.gone(COIN);
    }
    w.node.slot.store(15, Ordering::Relaxed);
    let _ = block_on(w.router.quote_cold(&ask()));
    assert!(
        matches!(w.router.store().get(&COIN), Got::Absent(15)),
        "{:?}, calls {:?}",
        w.router.store().get(&COIN),
        w.node.calls()
    );
    {
        let mut node = w.node.chain.lock().unwrap();
        let Held::Present(mint) = Accounts::get(&w.chain, &COIN) else {
            panic!("the coin's mint")
        };
        node.put(COIN, mint);
    }
    w.node.slot.store(30, Ordering::Relaxed);
    push_born(&w);
    assert!(
        wait_most(&w.router, BEHIND, coin_held),
        "read again: {:?}, calls {:?}",
        w.router.store().get(&COIN),
        w.node.calls()
    );
    w.router.stop();
}

/// A pool of a Token-2022 coin against SOL, whose list reads its coin's
/// mint: a pool that lacks it is missing it, and asks for it at each
/// write. On the test's chain and the node's.
fn t22_pool(w: &World, coin: Address) -> (VaultsSpec, Chain) {
    let spec = VaultsSpec::new(
        address("cold t22 pool"),
        coin,
        WRAPPED_SOL_MINT,
        [1 << 32, 1 << 32],
    )
    .programs(
        dad_token::address::TOKEN_2022_PROGRAM,
        dad_token::address::TOKEN_PROGRAM,
    );
    let mut chain = w.chain.clone();
    spec.put(&mut chain);
    spec.put(&mut w.node.chain.lock().unwrap());
    (spec, chain)
}

/// The pool `spec` written again at `slot`, its bytes changed.
fn write_again(w: &World, chain: &mut Chain, spec: &VaultsSpec, slot: u64) {
    let bps = 30 + u16::try_from(slot % 2).unwrap();
    chain.put(spec.key, spec.fee(bps).account());
    push(&w.router, chain, &[spec.key], slot);
    let written =
        |r: &Router| matches!(r.store().get(&spec.key), Got::Present(_, s, _) if s == slot);
    assert!(wait(&w.router, written), "written at {slot}");
}

/// **The mint of a pool written every slot is read from a node one slot
/// behind the feed**: a pool of a Token-2022 coin, whose list reads its
/// mint, comes on the feed without it at slot 20 and is written again
/// every slot after; the mint is old, on chain at every slot the node
/// answers at. The node is one slot behind the pool's newest write, as a
/// node behind a gRPC feed is. No request is made: the reader behind the
/// requests reads the mint, at whatever slot the node is at.
///
/// Red (the reader taking only answers at or past the newest write that
/// asked, with that write's slot kept on the ask): every answer below
/// it, the mint never held while the pool is written. A present answer
/// dropped below the ask's slot alone is caught by
/// `a_mint_on_chain_read_from_a_node_behind_its_pool_is_held`.
#[test]
fn a_mint_of_a_pool_written_every_slot_is_read_from_a_node_a_slot_behind() {
    let w = world(Settings::default(), None, None);
    let coin = address("cold t22 coin");
    let (spec, mut chain) = t22_pool(&w, coin);
    let _ = w.node.behind_of.set((w.router.ctx.store.clone(), spec.key));
    let s = spec.state;
    push(
        &w.router,
        &chain,
        &[spec.key, s.base_vault, s.quote_vault, WRAPPED_SOL_MINT],
        20,
    );
    assert!(
        wait_most(&w.router, BEHIND, |r| status_of(r, &spec.key)
            == Some(dad_search::market::Status::Missing(coin))),
        "missing its mint: {:?}",
        status_of(&w.router, &spec.key)
    );
    let held = |r: &Router| matches!(r.store().get(&coin), Got::Present(..));
    // A write a slot until the mint is held, a bounded number of them:
    // the reader reads one round a look.
    let mut slot = 20;
    while !held(&w.router) && slot < 100 {
        assert!(looks_pass(&w, 1), "a look");
        slot += 1;
        write_again(&w, &mut chain, &spec, slot);
    }
    assert!(
        held(&w.router),
        "the mint read by slot {slot}: calls {:?}",
        w.node.calls()
    );
    w.router.stop();
}

/// **A request reads the mint of its pool from a node one slot behind
/// the pool's newest write**: with the reader behind the requests off,
/// the coin's pool comes on the feed at 20, its mint made in that slot;
/// the node, one slot behind the pool's newest write, answers a first
/// request at 19 (the mint not on chain there: no absence). The pool is
/// written at 21; the node, at 20, holds the mint. A request for the
/// coin reads it and is priced.
///
/// Red (a request's read held to the newest write of the pool that
/// names the mint): refused, answered `fetching`, at every write.
#[test]
fn a_request_reads_a_mint_from_a_node_a_slot_behind_the_pools_newest_write() {
    let w = world(Settings::default(), None, None);
    behind_off(&w);
    let _ = w
        .node
        .behind_of
        .set((w.router.ctx.store.clone(), w.pool.key));
    w.node.born.lock().unwrap().push((COIN, 20));
    push_born(&w);
    assert!(
        wait_most(&w.router, BEHIND, |r| coin_lists(r, &w.pool.key)),
        "the pool listed under its coin"
    );
    let first = block_on(w.router.quote_cold(&ask()));
    let stale = w.router.ctx.tasks.cold.counts.stale.load(Ordering::Relaxed);
    assert!(
        !matches!(w.router.store().get(&COIN), Got::Absent(_)),
        "no absence at 19: {first:?}"
    );
    assert!(stale >= 1, "the null at 19 counted");
    let mut chain = w.chain.clone();
    write_again(&w, &mut chain, &w.pool, 21);
    let second = block_on(w.router.quote_cold(&ask()));
    let third = block_on(w.router.quote_cold(&ask()));
    eprintln!(
        "first {:?}\nsecond {:?}\nthird {:?}\nmint {:?}, calls {:?}",
        first.as_ref().map(pools),
        second.as_ref().map(pools),
        third.as_ref().map(pools),
        w.router.store().get(&COIN),
        w.node.calls()
    );
    let answer = third.expect("priced: the node holds the mint");
    assert_eq!(pools(&answer), [w.pool.key]);
    w.router.stop();
}

/// **A mint held absent from before its pool came is read again though
/// its ask was let go**: a request for the coin, before any pool of it is
/// held, reads its mint from a node at 15: `null`, its absence, held and
/// kept. The pool comes on the feed at 20 and its first open asks for
/// the mint there; before the reader behind the requests takes that ask,
/// the index's asks run past their bound ([`dad_index::ASKED`]) and the
/// oldest, the mint's, is let go (counted). The node, caught up, holds
/// the mint. The pool is refused `absent` for its mint; the mint is
/// below the slot of the pool's account that names it, so it is read
/// again, and a request is priced.
///
/// Red (a "no" on memory answered with no read while the mint is held
/// absent below its pool's slot): never read again, every request
/// `no_route`. Red (the plan hands a kept absence whatever its slot):
/// the same.
#[test]
fn a_mint_held_absent_below_its_pool_is_read_again_when_its_ask_was_let_go() {
    let w = world(Settings::default(), None, None);
    behind_off(&w);
    {
        let mut node = w.node.chain.lock().unwrap();
        node.gone(COIN);
    }
    w.node.slot.store(15, Ordering::Relaxed);
    let _ = block_on(w.router.quote_cold(&ask()));
    assert!(matches!(w.router.store().get(&COIN), Got::Absent(15)));
    {
        let mut node = w.node.chain.lock().unwrap();
        let Held::Present(mint) = Accounts::get(&w.chain, &COIN) else {
            panic!("the coin's mint")
        };
        node.put(COIN, mint);
    }
    w.node.slot.store(30, Ordering::Relaxed);
    push_born(&w);
    assert!(
        wait_most(&w.router, BEHIND, |r| coin_lists(r, &w.pool.key)),
        "the pool listed under its coin"
    );
    let index = &w.router.ctx.index;
    let dropped = index.fetch_dropped();
    let others: Vec<dad_index::ReadAsk> = (0..dad_index::ASKED)
        .map(|n| dad_index::ReadAsk::new(address(&format!("cold other {n}")), 0))
        .collect();
    index.fetch_again(&others);
    assert!(index.fetch_dropped() > dropped, "the oldest let go");
    let mut waiting = Vec::new();
    index.fetch_some(dad_index::ASKED, &mut waiting);
    assert!(
        !waiting.iter().any(|a| a.key == COIN),
        "the mint's ask let go"
    );
    w.router
        .ctx
        .tasks
        .cold
        .behind_off
        .store(false, Ordering::Relaxed);
    let first = block_on(w.router.quote_cold(&ask()));
    assert!(looks_pass(&w, 20), "twenty looks");
    let second = block_on(w.router.quote_cold(&ask()));
    eprintln!(
        "first {:?}, second {:?}, mint {:?}, calls {:?}",
        first.as_ref().map(pools),
        second.as_ref().map(pools),
        w.router.store().get(&COIN),
        w.node.calls()
    );
    assert!(coin_held(&w.router), "the mint read again");
    assert_eq!(pools(&second.expect("priced")), [w.pool.key]);
    w.router.stop();
}

/// **A mint held absent below its pool is read by one request, not by
/// every one**: a request before the pool reads the coin's mint from a
/// node at 15, `null`: its absence, held. The pool comes at 20, the
/// index's ask of the mint is taken and let go, and the reader behind
/// the requests is off. The node stays behind. Of five requests for the
/// coin the first reads the mint, `null` below the pool's slot again,
/// and asks it of the reader; the four after it read nothing while that
/// ask waits. Once the node passes 20, still without the mint, and the
/// ask is taken again, one request reads it, its absence settles at 30,
/// and the requests after it read nothing: it names nothing to read.
///
/// Red (a request reads a mint held absent below its pool whatever the
/// reader is asked): the mint read by every request.
#[test]
fn a_mint_held_absent_below_its_pool_is_read_by_one_request_not_every_one() {
    let w = world(Settings::default(), None, None);
    behind_off(&w);
    {
        let mut node = w.node.chain.lock().unwrap();
        node.gone(COIN);
    }
    w.node.slot.store(15, Ordering::Relaxed);
    let _ = block_on(w.router.quote_cold(&ask()));
    assert!(matches!(w.router.store().get(&COIN), Got::Absent(15)));
    push_born(&w);
    assert!(
        wait_most(&w.router, BEHIND, |r| coin_lists(r, &w.pool.key)),
        "the pool listed under its coin"
    );
    let index = &w.router.ctx.index;
    let mut taken = Vec::new();
    index.fetch_some(dad_index::ASKED, &mut taken);
    let reads = || {
        w.node
            .immediate()
            .iter()
            .filter(|c| c.contains(&COIN))
            .count()
    };
    let from = reads();
    for _ in 0..5 {
        let _ = block_on(w.router.quote_cold(&ask()));
    }
    assert_eq!(reads() - from, 1, "read once: {:?}", w.node.immediate());
    assert!(index.fetch_asked(&COIN), "asked of the reader");
    assert!(matches!(w.router.store().get(&COIN), Got::Absent(15)));
    w.node.slot.store(30, Ordering::Relaxed);
    index.fetch_some(dad_index::ASKED, &mut taken);
    let from = reads();
    for _ in 0..3 {
        let _ = block_on(w.router.quote_cold(&ask()));
    }
    assert_eq!(
        reads() - from,
        1,
        "read once more: {:?}",
        w.node.immediate()
    );
    assert!(
        matches!(w.router.store().get(&COIN), Got::Absent(30)),
        "settled: {:?}",
        w.router.store().get(&COIN)
    );
    w.router.stop();
}

/// **The account a pool that misses one misses, read by a request from a
/// node behind the feed, is no absence**: with the reader behind the
/// requests off, a walking pool of a coin against SOL comes on the feed
/// at slot 20 with every array but its third, made in that slot. The
/// node, at 15, answers that array `null` below the pool's account that
/// misses it: not handed over, never held absent, counted. Once the node
/// has caught up, a request reads the array and is priced.
///
/// Red (a request's bound on the mints and vaults of a pool alone): the
/// array held absent at 15.
#[test]
fn an_array_a_request_reads_from_a_node_behind_its_pool_is_no_absence() {
    use dad_testkit::walk::{array_of, WalkSpec};
    let w = world(Settings::default(), None, None);
    behind_off(&w);
    let coin = address("cold walk coin");
    let key = address("cold walk pool");
    let spec = WalkSpec::new(key, coin, WRAPPED_SOL_MINT);
    let mut chain = w.chain.clone();
    spec.put(&mut chain);
    spec.put(&mut w.node.chain.lock().unwrap());
    let late = array_of(&key, 3).unwrap();
    w.node.born.lock().unwrap().push((late, 20));
    w.node.slot.store(15, Ordering::Relaxed);
    let s = spec.state;
    let mut keys = vec![key, s.base_vault, s.quote_vault, coin];
    keys.extend([0, 1, 2, 4].map(|i| array_of(&key, i).unwrap()));
    push(&w.router, &chain, &keys, 20);
    assert!(
        wait_most(&w.router, BEHIND, |r| status_of(r, &key)
            == Some(dad_search::market::Status::Missing(late))),
        "missing its third array: {:?}",
        status_of(&w.router, &key)
    );
    let ask = Ask {
        output: coin,
        ..ask()
    };
    let first = block_on(w.router.quote_cold(&ask));
    let array = w.router.store().get(&late);
    let stale = w.router.ctx.tasks.cold.counts.stale.load(Ordering::Relaxed);
    eprintln!(
        "first {:?}, array {array:?}, calls {:?}",
        first.as_ref().map(pools),
        w.node.calls()
    );
    assert!(
        w.node.immediate().iter().any(|c| c.contains(&late)),
        "the request read the array"
    );
    assert!(!matches!(array, Got::Absent(_)), "no absence: {array:?}");
    assert!(stale >= 1, "counted");
    w.node.slot.store(30, Ordering::Relaxed);
    let _ = block_on(w.router.quote_cold(&ask));
    let answer = block_on(w.router.quote_cold(&ask)).expect("priced");
    assert_eq!(pools(&answer), [key]);
    w.router.stop();
}

/// **The arrays a walk reaches are read together**: a walking pool of a
/// coin against SOL whose bins up from the price hold little of the coin,
/// so that a buy of 0.01 SOL walks arrays 2, 3 and 4, comes on the feed
/// with its vaults and its coin and no array. A request reads every array
/// the pool's walks name from the price both ways (`Pool::reads`), not the
/// one each quote stops at: at most two calls, arrays 3 and 4 in one, and
/// the buy priced on all three.
///
/// Red (only what the search found missing, a call each): four calls,
/// arrays 2, 1, 0 and 3 one a call, and the request answered `fetching`.
#[test]
fn the_arrays_a_walk_reaches_are_read_together() {
    use dad_testkit::walk::{array_of, Bin, WalkSpec};
    let w = world(Settings::default(), None, None);
    behind_off(&w);
    let coin = address("cold walk coin");
    let key = address("cold walk pool");
    let mut spec = WalkSpec::new(key, coin, WRAPPED_SOL_MINT);
    for i in WalkSpec::ACTIVE..32 {
        let quote = if i == WalkSpec::ACTIVE {
            WalkSpec::DEPTH
        } else {
            0
        };
        spec = spec.bin(i, Bin { base: 1_000, quote });
    }
    let mut chain = w.chain.clone();
    spec.put(&mut chain);
    spec.put(&mut w.node.chain.lock().unwrap());
    let s = spec.state;
    push(
        &w.router,
        &chain,
        &[key, s.base_vault, s.quote_vault, coin],
        20,
    );
    assert!(
        wait_most(&w.router, BEHIND, |r| matches!(
            status_of(r, &key),
            Some(dad_search::market::Status::Missing(_))
        )),
        "missing an array: {:?}",
        status_of(&w.router, &key)
    );
    w.node.slot.store(30, Ordering::Relaxed);
    let ask = Ask {
        output: coin,
        ..ask()
    };
    let answer = block_on(w.router.quote_cold(&ask));
    let calls = w.node.immediate();
    eprintln!("answer {:?}, calls {calls:?}", answer.as_ref().map(pools));
    let arrays: Vec<Address> = [2, 3, 4].map(|i| array_of(&key, i).unwrap()).to_vec();
    assert!(calls.len() <= 2, "at most two calls: {calls:?}");
    assert!(
        calls
            .iter()
            .any(|c| c.contains(&arrays[1]) && c.contains(&arrays[2])),
        "arrays 3 and 4 in one call: {calls:?}"
    );
    let answer = answer.expect("priced");
    assert_eq!(pools(&answer), [key]);
    for array in &arrays {
        assert!(
            matches!(w.router.store().get(array), Got::Present(..)),
            "{array} held"
        );
    }
    w.router.stop();
}

/// **An array a walk reaches that the chain never had settles in the
/// request that reads it**: a walking pool of a coin against SOL comes on
/// the feed at slot 20 with its vaults and its coin and no array; the
/// chain never had its third. The node is at 30. A request reads the
/// arrays the pool's walk names together, the third `null` at 30, past
/// the slot the pool misses it from: its absence is handed, and the coin
/// is priced on the arrays the pool has, by that request. The walk wants
/// the third from no slot, so its first `null` is no absence; it is read
/// again in a later round once the pool misses it.
///
/// Red (a key a walk named asked once a fetch): the third's `null` taken
/// as a node behind and not read again when the pool comes to miss it,
/// the request answered `fetching` (coins of a walking venue on the cold
/// bench, four requests answered `fetching` running).
#[test]
fn an_array_a_walk_reaches_never_made_settles_in_the_request() {
    use dad_testkit::walk::{array_of, WalkSpec};
    let w = world(Settings::default(), None, None);
    behind_off(&w);
    let coin = address("cold walk coin");
    let key = address("cold walk pool");
    let spec = WalkSpec::new(key, coin, WRAPPED_SOL_MINT);
    let mut chain = w.chain.clone();
    spec.put(&mut chain);
    let late = array_of(&key, 3).unwrap();
    chain.gone(late);
    {
        let mut node = w.node.chain.lock().unwrap();
        spec.put(&mut node);
        node.gone(late);
    }
    let s = spec.state;
    push(
        &w.router,
        &chain,
        &[key, s.base_vault, s.quote_vault, coin],
        20,
    );
    assert!(
        wait_most(&w.router, BEHIND, |r| matches!(
            status_of(r, &key),
            Some(dad_search::market::Status::Missing(_))
        )),
        "missing an array: {:?}",
        status_of(&w.router, &key)
    );
    w.node.slot.store(30, Ordering::Relaxed);
    let ask = Ask {
        output: coin,
        ..ask()
    };
    let answer = block_on(w.router.quote_cold(&ask));
    eprintln!(
        "answer {:?}, array {:?}, calls {:?}",
        answer.as_ref().map(pools),
        w.router.store().get(&late),
        w.node.immediate()
    );
    assert!(
        matches!(w.router.store().get(&late), Got::Absent(slot) if slot >= 20),
        "the third array held absent: {:?}",
        w.router.store().get(&late)
    );
    assert_eq!(pools(&answer.expect("priced")), [key]);
    w.router.stop();
}

/// **The arrays a walk reaches that the chain never had settle with no
/// read of their own**: a walking pool of a coin against SOL comes on the
/// feed at slot 20 with its vaults and its coin and no array; the chain
/// never had its third and fourth. The node is at 30. A request reads the
/// arrays the pool's walk names in one call, the third and the fourth
/// `null` at 30: wanted from no slot then, no absence yet. Once the pool
/// misses each, from 20, that `null` read at 30 is its absence, handed
/// with no call again: the coin is priced after the one call that read
/// the arrays.
///
/// Red (a walk's `null` read again once a pool misses it): the third and
/// the fourth read again, a call each, three calls in all.
#[test]
fn the_arrays_a_walk_reaches_never_made_settle_with_no_read_of_their_own() {
    use dad_testkit::walk::{array_of, WalkSpec};
    let w = world(Settings::default(), None, None);
    behind_off(&w);
    let coin = address("cold walk coin");
    let key = address("cold walk pool");
    let spec = WalkSpec::new(key, coin, WRAPPED_SOL_MINT);
    let mut chain = w.chain.clone();
    spec.put(&mut chain);
    let (third, fourth) = (array_of(&key, 3).unwrap(), array_of(&key, 4).unwrap());
    chain.gone(third);
    chain.gone(fourth);
    {
        let mut node = w.node.chain.lock().unwrap();
        spec.put(&mut node);
        node.gone(third);
        node.gone(fourth);
    }
    let s = spec.state;
    push(
        &w.router,
        &chain,
        &[key, s.base_vault, s.quote_vault, coin],
        20,
    );
    // The pool published missing an array, not a vault or its coin: the
    // store holds them once applied, the pool says so at the boundary
    // after.
    let arrays: Vec<Address> = (0..16).filter_map(|i| array_of(&key, i)).collect();
    assert!(
        wait_most(&w.router, BEHIND, |r| matches!(
            status_of(r, &key),
            Some(dad_search::market::Status::Missing(k)) if arrays.contains(&k)
        )),
        "missing an array: {:?}",
        status_of(&w.router, &key)
    );
    w.node.slot.store(30, Ordering::Relaxed);
    let ask = Ask {
        output: coin,
        ..ask()
    };
    let answer = block_on(w.router.quote_cold(&ask));
    let calls = w.node.immediate();
    let (got3, got4) = (w.router.store().get(&third), w.router.store().get(&fourth));
    eprintln!(
        "answer {:?}, third {got3:?}, fourth {got4:?}, calls {calls:?}",
        answer.as_ref().map(pools)
    );
    assert!(
        matches!(got3, Got::Absent(30)),
        "the third settled: {got3:?}"
    );
    assert_eq!(pools(&answer.expect("priced")), [key]);
    assert_eq!(calls.len(), 1, "one call: {calls:?}");
    w.router.stop();
}

/// **An array never made, that a pool misses, settles as an absence once
/// the node has caught up**: a walking pool of a coin against SOL comes
/// on the feed at slot 20 with every array but its third, which the
/// chain never had. A request reads it from the node at 15, below the
/// pool's account: no absence, counted. The node then passes 20, and
/// with no other request the reader behind the requests reads the array
/// `null` there: its absence is held, and the coin is priced on the
/// arrays the pool has.
///
/// Red (the reader never keeps a `null`): the array never held absent.
#[test]
fn an_array_never_made_that_a_pool_misses_settles_once_the_node_caught_up() {
    use dad_testkit::walk::{array_of, WalkSpec};
    let w = world(Settings::default(), None, None);
    let coin = address("cold walk coin");
    let key = address("cold walk pool");
    let spec = WalkSpec::new(key, coin, WRAPPED_SOL_MINT);
    let mut chain = w.chain.clone();
    spec.put(&mut chain);
    let late = array_of(&key, 3).unwrap();
    chain.gone(late);
    {
        let mut node = w.node.chain.lock().unwrap();
        spec.put(&mut node);
        node.gone(late);
    }
    w.node.slot.store(15, Ordering::Relaxed);
    let s = spec.state;
    let mut keys = vec![key, s.base_vault, s.quote_vault, coin];
    keys.extend([0, 1, 2, 4].map(|i| array_of(&key, i).unwrap()));
    push(&w.router, &chain, &keys, 20);
    assert!(
        wait_most(&w.router, BEHIND, |r| status_of(r, &key)
            == Some(dad_search::market::Status::Missing(late))),
        "missing its third array: {:?}",
        status_of(&w.router, &key)
    );
    let ask = Ask {
        output: coin,
        ..ask()
    };
    let first = block_on(w.router.quote_cold(&ask));
    let array = w.router.store().get(&late);
    eprintln!(
        "first {:?}, array {array:?}, calls {:?}",
        first.as_ref().map(pools),
        w.node.calls()
    );
    assert!(
        !matches!(array, Got::Absent(slot) if slot < 20),
        "no absence below 20: {array:?}"
    );
    w.node.slot.store(30, Ordering::Relaxed);
    assert!(
        wait_most(&w.router, BEHIND, |r| matches!(
            r.store().get(&late),
            Got::Absent(slot) if slot >= 20
        )),
        "the absence settled: {:?}",
        w.router.store().get(&late)
    );
    let answer = block_on(w.router.quote_cold(&ask)).expect("priced");
    assert_eq!(pools(&answer), [key]);
    w.router.stop();
}

/// **A mint on chain, read from a node behind its pool, is held**: the
/// coin's pool comes on the feed at 20 without its mint; the node the
/// reader behind the requests asks is at 15 and holds the mint, made long
/// before. Its answer, below the slot of the pool's account that asked
/// for the mint, is present: handed over and held, as the store keeps
/// the later write of an account by its slot.
///
/// Red (the reader dropping any answer below the ask's slot): the mint
/// never held.
#[test]
fn a_mint_on_chain_read_from_a_node_behind_its_pool_is_held() {
    let w = world(Settings::default(), None, None);
    w.node.slot.store(15, Ordering::Relaxed);
    push_born(&w);
    assert!(
        wait_most(&w.router, BEHIND, coin_held),
        "the mint held: {:?}, calls {:?}",
        w.router.store().get(&COIN),
        w.node.calls()
    );
    assert_eq!(stale(&w.router), 0, "no answer taken as stale");
    w.router.stop();
}

/// Fills the state tier to between two sweeps: past the mark one cuts to,
/// where a pool the feed brings is listed asleep, and short of the bound
/// the next comes at.
fn no_room(w: &World) {
    let ledger = w.router.ledger();
    let part = ledger.part("index.pools").unwrap();
    let bound = ledger.bound(ledger.part("store.rows").unwrap());
    let fill = (bound / 100 * 95).saturating_sub(w.router.store().held());
    ledger.charge(part, 1, fill);
    assert!(!w.router.store().room(), "no room");
}

/// Fills the state tier to where the reader behind the requests reads
/// nothing, just under what a sweep comes at; what it was filled with.
fn at_bound(w: &World) -> u64 {
    let ledger = w.router.ledger();
    let part = ledger.part("index.pools").unwrap();
    let bound = ledger.bound(ledger.part("store.rows").unwrap());
    let fill = (bound / 1_000 * 995).saturating_sub(w.router.store().held());
    ledger.charge(part, 1, fill);
    assert!(!w.router.store().reads_behind(), "at the bound");
    fill
}

/// **A mint a request hands back while the state tier has no room is
/// still read by a request**: the mint held absent from before its pool
/// (a node at 15), the pool at 20, the index's ask of it taken. The tier
/// is past its room, so the reader behind the requests reads nothing. A
/// request reads the mint from a node at 18, `null` below the pool's
/// slot again, and hands it back to the index. The node then catches up
/// and holds the mint: a request is priced.
///
/// Red (a request leaves to the reader a key the index asks for, while
/// the reader reads nothing): every request after the first answered
/// from memory, `no_route`, and the mint never read again.
#[test]
fn a_mint_handed_back_while_the_store_has_no_room_is_read_by_a_request() {
    let w = world(Settings::default(), Some(STATE), None);
    behind_off(&w);
    w.node.chain.lock().unwrap().gone(COIN);
    w.node.slot.store(15, Ordering::Relaxed);
    let _ = block_on(w.router.quote_cold(&ask()));
    assert!(matches!(w.router.store().get(&COIN), Got::Absent(15)));
    push_born(&w);
    assert!(
        wait_most(&w.router, BEHIND, |r| coin_lists(r, &w.pool.key)),
        "the pool listed under its coin"
    );
    let index = &w.router.ctx.index;
    let mut taken = Vec::new();
    index.fetch_some(dad_index::ASKED, &mut taken);
    at_bound(&w);
    w.router
        .ctx
        .tasks
        .cold
        .behind_off
        .store(false, Ordering::Relaxed);
    w.node.slot.store(18, Ordering::Relaxed);
    let reads = || {
        w.node
            .immediate()
            .iter()
            .filter(|c| c.contains(&COIN))
            .count()
    };
    let from = reads();
    let _ = block_on(w.router.quote_cold(&ask()));
    assert_eq!(reads() - from, 1, "read: {:?}", w.node.calls());
    assert!(index.fetch_asked(&COIN), "handed back");
    {
        let mut node = w.node.chain.lock().unwrap();
        let Held::Present(mint) = Accounts::get(&w.chain, &COIN) else {
            panic!("the coin's mint")
        };
        node.put(COIN, mint);
    }
    w.node.slot.store(30, Ordering::Relaxed);
    assert!(looks_pass(&w, 20), "twenty looks");
    let mut answer = block_on(w.router.quote_cold(&ask()));
    for _ in 0..3 {
        if answer.is_ok() {
            break;
        }
        answer = block_on(w.router.quote_cold(&ask()));
    }
    eprintln!(
        "answer {:?}, mint {:?}, asked {}, calls {:?}",
        answer.as_ref().map(pools),
        w.router.store().get(&COIN),
        index.fetch_asked(&COIN),
        w.node.calls()
    );
    assert!(coin_held(&w.router), "the mint read again");
    assert_eq!(pools(&answer.expect("priced")), [w.pool.key]);
    w.router.stop();
}

/// **A mint a request handed back, its ask let go, is read by the next
/// request**: the mint held absent from before its pool, the pool at 20,
/// the reader behind the requests off. A request reads the mint from a
/// node at 15, `null` below the pool's slot again, and hands it back to
/// the index; the index's asks then run past their bound and the oldest,
/// the mint's, is let go. The node catches up: the next request reads
/// the mint and is priced.
///
/// Red (a request leaves the mint to the reader once handed back,
/// whatever became of the ask): never read again, `no_route`.
#[test]
fn a_mint_handed_back_and_let_go_is_read_by_the_next_request() {
    let w = world(Settings::default(), None, None);
    behind_off(&w);
    w.node.chain.lock().unwrap().gone(COIN);
    w.node.slot.store(15, Ordering::Relaxed);
    let _ = block_on(w.router.quote_cold(&ask()));
    assert!(matches!(w.router.store().get(&COIN), Got::Absent(15)));
    push_born(&w);
    assert!(
        wait_most(&w.router, BEHIND, |r| coin_lists(r, &w.pool.key)),
        "the pool listed under its coin"
    );
    let index = &w.router.ctx.index;
    let mut taken = Vec::new();
    index.fetch_some(dad_index::ASKED, &mut taken);
    let reads = || {
        w.node
            .immediate()
            .iter()
            .filter(|c| c.contains(&COIN))
            .count()
    };
    let from = reads();
    let _ = block_on(w.router.quote_cold(&ask()));
    assert_eq!(reads() - from, 1, "read: {:?}", w.node.calls());
    assert!(index.fetch_asked(&COIN), "handed back");
    let dropped = index.fetch_dropped();
    let others: Vec<dad_index::ReadAsk> = (0..dad_index::ASKED)
        .map(|n| dad_index::ReadAsk::new(address(&format!("cold other {n}")), 0))
        .collect();
    index.fetch_again(&others);
    assert!(index.fetch_dropped() > dropped, "the oldest let go");
    assert!(!index.fetch_asked(&COIN), "the mint's ask let go");
    {
        let mut node = w.node.chain.lock().unwrap();
        let Held::Present(mint) = Accounts::get(&w.chain, &COIN) else {
            panic!("the coin's mint")
        };
        node.put(COIN, mint);
    }
    w.node.slot.store(30, Ordering::Relaxed);
    let from = reads();
    let answer = block_on(w.router.quote_cold(&ask()));
    assert_eq!(reads() - from, 1, "read again: {:?}", w.node.immediate());
    assert!(coin_held(&w.router), "the mint read again");
    assert_eq!(pools(&answer.expect("priced")), [w.pool.key]);
    w.router.stop();
}

/// **With no room in the state tier, a mint held absent below its pool
/// is read once a request, no more**: the mint held absent from before
/// its pool (a node at 15), the pool at 20, the index's ask of it taken;
/// the tier past its room, so the reader behind the requests reads
/// nothing, and the node stays behind. Each of three requests reads the
/// mint in one call, `null` below the pool's slot, and hands it back: a
/// read a request, none more, and the ask waiting is read by no one
/// else.
///
/// Red (a request leaves to the reader a key the index asks for, while
/// the reader reads nothing): the second and third read nothing.
#[test]
fn with_no_room_a_mint_held_absent_below_its_pool_is_read_once_a_request() {
    let w = world(Settings::default(), Some(STATE), None);
    behind_off(&w);
    w.node.chain.lock().unwrap().gone(COIN);
    w.node.slot.store(15, Ordering::Relaxed);
    let _ = block_on(w.router.quote_cold(&ask()));
    assert!(matches!(w.router.store().get(&COIN), Got::Absent(15)));
    push_born(&w);
    assert!(
        wait_most(&w.router, BEHIND, |r| coin_lists(r, &w.pool.key)),
        "the pool listed under its coin"
    );
    let index = &w.router.ctx.index;
    let mut taken = Vec::new();
    index.fetch_some(dad_index::ASKED, &mut taken);
    at_bound(&w);
    let reads = || {
        w.node
            .immediate()
            .iter()
            .filter(|c| c.contains(&COIN))
            .count()
    };
    for n in 1..=3 {
        let from = reads();
        let _ = block_on(w.router.quote_cold(&ask()));
        assert_eq!(reads() - from, 1, "request {n}: {:?}", w.node.immediate());
        assert!(index.fetch_asked(&COIN), "handed back");
    }
    assert!(matches!(w.router.store().get(&COIN), Got::Absent(15)));
    w.router.stop();
}

/// **An array never made that a pool written every slot misses settles
/// while the state tier has no room**: a walking pool comes at 20
/// missing its third array, which the chain never had; the tier is past
/// its room, so the reader behind the requests reads nothing. The node
/// passes 20, but the pool is written again each time a slot past it.
/// Five requests each read the array; at the slot of the pool's first
/// write or past it, `null` is the array's absence: it settles, and the
/// coin is priced on the arrays the pool has.
///
/// Red (a request's `null` judged against the pool's newest write, and
/// only the reader reads at its first): five requests read, every one
/// `fetching`, the array never held absent.
#[test]
fn an_array_never_made_that_a_pool_written_every_slot_misses_settles_with_no_room() {
    use dad_testkit::walk::{array_of, WalkSpec};
    let w = world(Settings::default(), Some(STATE), None);
    let coin = address("cold walk coin");
    let key = address("cold walk pool");
    let spec = WalkSpec::new(key, coin, WRAPPED_SOL_MINT);
    let mut chain = w.chain.clone();
    spec.put(&mut chain);
    let late = array_of(&key, 3).unwrap();
    chain.gone(late);
    {
        let mut node = w.node.chain.lock().unwrap();
        spec.put(&mut node);
        node.gone(late);
    }
    let s = spec.state;
    let mut keys = vec![key, s.base_vault, s.quote_vault, coin];
    keys.extend([0, 1, 2, 4].map(|i| array_of(&key, i).unwrap()));
    behind_off(&w);
    push(&w.router, &chain, &keys, 20);
    assert!(
        wait_most(&w.router, BEHIND, |r| status_of(r, &key)
            == Some(dad_search::market::Status::Missing(late))),
        "missing its third array: {:?}",
        status_of(&w.router, &key)
    );
    no_room(&w);
    w.router
        .ctx
        .tasks
        .cold
        .behind_off
        .store(false, Ordering::Relaxed);
    let ask = Ask {
        output: coin,
        ..ask()
    };
    let mut answers = Vec::new();
    for n in 0..5u64 {
        w.node.slot.store(30 + n, Ordering::Relaxed);
        push(&w.router, &chain, &[key], 31 + n);
        assert!(wait_most(&w.router, BEHIND, |r| matches!(
            r.store().get(&key),
            Got::Present(_, slot, _) if slot == 31 + n
        )));
        answers.push(block_on(w.router.quote_cold(&ask)).map(|a| pools(&a)));
    }
    let array = w.router.store().get(&late);
    eprintln!(
        "answers {answers:?}, array {array:?}, stale {}, calls {:?}",
        stale(&w.router),
        w.node.calls()
    );
    assert!(
        matches!(array, Got::Absent(slot) if slot >= 20),
        "settled: {array:?}"
    );
    assert_eq!(answers.last().unwrap().as_deref().ok(), Some(&[key][..]));
    w.router.stop();
}

/// **A coin whose pools name an absence left to the reader is looked at
/// again once the reader's ask is let go**: the mint held absent from
/// before its pool, the pool at 20, the reader behind the requests off,
/// the tier with room. While the index asks for the mint, a "no" on
/// memory leaves it to the reader: nothing to read now. Its pools'
/// epoch does not move; the ask is let go: the next look names the mint
/// again, whatever was kept of the first.
///
/// Red (a coin kept as clean while its pools name an absence the reader
/// is asked for): the second look names nothing.
#[test]
fn a_coin_left_to_the_reader_is_looked_at_again_once_its_ask_is_let_go() {
    let w = world(Settings::default(), None, None);
    behind_off(&w);
    w.node.chain.lock().unwrap().gone(COIN);
    w.node.slot.store(15, Ordering::Relaxed);
    let _ = block_on(w.router.quote_cold(&ask()));
    assert!(matches!(w.router.store().get(&COIN), Got::Absent(15)));
    push_born(&w);
    assert!(
        wait_most(&w.router, BEHIND, |r| coin_lists(r, &w.pool.key)),
        "the pool listed under its coin"
    );
    let index = &w.router.ctx.index;
    let mut taken = Vec::new();
    index.fetch_some(dad_index::ASKED, &mut taken);
    index.fetch_again(&[dad_index::ReadAsk::new(COIN, 20)]);
    assert!(w.router.store().room(), "room");
    assert!(
        !super::stale_named(&w.router.ctx, &ask()),
        "left to the reader"
    );
    index.fetch_some(dad_index::ASKED, &mut taken);
    assert!(!index.fetch_asked(&COIN), "the ask let go");
    assert!(super::stale_named(&w.router.ctx, &ask()), "looked at again");
    w.router.stop();
}

/// What a "no" from memory pays for the look at what its coins' pools
/// name ([`super::stale_named`]), a coin of 1, 16 and 256 pools, all
/// trading: no read, the time of one look, the coin's pools unchanged
/// between looks. A measure, not a proof; run in release:
///
/// ```text
/// cargo test --release -p dad-router --lib \
///     tasks::cold::tests::what_the_look_of_a_no_on_memory_costs \
///     -- --ignored --nocapture
/// ```
#[test]
#[ignore]
fn what_the_look_of_a_no_on_memory_costs() {
    let w = world(Settings::default(), None, None);
    behind_off(&w);
    let mut chain = w.chain.clone();
    let mut held = 0usize;
    for want in [1usize, 16, 256] {
        let mut keys = vec![COIN];
        while held < want {
            let spec = VaultsSpec::new(
                address(&format!("cold many {held}")),
                COIN,
                WRAPPED_SOL_MINT,
                [1 << 32, 1 << 32],
            );
            spec.put(&mut chain);
            keys.extend(keys_of(&spec));
            held += 1;
        }
        push(&w.router, &chain, &keys, 20);
        let index = &w.router.ctx.index;
        assert!(
            wait_most(&w.router, BEHIND, |_| {
                let mut edges = dad_search::market::Edges::new();
                index
                    .mint(&COIN)
                    .map(|m| {
                        index.edges(m, &mut edges);
                        edges.iter().count()
                    })
                    .unwrap_or(0)
                    >= want
            }),
            "{want} pools listed"
        );
        let calls = w.node.calls().len();
        let n = 20_000u32;
        let started = Instant::now();
        let mut any = false;
        for _ in 0..n {
            any |= super::stale_named(&w.router.ctx, &ask());
        }
        let each = started.elapsed() / n;
        eprintln!("pools {want}: stale_named {each:?} a call, any {any}");
        assert!(!any, "nothing named");
        assert_eq!(w.node.calls().len(), calls, "no read");
    }
    w.router.stop();
}

/// **A coin found clean is looked at again once its pool is written**:
/// the mint held absent from before its pool (a node at 15), the pool
/// at 20, refused `absent` for it; the index's ask taken; a request
/// reads the mint from the node at 30, `null` at the pool's slot or
/// past it: its absence, settled. A "no" on memory then names nothing
/// and the coin is kept clean. The pool's account is written again at
/// 40, its status unchanged (its mints' epochs do not move); the mint
/// is on the node since. The absence is now below the slot of the
/// pool's account that names it: as [`super::stale_named`] says, a
/// pool's account written again names it to read again.
///
/// Red (a coin kept clean by its mint's epoch alone): the look after
/// the write names nothing, and the coin answers its refusal from
/// memory with the mint on chain.
#[test]
fn a_coin_found_clean_is_looked_at_again_once_its_pool_is_written() {
    let w = world(Settings::default(), None, None);
    behind_off(&w);
    w.node.chain.lock().unwrap().gone(COIN);
    w.node.slot.store(15, Ordering::Relaxed);
    let _ = block_on(w.router.quote_cold(&ask()));
    assert!(matches!(w.router.store().get(&COIN), Got::Absent(15)));
    push_born(&w);
    assert!(
        wait_most(&w.router, BEHIND, |r| coin_lists(r, &w.pool.key)),
        "the pool listed under its coin"
    );
    let index = &w.router.ctx.index;
    let mut taken = Vec::new();
    index.fetch_some(dad_index::ASKED, &mut taken);
    w.node.slot.store(30, Ordering::Relaxed);
    let _ = block_on(w.router.quote_cold(&ask()));
    assert!(
        matches!(w.router.store().get(&COIN), Got::Absent(30)),
        "settled: {:?}",
        w.router.store().get(&COIN)
    );
    index.fetch_some(dad_index::ASKED, &mut taken);
    assert!(
        !super::stale_named(&w.router.ctx, &ask()),
        "nothing named: kept clean"
    );
    let mint = index.mint(&COIN).expect("the coin's number");
    let epoch = index.epoch(mint);
    let status = status_of(&w.router, &w.pool.key);
    let mut chain = w.chain.clone();
    write_again(&w, &mut chain, &w.pool, 40);
    // A write after it applied: the boundary of the pool's write is past.
    push(&w.router, &w.chain, &[WRAPPED_SOL_MINT], 41);
    assert!(wait(&w.router, |r| matches!(
        r.store().get(&WRAPPED_SOL_MINT),
        Got::Present(_, 41, _)
    )));
    assert_eq!(
        status_of(&w.router, &w.pool.key),
        status,
        "status unchanged"
    );
    assert_eq!(index.epoch(mint), epoch, "no epoch moved");
    index.fetch_some(dad_index::ASKED, &mut taken);
    {
        let mut node = w.node.chain.lock().unwrap();
        let Held::Present(account) = Accounts::get(&w.chain, &COIN) else {
            panic!("the coin's mint")
        };
        node.put(COIN, account);
    }
    w.node.slot.store(50, Ordering::Relaxed);
    assert!(
        super::stale_named(&w.router.ctx, &ask()),
        "named again once the pool is written: mint {:?}, status {:?}",
        w.router.store().get(&COIN),
        status_of(&w.router, &w.pool.key)
    );
    w.router.stop();
}

/// **Two pools that name one mint bound it at the earlier of their
/// slots**: the coin's mint held absent from before its pools (a node at
/// 15); the coin's pool comes at 20 and a second pool of the coin at 40.
/// The mint is truly gone, and the node, at 30, answers it `null`: past
/// the slot of the first pool, whose account names a mint made before
/// the pool was, so no node at 30 is behind the mint's making and the
/// `null` is its absence, though below the second pool's slot. A request
/// reads it and holds its absence at 30.
///
/// Red (the later of the two slots): the `null` at 30 taken for a node
/// behind, the mint still held absent at 15.
#[test]
fn two_pools_that_name_one_mint_bound_it_at_the_earlier_slot() {
    let w = world(Settings::default(), None, None);
    behind_off(&w);
    w.node.chain.lock().unwrap().gone(COIN);
    w.node.slot.store(15, Ordering::Relaxed);
    let _ = block_on(w.router.quote_cold(&ask()));
    assert!(matches!(w.router.store().get(&COIN), Got::Absent(15)));
    push_born(&w);
    let second = VaultsSpec::new(
        address("cold second pool of the coin"),
        COIN,
        WRAPPED_SOL_MINT,
        [1 << 32, 1 << 32],
    );
    let mut chain = w.chain.clone();
    second.put(&mut chain);
    let s = second.state;
    push(
        &w.router,
        &chain,
        &[second.key, s.base_vault, s.quote_vault],
        40,
    );
    assert!(
        wait_most(&w.router, BEHIND, |r| coin_lists(r, &w.pool.key)
            && coin_lists(r, &second.key)),
        "both pools listed under the coin"
    );
    let index = &w.router.ctx.index;
    let mut taken = Vec::new();
    index.fetch_some(dad_index::ASKED, &mut taken);
    w.node.slot.store(30, Ordering::Relaxed);
    let _ = block_on(w.router.quote_cold(&ask()));
    assert!(
        matches!(w.router.store().get(&COIN), Got::Absent(30)),
        "settled at 30: {:?}, calls {:?}",
        w.router.store().get(&COIN),
        w.node.calls()
    );
    w.router.stop();
}

/// **What a pool misses once the array it missed before settled is
/// judged from when it began to miss it**: the walking pool comes at 20
/// missing its third array, never made, and its fourth, made at 35 and
/// not on the feed; it misses the third first. It is written again at 40,
/// missing the third still. A request reads from a node at 30: the third
/// is `null` past 20, its absence, and the pool then misses the fourth,
/// from 40. The fourth read at 30 is `null` below that, from a node behind
/// the write that named it: no absence. Once the node passes 35, a
/// request holds it and is priced.
///
/// Red (the slot a pool began to miss an account at carried to the next
/// account it misses): the fourth array held absent at 30, made since.
#[test]
fn what_a_pool_misses_after_another_array_settled_is_judged_from_when_it_began_to_miss_it() {
    use dad_search::market::Status;
    use dad_testkit::walk::{array_of, WalkSpec};
    let w = world(Settings::default(), None, None);
    behind_off(&w);
    let coin = address("cold walk coin");
    let key = address("cold walk pool");
    let spec = WalkSpec::new(key, coin, WRAPPED_SOL_MINT);
    let mut chain = w.chain.clone();
    spec.put(&mut chain);
    let (third, fourth) = (array_of(&key, 3).unwrap(), array_of(&key, 4).unwrap());
    chain.gone(third);
    {
        let mut node = w.node.chain.lock().unwrap();
        spec.put(&mut node);
        node.gone(third);
    }
    w.node.born.lock().unwrap().push((fourth, 35));
    let s = spec.state;
    let mut keys = vec![key, s.base_vault, s.quote_vault, coin];
    keys.extend([0, 1, 2].map(|i| array_of(&key, i).unwrap()));
    push(&w.router, &chain, &keys, 20);
    let missing = |r: &Router, k: Address| status_of(r, &key) == Some(Status::Missing(k));
    assert!(
        wait_most(&w.router, BEHIND, |r| missing(r, third)),
        "missing its third array: {:?}",
        status_of(&w.router, &key)
    );
    push(&w.router, &chain, &[key], 40);
    assert!(
        wait_most(&w.router, BEHIND, |r| missing(r, third)
            && matches!(r.store().get(&key), Got::Present(_, 40, _))),
        "written at 40, missing the third still: {:?}",
        status_of(&w.router, &key)
    );
    let ask = Ask {
        output: coin,
        ..ask()
    };
    w.node.slot.store(30, Ordering::Relaxed);
    let first = block_on(w.router.quote_cold(&ask)).map(|a| pools(&a));
    let (got3, got4) = (w.router.store().get(&third), w.router.store().get(&fourth));
    eprintln!(
        "first {first:?}, third {got3:?}, fourth {got4:?}, status {:?}, calls {:?}",
        status_of(&w.router, &key),
        w.node.calls()
    );
    assert!(
        matches!(got3, Got::Absent(30)),
        "the third settled: {got3:?}"
    );
    assert!(
        w.node.calls().iter().any(|c| c.contains(&fourth)),
        "the fourth read"
    );
    assert!(
        !matches!(got4, Got::Absent(_)),
        "no absence of the fourth: {got4:?}"
    );
    w.node.slot.store(45, Ordering::Relaxed);
    let mut answer = block_on(w.router.quote_cold(&ask));
    for _ in 0..3 {
        if answer.is_ok() {
            break;
        }
        answer = block_on(w.router.quote_cold(&ask));
    }
    assert!(
        matches!(w.router.store().get(&fourth), Got::Present(..)),
        "the fourth held: {:?}",
        w.router.store().get(&fourth)
    );
    assert_eq!(pools(&answer.expect("priced")), [key]);
    w.router.stop();
}

/// **An array made while a pool's price was away from it is no absence
/// from a node behind its making**: the walking pool comes at 20 missing
/// its third array, never made then. At 31 its price walks away (it
/// misses nothing, and wants the array no more); the array is made at 32,
/// which the feed does not bring, as nothing wants it; at 34 the price
/// is back and the pool misses the array again. A request reads from a
/// node at 25, behind the array's making and behind the write at 34 that
/// named it again: its `null` is no absence. Once the node passes 32, a
/// request holds the array and is priced.
///
/// Red (the slot the pool began to miss the array at, 20, carried across
/// the state that missed nothing): the array held absent at 25, made at
/// 32.
#[test]
fn an_array_made_while_a_pools_price_was_away_is_no_absence_from_a_node_behind_its_making() {
    use dad_search::market::Status;
    use dad_testkit::walk::{array_of, WalkSpec};
    let w = world(Settings::default(), None, None);
    behind_off(&w);
    let coin = address("cold walk coin");
    let key = address("cold walk pool");
    let spec = WalkSpec::new(key, coin, WRAPPED_SOL_MINT);
    let mut chain = w.chain.clone();
    spec.put(&mut chain);
    let third = array_of(&key, 3).unwrap();
    chain.gone(third);
    {
        let mut node = w.node.chain.lock().unwrap();
        spec.put(&mut node);
    }
    w.node.born.lock().unwrap().push((third, 32));
    let s = spec.state;
    let mut keys = vec![key, s.base_vault, s.quote_vault, coin];
    keys.extend([0, 1, 2, 4].map(|i| array_of(&key, i).unwrap()));
    push(&w.router, &chain, &keys, 20);
    let missing = |r: &Router| status_of(r, &key) == Some(Status::Missing(third));
    assert!(
        wait_most(&w.router, BEHIND, missing),
        "missing its third array: {:?}",
        status_of(&w.router, &key)
    );
    let (away, back) = (spec.clone().active(4).account(), spec.account());
    chain.put(key, away);
    push(&w.router, &chain, &[key], 31);
    assert!(
        wait_most(&w.router, BEHIND, |r| status_of(r, &key)
            == Some(Status::Trades)),
        "its price away from the array: {:?}",
        status_of(&w.router, &key)
    );
    chain.put(key, back);
    push(&w.router, &chain, &[key], 34);
    assert!(
        wait_most(&w.router, BEHIND, |r| missing(r)
            && matches!(r.store().get(&key), Got::Present(_, 34, _))),
        "back at 34, missing the array again: {:?}",
        status_of(&w.router, &key)
    );
    let ask = Ask {
        output: coin,
        ..ask()
    };
    w.node.slot.store(25, Ordering::Relaxed);
    let first = block_on(w.router.quote_cold(&ask)).map(|a| pools(&a));
    let got = w.router.store().get(&third);
    eprintln!(
        "first {first:?}, third {got:?}, status {:?}, stale {}, calls {:?}",
        status_of(&w.router, &key),
        stale(&w.router),
        w.node.calls()
    );
    assert!(
        w.node.calls().iter().any(|c| c.contains(&third)),
        "the third read"
    );
    assert!(
        !matches!(got, Got::Absent(_)),
        "no absence of the third: {got:?}"
    );
    w.node.slot.store(40, Ordering::Relaxed);
    let mut answer = block_on(w.router.quote_cold(&ask));
    for _ in 0..3 {
        if answer.is_ok() {
            break;
        }
        answer = block_on(w.router.quote_cold(&ask));
    }
    assert!(
        matches!(w.router.store().get(&third), Got::Present(..)),
        "the third held: {:?}",
        w.router.store().get(&third)
    );
    assert_eq!(pools(&answer.expect("priced")), [key]);
    w.router.stop();
}

/// **A pool that misses an array, then nothing, then the array again,
/// is no absence and no quote while the node is behind each write: the
/// known limit**: the walking pool at 20 missing its third array, never
/// made, the tier past its room. Before each request the pool is written
/// twice: its price in its first array, where it misses nothing (and
/// wants the array no more), then back at bin 20, missing the array
/// again from that write; the node a slot behind it. Each request reads
/// the array once, `null` below the slot the pool began to miss it at
/// again, and answers `fetching`: never a quote, never a refusal kept
/// for good, the array never held absent. A pool that misses an account
/// in turn with nothing, or with another account, starts again at each
/// change: once its writes stop, a node past the last one settles it.
///
/// Red (the slot carried across the state that misses nothing): the
/// array held absent and the pool quoted on it.
#[test]
fn a_pool_missing_an_array_then_nothing_in_turn_answers_fetching_one_read_a_request() {
    use dad_search::market::Status;
    use dad_testkit::walk::{array_of, WalkSpec};
    let w = world(Settings::default(), Some(STATE), None);
    let coin = address("cold walk coin");
    let key = address("cold walk pool");
    let spec = WalkSpec::new(key, coin, WRAPPED_SOL_MINT);
    let mut chain = w.chain.clone();
    spec.put(&mut chain);
    let late = array_of(&key, 3).unwrap();
    chain.gone(late);
    {
        let mut node = w.node.chain.lock().unwrap();
        spec.put(&mut node);
        node.gone(late);
    }
    let s = spec.state;
    let mut keys = vec![key, s.base_vault, s.quote_vault, coin];
    keys.extend([0, 1, 2, 4].map(|i| array_of(&key, i).unwrap()));
    behind_off(&w);
    push(&w.router, &chain, &keys, 20);
    let missing = |r: &Router| status_of(r, &key) == Some(Status::Missing(late));
    assert!(
        wait_most(&w.router, BEHIND, missing),
        "missing its third array: {:?}",
        status_of(&w.router, &key)
    );
    no_room(&w);
    w.router
        .ctx
        .tasks
        .cold
        .behind_off
        .store(false, Ordering::Relaxed);
    let ask = Ask {
        output: coin,
        ..ask()
    };
    let (away, back) = (spec.clone().active(4).account(), spec.account());
    let mut answers = Vec::new();
    let count = || {
        w.node
            .immediate()
            .iter()
            .filter(|c| c.contains(&late))
            .count()
    };
    let mut reads_at = vec![count()];
    for n in 0..5u64 {
        let slot = 31 + 2 * n;
        chain.put(key, away.clone());
        push(&w.router, &chain, &[key], slot);
        assert!(
            wait_most(&w.router, BEHIND, |r| status_of(r, &key)
                == Some(Status::Trades)),
            "its price away from the array: {:?}",
            status_of(&w.router, &key)
        );
        chain.put(key, back.clone());
        push(&w.router, &chain, &[key], slot + 1);
        // Back at bin 20: missing the array again, or priced where its
        // absence settled.
        let settled = |r: &Router| matches!(r.store().get(&late), Got::Absent(_));
        assert!(
            wait_most(&w.router, BEHIND, |r| (missing(r) || settled(r))
                && matches!(r.store().get(&key), Got::Present(_, at, _) if at == slot + 1)),
            "back, missing the array: {:?}",
            status_of(&w.router, &key)
        );
        w.node.slot.store(slot, Ordering::Relaxed);
        answers.push(block_on(w.router.quote_cold(&ask)).map(|a| pools(&a)));
        reads_at.push(count());
    }
    let array = w.router.store().get(&late);
    let reads: Vec<usize> = (0..5).map(|n| reads_at[n + 1] - reads_at[n]).collect();
    eprintln!(
        "answers {answers:?}, reads {reads:?}, array {array:?}, stale {}",
        stale(&w.router)
    );
    assert!(
        answers
            .iter()
            .all(|a| matches!(a, Err(NoAnswer::Fetching(_)))),
        "fetching each time: {answers:?}"
    );
    assert_eq!(reads, [1; 5], "one read a request");
    assert!(matches!(array, Got::NotHeld), "no absence: {array:?}");
    w.router.stop();
}

/// **A pool the store holds, met while the writer is between a write and
/// its boundary, is waited for, not read again nor answered `fetching`**:
/// the coin's pool listed asleep, all it reads in the store, and the
/// writer held past a write no boundary has published. A reader opens no
/// pool asleep then: a quote finds it missing its own account. It waits,
/// and once the writer goes on it is priced, with no read of what is held.
///
/// Red (the search's word taken as it is): a call to the node for the pool
/// the store holds, and on a busy machine a request whose read had just
/// landed answered `fetching`.
#[test]
fn a_pool_held_is_waited_for_while_the_writer_is_between_a_write_and_its_boundary() {
    let w = world(patient(), Some(STATE), None);
    behind_off(&w);
    no_room(&w);
    push(&w.router, &w.chain, &keys_of(&w.pool), 20);
    let asleep =
        |r: &Router| -> u64 { r.ctx.index.pools_by_venue().iter().map(|v| v.asleep).sum() };
    assert!(wait(&w.router, |r| pushed_applied(r) && asleep(r) == 1));

    let (held, holding) = std::sync::mpsc::channel();
    let (go, gone) = std::sync::mpsc::channel::<()>();
    let vault = w.pool.state.quote_vault;
    let Held::Present(a) = Accounts::get(&w.chain, &vault) else {
        panic!("{vault} is not on the chain");
    };
    let write = AccountWrite {
        key: vault,
        owner: a.owner,
        lamports: a.lamports,
        data: a.data,
        slot: 21,
        order: WriteOrder::UNKNOWN,
        cause: None,
    };
    let work: dad_ingest::Work = Box::new(move |writer, _| {
        let put = writer.put(write, None, dad_store::Origin::Read);
        assert!(put.changed(), "{put:?}");
        held.send(()).unwrap();
        gone.recv().unwrap();
    });
    w.router.ctx.poster.post(dad_ingest::Ask::Opened(work));
    holding.recv().unwrap();
    {
        let ask = ask();
        let mut quote = pin!(w.router.quote_cold(&ask));
        let early = block_within(quote.as_mut(), Duration::from_millis(300));
        assert!(early.is_none(), "waits for the writer: {early:?}");
        assert!(w.node.calls().is_empty(), "read: {:?}", w.node.calls());
        go.send(()).unwrap();
        let answer = block_on(quote.as_mut()).expect("priced");
        assert_eq!(pools(&answer), [w.pool.key]);
    }
    // The coin was not looked for in full: behind the answer, whenever the
    // machine gets to it, its other pools are read, and nothing held is.
    let read = w.node.calls().concat();
    let elsewhere = derived();
    assert!(read.iter().all(|k| elsewhere.contains(k)), "read: {read:?}");
    w.router.stop();
}

/// A walking pool of a coin against SOL, listed asleep: the tier past
/// its room, the pool comes on the feed at 20 with its vaults, its coin
/// and every array but its third, and is listed with no state (opened on
/// the writer only to say what a reader is answered). The head is then
/// moved past `made`, where the third array is made on the node's chain
/// (nothing wants it, so nothing keeps it). `None` third on the node
/// where it is never made.
fn woken_walk(w: &World, made: Option<u64>) -> (Address, Address, Address) {
    use dad_testkit::walk::{array_of, WalkSpec};
    let coin = address("cold woken coin");
    let key = address("cold woken pool");
    let spec = WalkSpec::new(key, coin, WRAPPED_SOL_MINT);
    let mut chain = w.chain.clone();
    spec.put(&mut chain);
    let third = array_of(&key, 3).unwrap();
    chain.gone(third);
    {
        let mut node = w.node.chain.lock().unwrap();
        spec.put(&mut node);
        match made {
            Some(at) => w.node.born.lock().unwrap().push((third, at)),
            None => {
                node.gone(third);
            }
        }
    }
    let s = spec.state;
    let mut keys = vec![key, s.base_vault, s.quote_vault, coin];
    keys.extend([0, 1, 2, 4].map(|i| array_of(&key, i).unwrap()));
    no_room(w);
    push(&w.router, &chain, &keys, 20);
    let head = made.unwrap_or(40) + 10;
    push(&w.router, &w.chain, &[WRAPPED_SOL_MINT], head);
    {
        let mut queue = w.router.ctx.queue.lock().unwrap();
        let slot = dad_source::SlotSeen {
            slot: head,
            parent: None,
            status: dad_source::SlotStatus::Processed,
        };
        let _ = dad_source::Sink::push(&mut *queue, Event::Slot(slot));
    }
    // The pool listed asleep, at the boundary after its write: the store
    // holds what was pushed before the index publishes it.
    let asleep =
        |r: &Router| -> u64 { r.ctx.index.pools_by_venue().iter().map(|v| v.asleep).sum() };
    assert!(wait(&w.router, |r| r.store().head() >= head
        && matches!(
            r.store().get(&WRAPPED_SOL_MINT),
            Got::Present(_, at, _) if at == head
        )
        && asleep(r) == 1));
    (coin, key, third)
}

/// **An array a pool woken for a request misses is no absence from a
/// node behind the wake**: the walking pool listed asleep at 20, its
/// third array made at 40, which nothing wanted then; the head at 50. A
/// request wakes the pool, which misses the array from the head it was
/// woken at, and reads it from a node at 30: past the pool's own slot,
/// behind the array's making. Its `null` is no absence. Once the node
/// has passed the head, a request holds the array.
///
/// Red (a woken pool's miss bound at its own account's slot, 20): the
/// array held absent at 30, made at 40.
#[test]
fn an_array_a_woken_pool_misses_is_no_absence_from_a_node_behind_the_wake() {
    let w = world(Settings::default(), Some(STATE), None);
    behind_off(&w);
    let (coin, key, third) = woken_walk(&w, Some(40));
    let ask = Ask {
        output: coin,
        ..ask()
    };
    w.node.slot.store(30, Ordering::Relaxed);
    let first = block_on(w.router.quote_cold(&ask)).map(|a| pools(&a));
    let got = w.router.store().get(&third);
    eprintln!(
        "first {first:?}, third {got:?}, status {:?}, head {}, calls {:?}",
        status_of(&w.router, &key),
        w.router.store().head(),
        w.node.calls()
    );
    assert!(
        w.node.calls().iter().any(|c| c.contains(&third)),
        "the third read"
    );
    assert!(!matches!(got, Got::Absent(_)), "no absence: {got:?}");
    w.node
        .slot
        .store(w.router.store().head() + 1, Ordering::Relaxed);
    let mut answer = block_on(w.router.quote_cold(&ask));
    for _ in 0..3 {
        if answer.is_ok() {
            break;
        }
        answer = block_on(w.router.quote_cold(&ask));
    }
    assert!(
        matches!(w.router.store().get(&third), Got::Present(..)),
        "the third held: {:?}, {answer:?}",
        w.router.store().get(&third)
    );
    w.router.stop();
}

/// **An array never made that a pool woken for a request misses settles
/// once a node passes the wake**: as the test before, the third array
/// never made. A node at 30 answers it `null`, below the head the pool
/// was woken at: no absence. A node past the head answers `null`: its
/// absence, held.
///
/// Red (no slot for a woken pool's miss): the `null` at 30 held absent.
#[test]
fn an_array_never_made_that_a_woken_pool_misses_settles_once_a_node_passes_the_wake() {
    let w = world(Settings::default(), Some(STATE), None);
    behind_off(&w);
    let (coin, _key, third) = woken_walk(&w, None);
    let ask = Ask {
        output: coin,
        ..ask()
    };
    w.node.slot.store(30, Ordering::Relaxed);
    let _ = block_on(w.router.quote_cold(&ask));
    let got = w.router.store().get(&third);
    assert!(
        w.node.calls().iter().any(|c| c.contains(&third)),
        "the third read: {:?}",
        w.node.calls()
    );
    assert!(!matches!(got, Got::Absent(_)), "no absence at 30: {got:?}");
    let past = w.router.store().head() + 1;
    w.node.slot.store(past, Ordering::Relaxed);
    let _ = block_on(w.router.quote_cold(&ask));
    assert!(
        matches!(w.router.store().get(&third), Got::Absent(at) if at == past),
        "settled past the wake: {:?}",
        w.router.store().get(&third)
    );
    w.router.stop();
}

/// **An array a pool woken for a request misses is no absence from a
/// node behind the wake once the writer publishes the pool again**: as
/// the first of these tests, the third array made at 40 and the head at
/// 50. A request wakes the pool and asks the writer to open it again,
/// which the next boundary does (a write of SOL's mint at 51): the pool
/// is held, published, missing the array from the head at that
/// boundary. A request then reads the array from a node at 30, behind
/// its making: no absence. Once the node has passed the head, a request
/// holds the array.
///
/// Red (the pool published again missing the array from its own
/// account's slot, 20): the array held absent at 30, made at 40.
#[test]
fn an_array_a_pool_published_again_after_a_wake_misses_is_no_absence_from_a_node_behind_it() {
    let w = world(Settings::default(), Some(STATE), None);
    behind_off(&w);
    let (coin, _key, third) = woken_walk(&w, Some(40));
    let asleep =
        |r: &Router| -> u64 { r.ctx.index.pools_by_venue().iter().map(|v| v.asleep).sum() };
    assert_eq!(asleep(&w.router), 1, "the pool listed asleep");
    let ask = Ask {
        output: coin,
        ..ask()
    };
    w.node.slot.store(30, Ordering::Relaxed);
    let _ = block_on(w.router.quote_cold(&ask));
    let head = w.router.store().head();
    push(&w.router, &w.chain, &[WRAPPED_SOL_MINT], head + 1);
    assert!(wait(&w.router, |r| asleep(r) == 0
        && matches!(
            r.store().get(&WRAPPED_SOL_MINT),
            Got::Present(_, at, _) if at == head + 1
        )));
    let before = w.node.calls().iter().filter(|c| c.contains(&third)).count();
    let _ = block_on(w.router.quote_cold(&ask));
    let got = w.router.store().get(&third);
    assert!(
        w.node.calls().iter().filter(|c| c.contains(&third)).count() > before,
        "the third read again: {:?}",
        w.node.calls()
    );
    assert!(!matches!(got, Got::Absent(_)), "no absence: {got:?}");
    w.node
        .slot
        .store(w.router.store().head() + 1, Ordering::Relaxed);
    let mut answer = block_on(w.router.quote_cold(&ask));
    for _ in 0..3 {
        if answer.is_ok() {
            break;
        }
        answer = block_on(w.router.quote_cold(&ask));
    }
    assert!(
        matches!(w.router.store().get(&third), Got::Present(..)),
        "the third held: {:?}, {answer:?}",
        w.router.store().get(&third)
    );
    w.router.stop();
}

/// **A vault a pool woken for a request misses is no absence from a
/// node behind the wake**: a pool of the kit's vaults, its coin against
/// SOL, comes at 20 with its quote vault and its coin, missing its base
/// vault, the tier past its room, and is listed asleep; the vault is
/// made on the node's chain at 40; the head is at 50. A request wakes
/// the pool and reads the vault from a node at 30: past the pool's own
/// slot, behind the vault's making. Its `null` is no absence. Once the
/// node has passed the head, a request holds the vault.
///
/// Red (a vault a pool misses bound at the pool's own slot as one its
/// account names): the vault held absent at 30, made at 40.
#[test]
fn a_vault_a_woken_pool_misses_is_no_absence_from_a_node_behind_the_wake() {
    let w = world(Settings::default(), Some(STATE), None);
    behind_off(&w);
    let coin = address("cold woken vaults coin");
    let spec = VaultsSpec::new(
        address("cold woken vaults pool"),
        coin,
        WRAPPED_SOL_MINT,
        [1 << 32, 1 << 32],
    );
    let vault = spec.state.base_vault;
    let mut chain = w.chain.clone();
    spec.put(&mut chain);
    {
        let mut node = w.node.chain.lock().unwrap();
        spec.put(&mut node);
        w.node.born.lock().unwrap().push((vault, 40));
    }
    no_room(&w);
    push(
        &w.router,
        &chain,
        &[spec.key, spec.state.quote_vault, coin],
        20,
    );
    let head = 50;
    push(&w.router, &w.chain, &[WRAPPED_SOL_MINT], head);
    {
        let mut queue = w.router.ctx.queue.lock().unwrap();
        let slot = dad_source::SlotSeen {
            slot: head,
            parent: None,
            status: dad_source::SlotStatus::Processed,
        };
        let _ = dad_source::Sink::push(&mut *queue, Event::Slot(slot));
    }
    assert!(wait(&w.router, |r| r.store().head() >= head
        && matches!(
            r.store().get(&WRAPPED_SOL_MINT),
            Got::Present(_, at, _) if at == head
        )));
    // Listed at its own account's write, then opened on what the store
    // holds: from then it misses its vault.
    assert!(
        wait(&w.router, |r| status_of(r, &spec.key)
            == Some(dad_search::market::Status::Missing(vault))),
        "the pool opened"
    );
    let asleep: u64 = w
        .router
        .ctx
        .index
        .pools_by_venue()
        .iter()
        .map(|v| v.asleep)
        .sum();
    eprintln!(
        "asleep {asleep}, status {:?}, vault {:?}, pool {:?}",
        status_of(&w.router, &spec.key),
        w.router.store().get(&vault),
        match w.router.store().get(&spec.key) {
            Got::Present(_, s, _) => Some(s),
            _ => None,
        }
    );
    assert_eq!(asleep, 1, "the pool listed asleep");
    let ask = ask_for(coin);
    w.node.slot.store(30, Ordering::Relaxed);
    let first = block_on(w.router.quote_cold(&ask)).map(|a| pools(&a));
    let got = w.router.store().get(&vault);
    eprintln!(
        "first {first:?}, vault {got:?}, status {:?}, calls {:?}",
        status_of(&w.router, &spec.key),
        w.node.calls()
    );
    assert!(
        w.node.calls().iter().any(|c| c.contains(&vault)),
        "the vault read"
    );
    assert!(!matches!(got, Got::Absent(_)), "no absence: {got:?}");
    w.node
        .slot
        .store(w.router.store().head() + 1, Ordering::Relaxed);
    let mut answer = block_on(w.router.quote_cold(&ask));
    for _ in 0..3 {
        if answer.is_ok() {
            break;
        }
        answer = block_on(w.router.quote_cold(&ask));
    }
    assert!(
        matches!(w.router.store().get(&vault), Got::Present(..)),
        "the vault held: {:?}, {answer:?}",
        w.router.store().get(&vault)
    );
    w.router.stop();
}

/// A derived pool whose base vault the index asks the reader behind the
/// requests for, then a hole: the reader off, a request names the coin
/// (the node, at 10, holds none of its pools), so the index derives the
/// coin's pool against SOL; the pool comes on the feed at 20 with its
/// coin and its quote vault, missing its base vault, which is born on
/// the node's chain at `made` (`None`: never made). The feed then has a
/// hole from 20 to 40, repaired from a node at 60 (the vault, not held,
/// not read again), and the pool misses the vault still.
fn holed_pool(w: &World, made: Option<u64>) -> (Address, VaultsSpec) {
    use dad_search::market::Status;
    behind_off(w);
    let coin = address("cold holed coin");
    let spec = VaultsSpec::canonical(coin, [1 << 31, 1 << 31]);
    let mut chain = w.chain.clone();
    spec.put(&mut chain);
    let vault = spec.state.base_vault;
    w.node.slot.store(10, Ordering::Relaxed);
    let _ = block_on(w.router.quote_cold(&ask_for(coin)));
    {
        let mut node = w.node.chain.lock().unwrap();
        spec.put(&mut node);
        match made {
            Some(at) => w.node.born.lock().unwrap().push((vault, at)),
            None => {
                node.gone(vault);
            }
        }
    }
    push(
        &w.router,
        &chain,
        &[spec.key, spec.state.quote_vault, coin],
        20,
    );
    let missing = |r: &Router| status_of(r, &spec.key) == Some(Status::Missing(vault));
    assert!(
        wait_most(&w.router, BEHIND, missing),
        "missing its base vault: {:?}",
        status_of(&w.router, &spec.key)
    );
    w.node.slot.store(60, Ordering::Relaxed);
    {
        let mut queue = w.router.ctx.queue.lock().unwrap();
        let _ = dad_source::Sink::push(
            &mut *queue,
            Event::Gap(Gap {
                last: 20,
                resume: 40,
                cause: GapCause::Detached,
            }),
        );
    }
    assert!(
        wait(&w.router, |r| {
            let c = r.store().coverage();
            c.covered_since == 40 && !c.repairing() && missing(r)
        }),
        "the hole repaired, the vault missed still: {:?}, {:?}",
        w.router.store().coverage(),
        status_of(&w.router, &spec.key)
    );
    assert!(
        matches!(w.router.store().get(&vault), Got::NotHeld),
        "the vault not read by the repair: {:?}",
        w.router.store().get(&vault)
    );
    (coin, spec)
}

/// The reader behind the requests on again, its count of answers from a
/// node behind the feed at `from`: whether it has read `key` and either
/// counted such an answer or held `key` absent.
fn reader_answered(w: &World, key: &Address, from: u64) -> bool {
    w.router
        .ctx
        .tasks
        .cold
        .behind_off
        .store(false, Ordering::Relaxed);
    wait_most(&w.router, BEHIND, |r| {
        stale(r) > from || matches!(r.store().get(key), Got::Absent(_))
    }) && w.node.calls().iter().any(|c| c.contains(key))
}

/// **What the reader behind the requests reads of what a derived pool
/// misses is no absence from a node behind the end of a hole**: the
/// coin's derived pool comes at 20 missing its base vault, which the
/// index asks the reader for at 20; the feed then has a hole, from 20 to
/// 40, in which the vault is made, at 35, unseen; the hole is repaired.
/// The reader reads the vault from a node at 30: past the ask's slot,
/// behind the hole's end and the vault's making. Its `null` is no
/// absence: counted, asked again, the pool still missing the vault (no
/// request is made meanwhile: what the reader lands alone is judged).
/// Once the node has passed the hole's end, the reader holds the vault
/// and the pool is priced.
///
/// Red (the reader's `null` judged against the ask's slot alone): the
/// vault held absent at 30, made at 35.
#[test]
fn what_the_reader_reads_of_what_a_derived_pool_misses_is_no_absence_behind_a_hole() {
    use dad_search::market::Status;
    let w = world(Settings::default(), None, None);
    let (coin, spec) = holed_pool(&w, Some(35));
    let vault = spec.state.base_vault;
    w.node.slot.store(30, Ordering::Relaxed);
    let from = stale(&w.router);
    assert!(
        reader_answered(&w, &vault, from),
        "the reader read the vault: {:?}",
        w.node.calls()
    );
    let got = w.router.store().get(&vault);
    eprintln!(
        "vault {got:?}, status {:?}, stale {}",
        status_of(&w.router, &spec.key),
        stale(&w.router)
    );
    assert!(!matches!(got, Got::Absent(_)), "no absence: {got:?}");
    assert!(stale(&w.router) > from, "counted from a node behind");
    assert_eq!(
        status_of(&w.router, &spec.key),
        Some(Status::Missing(vault)),
        "the pool misses the vault still"
    );
    w.node.slot.store(45, Ordering::Relaxed);
    assert!(
        wait_most(&w.router, BEHIND, |r| matches!(
            r.store().get(&vault),
            Got::Present(..)
        )),
        "the reader holds the vault: {:?}",
        w.router.store().get(&vault)
    );
    let ask = ask_for(coin);
    let mut answer = block_on(w.router.quote_cold(&ask));
    for _ in 0..3 {
        if answer.is_ok() {
            break;
        }
        answer = block_on(w.router.quote_cold(&ask));
    }
    assert!(
        pools(&answer.expect("priced")).contains(&spec.key),
        "priced through the pool"
    );
    w.router.stop();
}

/// **What the reader reads of an account never made that a derived pool
/// misses settles once a node passes the end of a hole**: as the test
/// before, the base vault never made. A node at 30 answers it `null`,
/// below the hole's end: no absence. A node at 45 answers `null`: its
/// absence, held at 45.
///
/// Red (the reader's `null` judged against the ask's slot alone): the
/// `null` at 30 held absent.
#[test]
fn what_the_reader_reads_of_what_a_derived_pool_misses_never_made_settles_past_a_hole() {
    let w = world(Settings::default(), None, None);
    let (_coin, spec) = holed_pool(&w, None);
    let vault = spec.state.base_vault;
    w.node.slot.store(30, Ordering::Relaxed);
    let from = stale(&w.router);
    assert!(
        reader_answered(&w, &vault, from),
        "the reader read the vault: {:?}",
        w.node.calls()
    );
    let got = w.router.store().get(&vault);
    assert!(!matches!(got, Got::Absent(_)), "no absence at 30: {got:?}");
    w.node.slot.store(45, Ordering::Relaxed);
    assert!(
        wait_most(&w.router, BEHIND, |r| matches!(
            r.store().get(&vault),
            Got::Absent(45)
        )),
        "settled past the hole: {:?}",
        w.router.store().get(&vault)
    );
    w.router.stop();
}

/// **What a pool misses is no absence from a node behind the end of a
/// hole in the feed**: the walking pool comes at 20 missing its third
/// array, never made then. The feed then has a hole, from 20 to 40, in
/// which the array is made, at 35, unseen; the hole is repaired (what
/// the store holds read again from a node at 60, the array, not held,
/// not among it), and the pool still misses the array from 20. A request
/// reads it from a node at 30: past the slot the pool began to miss it
/// at, behind the hole's end and the array's making. Its `null` is no
/// absence: counted, and asked again. Once the node passes the hole's
/// end, a request holds the array and is priced.
///
/// Red (what a pool misses wanted from the slot it began to miss it at
/// across a hole): the array held absent at 30, made at 35.
#[test]
fn what_a_pool_misses_is_no_absence_from_a_node_behind_the_end_of_a_hole() {
    use dad_search::market::Status;
    use dad_testkit::walk::{array_of, WalkSpec};
    let w = world(Settings::default(), None, None);
    behind_off(&w);
    let coin = address("cold walk coin");
    let key = address("cold walk pool");
    let spec = WalkSpec::new(key, coin, WRAPPED_SOL_MINT);
    let mut chain = w.chain.clone();
    spec.put(&mut chain);
    let third = array_of(&key, 3).unwrap();
    chain.gone(third);
    spec.put(&mut w.node.chain.lock().unwrap());
    w.node.born.lock().unwrap().push((third, 35));
    let s = spec.state;
    let mut keys = vec![key, s.base_vault, s.quote_vault, coin];
    keys.extend([0, 1, 2, 4].map(|i| array_of(&key, i).unwrap()));
    push(&w.router, &chain, &keys, 20);
    let missing = |r: &Router| status_of(r, &key) == Some(Status::Missing(third));
    assert!(
        wait_most(&w.router, BEHIND, missing),
        "missing its third array: {:?}",
        status_of(&w.router, &key)
    );
    let end = 40;
    w.node.slot.store(60, Ordering::Relaxed);
    {
        let mut queue = w.router.ctx.queue.lock().unwrap();
        let _ = dad_source::Sink::push(
            &mut *queue,
            Event::Gap(Gap {
                last: 20,
                resume: end,
                cause: GapCause::Detached,
            }),
        );
    }
    assert!(
        wait(&w.router, |r| {
            let c = r.store().coverage();
            c.covered_since == end && !c.repairing() && missing(r)
        }),
        "the hole repaired, the array missed still: {:?}, {:?}",
        w.router.store().coverage(),
        status_of(&w.router, &key)
    );
    assert!(
        matches!(w.router.store().get(&third), Got::NotHeld),
        "the array not read by the repair: {:?}",
        w.router.store().get(&third)
    );
    let ask = Ask {
        output: coin,
        ..ask()
    };
    w.node.slot.store(30, Ordering::Relaxed);
    let from = stale_read(&w.router);
    let first = block_on(w.router.quote_cold(&ask)).map(|a| pools(&a));
    let got = w.router.store().get(&third);
    eprintln!(
        "first {first:?}, third {got:?}, status {:?}, coverage {:?}",
        status_of(&w.router, &key),
        w.router.store().coverage()
    );
    assert!(stale_read(&w.router) > from, "counted from a node behind");
    assert!(
        w.router.ctx.index.fetch_asked(&third),
        "asked again of the reader"
    );
    assert!(
        w.node.calls().iter().any(|c| c.contains(&third)),
        "the third read"
    );
    assert!(!matches!(got, Got::Absent(_)), "no absence: {got:?}");
    w.node.slot.store(end + 5, Ordering::Relaxed);
    let mut answer = block_on(w.router.quote_cold(&ask));
    for _ in 0..3 {
        if answer.is_ok() {
            break;
        }
        answer = block_on(w.router.quote_cold(&ask));
    }
    assert!(
        matches!(w.router.store().get(&third), Got::Present(..)),
        "the third held: {:?}, {answer:?}",
        w.router.store().get(&third)
    );
    assert_eq!(pools(&answer.expect("priced")), [key]);
    w.router.stop();
}

/// **A vault a pool misses is no absence from a node behind the end of a
/// hole the pool was not written in**: a pool of the kit's vaults, its
/// coin against SOL, comes at 20 with its quote vault and its coin,
/// missing its base vault. The feed then has a hole, from 20 to 40, in
/// which the vault is made, at 35, unseen; the node gives each block's
/// writes, and no block of the hole wrote the pool or the vault, so the
/// repair, by blocks, reads neither again: the pool stays at 20. A
/// request reads the vault from a node at 30: past the pool's slot,
/// behind the hole's end and the vault's making. Its `null` is no
/// absence. Once the node has passed the hole's end, a request holds the
/// vault and is priced.
///
/// Red (a vault a pool misses bound at the pool's own slot as one its
/// account names): the vault held absent at 30, made at 35.
#[test]
fn a_vault_a_pool_misses_is_no_absence_from_a_node_behind_a_hole_it_was_not_written_in() {
    use dad_search::market::Status;
    let w = with_blocks(|| world(Settings::default(), None, None));
    behind_off(&w);
    let coin = address("cold holed vaults coin");
    let spec = VaultsSpec::new(
        address("cold holed vaults pool"),
        coin,
        WRAPPED_SOL_MINT,
        [1 << 32, 1 << 32],
    );
    let vault = spec.state.base_vault;
    let mut chain = w.chain.clone();
    spec.put(&mut chain);
    {
        let mut node = w.node.chain.lock().unwrap();
        spec.put(&mut node);
        w.node.born.lock().unwrap().push((vault, 35));
    }
    push(
        &w.router,
        &chain,
        &[spec.key, spec.state.quote_vault, coin],
        20,
    );
    let missing = |r: &Router| status_of(r, &spec.key) == Some(Status::Missing(vault));
    assert!(
        wait_most(&w.router, BEHIND, missing),
        "missing its base vault: {:?}",
        status_of(&w.router, &spec.key)
    );
    hole_by_blocks(&w, 20, 40);
    assert!(
        matches!(w.router.store().get(&spec.key), Got::Present(_, 20, _)) && missing(&w.router),
        "the pool not read again, missing the vault still: {:?}, {:?}",
        w.router.store().get(&spec.key),
        status_of(&w.router, &spec.key)
    );
    let ask = ask_for(coin);
    w.node.slot.store(30, Ordering::Relaxed);
    let first = block_on(w.router.quote_cold(&ask)).map(|a| pools(&a));
    let got = w.router.store().get(&vault);
    eprintln!(
        "first {first:?}, vault {got:?}, status {:?}",
        status_of(&w.router, &spec.key)
    );
    assert!(
        w.node.calls().iter().any(|c| c.contains(&vault)),
        "the vault read"
    );
    assert!(!matches!(got, Got::Absent(_)), "no absence: {got:?}");
    w.node.slot.store(45, Ordering::Relaxed);
    let mut answer = block_on(w.router.quote_cold(&ask));
    for _ in 0..3 {
        if answer.is_ok() {
            break;
        }
        answer = block_on(w.router.quote_cold(&ask));
    }
    assert!(
        matches!(w.router.store().get(&vault), Got::Present(..)),
        "the vault held: {:?}, {answer:?}",
        w.router.store().get(&vault)
    );
    assert_eq!(pools(&answer.expect("priced")), [spec.key]);
    w.router.stop();
}

/// **A hole in the feed from `last` to `resume`, repaired by its blocks**
/// (the node gives them; [`with_blocks`]): the hole, then its end
/// confirmed, and the repair done.
fn hole_by_blocks(w: &World, last: u64, resume: u64) {
    {
        let mut queue = w.router.ctx.queue.lock().unwrap();
        let _ = dad_source::Sink::push(
            &mut *queue,
            Event::Gap(Gap {
                last,
                resume,
                cause: GapCause::Detached,
            }),
        );
        let slot = dad_source::SlotSeen {
            slot: resume,
            parent: None,
            status: dad_source::SlotStatus::Confirmed,
        };
        let _ = dad_source::Sink::push(&mut *queue, Event::Slot(slot));
    }
    assert!(
        wait(&w.router, |r| {
            let c = r.store().coverage();
            c.covered_since == resume && !c.repairing()
        }),
        "the hole repaired by its blocks: {:?}",
        w.router.store().coverage()
    );
}

/// **Settings whose requests have ten seconds for their read**: a test of
/// what a request reads and answers, not of its deadline, however loaded
/// the machine that runs it.
fn patient() -> Settings {
    let mut settings = Settings::default();
    settings.request.cold_ms = 10_000;
    settings
}

/// **Settings whose requests wait long for their read**: a test that holds
/// a request's read at the node while the feed moves on, however slowly
/// the machine runs it.
fn held() -> Settings {
    let mut settings = Settings::default();
    settings.request.cold_ms = 600_000;
    settings
}

/// **Polls `quote` until the node holds its read of `key`** (the node
/// shut): pending then.
fn held_reading<F: Future>(w: &World, mut quote: Pin<&mut F>, key: &Address) {
    let reading = || w.node.calls().iter().any(|c| c.contains(key));
    for _ in 0..200 {
        if reading() {
            break;
        }
        assert!(
            block_within(quote.as_mut(), Duration::from_millis(50)).is_none(),
            "answered before its read"
        );
    }
    assert!(reading(), "the read held: {:?}", w.node.calls());
}

/// **What a request reads while a hole comes and is repaired is judged
/// against the hole's end**: the walking pool comes at 20 missing its
/// third array, made at 35. The node holds a request's read of the
/// array; meanwhile the feed has a hole from 20 to 40, repaired by its
/// blocks (none wrote the pool or the array). The node then answers at
/// 30: past the slot the pool began to miss the array at, behind the
/// hole's end and the array's making. Its `null` is no absence: counted,
/// and asked again. The request's deadline is long ([`held`]): its read
/// is held for as long as the hole takes.
///
/// Red (the hole's end loaded before the read): the array held absent at
/// 30, made at 35, or, the writer refusing it, not counted.
#[test]
fn what_a_request_reads_while_a_hole_comes_is_judged_against_its_end() {
    use dad_search::market::Status;
    use dad_testkit::walk::{array_of, WalkSpec};
    let w = with_blocks(|| world(held(), None, None));
    behind_off(&w);
    let coin = address("cold gated walk coin");
    let key = address("cold gated walk pool");
    let spec = WalkSpec::new(key, coin, WRAPPED_SOL_MINT);
    let mut chain = w.chain.clone();
    spec.put(&mut chain);
    let third = array_of(&key, 3).unwrap();
    chain.gone(third);
    spec.put(&mut w.node.chain.lock().unwrap());
    w.node.born.lock().unwrap().push((third, 35));
    let s = spec.state;
    let mut keys = vec![key, s.base_vault, s.quote_vault, coin];
    keys.extend([0, 1, 2, 4].map(|i| array_of(&key, i).unwrap()));
    push(&w.router, &chain, &keys, 20);
    assert!(
        wait_most(&w.router, BEHIND, |r| status_of(r, &key)
            == Some(Status::Missing(third))),
        "missing its third array: {:?}",
        status_of(&w.router, &key)
    );
    let ask = ask_for(coin);
    w.node.slot.store(30, Ordering::Relaxed);
    w.node.shut(true);
    let from = stale_read(&w.router);
    let answer = {
        let mut quote = pin!(w.router.quote_cold(&ask));
        held_reading(&w, quote.as_mut(), &third);
        hole_by_blocks(&w, 20, 40);
        w.node.shut(false);
        block_on(quote.as_mut()).map(|a| pools(&a))
    };
    let got = w.router.store().get(&third);
    eprintln!(
        "answer {answer:?}, third {got:?}, status {:?}",
        status_of(&w.router, &key)
    );
    assert!(!matches!(got, Got::Absent(_)), "no absence: {got:?}");
    assert!(stale_read(&w.router) > from, "counted from a node behind");
    assert!(
        w.router.ctx.index.fetch_asked(&third),
        "asked again of the reader"
    );
    w.router.stop();
}

/// **What the reader behind the requests reads while a hole comes and is
/// repaired is judged against the hole's end**: a request names a coin,
/// whose derived pool against SOL comes at 20 missing its base vault,
/// made at 35, which the index asks the reader for at 20. The node holds
/// the reader's read of the vault; meanwhile the feed has a hole from 20
/// to 40, repaired by its blocks. The node then answers at 30: past the
/// ask's slot, behind the hole's end. Its `null` is no absence.
///
/// Red (the hole's end loaded before the read): the vault held absent at
/// 30, made at 35.
#[test]
fn what_the_reader_reads_while_a_hole_comes_is_judged_against_its_end() {
    use dad_search::market::Status;
    let w = with_blocks(|| world(held(), None, None));
    behind_off(&w);
    let coin = address("cold gated reader coin");
    let spec = VaultsSpec::canonical(coin, [1 << 31, 1 << 31]);
    let mut chain = w.chain.clone();
    spec.put(&mut chain);
    let vault = spec.state.base_vault;
    w.node.slot.store(10, Ordering::Relaxed);
    let _ = block_on(w.router.quote_cold(&ask_for(coin)));
    spec.put(&mut w.node.chain.lock().unwrap());
    w.node.born.lock().unwrap().push((vault, 35));
    push(
        &w.router,
        &chain,
        &[spec.key, spec.state.quote_vault, coin],
        20,
    );
    assert!(
        wait_most(&w.router, BEHIND, |r| status_of(r, &spec.key)
            == Some(Status::Missing(vault))),
        "missing its base vault: {:?}",
        status_of(&w.router, &spec.key)
    );
    w.node.slot.store(30, Ordering::Relaxed);
    w.node.shut(true);
    let from = stale(&w.router);
    w.router
        .ctx
        .tasks
        .cold
        .behind_off
        .store(false, Ordering::Relaxed);
    assert!(
        at_last(|| w.node.calls().iter().any(|c| c.contains(&vault))),
        "the reader's read held: {:?}",
        w.node.calls()
    );
    hole_by_blocks(&w, 20, 40);
    w.node.shut(false);
    assert!(
        wait_most(&w.router, BEHIND, |r| stale(r) > from
            || matches!(r.store().get(&vault), Got::Absent(_))),
        "answered: {:?}",
        w.router.store().get(&vault)
    );
    let got = w.router.store().get(&vault);
    assert!(!matches!(got, Got::Absent(_)), "no absence: {got:?}");
    w.router.stop();
}

/// **An absence read below a hole's end and landed after its repair is
/// not put**: the walking pool comes at 20 missing its third array,
/// made at 35. A read of the array, `null` at 30 and judged before any
/// hole (the pool wants it from 20), reaches the writer only once a hole
/// from 20 to 40 has come and been repaired by its blocks, with a read
/// of SOL's mint at 45. The writer puts no absence below the hole's end:
/// the array is not held, the mint is. Once a node has passed 40, a
/// request holds the array and is priced.
///
/// Red (a landed absence put whatever the end of the last hole): the
/// array held absent at 30, made at 35.
#[test]
fn an_absence_read_below_a_holes_end_and_landed_after_its_repair_is_not_put() {
    use dad_search::market::Status;
    use dad_testkit::walk::{array_of, WalkSpec};
    let w = with_blocks(|| world(Settings::default(), None, None));
    behind_off(&w);
    let coin = address("cold landed walk coin");
    let key = address("cold landed walk pool");
    let spec = WalkSpec::new(key, coin, WRAPPED_SOL_MINT);
    let mut chain = w.chain.clone();
    spec.put(&mut chain);
    let third = array_of(&key, 3).unwrap();
    chain.gone(third);
    spec.put(&mut w.node.chain.lock().unwrap());
    w.node.born.lock().unwrap().push((third, 35));
    let s = spec.state;
    let mut keys = vec![key, s.base_vault, s.quote_vault, coin];
    keys.extend([0, 1, 2, 4].map(|i| array_of(&key, i).unwrap()));
    push(&w.router, &chain, &keys, 20);
    assert!(
        wait_most(&w.router, BEHIND, |r| status_of(r, &key)
            == Some(Status::Missing(third))),
        "missing its third array: {:?}",
        status_of(&w.router, &key)
    );
    hole_by_blocks(&w, 20, 40);
    let Held::Present(sol) = Accounts::get(&w.chain, &WRAPPED_SOL_MINT) else {
        panic!("SOL's mint")
    };
    w.router.post_reads(vec![
        Read {
            key: third,
            slot: 30,
            account: None,
        },
        Read {
            key: WRAPPED_SOL_MINT,
            slot: 45,
            account: Some(sol),
        },
    ]);
    assert!(
        wait(&w.router, |r| matches!(
            r.store().get(&WRAPPED_SOL_MINT),
            Got::Present(_, 45, _)
        )),
        "the reads applied"
    );
    let got = w.router.store().get(&third);
    assert!(!matches!(got, Got::Absent(_)), "no absence: {got:?}");
    w.node.slot.store(45, Ordering::Relaxed);
    let ask = ask_for(coin);
    let mut answer = block_on(w.router.quote_cold(&ask));
    for _ in 0..3 {
        if answer.is_ok() {
            break;
        }
        answer = block_on(w.router.quote_cold(&ask));
    }
    assert!(
        matches!(w.router.store().get(&third), Got::Present(..)),
        "the third held: {:?}, {answer:?}",
        w.router.store().get(&third)
    );
    assert_eq!(pools(&answer.expect("priced")), [key]);
    w.router.stop();
}

/// **What a pool read from a node behind the feed misses is wanted from
/// the head it is opened at**: the head at 50; a request for a coin
/// whose walking pool is noted in the directory reads the pool from a
/// node at 20, behind the feed, and the writer opens it then, not on a
/// write of the feed, its account at 20. It misses its third array, made
/// at 30, which nothing wanted before it was opened. A request reads the
/// array from the node at 20 (the first, or one after it): at the pool's own slot, behind the
/// head the pool was opened at and the array's making. Its `null` is no
/// absence. Once the node has passed the head, a request holds the array
/// and is priced.
///
/// Red (the first state of a pool opened later than its own slot missing
/// from that slot): the array held absent at 20, made at 30, and the
/// pool priced on it.
#[test]
fn what_a_pool_read_from_a_node_behind_misses_is_wanted_from_the_head_it_is_opened_at() {
    use dad_search::market::Status;
    use dad_testkit::walk::{array_of, WalkSpec};
    let (ledger, ids) = Ledger::new(None, &[dad_cold::memory::PART]).unwrap();
    let dir = Arc::new(dad_cold::memory::MemoryDirectory::new(
        Arc::new(ledger),
        ids[0],
    ));
    let w = world(
        Settings::default(),
        None,
        Some(Box::new(Shared(dir.clone()))),
    );
    behind_off(&w);
    let coin = address("cold lagging walk coin");
    let key = address("cold lagging walk pool");
    let spec = WalkSpec::new(key, coin, WRAPPED_SOL_MINT);
    let s = spec.state;
    dir.note(&PoolNote::new(
        key,
        KIT_WALK.info().id,
        [coin, WRAPPED_SOL_MINT],
        [s.base_vault, s.quote_vault],
        20,
    ))
    .unwrap();
    let third = array_of(&key, 3).unwrap();
    spec.put(&mut w.node.chain.lock().unwrap());
    w.node.born.lock().unwrap().push((third, 30));
    push(&w.router, &w.chain, &[WRAPPED_SOL_MINT], 50);
    {
        let mut queue = w.router.ctx.queue.lock().unwrap();
        let slot = dad_source::SlotSeen {
            slot: 50,
            parent: None,
            status: dad_source::SlotStatus::Processed,
        };
        let _ = dad_source::Sink::push(&mut *queue, Event::Slot(slot));
    }
    assert!(wait(&w.router, |r| r.store().head() >= 50));
    w.node.slot.store(20, Ordering::Relaxed);
    let ask = ask_for(coin);
    let read = |w: &World| w.node.calls().iter().any(|c| c.contains(&third));
    let mut first = block_on(w.router.quote_cold(&ask)).map(|a| pools(&a));
    for _ in 0..3 {
        if read(&w) {
            break;
        }
        first = block_on(w.router.quote_cold(&ask)).map(|a| pools(&a));
    }
    assert!(read(&w), "the array read: {:?}", w.node.calls());
    let got = w.router.store().get(&third);
    eprintln!(
        "first {first:?}, third {got:?}, status {:?}, pool {:?}",
        status_of(&w.router, &key),
        w.router.store().get(&key)
    );
    assert!(
        matches!(w.router.store().get(&key), Got::Present(_, 20, _)),
        "the pool read at 20: {:?}",
        w.router.store().get(&key)
    );
    assert!(!matches!(got, Got::Absent(_)), "no absence: {got:?}");
    assert_eq!(
        status_of(&w.router, &key),
        Some(Status::Missing(third)),
        "missing the array still"
    );
    w.node.slot.store(51, Ordering::Relaxed);
    let mut answer = block_on(w.router.quote_cold(&ask));
    for _ in 0..3 {
        if answer.is_ok() {
            break;
        }
        answer = block_on(w.router.quote_cold(&ask));
    }
    assert!(
        matches!(w.router.store().get(&third), Got::Present(..)),
        "the third held: {:?}, {answer:?}",
        w.router.store().get(&third)
    );
    assert_eq!(pools(&answer.expect("priced")), [key]);
    w.router.stop();
}

/// **What a pool the feed publishes misses is wanted from its own
/// write**: the head at 50; a pool of the kit's vaults, its coin against
/// SOL, comes on the feed at 20, a late write, with its quote vault and
/// its coin, missing its base vault, never made: its first state, on
/// that write, misses the vault. A request reads the vault from a node at
/// 30: past the write that published the pool, so its `null` is the
/// vault's absence, held at 30, though below the head.
///
/// Red (a state published on the feed's write missing from the head it
/// is published at): the vault not held absent while the node is below
/// the head.
#[test]
fn what_a_pool_the_feed_publishes_misses_settles_from_its_own_write() {
    use dad_search::market::Status;
    let w = world(Settings::default(), None, None);
    behind_off(&w);
    push(&w.router, &w.chain, &[WRAPPED_SOL_MINT], 50);
    {
        let mut queue = w.router.ctx.queue.lock().unwrap();
        let slot = dad_source::SlotSeen {
            slot: 50,
            parent: None,
            status: dad_source::SlotStatus::Processed,
        };
        let _ = dad_source::Sink::push(&mut *queue, Event::Slot(slot));
    }
    assert!(wait(&w.router, |r| r.store().head() >= 50));
    let coin = address("cold fed vaults coin");
    let spec = VaultsSpec::new(
        address("cold fed vaults pool"),
        coin,
        WRAPPED_SOL_MINT,
        [1 << 32, 1 << 32],
    );
    let vault = spec.state.base_vault;
    let mut chain = w.chain.clone();
    spec.put(&mut chain);
    {
        let mut node = w.node.chain.lock().unwrap();
        spec.put(&mut node);
        node.gone(vault);
    }
    push(
        &w.router,
        &chain,
        &[spec.key, spec.state.quote_vault, coin],
        20,
    );
    assert!(
        wait_most(&w.router, BEHIND, |r| status_of(r, &spec.key)
            == Some(Status::Missing(vault))),
        "missing its base vault: {:?}",
        status_of(&w.router, &spec.key)
    );
    w.node.slot.store(30, Ordering::Relaxed);
    let _ = block_on(w.router.quote_cold(&ask_for(coin)));
    assert!(
        matches!(w.router.store().get(&vault), Got::Absent(30)),
        "held absent at 30: {:?}",
        w.router.store().get(&vault)
    );
    w.router.stop();
}

/// **A derived pool a request reads from a node behind the feed is no
/// absence below the head the request saw**: the head at 50; a request
/// for a coin reads what the coin derives from a node at 20, behind the
/// feed: the coin's curve, made at 30, is `null` there. That is no
/// absence. Once the node has passed the head, a request reads the curve
/// and is priced through it.
///
/// Red (what a request's look asks judged against nothing): the curve
/// held absent at 20, made at 30, and the coin never priced through it.
#[test]
fn a_derived_pool_read_from_a_node_behind_the_head_is_no_absence() {
    let w = world(Settings::default(), None, None);
    behind_off(&w);
    let coin = address("cold lagging curve coin");
    let curve = CurveSpec::new(coin);
    let key = curve.put(&mut w.node.chain.lock().unwrap());
    w.node.born.lock().unwrap().push((key, 30));
    push(&w.router, &w.chain, &[WRAPPED_SOL_MINT], 50);
    {
        let mut queue = w.router.ctx.queue.lock().unwrap();
        let slot = dad_source::SlotSeen {
            slot: 50,
            parent: None,
            status: dad_source::SlotStatus::Processed,
        };
        let _ = dad_source::Sink::push(&mut *queue, Event::Slot(slot));
    }
    assert!(wait(&w.router, |r| r.store().head() >= 50));
    w.node.slot.store(20, Ordering::Relaxed);
    let ask = ask_for(coin);
    let first = block_on(w.router.quote_cold(&ask)).map(|a| pools(&a));
    let got = w.router.store().get(&key);
    eprintln!("first {first:?}, curve {got:?}");
    assert!(
        w.node.calls().iter().any(|c| c.contains(&key)),
        "the curve read"
    );
    assert!(!matches!(got, Got::Absent(_)), "no absence: {got:?}");
    w.node.slot.store(51, Ordering::Relaxed);
    let mut answer = block_on(w.router.quote_cold(&ask));
    for _ in 0..3 {
        if answer.is_ok() {
            break;
        }
        answer = block_on(w.router.quote_cold(&ask));
    }
    assert!(
        pools(&answer.expect("priced")).contains(&key),
        "priced through the curve"
    );
    w.router.stop();
}

/// **What a pool woken for a request misses is no absence from a node
/// behind the boundary that publishes it**: the walking pool listed
/// asleep at 20, the head at 50, its third array made at 57, which
/// nothing wants while the pool sleeps. A request wakes the pool, and the
/// node holds its read of the array; the head moves to 60, and the
/// boundary there publishes the pool, which from then wants the array.
/// The node then answers at 55: past the head the pool was woken at,
/// behind the boundary that made it wanted and behind its making. Its
/// `null` is no absence, nor asked of the reader from a slot no node
/// reaches (from 60, where the fetch reads it again once the pool misses
/// it from there). Once the node has passed 60, a request holds the array. The
/// request's deadline is long ([`held`]): its read is held for as long
/// as the publish takes; and it wakes the pool once the writer has
/// published every write, so that the pool is opened, not stood in for.
///
/// Where a boundary at the head the pool was woken at, 50, publishes it
/// before the head moves (a race the test does not hold off), it wants
/// the array from 50, and the array's making at 57, on the feed, is kept
/// over the `null` read at 55: no absence either way.
///
/// Red (what a woken pool misses judged from the head it was woken at):
/// the array held absent at 55, made at 57.
#[test]
fn an_array_a_woken_pool_misses_is_no_absence_from_a_node_behind_its_publish() {
    let w = world(held(), Some(STATE), None);
    behind_off(&w);
    // Woken at 50: the array made at 57, not 40.
    let (coin, key, third) = woken_walk(&w, Some(40));
    for made in w.node.born.lock().unwrap().iter_mut() {
        if made.0 == third {
            made.1 = 57;
        }
    }
    let ask = Ask {
        output: coin,
        ..ask()
    };
    // Woken at a moment the writer has published whole: a reader opens
    // the pool missing its array, not a stand-in missing its own account
    // (the store written since the last boundary).
    assert!(
        wait(&w.router, |r| status_of(r, &key)
            == Some(dad_search::market::Status::Missing(third))),
        "woken missing its array: {:?}",
        status_of(&w.router, &key)
    );
    w.node.slot.store(55, Ordering::Relaxed);
    w.node.shut(true);
    let first = {
        let mut quote = pin!(w.router.quote_cold(&ask));
        held_reading(&w, quote.as_mut(), &third);
        let asleep =
            |r: &Router| -> u64 { r.ctx.index.pools_by_venue().iter().map(|v| v.asleep).sum() };
        // The array's making at 57 comes on the feed, as every write of
        // the venue's accounts does: kept where the pool wants it from a
        // boundary before it (published at the head it was woken at, 50,
        // where a boundary came first), let go where the pool is published
        // at 60.
        let made = w.node.chain.lock().unwrap().clone();
        push(&w.router, &made, &[third], 57);
        push(&w.router, &w.chain, &[WRAPPED_SOL_MINT], 60);
        {
            let mut queue = w.router.ctx.queue.lock().unwrap();
            let slot = dad_source::SlotSeen {
                slot: 60,
                parent: None,
                status: dad_source::SlotStatus::Processed,
            };
            let _ = dad_source::Sink::push(&mut *queue, Event::Slot(slot));
        }
        assert!(
            wait(&w.router, |r| r.store().head() >= 60 && asleep(r) == 0),
            "published at 60: head {}, asleep {}",
            w.router.store().head(),
            asleep(&w.router)
        );
        w.node.shut(false);
        block_on(quote.as_mut()).map(|a| pools(&a))
    };
    let got = w.router.store().get(&third);
    eprintln!(
        "first {first:?}, third {got:?}, status {:?}",
        status_of(&w.router, &key)
    );
    assert!(!matches!(got, Got::Absent(_)), "no absence: {got:?}");
    // Asked of the reader, if at all, from the boundary that made it
    // wanted, a slot a node reaches: never from no slot (`u64::MAX`).
    let mut asks = Vec::new();
    w.router.ctx.index.fetch_some(usize::MAX, &mut asks);
    for a in asks.iter().filter(|a| a.key == third) {
        assert!(
            (60..u64::MAX).contains(&a.slot),
            "not asked of the reader from a slot no node reaches: {}",
            a.slot
        );
    }
    w.router.ctx.index.fetch_again(&asks);
    w.node.slot.store(61, Ordering::Relaxed);
    let mut answer = block_on(w.router.quote_cold(&ask));
    for _ in 0..3 {
        if answer.is_ok() {
            break;
        }
        answer = block_on(w.router.quote_cold(&ask));
    }
    assert!(
        matches!(w.router.store().get(&third), Got::Present(..)),
        "the third held: {:?}, {answer:?}",
        w.router.store().get(&third)
    );
    w.router.stop();
}

/// **What a pool comes to miss on a write of another account is wanted
/// from the head then**: the walking pool comes at 20 missing its third
/// array, never made, and its fourth, made at 47 and not on the feed; it
/// misses the third first. It is written again at 40, missing the third
/// still, and the head moves on to 50 with no write of it. A request
/// reads from a node at 45: the third is `null` past 20, its absence;
/// the pool, published again on that read, not on the feed's write of
/// its own account, misses the fourth from the head then, 50. The
/// fourth read at 45 is `null` below that, from a node behind its
/// making: no absence. Once the node passes 50, a request holds it and
/// is priced.
///
/// Red (the pools whose own account the feed wrote kept so past their
/// boundary): the fourth held absent at 45, made at 47.
#[test]
fn what_a_pool_comes_to_miss_on_a_write_of_another_account_is_wanted_from_the_head_then() {
    use dad_search::market::Status;
    use dad_testkit::walk::{array_of, WalkSpec};
    let w = world(Settings::default(), None, None);
    behind_off(&w);
    let coin = address("cold walk coin");
    let key = address("cold walk pool");
    let spec = WalkSpec::new(key, coin, WRAPPED_SOL_MINT);
    let mut chain = w.chain.clone();
    spec.put(&mut chain);
    let (third, fourth) = (array_of(&key, 3).unwrap(), array_of(&key, 4).unwrap());
    chain.gone(third);
    {
        let mut node = w.node.chain.lock().unwrap();
        spec.put(&mut node);
        node.gone(third);
    }
    w.node.born.lock().unwrap().push((fourth, 47));
    let s = spec.state;
    let mut keys = vec![key, s.base_vault, s.quote_vault, coin];
    keys.extend([0, 1, 2].map(|i| array_of(&key, i).unwrap()));
    push(&w.router, &chain, &keys, 20);
    let missing = |r: &Router, k: Address| status_of(r, &key) == Some(Status::Missing(k));
    assert!(
        wait_most(&w.router, BEHIND, |r| missing(r, third)),
        "missing its third array: {:?}",
        status_of(&w.router, &key)
    );
    push(&w.router, &chain, &[key], 40);
    assert!(
        wait_most(&w.router, BEHIND, |r| missing(r, third)
            && matches!(r.store().get(&key), Got::Present(_, 40, _))),
        "written at 40, missing the third still: {:?}",
        status_of(&w.router, &key)
    );
    let head = 50;
    push(&w.router, &w.chain, &[WRAPPED_SOL_MINT], head);
    {
        let mut queue = w.router.ctx.queue.lock().unwrap();
        let slot = dad_source::SlotSeen {
            slot: head,
            parent: None,
            status: dad_source::SlotStatus::Processed,
        };
        let _ = dad_source::Sink::push(&mut *queue, Event::Slot(slot));
    }
    assert!(
        wait(&w.router, |r| r.store().head() >= head
            && matches!(
                r.store().get(&WRAPPED_SOL_MINT),
                Got::Present(_, at, _) if at == head
            )),
        "the head at 50: {}",
        w.router.store().head()
    );
    let ask = Ask {
        output: coin,
        ..ask()
    };
    w.node.slot.store(45, Ordering::Relaxed);
    let _ = block_on(w.router.quote_cold(&ask));
    let (got3, got4) = (w.router.store().get(&third), w.router.store().get(&fourth));
    assert!(
        matches!(got3, Got::Absent(45)),
        "the third settled: {got3:?}"
    );
    assert!(
        w.node.calls().iter().any(|c| c.contains(&fourth)),
        "the fourth read"
    );
    assert!(
        !matches!(got4, Got::Absent(_)),
        "no absence of the fourth: {got4:?}"
    );
    w.node.slot.store(head + 5, Ordering::Relaxed);
    let mut answer = block_on(w.router.quote_cold(&ask));
    for _ in 0..3 {
        if answer.is_ok() {
            break;
        }
        answer = block_on(w.router.quote_cold(&ask));
    }
    assert!(
        matches!(w.router.store().get(&fourth), Got::Present(..)),
        "the fourth held: {:?}",
        w.router.store().get(&fourth)
    );
    assert_eq!(pools(&answer.expect("priced")), [key]);
    w.router.stop();
}

/// What a "no" from memory pays for the look at what its coins' pools
/// name ([`super::stale_named`]) where a pool of the coin names a mint
/// the store holds absent: as the test before, a coin of 1, 16 and 256
/// pools, one of them against a mint not on chain, its absence held past
/// that pool's slot (the kit's pool trades on it: its module reads no
/// mint). Nothing is named to read, and such a coin is never kept clean
/// ([`super::Clean`]): each look walks every pool. A measure, not a
/// proof; run in release:
///
/// ```text
/// cargo test --release -p dad-router --lib \
///     tasks::cold::tests::what_the_look_of_a_no_on_memory_costs_with_a_mint_held_absent \
///     -- --ignored --nocapture
/// ```
#[test]
#[ignore]
fn what_the_look_of_a_no_on_memory_costs_with_a_mint_held_absent() {
    let w = world(Settings::default(), None, None);
    let gone = address("cold gone mint");
    let mut chain = w.chain.clone();
    chain.gone(gone);
    w.node.chain.lock().unwrap().gone(gone);
    let refused = VaultsSpec::new(address("cold refused pool"), COIN, gone, [1 << 32, 1 << 32]);
    refused.put(&mut chain);
    let s = refused.state;
    push(
        &w.router,
        &chain,
        &[COIN, refused.key, s.base_vault, s.quote_vault],
        20,
    );
    assert!(
        wait_most(&w.router, BEHIND, |r| matches!(
            r.store().get(&gone),
            Got::Absent(slot) if slot >= 20
        ) && coin_lists(r, &refused.key)),
        "the mint's absence settled: {:?}, pool {:?}",
        w.router.store().get(&gone),
        status_of(&w.router, &refused.key)
    );
    behind_off(&w);
    eprintln!(
        "the pool of the mint absent: {:?}",
        status_of(&w.router, &refused.key)
    );
    let mut held = 0usize;
    for want in [1usize, 16, 256] {
        let mut keys = vec![COIN];
        while held + 1 < want {
            let spec = VaultsSpec::new(
                address(&format!("cold many {held}")),
                COIN,
                WRAPPED_SOL_MINT,
                [1 << 32, 1 << 32],
            );
            spec.put(&mut chain);
            keys.extend(keys_of(&spec));
            held += 1;
        }
        push(&w.router, &chain, &keys, 20);
        let index = &w.router.ctx.index;
        assert!(
            wait_most(&w.router, BEHIND, |_| {
                let mut edges = dad_search::market::Edges::new();
                index
                    .mint(&COIN)
                    .map(|m| {
                        index.edges(m, &mut edges);
                        edges.iter().count()
                    })
                    .unwrap_or(0)
                    >= want
            }),
            "{want} pools listed, the one of the mint absent among them"
        );
        let calls = w.node.calls().len();
        let n = 20_000u32;
        let started = Instant::now();
        let mut any = false;
        for _ in 0..n {
            any |= super::stale_named(&w.router.ctx, &ask());
        }
        let each = started.elapsed() / n;
        eprintln!("pools {want}, a mint absent: stale_named {each:?} a call, any {any}");
        assert!(!any, "nothing named");
        assert_eq!(w.node.calls().len(), calls, "no read");
    }
    w.router.stop();
}

/// An exact-in quote of a hundredth of a SOL for USDT: two hubs.
fn ask_hubs(usdt: Address) -> Ask {
    Ask {
        output: usdt,
        ..ask()
    }
}

/// **A pool between two hubs that misses an account its quote reads has
/// it read for the quote.** The ask names no coin, so no flight looks for
/// a mint's pools; the feed brought the pool, its base vault and its
/// mints, not its quote vault, which the node holds. Memory says it is
/// fetching that vault; the quote reads it and is served through the pool.
///
/// Red (an ask with no coin answered from memory, nothing read):
/// `fetching` with the vault at every ask.
#[test]
fn a_pool_between_hubs_that_misses_an_account_is_read_for_the_quote() {
    let w = world(Settings::default(), None, None);
    // The reader behind the requests off: it would read the vault first.
    behind_off(&w);
    let usdt = Address::from_str_const("Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB");
    let mut side = Chain::new();
    let pair = VaultsSpec::new(
        address("cold hubs pool"),
        WRAPPED_SOL_MINT,
        usdt,
        [1 << 40, 1 << 40],
    );
    pair.put(&mut side);
    let vault = pair.state.quote_vault;
    // The node holds the whole pool: one with the vault alone, asked for
    // another of its accounts, says that what the feed wrote is not there.
    pair.put(&mut w.node.chain.lock().unwrap());
    push(
        &w.router,
        &side,
        &[pair.key, pair.state.base_vault, usdt],
        20,
    );
    let asked = crate::quote::Asked {
        ask: ask_hubs(usdt),
        facts: Facts::default(),
    };
    assert!(
        wait(&w.router, |r| matches!(
            super::memory(&r.ctx, &asked),
            Err(NoAnswer::Fetching(ref f)) if f.accounts.contains(&vault)
        )),
        "{:?}",
        super::memory(&w.router.ctx, &asked)
    );
    let answer = block_on(w.router.quote_cold(&ask_hubs(usdt))).expect("priced once read");
    assert_eq!(pools(&answer), [pair.key]);
    assert!(
        w.node.calls().iter().any(|call| call.contains(&vault)),
        "{:?}",
        w.node.calls()
    );
    w.router.stop();
}

/// The arrays a pool of [`FarWalk`] reads past those of the kit's walk:
/// arrays 5 to 7, three past the active one at the most.
const FAR: std::ops::RangeInclusive<u32> = 5..=7;
/// A quote of more than this walks into the far arrays.
const FAR_BIG: u64 = 1 << 20;

/// **The kit's walking venue, with arrays past its near ones** (as the
/// index's tests make it): each pool reads, at its widest walk, the kit's
/// arrays and arrays 5 to 7 too, and a quote of more than [`FAR_BIG`]
/// reads those, refused `not_held` with the first not held, as a pool of
/// bin arrays whose far arrays the router does not hold. One not on
/// chain ends no walk here: its absence held is all a quote asks.
struct FarWalk;

static FAR_WALK: FarWalk = FarWalk;

struct FarPool {
    inner: Arc<dyn dad_venue::Pool>,
}

impl FarPool {
    fn far(&self) -> impl Iterator<Item = Address> + '_ {
        FAR.filter_map(|i| dad_testkit::walk::array_of(&self.inner.key(), i))
    }

    fn of(inner: Arc<dyn dad_venue::Pool>) -> Arc<dyn dad_venue::Pool> {
        Arc::new(FarPool { inner })
    }
}

impl dad_venue::Pool for FarPool {
    fn info(&self) -> &'static dad_venue::Info {
        self.inner.info()
    }
    fn key(&self) -> Address {
        self.inner.key()
    }
    fn pair(&self) -> dad_venue::Pair {
        self.inner.pair()
    }
    fn reads(
        &self,
        input: &Address,
        walk: dad_venue::Walk,
        accounts: &dyn Accounts,
    ) -> Vec<Address> {
        let mut keys = self.inner.reads(input, walk, accounts);
        if walk.0 > 3 {
            keys.extend(self.far());
        }
        keys
    }
    fn quote(&self, q: &dad_venue::Query<'_>) -> Result<dad_venue::Quoted, dad_venue::Refusal> {
        if q.amount > FAR_BIG {
            for key in self.far() {
                if matches!(q.accounts.get(&key), Held::NotHeld) {
                    return Err(dad_venue::Refusal::NotHeld(key));
                }
            }
        }
        self.inner.quote(q)
    }
    fn at_spot(&self, q: &dad_venue::Query<'_>) -> Result<u64, dad_venue::Refusal> {
        self.inner.at_spot(q)
    }
    fn leg(
        &self,
        req: &dad_venue::LegReq,
        accounts: &dyn Accounts,
        clock: &dad_venue::Clock,
    ) -> Result<dad_venue::Leg, dad_venue::Decline> {
        self.inner.leg(req, accounts, clock)
    }
    fn reopen(
        &self,
        accounts: &dyn Accounts,
    ) -> Option<Result<Arc<dyn dad_venue::Pool>, dad_venue::Refusal>> {
        self.inner.reopen(accounts).map(|p| p.map(FarPool::of))
    }
}

impl Venue for FarWalk {
    fn info(&self) -> &'static dad_venue::Info {
        KIT_WALK.info()
    }
    fn pool_of(&self, role: dad_venue::Role, data: &[u8]) -> Option<Address> {
        KIT_WALK.pool_of(role, data)
    }
    fn names(&self, role: dad_venue::Role, data: &[u8]) -> Option<dad_venue::Named> {
        KIT_WALK.names(role, data)
    }
    fn trading(&self, role: dad_venue::Role, data: &[u8]) -> Option<bool> {
        KIT_WALK.trading(role, data)
    }
    fn open(
        &self,
        at: &dad_venue::Candidate,
        accounts: &dyn Accounts,
    ) -> Result<Arc<dyn dad_venue::Pool>, dad_venue::Refusal> {
        KIT_WALK.open(at, accounts).map(FarPool::of)
    }
    fn row(&self) -> dad_venue::Row {
        KIT_WALK.row()
    }
}

/// **A coin looked for in full, and a better pool of it narrowed**: a
/// router of the kit's venues, its walk [`FarWalk`]'s, the reader behind
/// the requests off (a test counts the reads behind an answer). The coin
/// is held through a thin pool against SOL, priced far off its market (a
/// coin for 64 SOL), and looked for in full by a build, which waits for
/// its read. Then a walking pool of the coin against SOL, deep and at the
/// market, comes on the feed at slot 21 with its vaults and its near
/// arrays, none of its far ones: narrowed, a buy of a hundredth of a SOL
/// refused `not_held` with its first far array. The node holds the far
/// arrays but `never`, which the chain never had. The thin pool, the
/// walking pool and its far arrays.
fn far_world(never: Option<u32>) -> (World, Address, Address, Vec<Address>) {
    use dad_search::market::Status;
    use dad_testkit::walk::{array_of, Bin, WalkSpec};
    let modules = vec![
        Module::new(&KIT_CURVE),
        Module::new(&KIT_VAULTS),
        Module::new(&FAR_WALK),
    ];
    let w = world_with(modules, Settings::default(), None, None, dad_index::FORGOT);
    behind_off(&w);
    let mut side = Chain::new();
    let thin = VaultsSpec::new(
        address("cold far thin pool"),
        COIN,
        WRAPPED_SOL_MINT,
        [1 << 28, 1 << 34],
    );
    thin.put(&mut side);
    push(&w.router, &side, &keys_of(&thin), 20);
    assert!(
        wait(&w.router, |r| from_memory(r).is_ok()),
        "{:?}",
        from_memory(&w.router)
    );
    let built = block_on(w.router.cold(&ask(), Facts::default(), Kind::Build)).expect("priced");
    assert_eq!(pools(&built), [thin.key]);
    assert!(at_last(|| landed(&w)), "the build's read landed");
    assert_eq!(w.router.ctx.index.looked(&COIN), Looked::Complete);
    let key = address("cold far walk pool");
    let mut spec = WalkSpec::new(key, COIN, WRAPPED_SOL_MINT);
    for i in 40..64 {
        spec = spec.bin(
            i,
            Bin {
                base: WalkSpec::DEPTH,
                quote: 0,
            },
        );
    }
    let mut chain = w.chain.clone();
    spec.put(&mut chain);
    let far: Vec<Address> = FAR.map(|i| array_of(&key, i).unwrap()).collect();
    {
        let mut node = w.node.chain.lock().unwrap();
        spec.put(&mut node);
        if let Some(i) = never {
            node.gone(array_of(&key, i).unwrap());
        }
    }
    let s = spec.state;
    let mut keys = vec![key, s.base_vault, s.quote_vault];
    keys.extend((0..5).map(|i| array_of(&key, i).unwrap()));
    push(&w.router, &chain, &keys, 21);
    assert!(
        wait(&w.router, |r| status_of(r, &key) == Some(Status::Narrowed)),
        "narrowed: {:?}",
        status_of(&w.router, &key)
    );
    match from_memory(&w.router) {
        Ok(answer) => assert_eq!(pools(&answer), [thin.key], "the walking pool refused"),
        Err(no) => panic!("the thin pool prices: {no:?}"),
    }
    (w, thin.key, key, far)
}

/// **A better pool that misses an account is read while another route
/// answers** (a coin quoted worse for minutes, until a quote restricted
/// to the better pool's venue read the bin array that pool missed). The coin is looked for in full and its thin
/// pool prices; its walking pool, deep and at the market, is narrowed,
/// and the node holds its far arrays. The quote is answered at once
/// through the thin pool, as memory says it, and the far arrays are read
/// behind it in one call; the next ask goes through the walking pool and
/// pays more.
///
/// Red (a route served for a coin looked for in full reads nothing): no
/// call names a far array, and every ask is answered through the thin
/// pool.
#[test]
fn a_better_pool_that_misses_an_account_is_read_while_another_route_answers() {
    use dad_search::market::Status;
    let (w, thin, key, far) = far_world(None);
    let first = block_on(w.router.quote_cold(&ask())).expect("priced from memory");
    assert_eq!(pools(&first), [thin]);
    assert_eq!(first.looked, Looked::Complete);
    let read = at_last(|| {
        w.node
            .calls()
            .iter()
            .any(|c| far.iter().all(|a| c.contains(a)))
    });
    assert!(
        read,
        "the far arrays read behind, in one call: {:?}",
        w.node.calls()
    );
    assert!(at_last(|| landed(&w)), "the read behind landed");
    assert!(
        wait(&w.router, |r| status_of(r, &key) == Some(Status::Trades)),
        "{:?}",
        status_of(&w.router, &key)
    );
    let next = block_on(w.router.quote_cold(&ask())).expect("priced");
    assert_eq!(pools(&next), [key], "through the pool read behind");
    assert!(next.amount_out > first.amount_out);
    w.router.stop();
}

/// **A far array the chain never had is held absent once read** (a
/// pool refused for minutes for a bin array not on chain, its `null` never settled). The
/// world of [`a_better_pool_that_misses_an_account_is_read_while_another_route_answers`],
/// the chain never had the last far array. The quote is answered through
/// the thin pool and the far arrays are read behind it: the last's `null`,
/// at the node's slot, past the head at which the search found it
/// missing, is its absence, held; the walking pool trades, the next ask
/// goes through it and nothing is read again.
///
/// Red (what a walk names wanted from no slot, whoever asks for it): the
/// `null` taken as from a node behind and never held, the pool narrowed
/// for good and each ask reading the array again.
#[test]
fn a_far_array_the_chain_never_had_is_held_absent_once_read() {
    use dad_search::market::Status;
    let (w, thin, key, far) = far_world(Some(7));
    let first = block_on(w.router.quote_cold(&ask())).expect("priced from memory");
    assert_eq!(pools(&first), [thin]);
    let absent = at_last(|| matches!(w.router.store().get(&far[2]), Got::Absent(_)));
    assert!(
        absent,
        "held absent: {:?}, stale {}, calls {:?}",
        w.router.store().get(&far[2]),
        stale_read(&w.router),
        w.node.calls()
    );
    assert!(at_last(|| landed(&w)), "the read behind landed");
    assert!(
        wait(&w.router, |r| status_of(r, &key) == Some(Status::Trades)),
        "{:?}",
        status_of(&w.router, &key)
    );
    let calls = w.node.calls().len();
    let next = block_on(w.router.quote_cold(&ask())).expect("priced");
    assert_eq!(pools(&next), [key], "through the walking pool");
    assert!(next.amount_out > first.amount_out);
    assert!(at_last(|| landed(&w)));
    assert_eq!(w.node.calls().len(), calls, "nothing read again");
    w.router.stop();
}

/// **A far array never made, read from a node behind the head, is no
/// absence until a read past it**: the world of
/// [`a_far_array_the_chain_never_had_is_held_absent_once_read`], the
/// head at 50 and the node at 40, below the head at which the search
/// found the array missing. Its `null` there may be a node behind the making of it: not
/// held, counted, and asked of the reader behind the requests from that
/// head. Once the node has caught up and the reader runs, the absence is
/// held and the walking pool trades.
///
/// Red (wanted from no slot): never asked of the reader, never held.
#[test]
fn a_far_array_never_made_read_from_a_node_behind_settles_by_the_reader() {
    use dad_search::market::Status;
    let (w, thin, key, far) = far_world(Some(7));
    {
        let mut queue = w.router.ctx.queue.lock().unwrap();
        let slot = dad_source::SlotSeen {
            slot: 50,
            parent: None,
            status: dad_source::SlotStatus::Processed,
        };
        let _ = dad_source::Sink::push(&mut *queue, Event::Slot(slot));
    }
    assert!(wait(&w.router, |r| r.store().head() >= 50));
    w.node.slot.store(40, Ordering::Relaxed);
    let first = block_on(w.router.quote_cold(&ask())).expect("priced from memory");
    assert_eq!(pools(&first), [thin]);
    assert!(at_last(|| landed(&w)), "the read behind landed");
    assert!(stale_read(&w.router) >= 1, "counted");
    assert!(
        !matches!(w.router.store().get(&far[2]), Got::Absent(_)),
        "no absence from a node behind"
    );
    assert!(
        w.router.ctx.index.fetch_asked(&far[2]),
        "asked of the reader behind the requests"
    );
    w.node.slot.store(60, Ordering::Relaxed);
    w.router
        .ctx
        .tasks
        .cold
        .behind_off
        .store(false, Ordering::Relaxed);
    assert!(
        wait_most(&w.router, BEHIND, |r| matches!(
            r.store().get(&far[2]),
            Got::Absent(_)
        )),
        "held absent once read past the head: {:?}",
        w.router.store().get(&far[2])
    );
    assert!(
        wait(&w.router, |r| status_of(r, &key) == Some(Status::Trades)),
        "{:?}",
        status_of(&w.router, &key)
    );
    let next = block_on(w.router.quote_cold(&ask())).expect("priced");
    assert_eq!(pools(&next), [key]);
    w.router.stop();
}
