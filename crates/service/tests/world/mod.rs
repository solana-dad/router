//! **What the service's tests run on**: the service of the kit's made-up
//! venues on its two loopback ports, a feed that writes made-up pools, a
//! node that answers from a made-up chain, and its log kept in memory.
//! Requests are sent as a client sends them, over a socket.

#![allow(dead_code)]

use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use dad_router::{Module, Settings};
use dad_service::log::Log;
use dad_service::signals::Halt;
use dad_service::sources::Sources;
use dad_service::{Fatal, Parts};
use dad_source::{
    Abilities, Blockhash, Feed, Lane, PoolNote, Read, ReadError, Reader, Reading, ScanFilter,
    SlotStatus,
};
use dad_testkit::accounts::{account, address, Chain, Mint};
use dad_testkit::deploy::{self, Deploy};
use dad_testkit::feed::Script;
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::{KIT_CURVE, KIT_VAULTS, KIT_WALK};
use dad_venue::{Account, Accounts, Address, Held};

pub const SOL: Address = Address::from_str_const("So11111111111111111111111111111111111111112");
pub const CLOCK: Address = Address::from_str_const("SysvarC1ock11111111111111111111111111111111");
pub const RENT: Address = Address::from_str_const("SysvarRent111111111111111111111111111111111");
pub const SYSVAR: Address = Address::from_str_const("Sysvar1111111111111111111111111111111111111");
/// A made-up dollar coin, six decimals.
pub const USD: Address = address("service usd");
/// The slot the node reads at: a few past the feed's own (13), as a node
/// is. Thousands past, the router is behind the chain (`store_behind`).
pub const NODE_SLOT: u64 = 20;
pub const E9: u64 = 1_000_000_000;

/// A made-up coin.
pub fn coin(name: &str) -> Address {
    address(&format!("service coin {name}"))
}

/// The wallet that trades in these tests.
pub const WALLET: Address = address("service wallet");

/// The kit's three venues.
pub fn kit() -> Vec<Module> {
    vec![
        Module::new(&KIT_CURVE),
        Module::new(&KIT_VAULTS),
        Module::new(&KIT_WALK),
    ]
}

