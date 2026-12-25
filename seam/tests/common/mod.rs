//! **What the seam is held to**, run on a made-up chain: the build's
//! module and extras through the public service, beside the public
//! modules or with none of them, the kit's venues in both. Requests are
//! sent as a client sends them, over a socket.
//!
//! [`holds`] is the whole proof, run with the public modules and with
//! none of them.

#![allow(dead_code)]

use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use dad_router::{Module, Settings, StartError};
use dad_seam::extras::{FEE_BPS, LABEL, UNREAD};
use dad_seam::thirteen::{self, PoolState, Thirteen, RATES_PROGRAM, TAP_BOUND, TAP_PART};
use dad_seam::Handles;
use dad_service::log::Log;
use dad_service::signals::Halt;
use dad_service::sources::Sources;
use dad_service::{Fatal, Parts};
use dad_source::{
    Abilities, Blockhash, Feed, FeedError, Lane, PoolNote, Read, ReadError, Reader, Reading,
    ScanFilter, Sink, SlotStatus, Stop, TxSeen, Want, WantCell,
};
use dad_testkit::accounts::{account, address, token_account, Chain, Mint};
use dad_testkit::deploy::{self, Deploy};
use dad_testkit::feed::Script;
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::{KIT_CURVE, KIT_VAULTS, KIT_WALK};
use dad_token::address::{TOKEN_PROGRAM, WRAPPED_SOL_MINT as SOL};
use dad_venue::{Account, Accounts, Address, Held, Info, RegistryError, VenueId, VenueRow};
use serde_json::Value;

const CLOCK: Address = Address::from_str_const("SysvarC1ock11111111111111111111111111111111");
const RENT: Address = Address::from_str_const("SysvarRent111111111111111111111111111111111");
const SYSVAR: Address = Address::from_str_const("Sysvar1111111111111111111111111111111111111");
/// The slot the node reads at: a few past the feed's own (13), as a node
/// is. Thousands past, the router is behind the chain (`store_behind`).
const NODE_SLOT: u64 = 20;
const E9: u64 = 1_000_000_000;
const E6: u64 = 1_000_000;

/// A made-up dollar, six decimals.
pub const USD: Address = address("seam usd");
/// The coin venue 13 trades against SOL.
pub const COIN: Address = address("seam coin");
/// The coin the build's policy charges its fee on, traded on the kit.
pub const FEE_COIN: Address = address("seam fee coin");
/// A coin the router never saw: its pool, of venue 13, is on the node and
/// in the build's source alone.
pub const COLD_COIN: Address = address("seam cold coin");
/// A coin with no pool at all.
pub const LONELY: Address = address("seam lonely coin");

pub const POOL: Address = address("seam pool of venue 13");
/// The rate the pool reads: an account of another program, brought by
/// the feed and held by no node.
pub const RATE: Address = address("seam rate of venue 13");
pub const COLD_POOL: Address = address("seam cold pool of venue 13");
pub const COLD_RATE: Address = address("seam cold rate of venue 13");

pub const WALLET: Address = address("seam wallet");
pub const FEE_WALLET: Address = address("seam fee wallet");

/// The rate of venue 13's pools: an atom of the coin is worth 3 / 2
/// atoms of SOL.
const NUM: u64 = 3;
const DEN: u64 = 2;
/// Venue 13's fee.
const FEE: u16 = 40;

fn sol_usd() -> VaultsSpec {
    VaultsSpec::new(
        address("seam pool sol usd"),
        SOL,
        USD,
        [100 * E9, 10_000 * E6],
    )
    .fee(30)
}

fn fee_coin_pool() -> VaultsSpec {
    VaultsSpec::new(
        address("seam pool fee coin"),
        FEE_COIN,
        SOL,
        [1_000_000 * E6, 1_000 * E9],
    )
    .fee(25)
}

/// The kit's three venues.
pub fn kit() -> Vec<Module> {
    vec![
        Module::new(&KIT_CURVE),
        Module::new(&KIT_VAULTS),
        Module::new(&KIT_WALK),
    ]
}

/// **The modules of one router of the build**: the public ones where
/// asked, the kit's, then its own, venue 13 made for this router.
pub struct Build {
    pub modules: Vec<Module>,
    pub own: &'static Thirteen,
}

