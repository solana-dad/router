//! **What the calls' tests run on**: a router of the kit's made-up
//! venues, embedded with no socket, a feed that writes made-up pools, and
//! a node that answers from a made-up chain, counting what the calls ask
//! of it (what the router's own tasks read at their start is answered
//! uncounted), and noting the thread each call of any kind was made on.
//! Its blockhash and its recent fees are what the test sets. The deploy of the `swap` program the node holds has a row
//! for each of the kit's venues, as its admin would write them from the
//! modules' own rows.

#![allow(dead_code)]

use std::cell::Cell;
use std::future::Future;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::ThreadId;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dad_api::build::{BuildAsk, Context as BuildContext};
use dad_api::quote::QuoteAsk;
use dad_api::shapes::{BuildRequest, QuoteRequest};
use dad_api::ReadyView;
use dad_router::settings::{Builds, OnUnverified};
use dad_router::{Behind, Extras, Journal, Module, Record, Router, Settings};
use dad_search::market::Market;
use dad_source::{
    Abilities, Blockhash, Feed, Lane, PoolNote, Read, ReadError, Reader, Reading, ScanFilter,
};
use dad_testkit::accounts::{account, address, Chain, Mint};
use dad_testkit::curve::CurveSpec;
use dad_testkit::deploy::{self, Deploy};
use dad_testkit::feed::Script;
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::{KIT_CURVE, KIT_VAULTS, KIT_WALK};
use dad_token::address::{CLOCK_SYSVAR, RENT_SYSVAR, WRAPPED_SOL_MINT};
use dad_venue::{Account, Accounts, Address, Held, Venue};

pub const SOL: Address = WRAPPED_SOL_MINT;
pub const USD: Address = address("calls usd");
pub const SYSVAR: Address = Address::from_str_const("Sysvar1111111111111111111111111111111111111");
/// The slot the node reads at: a few past the feed's own (13), as a node
/// is. Thousands past, the router is behind the chain (`store_behind`).
pub const NODE_SLOT: u64 = 20;

thread_local! {
    /// The slot the next [`world_with`] feed ends at. 13, unless a test
    /// sets another for the light profile's gate.
    static SCRIPT_HEAD: Cell<u64> = const { Cell::new(13) };
}

/// The feed of the next world ends at `slot`.
pub fn at_slot(slot: u64) {
    SCRIPT_HEAD.with(|c| c.set(slot));
}
/// The blockhash the node answers.
pub const HASH: [u8; 32] = [7; 32];
/// The node's blockhash, with its last valid height and its slot.
pub const NODE_HASH: Blockhash = Blockhash {
    hash: HASH,
    last_valid_block_height: 1_000,
    slot: NODE_SLOT,
};
pub const E9: u64 = 1_000_000_000;

/// A made-up coin.
pub fn coin(name: &str) -> Address {
    address(&format!("calls coin {name}"))
}

/// The kit's three venues, each safe in a bundle.
pub fn kit() -> Vec<Module> {
    vec![
        Module::new(&KIT_CURVE),
        Module::new(&KIT_VAULTS),
        Module::new(&KIT_WALK),
    ]
}

/// The settings of a router that accepts the kit's build of the `swap`
/// program.
pub fn settings() -> Settings {
    let mut settings = Settings::default();
    settings.swap.accept_builds = Builds::These(vec![deploy::build()]);
    // The kit's modules name no build of their programs: unverified
    // for good, they are quoted as an operator's `warn` has them.
    settings.verify.on_unverified = OnUnverified::Warn;
    settings
}

/// The `Clock` sysvar at `slot`, of the kit's epoch and time.
pub fn clock(slot: u64) -> Account {
    let mut bytes = vec![0u8; 40];
    bytes[..8].copy_from_slice(&slot.to_le_bytes());
    bytes[16..24].copy_from_slice(&dad_testkit::CLOCK.epoch.to_le_bytes());
    bytes[32..40].copy_from_slice(&dad_testkit::CLOCK.unix_timestamp.to_le_bytes());
    account(SYSVAR, bytes, 1_169_280)
}