/// **A pool of the kit's vaults** of `a` against `b`, holding `held`, at
/// `fee` bps.
pub fn pool(name: &str, a: Address, b: Address, held: [u64; 2], fee: u16) -> VaultsSpec {
    VaultsSpec::new(address(&format!("service pool {name}")), a, b, held).fee(fee)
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

/// **A node**: what its chain holds at [`NODE_SLOT`], the deploy of the
/// `swap` program with a row for each of the modules; its calls counted
/// (but those of the sysvars and the deploy alone), each waiting `delay`
/// while one is set.
pub struct Node {
    pub chain: Mutex<Chain>,
    own: Vec<Address>,
    pub calls: AtomicU64,
    pub delay_ms: AtomicU64,
    pub fail: AtomicBool,
    /// The slot it answers accounts at: [`NODE_SLOT`].
    pub slot: AtomicU64,
}

impl Node {
    pub fn new(chain: Chain, modules: &[Module]) -> Arc<Node> {
        let made = Deploy::reference();
        let rows: Vec<_> = modules
            .iter()
            .filter_map(|m| m.venue().row().of(m.venue().info()).ok())
            .collect();
        let mut chain = chain;
        chain
            .put(made.config, made.config_account(&rows, false))
            .put(made.data, made.kit_data(1))
            .put(CLOCK, clock(NODE_SLOT))
            .put(RENT, rent());
        let own = vec![CLOCK, RENT, made.config, made.data];
        Arc::new(Node {
            chain: Mutex::new(chain),
            own,
            calls: AtomicU64::new(0),
            delay_ms: AtomicU64::new(0),
            fail: AtomicBool::new(false),
            slot: AtomicU64::new(NODE_SLOT),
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
        let own = keys.iter().all(|k| self.own.contains(k));
        let delay = if own {
            0
        } else {
            self.calls.fetch_add(1, Ordering::Relaxed);
            self.delay_ms.load(Ordering::Relaxed)
        };
        if !own && self.fail.load(Ordering::Relaxed) {
            return Box::pin(async { Err(ReadError::Transient("the node failed".into())) });
        }
        let slot = self.slot.load(Ordering::Relaxed);
        let chain = self.chain.lock().unwrap();
        let reads: Vec<Read> = keys
            .iter()
            .map(|key| Read {
                key: *key,
                slot,
                account: match Accounts::get(&*chain, key) {
                    Held::Present(a) => Some(a),
                    _ => None,
                },
            })
            .collect();
        Box::pin(async move {
            if delay > 0 {
                Delay::new(Duration::from_millis(delay)).await;
            }
            Ok(reads)
        })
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

/// A wait of its own, on no runtime: a thread sleeps it, then wakes the
/// task.
struct Delay {
    done: Arc<AtomicBool>,
    waker: Arc<Mutex<Option<std::task::Waker>>>,
    started: Option<Duration>,
}

impl Delay {
    fn new(d: Duration) -> Delay {
        Delay {
            done: Arc::new(AtomicBool::new(false)),
            waker: Arc::new(Mutex::new(None)),
            started: Some(d),
        }
    }
}

impl std::future::Future for Delay {
    type Output = ();

    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<()> {
        *self.waker.lock().unwrap() = Some(cx.waker().clone());
        if let Some(d) = self.started.take() {
            let (done, waker) = (self.done.clone(), self.waker.clone());
            std::thread::spawn(move || {
                std::thread::sleep(d);
                done.store(true, Ordering::Release);
                let waker = waker.lock().unwrap().take();
                if let Some(w) = waker {
                    w.wake();
                }
            });
        }
        if self.done.load(Ordering::Acquire) {
            std::task::Poll::Ready(())
        } else {
            std::task::Poll::Pending
        }
    }
}

/// **The log's output**, kept: its lines. While closed, a write waits.
#[derive(Clone)]
pub struct Lines {
    text: Arc<Mutex<String>>,
    open: Arc<(Mutex<bool>, std::sync::Condvar)>,
}

impl Default for Lines {
    fn default() -> Lines {
        Lines {
            text: Arc::default(),
            open: Arc::new((Mutex::new(true), std::sync::Condvar::new())),
        }
    }
}

impl std::io::Write for Lines {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut open = self.open.0.lock().unwrap();
        while !*open {
            open = self.open.1.wait(open).unwrap();
        }
        self.text
            .lock()
            .unwrap()
            .push_str(&String::from_utf8_lossy(buf));
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Lines {
    pub fn lines(&self) -> Vec<String> {
        self.text
            .lock()
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect()
    }

    /// The lines of `event`.
    pub fn of(&self, event: &str) -> Vec<String> {
        let event = format!("\"event\":\"{event}\"");
        self.lines()
            .into_iter()
            .filter(|l| l.contains(&event))
            .collect()
    }

    /// Writes wait from now on.
    pub fn close(&self) {
        *self.open.0.lock().unwrap() = false;
    }

    pub fn open(&self) {
        *self.open.0.lock().unwrap() = true;
        self.open.1.notify_all();
    }
}

/// **The settings of a test's service**: loopback ports of the system's
/// choosing, the kit's build of the `swap` program accepted, and `env`.
pub fn settings(env: &[(&str, &str)]) -> Settings {
    let build: String = deploy::build().iter().map(|b| format!("{b:02x}")).collect();
    let mut vars = vec![
        ("DAD_ROUTER_LISTEN_API", "127.0.0.1:0"),
        ("DAD_ROUTER_LISTEN_METRICS", "127.0.0.1:0"),
        ("DAD_ROUTER_SWAP_ACCEPT_BUILDS", build.as_str()),
        // The kit's modules name no build of their programs: unverified
        // for good, they are quoted as an operator's `warn` has them.
        ("DAD_ROUTER_VERIFY_ON_UNVERIFIED", "warn"),
        // Every request's record, which the tests read.
        ("DAD_ROUTER_LOG_QUOTES", "all"),
    ];
    vars.extend_from_slice(env);
    Settings::read("", vars).expect("settings")
}

/// **A service that runs**, on its own thread.
pub struct Service {
    pub api: u16,
    pub metrics: u16,
    pub node: Arc<Node>,
    pub lines: Lines,
    pub log: Log,
    halt: Halt,
    thread: Option<std::thread::JoinHandle<Result<(), Fatal>>>,
}

impl Service {
    /// **Halts the service and waits for its thread**: how long the stop
    /// took. Its log's lines stay readable.
    pub fn halt_and_wait(&mut self) -> Duration {
        let begun = Instant::now();
        self.halt.halt();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        begun.elapsed()
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.lines.open();
        self.halt.halt();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.log.stop();
    }
}

/// What the made-up feed can do: the baseline, transactions, which a full
/// profile follows its vaults through, and saying the holes it leaves.
fn streams() -> Abilities {
    Abilities {
        transactions: true,
        gap_notice: true,
        ..Abilities::baseline()
    }
}

/// The feed of `pools` and `more`: each pool at slot 11; its vaults and
/// mints at 12, once the pool is open and wants them; the clock and the
/// rent at 13.
fn feed(pools: &[VaultsSpec], chain: &Chain) -> Script {
    let mut script = Script::new(streams());
    for spec in pools {
        if let Held::Present(held) = Accounts::get(chain, &spec.key) {
            script = script.write(spec.key, &held, 11);
        }
    }
    script = script.slot(11, None, SlotStatus::Processed);
    let mut written: Vec<Address> = Vec::new();
    for spec in pools {
        let s = &spec.state;
        for key in [s.base_vault, s.quote_vault, s.base, s.quote] {
            if written.contains(&key) {
                continue;
            }
            if let Held::Present(held) = Accounts::get(chain, &key) {
                script = script.write(key, &held, 12);
                written.push(key);
            }
        }
    }
    script
        .slot(12, Some(11), SlotStatus::Processed)
        .write(CLOCK, &clock(13), 13)
        .write(RENT, &rent(), 13)
        .slot(13, Some(12), SlotStatus::Processed)
}

/// **The service of the kit's venues holding `pools`**, set with `env`:
/// started, ready, and each pool quoted over the request port before it
/// is handed over.
pub fn service(pools: Vec<VaultsSpec>, env: &[(&str, &str)]) -> Service {
    service_of(kit(), pools, env)
}

/// [`service`], with `modules`.
pub fn service_of(modules: Vec<Module>, pools: Vec<VaultsSpec>, env: &[(&str, &str)]) -> Service {
    start(modules, pools, env, None, true)
}

/// **A service**: of `modules` holding `pools`, set with `env`, its log's
/// ring of `ring` bytes with a request's wait where one is given; ready,
/// and each pool quoted, before it is handed over where `ready`, else as
/// soon as its ports are bound, its feed silent.
pub fn start(
    modules: Vec<Module>,
    pools: Vec<VaultsSpec>,
    env: &[(&str, &str)],
    ring: Option<(u64, Duration)>,
    ready: bool,
) -> Service {
    start_fed(modules, pools, env, ring, ready, |script| script)
}

/// [`start`], the feed going on as `more` writes it after the pools.
pub fn start_fed(
    modules: Vec<Module>,
    pools: Vec<VaultsSpec>,
    env: &[(&str, &str)],
    ring: Option<(u64, Duration)>,
    ready: bool,
    more: impl FnOnce(Script) -> Script,
) -> Service {
    let mut chain = Chain::new();
    chain
        .put(SOL, Mint::spl(9).account())
        .put(USD, Mint::spl(6).account());
    for spec in &pools {
        spec.put(&mut chain);
    }
    let node = Node::new(chain.clone(), &modules);
    let script = if ready {
        more(feed(&pools, &chain))
    } else {
        Script::new(streams()).silent(Duration::from_secs(600))
    };
    let sources = Sources {
        feeds: vec![Box::new(script) as Box<dyn Feed>],
        reader: node.clone(),
        watch: None,
    };
    let s = settings(env);
    let lines = Lines::default();
    let log = match ring {
        Some((bound, wait)) => Log::with(&s, Box::new(lines.clone()), bound, wait),
        None => Log::start(&s, Box::new(lines.clone())),
    }
    .expect("the log");
    let halt = Halt::new();
    let (tx, rx) = mpsc::channel();
    let thread = {
        let (log, halt) = (log.clone(), halt.clone());
        std::thread::spawn(move || {
            dad_service::serve_on(Parts::new(modules), s, &log, &halt, sources, tx)
        })
    };
    let (api, metrics) = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("the ports are bound");
    let service = Service {
        api,
        metrics,
        node,
        lines,
        log,
        halt,
        thread: Some(thread),
    };
    if !ready {
        return service;
    }
    let green = until(|| get(service.metrics, "/ready").0 == 200);
    assert!(green, "not ready: {}", get(service.metrics, "/ready").1);
    for spec in &pools {
        let path = format!(
            "/quote?inputMint={}&outputMint={}&amount=1000",
            spec.state.quote, spec.state.base
        );
        let priced = until(|| get(service.api, &path).0 == 200);
        assert!(priced, "{}: {}", spec.key, get(service.api, &path).1);
    }
    service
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

/// **An answer, as a client reads it**: its status, its headers (names in
/// lower case), its body.
#[derive(Debug, Clone)]
pub struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Answer {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body)
            .unwrap_or_else(|e| panic!("{e}: {} {}", self.status, self.body))
    }
}

/// **A request to `port`**, one connection, closed after it.
pub fn call(port: u16, method: &str, path: &str, body: Option<&str>) -> Answer {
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
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|l| l.get(9..12))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(n, v)| (n.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    Answer {
        status,
        headers,
        body: body.to_string(),
    }
}

/// A GET of `path`: its status and its body.
pub fn get(port: u16, path: &str) -> (u16, String) {
    let a = call(port, "GET", path, None);
    (a.status, a.body)
}

/// A POST of `body` (JSON) to `path`.
pub fn post(port: u16, path: &str, body: &serde_json::Value) -> Answer {
    call(port, "POST", path, Some(&body.to_string()))
}

/// The value of the series `line` on the metrics port: the number after
/// the exact line's name and labels.
pub fn series(metrics: u16, line: &str) -> Option<u64> {
    let (_, text) = get(metrics, "/metrics");
    text.lines()
        .find_map(|l| l.strip_prefix(line)?.strip_prefix(' ')?.parse().ok())
}

/// **A WebSocket client**, over one connection to the request port.
pub struct Socket {
    stream: TcpStream,
    buf: Vec<u8>,
}

/// What the server sent: an opcode and its payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WsFrame {
    pub opcode: u8,
    pub payload: Vec<u8>,
}

impl WsFrame {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.payload).into_owned()
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.payload).unwrap_or(serde_json::Value::Null)
    }
}

impl Socket {
    /// Opens `/quote/stream` as a WebSocket: the server's answer's head,
    /// and the socket where it is 101.
    pub fn open(port: u16, key: &str) -> (String, Option<Socket>) {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("the port");
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let ask = format!(
            "GET /quote/stream HTTP/1.1\r\nhost: x\r\nupgrade: websocket\r\nconnection: Upgrade\r\nsec-websocket-key: {key}\r\nsec-websocket-version: 13\r\n\r\n"
        );
        stream.write_all(ask.as_bytes()).expect("sent");
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        let end = loop {
            if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break at + 4;
            }
            let n = stream.read(&mut chunk).expect("an answer");
            assert!(n > 0, "closed before its head");
            buf.extend_from_slice(&chunk[..n]);
        };
        let head = String::from_utf8_lossy(&buf[..end]).to_string();
        let rest = buf[end..].to_vec();
        let open = head.starts_with("HTTP/1.1 101 ");
        (head, open.then_some(Socket { stream, buf: rest }))
    }

    /// Sends a frame of `opcode`, masked as a client's is.
    pub fn send_frame(&mut self, opcode: u8, fin: bool, payload: &[u8]) {
        let mask = [0x37, 0xfa, 0x21, 0x3d];
        let mut out = vec![if fin { 0x80 } else { 0 } | opcode];
        match payload.len() {
            n if n < 126 => out.push(0x80 | n as u8),
            n if n <= 65_535 => {
                out.push(0x80 | 126);
                out.extend_from_slice(&(n as u16).to_be_bytes());
            }
            n => {
                out.push(0x80 | 127);
                out.extend_from_slice(&(n as u64).to_be_bytes());
            }
        }
        out.extend_from_slice(&mask);
        out.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        self.stream.write_all(&out).expect("sent");
    }

    /// Sends a text message.
    pub fn send(&mut self, text: &str) {
        self.send_frame(0x1, true, text.as_bytes());
    }

    /// The next frame, within 10 s; `None` where the server closed.
    pub fn next(&mut self) -> Option<WsFrame> {
        let mut chunk = [0u8; 8192];
        loop {
            if self.buf.len() >= 2 {
                let (len, at) = match self.buf[1] & 0x7f {
                    126 if self.buf.len() >= 4 => {
                        (u16::from_be_bytes([self.buf[2], self.buf[3]]) as usize, 4)
                    }
                    127 if self.buf.len() >= 10 => {
                        let mut b = [0u8; 8];
                        b.copy_from_slice(&self.buf[2..10]);
                        (u64::from_be_bytes(b) as usize, 10)
                    }
                    126 | 127 => (usize::MAX, 0),
                    n => (n as usize, 2),
                };
                if len != usize::MAX && self.buf.len() >= at + len {
                    assert_eq!(self.buf[1] & 0x80, 0, "a server's frame is not masked");
                    let frame = WsFrame {
                        opcode: self.buf[0] & 0x0f,
                        payload: self.buf[at..at + len].to_vec(),
                    };
                    self.buf.drain(..at + len);
                    return Some(frame);
                }
            }
            match self.stream.read(&mut chunk) {
                Ok(n) if n > 0 => self.buf.extend_from_slice(&chunk[..n]),
                _ => return None,
            }
        }
    }

    /// The next text frame whose `op` is `op`, the others passed over.
    pub fn next_op(&mut self, op: &str) -> serde_json::Value {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            assert!(Instant::now() < deadline, "no {op} within 15 s");
            let frame = self.next().unwrap_or_else(|| panic!("closed before {op}"));
            if frame.opcode != 0x1 {
                continue;
            }
            let json = frame.json();
            if json["op"] == op {
                return json;
            }
        }
    }
}