pub fn build(public: bool) -> Build {
    let mut modules = if public {
        dad_modules::public()
    } else {
        Vec::new()
    };
    modules.extend(kit());
    let own = Thirteen::made();
    modules.extend(dad_seam::modules(own));
    Build { modules, own }
}

/// The row a module's descriptor gives it: at its own number.
pub fn own_row(m: &Module) -> Option<VenueRow> {
    m.venue().row().of(m.venue().info()).ok()
}

/// A pool of venue 13 of `coin` against SOL at `key`, reading `rate`, and
/// its two vaults, put on `chain`.
fn put_thirteen(chain: &mut Chain, key: Address, coin: Address, rate: Address) -> PoolState {
    let state = PoolState::new(&key, coin, SOL, rate, FEE);
    chain.put(key, account(thirteen::PROGRAM, state.bytes(), 2_000_000));
    chain.put(
        state.base_vault,
        token_account(&coin, &key, 1_000_000 * E6, &TOKEN_PROGRAM),
    );
    chain.put(
        state.quote_vault,
        token_account(&SOL, &key, 1_000 * E9, &TOKEN_PROGRAM),
    );
    state
}

fn rate_account() -> Account {
    account(RATES_PROGRAM, thirteen::rate_bytes(NUM, DEN), 1_000_000)
}

fn clock(slot: u64) -> Account {
    let mut bytes = vec![0u8; 40];
    bytes[..8].copy_from_slice(&slot.to_le_bytes());
    bytes[16..24].copy_from_slice(&dad_testkit::CLOCK.epoch.to_le_bytes());
    bytes[32..40].copy_from_slice(&dad_testkit::CLOCK.unix_timestamp.to_le_bytes());
    account(SYSVAR, bytes, 1_169_280)
}

fn rent() -> Account {
    let mut data = 3_480u64.to_le_bytes().to_vec();
    data.extend_from_slice(&2.0f64.to_le_bytes());
    data.push(50);
    account(SYSVAR, data, 1_009_200)
}

/// **The node**: what its chain holds at [`NODE_SLOT`], and the deploy
/// of the `swap` program with the row `row` gives each module, if any.
struct Node {
    chain: Mutex<Chain>,
}

impl Node {
    fn new(
        mut chain: Chain,
        modules: &[Module],
        row: impl Fn(&Module) -> Option<VenueRow>,
    ) -> Arc<Node> {
        let made = Deploy::reference();
        let rows: Vec<_> = modules.iter().filter_map(row).collect();
        chain
            .put(made.config, made.config_account(&rows, false))
            .put(made.data, made.kit_data(1))
            .put(CLOCK, clock(NODE_SLOT))
            .put(RENT, rent());
        Arc::new(Node {
            chain: Mutex::new(chain),
        })
    }
}

fn none<'a, T: Send + 'a>() -> Reading<'a, T> {
    Box::pin(async { Err(ReadError::NotOffered) })
}

impl Reader for Node {
    fn abilities(&self) -> Abilities {
        Abilities::baseline()
    }

    fn accounts<'a>(&'a self, keys: &'a [Address], _lane: Lane) -> Reading<'a, Vec<Read>> {
        let chain = self.chain.lock().unwrap();
        let reads: Vec<Read> = keys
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
        Box::pin(async move { Ok(reads) })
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
        Box::pin(async {
            Ok(Blockhash {
                hash: [7; 32],
                last_valid_block_height: 1_000,
                slot: NODE_SLOT,
            })
        })
    }

    fn priority_fees<'a>(&'a self, _accounts: &'a [Address]) -> Reading<'a, Vec<u64>> {
        none()
    }
}

/// **A feed that keeps what it is asked for**, then says what its script
/// says.
struct Keeping {
    script: Script,
    asked: Arc<Mutex<Option<Arc<WantCell>>>>,
}

impl Feed for Keeping {
    fn abilities(&self) -> Abilities {
        self.script.abilities().clone()
    }

    fn run(
        self: Box<Self>,
        want: Arc<WantCell>,
        sink: Box<dyn Sink>,
        stop: Stop,
    ) -> Result<(), FeedError> {
        *self.asked.lock().unwrap() = Some(want.clone());
        Box::new(self.script).run(want, sink, stop)
    }
}