/// The `Rent` sysvar at mainnet's rate.
pub fn rent() -> Account {
    let mut data = 3_480u64.to_le_bytes().to_vec();
    data.extend_from_slice(&2.0f64.to_le_bytes());
    data.push(50);
    account(SYSVAR, data, 1_009_200)
}

/// **A node**: what its chain holds at [`NODE_SLOT`]; the deploy of the
/// `swap` program with a row for each of `modules`; each call of the
/// calls counted with its keys, failing while told to.
pub struct Node {
    pub chain: Mutex<Chain>,
    /// What the router's own tasks read: answered at once, uncounted.
    own: Vec<Address>,
    pub calls: Mutex<Vec<Vec<Address>>>,
    /// The slot it reads accounts at: [`NODE_SLOT`] unless a test moves
    /// it on.
    pub at: AtomicU64,
    pub fail: AtomicBool,
    /// How long it takes to answer a read of the background lane, in
    /// milliseconds (0: at once), and how many such reads it holds now.
    pub slow: AtomicU64,
    pub holds: Arc<AtomicU64>,
    pub hashes: AtomicU64,
    /// The blockhash it answers (`None`: it answers none), and the recent
    /// fees (`None`: not offered).
    pub hash: Mutex<Option<Blockhash>>,
    pub fees: Mutex<Option<Vec<u64>>>,
    pub fee_calls: AtomicU64,
    /// The accounts each call for the recent fees named.
    pub fees_asked: Mutex<Vec<Vec<Address>>>,
    /// The thread each call was made on, which call, and when.
    pub callers: Mutex<Vec<(ThreadId, &'static str, Instant)>>,
    /// **A pause on the next read of the immediate lane** (a build's read
    /// of the wallet), where a test sets one: the read says it was reached
    /// on the first channel and answers once the second says go.
    pub pause: Mutex<Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>>,
    /// The slot the next read of a key is answered at, once, in place of
    /// [`at`]. Spent by that read.
    pub once_slot: Mutex<Vec<(Address, u64)>>,
    /// An immediate read that names this key fails, where a test sets one.
    pub fails_for: Mutex<Option<Address>>,
    /// An account its answers leave out, where a test sets one.
    pub omits: Mutex<Option<Address>>,
    /// An immediate read that names this key, after its [`once_slot`] was
    /// spent, waits this many milliseconds before it answers. `(default, 0)`:
    /// it does not.
    pub lag_after: Mutex<(Address, u64)>,
    /// Whether it refuses every read of the immediate lane, the calls it
    /// is asked a second spent.
    pub busy: AtomicBool,
}

impl Node {
    pub fn new(chain: Chain, modules: &[Module]) -> Arc<Node> {
        Node::with_rows(chain, modules, modules)
    }