impl Socket {
    /// The next frame of `opcode`, the others passed over, within 15 s.
    pub fn next_of(&mut self, opcode: u8) -> Option<WsFrame> {
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            match self.next() {
                Some(frame) if frame.opcode == opcode => return Some(frame),
                Some(_) => continue,
                None => return None,
            }
        }
        None
    }
}

impl Socket {
    /// Sends `bytes` as they are: a frame written by hand.
    pub fn send_raw(&mut self, bytes: &[u8]) {
        self.stream.write_all(bytes).expect("sent");
    }

    /// The code of the close the server sends next, other frames passed
    /// over; `None` where it closed with none.
    pub fn close_code(&mut self) -> Option<u16> {
        let frame = self.next_of(0x8)?;
        (frame.payload.len() >= 2).then(|| u16::from_be_bytes([frame.payload[0], frame.payload[1]]))
    }

    /// A clone of the connection, to write on from another thread.
    pub fn writer(&self) -> TcpStream {
        self.stream.try_clone().expect("a clone")
    }

    /// Opens `/quote/stream` as a WebSocket of `version`: the answer's head.
    pub fn open_version(port: u16, version: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("the port");
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let ask = format!(
            "GET /quote/stream HTTP/1.1\r\nhost: x\r\nupgrade: websocket\r\nconnection: Upgrade\r\nsec-websocket-key: dGhlIHNhbXBsZSBub25jZQ==\r\nsec-websocket-version: {version}\r\n\r\n"
        );
        stream.write_all(ask.as_bytes()).expect("sent");
        let mut answer = Vec::new();
        let _ = stream.read_to_end(&mut answer);
        String::from_utf8_lossy(&answer).to_string()
    }
}

/// A client's frame, masked, its first byte `first` as given (FIN, RSV
/// bits, opcode).
pub fn masked(first: u8, payload: &[u8]) -> Vec<u8> {
    let mask = [0x11, 0x22, 0x33, 0x44];
    let mut out = vec![first];
    match payload.len() {
        n if n < 126 => out.push(0x80 | n as u8),
        n if n <= 65_535 => {
            out.push(0x80 | 126);
            out.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            out.push(0x80 | 127);
            out.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    out.extend_from_slice(&mask);
    out.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    out
}