/// A transaction naming `program`, its signature `n` throughout.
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

/// What the feed says: the pools and the rate at slot 11, their vaults
/// and mints at 12, a transaction of venue 13's program and one of
/// another, then the clock and the rent at 13.
fn script(chain: &Chain, keys: &[Address], vaults: &[Address]) -> Script {
    let abilities = Abilities {
        transactions: true,
        max_owner_filters: 64,
        ..Abilities::baseline()
    };
    let mut s = Script::new(abilities);
    for key in keys {
        if let Held::Present(held) = Accounts::get(chain, key) {
            s = s.write(*key, &held, 11);
        }
    }
    s = s.write(RATE, &rate_account(), 11);
    s = s.slot(11, None, SlotStatus::Processed);
    for key in vaults {
        if let Held::Present(held) = Accounts::get(chain, key) {
            s = s.write(*key, &held, 12);
        }
    }
    s.transaction(naming(thirteen::PROGRAM, 12, 13))
        .transaction(naming(address("seam another program"), 12, 7))
        .slot(12, Some(11), SlotStatus::Processed)
        .write(CLOCK, &clock(13), 13)
        .write(RENT, &rent(), 13)
        .slot(13, Some(12), SlotStatus::Processed)
}

/// **A service of the build that runs**, on its own thread.
pub struct Service {
    pub api: u16,
    pub metrics: u16,
    pub handles: Handles,
    /// What the feed was asked for.
    pub want: Arc<Mutex<Option<Arc<WantCell>>>>,
    log: Log,
    halt: Halt,
    thread: Option<std::thread::JoinHandle<Result<(), Fatal>>>,
}

impl Service {
    pub fn want(&self) -> Arc<Want> {
        let cell = self.want.lock().unwrap().clone().expect("the feed runs");
        cell.get().1
    }

    /// Halts the service: how it ended.
    pub fn halt(mut self) -> Result<(), Fatal> {
        self.halt.halt();
        let ended = self.thread.take().map_or(Ok(()), |t| t.join().unwrap());
        self.log.stop();
        ended
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.halt.halt();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.log.stop();
    }
}

/// The made-up chain: the kit's pools, venue 13's pool without its rate,
/// which only the feed brings, and the cold coin's pool and rate, which
/// only the node has.
fn chain() -> (Chain, Vec<Address>, Vec<Address>) {
    let mut chain = Chain::new();
    chain
        .put(SOL, Mint::spl(9).account())
        .put(USD, Mint::spl(6).account())
        .put(COIN, Mint::spl(6).account())
        .put(COLD_COIN, Mint::spl(6).account());
    let mut keys = Vec::new();
    let mut vaults = Vec::new();
    for spec in [sol_usd(), fee_coin_pool()] {
        spec.put(&mut chain);
        keys.push(spec.key);
        vaults.extend([spec.state.base_vault, spec.state.quote_vault]);
    }
    let state = put_thirteen(&mut chain, POOL, COIN, RATE);
    keys.push(POOL);
    vaults.extend([state.base_vault, state.quote_vault]);
    vaults.extend([SOL, USD, COIN, FEE_COIN]);
    put_thirteen(&mut chain, COLD_POOL, COLD_COIN, COLD_RATE);
    chain.put(COLD_RATE, rate_account());
    (chain, keys, vaults)
}

/// The note the build's source has of the cold coin's pool.
fn cold_note() -> PoolNote {
    let state = PoolState::new(&COLD_POOL, COLD_COIN, SOL, COLD_RATE, FEE);
    PoolNote::new(
        COLD_POOL,
        VenueId(13),
        [COLD_COIN, SOL],
        [state.base_vault, state.quote_vault, COLD_RATE],
        NODE_SLOT,
    )
}

fn settings() -> Settings {
    let build: String = deploy::build().iter().map(|b| format!("{b:02x}")).collect();
    Settings::read(
        "",
        [
            ("DAD_ROUTER_LISTEN_API", "127.0.0.1:0"),
            ("DAD_ROUTER_LISTEN_METRICS", "127.0.0.1:0"),
            ("DAD_ROUTER_SWAP_ACCEPT_BUILDS", build.as_str()),
            // The kit's and the seam's modules name no build of their
            // programs: unverified for good, they are quoted as an
            // operator's `warn` has them.
            ("DAD_ROUTER_VERIFY_ON_UNVERIFIED", "warn"),
            // The journal and the log are read of every quote.
            ("DAD_ROUTER_LOG_QUOTES", "all"),
        ],
    )
    .expect("settings")
}