    /// [`Node::new`], the deploy's config with a row for each of `rowed`
    /// only.
    pub fn with_rows(chain: Chain, modules: &[Module], rowed: &[Module]) -> Arc<Node> {
        let made = Deploy::reference();
        let rows: Vec<_> = rowed
            .iter()
            .filter_map(|m| m.venue().row().of(m.venue().info()).ok())
            .collect();
        let mut chain = chain;
        chain
            .put(made.config, made.config_account(&rows, false))
            .put(made.data, made.kit_data(1));
        let mut own = vec![CLOCK_SYSVAR, RENT_SYSVAR, made.config, made.data];
        own.extend(
            modules
                .iter()
                .filter_map(|m| dad_verify::image::program_data(&m.venue().info().program)),
        );
        // The token programs the router holds to their builds, each
        // running the kit's build, which a test's operator may accept.
        for build in dad_verify::TOKEN_BUILDS {
            if let Some(data) = dad_verify::image::program_data(&build.program) {
                chain.put_if_unknown(data, made.kit_data(1));
                own.push(data);
            }
        }
        Arc::new(Node {
            chain: Mutex::new(chain),
            own,
            calls: Mutex::new(Vec::new()),
            at: AtomicU64::new(NODE_SLOT),
            fail: AtomicBool::new(false),
            slow: AtomicU64::new(0),
            holds: Arc::new(AtomicU64::new(0)),
            hashes: AtomicU64::new(0),
            hash: Mutex::new(Some(NODE_HASH)),
            fees: Mutex::new(None),
            fee_calls: AtomicU64::new(0),
            fees_asked: Mutex::new(Vec::new()),
            callers: Mutex::new(Vec::new()),
            pause: Mutex::new(None),
            once_slot: Mutex::new(Vec::new()),
            fails_for: Mutex::new(None),
            omits: Mutex::new(None),
            lag_after: Mutex::new((Address::default(), 0)),
            busy: AtomicBool::new(false),
        })
    }

    /// The calls made on this thread so far, of any kind.
    pub fn calls_here(&self) -> Vec<&'static str> {
        let here = std::thread::current().id();
        self.callers
            .lock()
            .unwrap()
            .iter()
            .filter(|(on, _, _)| *on == here)
            .map(|(_, call, _)| *call)
            .collect()
    }

    /// Every call made so far, on any thread.
    pub fn calls_anywhere(&self) -> usize {
        self.callers.lock().unwrap().len()
    }

    /// When the node was last asked for `call`.
    pub fn last(&self, call: &str) -> Option<Instant> {
        self.callers
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|(_, c, _)| *c == call)
            .map(|(_, _, at)| *at)
    }

    fn called(&self, call: &'static str) {
        self.callers
            .lock()
            .unwrap()
            .push((std::thread::current().id(), call, Instant::now()));
    }

    /// The calls the router's calls made, each with its keys.
    pub fn calls(&self) -> Vec<Vec<Address>> {
        self.calls.lock().unwrap().clone()
    }

    pub fn put(&self, key: Address, account: Account) {
        self.chain.lock().unwrap().put(key, account);
    }
}

fn none<'a, T: Send + 'a>() -> Reading<'a, T> {
    Box::pin(async { Err(ReadError::NotOffered) })
}

impl Reader for Node {
    fn abilities(&self) -> Abilities {
        Abilities::baseline()
    }

    fn accounts<'a>(&'a self, keys: &'a [Address], lane: Lane) -> Reading<'a, Vec<Read>> {
        self.called("accounts");
        let (lag_key, lag_ms) = *self.lag_after.lock().unwrap();
        let lag = lag_ms > 0
            && matches!(lane, Lane::Immediate)
            && keys.contains(&lag_key)
            && !self
                .once_slot
                .lock()
                .unwrap()
                .iter()
                .any(|(k, _)| *k == lag_key);
        if matches!(lane, Lane::Immediate) && self.busy.load(Ordering::Relaxed) {
            return Box::pin(async { Err(ReadError::Busy) });
        }
        if matches!(lane, Lane::Immediate) {
            let pause = self.pause.lock().unwrap().take();
            if let Some((reached, go)) = pause {
                let _ = reached.send(());
                let _ = go.recv();
            }
        }
        let own = keys.iter().all(|k| self.own.contains(k));
        if !own {
            self.calls.lock().unwrap().push(keys.to_vec());
            let fails = matches!(lane, Lane::Immediate)
                && (self.fails_for.lock().unwrap()).is_some_and(|key| keys.contains(&key));
            if fails || self.fail.load(Ordering::Relaxed) {
                return Box::pin(async { Err(ReadError::Transient("the node failed".into())) });
            }
        }
        let chain = self.chain.lock().unwrap();
        let slot = self.at.load(Ordering::Relaxed);
        let mut once = self.once_slot.lock().unwrap();
        let omits = *self.omits.lock().unwrap();
        let reads: Vec<Read> = keys
            .iter()
            .filter(|key| omits != Some(**key))
            .map(|key| {
                let answered = once
                    .iter()
                    .position(|(k, _)| k == key)
                    .map(|i| once.swap_remove(i).1)
                    .unwrap_or(slot);
                Read {
                    key: *key,
                    slot: answered,
                    account: match Accounts::get(&*chain, key) {
                        Held::Present(a) => Some(a),
                        _ => None,
                    },
                }
            })
            .collect();
        drop(once);
        drop(chain);
        let slow = self.slow.load(Ordering::Relaxed);
        if slow > 0 && !own && matches!(lane, Lane::Background) {
            self.holds.fetch_add(1, Ordering::Relaxed);
            return Box::pin(Late {
                at: Instant::now() + Duration::from_millis(slow),
                reads: Some(reads),
                holds: self.holds.clone(),
            });
        }
        if lag && !own {
            self.holds.fetch_add(1, Ordering::Relaxed);
            return Box::pin(Late {
                at: Instant::now() + Duration::from_millis(lag_ms),
                reads: Some(reads),
                holds: self.holds.clone(),
            });
        }
        Box::pin(async move { Ok(reads) })
    }

    fn block_writes<'a>(&'a self, _slot: u64) -> Reading<'a, Option<Vec<Address>>> {
        self.called("block_writes");
        none()
    }

    fn scan<'a>(&'a self, _f: &'a ScanFilter) -> Reading<'a, Vec<Address>> {
        self.called("scan");
        none()
    }

    fn pools_of<'a>(&'a self, _mint: &'a Address) -> Reading<'a, Option<Vec<PoolNote>>> {
        self.called("pools_of");
        none()
    }

    fn blockhash<'a>(&'a self) -> Reading<'a, Blockhash> {
        self.called("blockhash");
        self.hashes.fetch_add(1, Ordering::Relaxed);
        let hash = *self.hash.lock().unwrap();
        Box::pin(async move {
            hash.ok_or_else(|| ReadError::Transient("the node gives no blockhash".into()))
        })
    }

    fn priority_fees<'a>(&'a self, accounts: &'a [Address]) -> Reading<'a, Vec<u64>> {
        self.called("priority_fees");
        self.fees_asked.lock().unwrap().push(accounts.to_vec());
        self.fee_calls.fetch_add(1, Ordering::Relaxed);
        let fees = self.fees.lock().unwrap().clone();
        Box::pin(async move { fees.ok_or(ReadError::NotOffered) })
    }
}

/// **A journal** that keeps every record, with room for `room` of them
/// at most (`u64::MAX`: no bound), the last `reserve` of it kept for
/// served quotes; a record past it is refused at once.
#[derive(Default)]
pub struct Kept {
    pub records: Mutex<Vec<Record>>,
    pub room: AtomicU64,
    pub reserve: AtomicU64,
    pub refused: AtomicU64,
}

impl Kept {
    pub fn new(room: u64) -> Arc<Kept> {
        Arc::new(Kept {
            records: Mutex::new(Vec::new()),
            room: AtomicU64::new(room),
            reserve: AtomicU64::new(0),
            refused: AtomicU64::new(0),
        })
    }

    pub fn records(&self) -> Vec<Record> {
        self.records.lock().unwrap().clone()
    }
}

/// The journal a router is given: the test keeps the other end.
pub struct Shared(pub Arc<Kept>);

impl Journal for Shared {
    fn keep(&self, record: &Record) -> Result<(), Behind> {
        let mut records = self.0.records.lock().unwrap();
        if records.len() as u64 >= self.0.room.load(Ordering::Relaxed) {
            self.0.refused.fetch_add(1, Ordering::Relaxed);
            return Err(Behind);
        }
        records.push(record.clone());
        Ok(())
    }