/// **The service of `modules`** with the build's extras, the node's
/// config holding the row `row` gives each module, if any; its ports
/// bound, not waited ready.
pub fn start(modules: Vec<Module>, row: impl Fn(&Module) -> Option<VenueRow>) -> Service {
    let (chain, keys, vaults) = chain();
    let node = Node::new(chain.clone(), &modules, row);
    let want = Arc::new(Mutex::new(None));
    let feed = Keeping {
        script: script(&chain, &keys, &vaults),
        asked: want.clone(),
    };
    let sources = Sources {
        feeds: vec![Box::new(feed) as Box<dyn Feed>],
        reader: node,
        watch: None,
    };
    let handles = Handles {
        fee_coin: FEE_COIN,
        fee_wallet: FEE_WALLET,
        ..Handles::default()
    };
    let extras = dad_seam::extras(handles.clone(), vec![cold_note()]);
    let parts = Parts::with_extras(modules, extras)
        .layer(Box::new(dad_seam::Events(handles.events.clone())))
        .aliases(vec![dad_service::Alias {
            from: "part_entries",
            to: "part_entries_also",
        }]);
    let s = settings();
    let log = Log::start(&s, Box::new(std::io::sink())).expect("the log");
    let halt = Halt::new();
    let (tx, rx) = mpsc::channel();
    let thread = {
        let (log, halt) = (log.clone(), halt.clone());
        std::thread::spawn(move || dad_service::serve_on(parts, s, &log, &halt, sources, tx))
    };
    let (api, metrics) = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("the ports are bound");
    Service {
        api,
        metrics,
        handles,
        want,
        log,
        halt,
        thread: Some(thread),
    }
}

/// What `/venues` says venue `label` has indexed.
fn indexed(s: &Service, label: &str) -> Option<u64> {
    let (_, body) = get(s.api, "/venues");
    let listed: Value = serde_json::from_str(&body).ok()?;
    listed["venues"]
        .as_array()?
        .iter()
        .find(|r| r["dex"] == label)?["indexedPools"]
        .as_u64()
}

/// **What the observer was told, once it stops changing**: the routed
/// count after 250 ms in which nothing more was told.
fn settled(told: &dad_seam::extras::Told) -> u64 {
    let both = || {
        (
            told.routed.load(Ordering::Relaxed),
            told.refused.load(Ordering::Relaxed),
        )
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut last = both();
    loop {
        if Instant::now() >= deadline {
            panic!(
                "the observer did not settle in 10 s: routed {}, refused {}",
                last.0, last.1
            );
        }
        std::thread::sleep(Duration::from_millis(250));
        let now = both();
        if now == last {
            return now.0;
        }
        last = now;
    }
}

/// `f` until it holds, 10 s at most.
pub fn until(f: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !f() {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}

/// A request to `port`: its status and its body.
pub fn call(port: u16, method: &str, path: &str, body: Option<&str>) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("the port");
    let mut ask = format!("{method} {path} HTTP/1.1\r\nhost: x\r\nconnection: close\r\n");
    if let Some(body) = body {
        ask.push_str(&format!(
            "content-type: application/json\r\ncontent-length: {}\r\n",
            body.len()
        ));
    }
    ask.push_str("\r\n");
    ask.push_str(body.unwrap_or(""));
    stream.write_all(ask.as_bytes()).expect("sent");
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).expect("answered");
    let answer = String::from_utf8_lossy(&answer).to_string();
    let (head, body) = answer.split_once("\r\n\r\n").unwrap_or((&answer, ""));
    let status = head.get(9..12).and_then(|s| s.parse().ok()).unwrap_or(0);
    (status, body.to_string())
}

pub fn get(port: u16, path: &str) -> (u16, String) {
    call(port, "GET", path, None)
}

fn json(body: &str) -> Value {
    serde_json::from_str(body).unwrap_or_else(|e| panic!("{e}: {body}"))
}