    fn reserved(&self) -> bool {
        let held = self.0.records.lock().unwrap().len() as u64;
        held.saturating_add(self.0.reserve.load(Ordering::Relaxed))
            >= self.0.room.load(Ordering::Relaxed)
    }
}

/// What a test's router runs on.
pub struct World {
    pub router: Router,
    pub node: Arc<Node>,
    pub pools: Vec<VaultsSpec>,
    pub journal: Arc<Kept>,
}

/// **A router of `modules` holding `pools`**, written by its feed: each
/// pool at slot 11, its vaults and mints at 12, the clock and the rent at
/// 13; ready, and each pool quoted, before it is handed over. `node` holds
/// the same chain and `more`.
pub fn world(modules: Vec<Module>, pools: Vec<VaultsSpec>, more: &Chain) -> World {
    world_with(modules, pools, Vec::new(), more, settings())
}

/// [`world`] with `settings`.
pub fn world_with(
    modules: Vec<Module>,
    pools: Vec<VaultsSpec>,
    curves: Vec<CurveSpec>,
    more: &Chain,
    settings: Settings,
) -> World {
    let rowed = modules.clone();
    world_rowed(modules, pools, curves, more, settings, &rowed)
}

/// [`world_with`], the deploy of the `swap` program with a row for each
/// of `rowed` only: a route through another venue does not build.
pub fn world_rowed(
    modules: Vec<Module>,
    pools: Vec<VaultsSpec>,
    curves: Vec<CurveSpec>,
    more: &Chain,
    settings: Settings,
    rowed: &[Module],
) -> World {
    world_full(modules, pools, curves, more, settings, rowed, None)
}

/// [`world`], the build's policy `policy`.
pub fn world_policy(
    modules: Vec<Module>,
    pools: Vec<VaultsSpec>,
    policy: Box<dyn dad_router::Policy>,
) -> World {
    let rowed = modules.clone();
    world_full(
        modules,
        pools,
        Vec::new(),
        &Chain::new(),
        settings(),
        &rowed,
        Some(policy),
    )
}

/// [`world`], the node answering `hash` for its blockhash (`None`: none)
/// and `fees` for its recent fees (`None`: not offered) from the start.
pub fn world_chain(
    modules: Vec<Module>,
    pools: Vec<VaultsSpec>,
    hash: Option<Blockhash>,
    fees: Option<Vec<u64>>,
) -> World {
    let rowed = modules.clone();
    world_node(
        modules,
        pools,
        Vec::new(),
        &Chain::new(),
        settings(),
        &rowed,
        None,
        |node| {
            *node.hash.lock().unwrap() = hash;
            *node.fees.lock().unwrap() = fees;
        },
    )
}

/// The world of every option.
pub fn world_full(
    modules: Vec<Module>,
    pools: Vec<VaultsSpec>,
    curves: Vec<CurveSpec>,
    more: &Chain,
    settings: Settings,
    rowed: &[Module],
    policy: Option<Box<dyn dad_router::Policy>>,
) -> World {
    world_node(
        modules,
        pools,
        curves,
        more,
        settings,
        rowed,
        policy,
        |_| {},
    )
}

/// [`world_full`], the node set by `node` before the router starts.
#[allow(clippy::too_many_arguments)]
pub fn world_node(
    modules: Vec<Module>,
    pools: Vec<VaultsSpec>,
    curves: Vec<CurveSpec>,
    more: &Chain,
    settings: Settings,
    rowed: &[Module],
    policy: Option<Box<dyn dad_router::Policy>>,
    node: impl FnOnce(&Node),
) -> World {
    world_configured(
        modules,
        pools,
        curves,
        more,
        settings,
        rowed,
        node,
        |extras| {
            extras.policy = policy;
        },
    )
}

/// [`world`], also writing to a second journal.
pub fn world_journalled(
    modules: Vec<Module>,
    pools: Vec<VaultsSpec>,
    second: Box<dyn Journal>,
) -> World {
    let rowed = modules.clone();
    world_configured(
        modules,
        pools,
        Vec::new(),
        &Chain::new(),
        settings(),
        &rowed,
        |_| {},
        |extras| {
            extras.chain_journal(second);
        },
    )
}

/// [`world`], with an observer of what it answers.
pub fn world_observed(
    modules: Vec<Module>,
    pools: Vec<VaultsSpec>,
    observer: Box<dyn dad_router::Observer>,
) -> World {
    let rowed = modules.clone();
    world_configured(
        modules,
        pools,
        Vec::new(),
        &Chain::new(),
        settings(),
        &rowed,
        |_| {},
        |extras| {
            extras.observers.push(observer);
        },
    )
}

#[allow(clippy::too_many_arguments)]
fn world_configured(
    modules: Vec<Module>,
    pools: Vec<VaultsSpec>,
    curves: Vec<CurveSpec>,
    more: &Chain,
    settings: Settings,
    rowed: &[Module],
    set: impl FnOnce(&Node),
    configure: impl FnOnce(&mut Extras),
) -> World {
    let mut chain = Chain::new();
    chain
        .put(SOL, Mint::spl(9).account())
        .put(USD, Mint::spl(6).account());
    for spec in &pools {
        spec.put(&mut chain);
    }
    for curve in &curves {
        curve.put(&mut chain);
    }
    // Each pool, then its vaults and mints, which it wants once opened,
    // on a feed that streams transactions: a full profile follows its
    // vaults through them.
    let mut script = Script::new(Abilities {
        transactions: true,
        ..Abilities::baseline()
    });
    let mut written: Vec<Address> = Vec::new();
    for curve in &curves {
        script = script.write(curve.key(), &curve.account(), 11);
        written.push(curve.key());
    }
    for spec in &pools {
        let s = &spec.state;
        for key in [spec.key, s.base_vault, s.quote_vault, s.base, s.quote] {
            if written.contains(&key) {
                continue;
            }
            if let Held::Present(held) = Accounts::get(&chain, &key) {
                script = script.write(key, &held, 11);
                written.push(key);
            }
        }
    }
    let head = SCRIPT_HEAD.with(|c| c.get());
    script = script
        .write(CLOCK_SYSVAR, &clock(head), head)
        .write(RENT_SYSVAR, &rent(), head)
        .slot(
            head,
            Some(head.saturating_sub(1)),
            dad_source::SlotStatus::Processed,
        );
    let mut node_chain = chain.clone();
    node_chain
        .put(CLOCK_SYSVAR, clock(NODE_SLOT))
        .put(RENT_SYSVAR, rent());
    for (key, held) in more.iter() {
        node_chain.put(*key, held.clone());
    }
    let node = Node::with_rows(node_chain, &modules, rowed);
    // As far past this feed's end as `NODE_SLOT` is past 13.
    node.at.store(head + NODE_SLOT - 13, Ordering::Relaxed);
    set(&node);
    let journal = Kept::new(u64::MAX);
    let mut extras = Extras::default();
    extras.journal = Some(Box::new(Shared(journal.clone())));
    configure(&mut extras);
    let router = Router::start(
        modules,
        settings,
        vec![Box::new(script) as Box<dyn Feed>],
        node.clone(),
        None,
        extras,
    )
    .expect("the router starts");
    let world = World {
        router,
        node,
        pools,
        journal,
    };
    let ready = world.until(|w| w.router.ready().ready());
    assert!(ready, "not ready: {:?}", world.router.ready().reds);
    // What a pool wants once opened (its vaults, its mints) the feed
    // brought before the pool was: read from the node, as the router's
    // own repairs would, again until every pool prices: a read of an
    // account no pool wants yet is not kept.
    let wanted: Vec<Read> = chain
        .iter()
        .filter(|(key, _)| world.pools.iter().all(|p| p.key != **key))
        .filter(|(key, _)| curves.iter().all(|c| c.key() != **key))
        .map(|(key, held)| Read {
            key: *key,
            slot: 12,
            account: Some(held.clone()),
        })
        .collect();
    let pairs: Vec<(Address, Address, Address)> = world
        .pools
        .iter()
        .map(|p| (p.key, p.state.quote, p.state.base))
        .chain(curves.iter().map(|c| (c.key(), SOL, c.coin)))
        .collect();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        world.router.post_reads(wanted.clone());
        // A curve names no mint: it is opened when a request derives it
        // from its coin.
        for curve in &curves {
            let _ = block_on(world.router.quote_cold(&dad_search::route::Ask {
                input: SOL,
                output: curve.coin,
                amount: 1_000,
                mode: dad_venue::Mode::ExactIn,
                slippage_bps: 50,
                max_steps: 1,
                venues: dad_search::route::VenueSet::ALL,
                split: false,
                deposit: None,
                reserve_keys: 0,
                limits: dad_search::guard::Limits::NONE,
                work: 1_024,
                until: None,
                sample_deep: false,
            }));
        }
        let posted = Instant::now();
        let priced = world.until(|w| {
            posted.elapsed() > Duration::from_millis(100)
                || pairs.iter().all(|(key, a, b)| w.prices(*key, *a, *b))
        });
        if priced && pairs.iter().all(|(key, a, b)| world.prices(*key, *a, *b)) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "a pool is not held: {:?}",
            pairs
                .iter()
                .filter(|(key, a, b)| !world.prices(*key, *a, *b))
                .map(|(key, _, _)| *key)
                .collect::<Vec<_>>()
        );
    }
    world
}