/// A quote of `amount` of `input` for `output`, and `more` query fields.
fn quote(s: &Service, input: Address, output: Address, amount: u64, more: &str) -> (u16, Value) {
    let path = format!("/quote?inputMint={input}&outputMint={output}&amount={amount}{more}");
    let (status, body) = get(s.api, &path);
    (status, json(&body))
}

/// The value of the series `line` on the metrics port.
fn series(s: &Service, line: &str) -> Option<u64> {
    let (_, text) = get(s.metrics, "/metrics");
    text.lines()
        .find_map(|l| l.strip_prefix(line)?.strip_prefix(' ')?.parse().ok())
}

fn atoms(v: &Value) -> u64 {
    v.as_str()
        .and_then(|t| t.parse().ok())
        .unwrap_or_else(|| panic!("an amount as text: {v}"))
}

/// The labels of a quote's steps.
fn labels(q: &Value) -> Vec<String> {
    q["routePlan"]
        .as_array()
        .unwrap_or_else(|| panic!("a route: {q}"))
        .iter()
        .map(|step| step["swapInfo"]["label"].as_str().unwrap().to_string())
        .collect()
}

/// **The module refused at a number another module of the build has**:
/// the first one's, a public module's where there are public modules.
/// The service does not start, and says why: the two modules and the
/// number.
pub fn refused_at_a_taken_number(public: bool) {
    let mut modules = build(public).modules;
    // An experimental module is off unless the profile names it, and
    // this build names none, so it is not a number the registry holds.
    let (id, name) = {
        let taken = modules
            .iter()
            .find(|module| !module.is_experimental())
            .expect("a module that is on")
            .venue()
            .info();
        (taken.id, taken.name)
    };
    let last = modules.len() - 1;
    modules[last] = Module::new(Thirteen::at(id)).bundle_safe(false);
    let ended = start(modules, own_row).halt();
    match ended {
        Err(Fatal::Start(StartError::Registry(RegistryError::Id(number, first, second)))) => {
            assert_eq!(number, id);
            assert_eq!((first, second), (name, "SeamThirteen"));
        }
        other => panic!("a twin at {id} started: {other:?}"),
    }
    // At its own number it registers, and the service starts.
    let s = start(build(public).modules, own_row);
    assert!(until(|| get(s.metrics, "/ready").0 == 200));
    assert!(s.halt().is_ok());
}

/// How venue 13 is left without a row of its own in the node's config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rowless {
    /// The config has no row of its program.
    NoRow,
    /// The module is registered at 14, and the row of its program carries
    /// 13: a row of another number, which is not the venue's.
    OtherNumber,
}

/// **A route through venue 13 is served only with a row of its own**:
/// with none, or with its program's row at another number, the route is
/// refused as one that does not build, quoted or built, while the kit's
/// pairs are served; a direct swap on the venue is built as its own
/// instruction; `/venues` says it is built alone; and a row of another
/// number is warned of, naming the venue.
pub fn served_alone(public: bool, rowless: Rowless) {
    let mut b = build(public);
    if rowless == Rowless::OtherNumber {
        let last = b.modules.len() - 1;
        let at = Thirteen::at(VenueId(14));
        b.modules[last] = Module::new(at).tap(at.tap().clone()).bundle_safe(false);
    }
    let s = start(b.modules, move |m| {
        let info = *m.venue().info();
        match (info.program == thirteen::PROGRAM, rowless) {
            (false, _) => own_row(m),
            (true, Rowless::NoRow) => None,
            (true, Rowless::OtherNumber) => {
                let at_13 = Info {
                    id: VenueId(13),
                    ..info
                };
                m.venue().row().of(&at_13).ok()
            }
        }
    });
    assert!(until(|| get(s.metrics, "/ready").0 == 200));
    let kit = until(|| quote(&s, USD, SOL, 100 * E6, "").0 == 200);
    assert!(kit, "{:?}", quote(&s, USD, SOL, 100 * E6, ""));
    let direct = until(|| quote(&s, SOL, COIN, E9, "").0 == 200);
    assert!(direct, "{:?}", quote(&s, SOL, COIN, E9, ""));
    let (status, q) = quote(&s, USD, COIN, 100 * E6, "");
    assert_eq!(status, 422, "{q}");
    let refused = (&"declined".into(), &"unbuildable".into());
    assert_eq!((&q["error"], &q["code"]), refused, "{q}");
    let (status, body) = call(s.api, "POST", "/swap-instructions", Some(&build_body(USD)));
    assert_eq!(status, 422, "built with no row of its own: {body}");
    // A direct swap on the venue is served, its own instruction alone.
    let (status, body) = call(s.api, "POST", "/swap-instructions", Some(&build_body(SOL)));
    assert_eq!(status, 200, "{body}");
    let b = json(&body);
    assert_eq!(
        b["swapInstruction"]["programId"],
        thirteen::PROGRAM.to_string(),
        "{b}"
    );
    let (_, body) = get(s.api, "/venues");
    let listed = json(&body);
    let row = listed["venues"]
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r["dex"] == LABEL))
        .unwrap_or_else(|| panic!("{listed}"));
    assert_eq!(row["build"], "alone", "{row}");
    let (_, body) = get(s.metrics, "/ready");
    let ready = json(&body);
    let warned = ready["warning_codes"]
        .as_array()
        .unwrap_or_else(|| panic!("{ready}"))
        .iter()
        .any(|w| w == "row_misnumbered:SeamThirteen");
    assert_eq!(warned, rowless == Rowless::OtherNumber, "{ready}");
}