impl World {
    /// **Whether the pool at `key` is held and prices** `input` for
    /// `output` on its own: the index lists it among the pools of the
    /// pair, and a quote on its venue alone is served through it.
    pub fn prices(&self, key: Address, input: Address, output: Address) -> bool {
        let index = self.router.index();
        let (Some(a), Some(b), Some(clock)) =
            (index.mint(&input), index.mint(&output), index.clock())
        else {
            return false;
        };
        let mut edges = dad_search::market::Edges::new();
        index.pair(a, b, &mut edges);
        edges.iter().any(|e| {
            let Some(pin) = index.pool(e.pool) else {
                return false;
            };
            let held = dad_search::market::Pinned::held(&pin);
            let quoted = held.pool.quote(&dad_venue::Query {
                accounts: held.accounts,
                clock: &clock,
                input,
                amount: 1_000,
                mode: dad_venue::Mode::ExactIn,
                walk: dad_venue::Walk::WIDEST,
            });
            if std::env::var("CALLS_DEBUG").is_ok() {
                eprintln!("{key} {quoted:?}");
            }
            held.key == key && quoted.is_ok()
        })
    }

    /// `until` of the world, waited for 10 s at most.
    pub fn until(&self, until: impl Fn(&World) -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !until(self) {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        true
    }

    /// **What a quote of `asked` reads behind its answer has landed.** A
    /// request with a route in memory is answered at once, and what its
    /// coins miss is read behind it: a test that counts the node's calls
    /// after a quote waits here first, until no read of either mint is
    /// under way (the fetch's last round landed, its flight given back)
    /// and the pair is quoted from memory with every pool of its mints
    /// looked for.
    pub fn settled(&self, asked: &QuoteAsk) -> bool {
        self.until(|w| {
            let (input, output) = (asked.ask.input, asked.ask.output);
            let mut scratch = dad_search::route::Scratch::new();
            !w.router.in_flight(&input)
                && !w.router.in_flight(&output)
                && w.router
                    .quote(&asked.ask, &mut scratch)
                    .is_ok_and(|found| found.looked == dad_search::market::Looked::Complete)
        })
    }

    /// The view of readiness.
    pub fn ready(&self) -> Arc<ReadyView> {
        self.router.ready()
    }

    /// **A quote request**, written as a client writes `/quote`'s query in
    /// JSON, read by the API crate on this router's venues.
    pub fn quote_ask(&self, json: serde_json::Value) -> QuoteAsk {
        let req: QuoteRequest = serde_json::from_value(json).expect("a quote request");
        dad_api::quote::read(&req, &self.router.wire_venues(), 1_024).expect("reads")
    }

    /// **A build request**, written as a client writes
    /// `/swap-instructions`' body, read by the API crate on this router's
    /// venues and tickets.
    pub fn build_ask(&self, json: serde_json::Value) -> Result<BuildAsk, dad_api::parse::Refused> {
        let req: BuildRequest = serde_json::from_value(json).expect("a build request");
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let tickets = self.router.tickets(now);
        dad_api::build::read(
            &req,
            &BuildContext {
                venues: self.router.wire_venues(),
                tickets: &tickets,
                tip_account: address("calls tip account"),
                work: 1_024,
                limits: dad_search::guard::Limits::DEFAULT,
            },
        )
    }

    /// Pushes `reads` into the router as reads of the node at `slot`,
    /// and waits until the store holds the first at that slot.
    pub fn post(&self, reads: Vec<(Address, Account)>, slot: u64) {
        let first = reads.first().map(|(k, _)| *k);
        self.router.post_reads(
            reads
                .into_iter()
                .map(|(key, account)| Read {
                    key,
                    slot,
                    account: Some(account),
                })
                .collect(),
        );
        if let Some(first) = first {
            let landed = self.until(|w| {
                matches!(w.router.store().get(&first), dad_store::Got::Present(_, s, _) if s >= slot)
            });
            assert!(landed, "the read of {first} did not land");
        }
    }
}

/// **A pool of the kit's vaults** of `a` against `b`, holding `held`, at
/// `fee` bps.
pub fn pool(name: &str, a: Address, b: Address, held: [u64; 2], fee: u16) -> VaultsSpec {
    VaultsSpec::new(address(&format!("calls pool {name}")), a, b, held).fee(fee)
}

/// Runs `f` to its end on this thread.
pub fn block_on<F: Future>(f: F) -> F::Output {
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
        std::thread::park_timeout(Duration::from_millis(20));
    }
}