fn build_body(input: Address) -> String {
    serde_json::json!({
        "userPublicKey": WALLET.to_string(),
        "wrapAndUnwrapSol": true,
        "inputMint": input.to_string(),
        "outputMint": COIN.to_string(),
        "amount": "100000000",
        "slippageBps": 100,
    })
    .to_string()
}
/// **Every hold of the seam**, on the build of `public` and the kit.
pub fn holds(public: bool) {
    let Build { modules, own } = build(public);
    let tap = own.tap().clone();
    // An experimental module the profile does not name is not in
    // the build, and `/venues` does not list it.
    let count = modules.iter().filter(|m| !m.is_experimental()).count();
    let s = start(modules, own_row);
    let ready = until(|| get(s.metrics, "/ready").0 == 200);
    assert!(ready, "not ready: {}", get(s.metrics, "/ready").1);
    // Ready is a warm store; the pools are indexed once the writer has
    // opened them: venue 13's one and the kit's two pools of vaults, which
    // no quote is asked before.
    let indexed = until(|| indexed(&s, LABEL) == Some(1) && indexed(&s, "Kit Vaults") == Some(2));
    assert!(indexed, "{}", get(s.api, "/venues").1);

    // Subscribed: the venue's pools, the other program's rates, the
    // transactions of the venue's program.
    let want = s.want();
    let owners: Vec<Address> = want.owners.iter().map(|f| f.owner).collect();
    assert!(owners.contains(&thirteen::PROGRAM), "{owners:?}");
    assert!(owners.contains(&RATES_PROGRAM), "{owners:?}");
    assert!(want.programs.contains(&thirteen::PROGRAM));

    // Opened, indexed and routed in two steps with a kit pool, priced at
    // the rate the feed brought, which no node holds: the store admitted
    // the other program's account.
    let amount = 100 * E6;
    let routed = until(|| quote(&s, USD, COIN, amount, "").0 == 200);
    assert!(routed, "{:?}", quote(&s, USD, COIN, amount, ""));
    // The build's journal took the quote before the answer. The log's
    // layer is told of the record on the log's thread, so the event can
    // arrive a moment later.
    assert!(s.handles.quotes.load(Ordering::Relaxed) >= 1);
    assert!(
        until(|| { s.handles.events.lock().unwrap().contains(&"quote") }),
        "{:?}",
        s.handles.events.lock().unwrap()
    );
    let (_, q) = quote(&s, USD, COIN, amount, "");
    assert_eq!(labels(&q), ["Kit Vaults", LABEL], "{q}");
    let second = &q["routePlan"][1]["swapInfo"];
    assert_eq!(second["ammKey"], POOL.to_string());
    let sol = atoms(&q["routePlan"][0]["swapInfo"]["outAmount"]);
    let fee = (sol * u64::from(FEE)).div_ceil(10_000);
    let paid = (u128::from(sol - fee) * u128::from(DEN) / u128::from(NUM)) as u64;
    assert_eq!(atoms(&second["outAmount"]), paid, "{q}");
    assert_eq!(atoms(&q["outAmount"]), paid);

    // Built through the `swap` program, venue 13's leg inside it.
    let (status, body) = call(s.api, "POST", "/swap-instructions", Some(&build_body(USD)));
    assert_eq!(status, 200, "{body}");
    let b = json(&body);
    let swap = &b["swapInstruction"];
    assert_eq!(swap["programId"], Deploy::reference().program.to_string());
    let keys: Vec<&str> = swap["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["pubkey"].as_str().unwrap())
        .collect();
    for named in [thirteen::PROGRAM, POOL, RATE] {
        assert!(keys.contains(&named.to_string().as_str()), "{named}: {b}");
    }

    // The tap, this router's own: told of the transaction of its venue's
    // program alone and of the writes of its venue's accounts, and what it
    // keeps a part of the ledger, by its name.
    assert_eq!(tap.signatures(), vec![[13u8; 64]]);
    assert!(tap.accounts() > 0, "the tap was told of no account");
    let entries = format!("dad_router_part_entries{{part=\"{TAP_PART}\"}}");
    assert!(until(|| series(&s, &entries) == Some(1)), "{entries}");
    let also = format!("dad_router_part_entries_also{{part=\"{TAP_PART}\"}}");
    assert!(until(|| series(&s, &also) == Some(1)), "{also}");
    let bound = format!("dad_router_part_bound_bytes{{part=\"{TAP_PART}\"}}");
    assert_eq!(series(&s, &bound), Some(TAP_BOUND));

    // Listed in `/venues`, by the build's label, beside every other module.
    let (status, body) = get(s.api, "/venues");
    assert_eq!(status, 200, "{body}");
    let listed = json(&body);
    let rows = listed["venues"]
        .as_array()
        .unwrap_or_else(|| panic!("{listed}"));
    assert_eq!(rows.len(), count, "{listed}");
    let row = rows
        .iter()
        .find(|r| r["dex"] == LABEL)
        .unwrap_or_else(|| panic!("venue 13 not listed: {listed}"));
    assert_eq!(row["programId"], thirteen::PROGRAM.to_string(), "{row}");
    assert_eq!(row["pricing"], "observed", "{row}");
    assert_eq!(row["indexedPools"], 1, "{row}");
    assert!(rows.iter().any(|r| r["dex"] == "Kit Vaults"), "{listed}");

    // Filtered by name: kept alone by any of its spellings, left out by
    // another.
    for name in ["SeamThirteen", "Lucky+Thirteen"] {
        let (status, q) = quote(&s, SOL, COIN, E9, &format!("&dexes={name}"));
        assert_eq!(status, 200, "{name}: {q}");
        assert_eq!(labels(&q), [LABEL]);
    }
    let (status, q) = quote(&s, USD, COIN, amount, "&excludeDexes=seam-13");
    assert!((400..500).contains(&status), "{q}");
    let (status, q) = quote(&s, USD, COIN, amount, "&dexes=Kit+Vaults");
    assert!((400..500).contains(&status), "{q}");

    // Left out of a bundle: its only route is refused, a kit pair is not.
    let (status, q) = quote(&s, USD, COIN, amount, "&forJitoBundle=true");
    assert!((400..500).contains(&status), "routed in a bundle: {q}");
    let (status, q) = quote(&s, USD, SOL, amount, "&forJitoBundle=true");
    assert_eq!(status, 200, "{q}");

    // The source of cold pools: asked of no mint derivation and the
    // directory found pools of; asked once of a coin never seen, whose
    // pool it names and the node then holds, and routed on that pool.
    assert!(s.handles.asked.lock().unwrap().is_empty());
    let found = until(|| quote(&s, SOL, COLD_COIN, E9, "").0 == 200);
    let (_, q) = quote(&s, SOL, COLD_COIN, E9, "");
    assert!(found, "{q}");
    assert_eq!(
        q["routePlan"][0]["swapInfo"]["ammKey"],
        COLD_POOL.to_string()
    );
    assert_eq!(*s.handles.asked.lock().unwrap(), vec![COLD_COIN]);

    // The observer: told of a quote, off the threads that answer, once
    // what it was told of the quotes before has all arrived.
    let told = &s.handles.told;
    let before = settled(told);
    assert_eq!(quote(&s, SOL, COIN, E9, "").0, 200);
    assert!(until(|| told.routed.load(Ordering::Relaxed) > before));
    assert_eq!(settled(told), before + 1);
    let refused = told.refused.load(Ordering::Relaxed);
    assert!(refused > 0, "no refusal was told");

    // The policy: its fee on the coin it names, where the request names
    // none; the request's own fee where it names one; none elsewhere.
    let (status, q) = quote(&s, SOL, FEE_COIN, E9, "");
    assert_eq!(status, 200, "{q}");
    assert_eq!(q["platformFee"]["feeBps"], FEE_BPS, "{q}");
    let (_, q) = quote(&s, SOL, FEE_COIN, E9, "&platformFeeBps=50");
    assert_eq!(q["platformFee"]["feeBps"], 50, "{q}");
    let (_, q) = quote(&s, SOL, COIN, E9, "");
    assert!(q["platformFee"].is_null(), "{q}");
    // And in a build of the coin it names, a pair asked with no fee.
    let body = serde_json::json!({
        "userPublicKey": WALLET.to_string(),
        "wrapAndUnwrapSol": true,
        "inputMint": SOL.to_string(),
        "outputMint": FEE_COIN.to_string(),
        "amount": E9.to_string(),
        "slippageBps": 100,
    })
    .to_string();
    let (status, body) = call(s.api, "POST", "/swap-instructions", Some(&body));
    assert_eq!(status, 200, "{body}");
    let b = json(&body);
    let kept = E9 * u64::from(FEE_BPS) / 10_000;
    let swapped = atoms(&b["routePlan"][0]["swapInfo"]["inAmount"]);
    assert_eq!((atoms(&b["inAmount"]), swapped), (E9, E9 - kept), "{b}");
    let fee_account = dad_token::pda::ata(&FEE_WALLET, &TOKEN_PROGRAM, &SOL).unwrap();
    let paid = b["swapInstruction"]["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["pubkey"] == fee_account.to_string());
    assert!(paid, "the fee's account is not in the swap: {b}");

    // The dialect: one sentence and one label its own, the codes and the
    // words clients match the same, every other sentence the
    // repository's.
    let path = format!("/quote?inputMint={SOL}&outputMint={COIN}&amount=10&slippageBps=20000");
    let (status, body) = get(s.api, &path);
    assert_eq!(status, 400, "{body}");
    let q = json(&body);
    assert_eq!(q["error"], "bad_request", "{q}");
    assert_eq!(
        q["reason"],
        format!("{UNREAD}slippageBps above 10000"),
        "{q}"
    );
    let (status, q) = quote(&s, USD, LONELY, amount, "");
    assert!((400..500).contains(&status), "{q}");
    assert_eq!(
        (&q["code"], &q["reason"]),
        (&"no_pool".into(), &"no_route".into()),
        "{q}"
    );
    let (_, body) = get(s.metrics, "/ready");
    let warned = json(&body);
    let unverified = dad_api::English::own_warning(dad_api::Warning::Unverified);
    let warnings = warned["warnings"]
        .as_array()
        .unwrap_or_else(|| panic!("{warned}"));
    assert!(
        warnings
            .iter()
            .any(|w| w.as_str().is_some_and(|w| w.starts_with(unverified))),
        "{warned}"
    );
    drop(s);
}

/// **Two routers of the build in one process, both alive**, each with
/// venue 13 and its tap made for it: each tap is told of its own router's
/// feed alone, one transaction of the venue, and each router's ledger
/// reports its own tap's one entry.
pub fn two_routers_at_once() {
    let one = build(false);
    let two = build(false);
    let (one_tap, two_tap) = (one.own.tap().clone(), two.own.tap().clone());
    let a = start(one.modules, own_row);
    let b = start(two.modules, own_row);
    let entries = format!("dad_router_part_entries{{part=\"{TAP_PART}\"}}");
    for s in [&a, &b] {
        assert!(until(|| get(s.metrics, "/ready").0 == 200));
        assert!(until(|| series(s, &entries) == Some(1)), "{entries}");
    }
    assert_eq!(one_tap.signatures(), vec![[13u8; 64]]);
    assert_eq!(two_tap.signatures(), vec![[13u8; 64]]);
    assert_eq!(
        (series(&a, &entries), series(&b, &entries)),
        (Some(1), Some(1))
    );
}