/// The wallet that trades in these tests.
pub const WALLET: Address = address("calls wallet");

/// The venue a test's router has at place `at`.
pub fn venue_name(modules: &[Module], at: usize) -> &'static str {
    modules[at].venue().info().name
}

/// Every key a list of instructions names.
pub fn keys_of(instructions: &[dad_venue::Instruction]) -> Vec<Address> {
    let mut keys: Vec<Address> = instructions
        .iter()
        .flat_map(|ix| {
            std::iter::once(ix.program_id).chain(ix.accounts.iter().map(|meta| meta.pubkey))
        })
        .collect();
    keys.sort_unstable();
    keys.dedup();
    keys
}

/// Whether `_` is used.
pub fn venue_of(_: &dyn Venue) {}

/// A read the node answers at `at`, as it was when asked.
pub struct Late {
    at: Instant,
    reads: Option<Vec<Read>>,
    holds: Arc<AtomicU64>,
}

impl Future for Late {
    type Output = Result<Vec<Read>, ReadError>;

    fn poll(mut self: std::pin::Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let now = Instant::now();
        if now >= self.at {
            return Poll::Ready(Ok(self.reads.take().unwrap_or_default()));
        }
        let (waker, wait) = (cx.waker().clone(), self.at - now);
        std::thread::spawn(move || {
            std::thread::sleep(wait);
            waker.wake();
        });
        Poll::Pending
    }
}

impl Drop for Late {
    fn drop(&mut self) {
        self.holds.fetch_sub(1, Ordering::Relaxed);
    }
}
