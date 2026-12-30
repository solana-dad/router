//! The router as an HTTP service.
//!
//! [`main`] is the `dad-router` binary's entry: no arguments, settings from the
//! file named by `DAD_ROUTER_SETTINGS` plus the environment; exit status 0
//! after a stop, 1 after a failed start. [`run`] starts, in order:
//!
//! 1. **the log** ([`log`]): one line per record to standard output through a
//!    bounded ring; the first lines are the settings, with every address and
//!    secret masked;
//! 2. **the serve runtime**: one thread per core less two (at least one);
//! 3. **the two ports** ([`ops`]), `listen.api` and `listen.metrics`, bound
//!    before anything else, so `/health` answers at once and `/ready` stays
//!    red until the router has started; and, where `listen.events` names
//!    it, the port of the events ([`events`]);
//! 4. **the signals** ([`signals`]): `SIGTERM` or `SIGINT` stops the service,
//!    `SIGUSR1` has the snapshot saved;
//! 5. **the sources** the settings name ([`sources`]): the node reader, the
//!    feed and an optional standby feed, retried until they answer;
//! 6. **the router** ([`dad_router::Router::start`]) with the build's modules
//!    and extras.
//!
//! It then serves until stopped, and shuts down in reverse: the ports stop
//! taking requests, the router stops (its threads get five seconds at most),
//! the log is flushed.
//!
//! # Guarantees
//!
//! - A port that cannot be bound, or a router that does not start, stops the
//!   start with its name.
//! - Nothing is reported anywhere: the only outgoing connections are to the
//!   provider addresses in the settings, and it listens on its ports only.
//! - No log line and no exported series names a host or a key.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod events;
pub mod journal;
pub mod limits;
pub mod log;
pub mod ops;
pub mod signals;
pub mod sources;

// The request surface and the quote stream: written by the change that
// mounts them.
mod http;
mod ws;

pub use http::query_pairs;

pub use dad_metrics::Alias;

use std::fmt;
use std::io::Write as _;
use std::net::SocketAddr;
use std::num::NonZeroUsize;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use dad_router::settings::{Place, SettingsError, KEYS};
use dad_router::{Extras, Module, Router, Settings, StartError};
use dad_search::market::Market as _;
use tokio::net::TcpListener;
use tokio::runtime::Runtime;

use crate::log::{Level, Log, Record, Scrub};
use crate::ops::{Ops, Port};
use crate::signals::Halt;
use crate::sources::Sources;

/// **What a build starts the service with**: its modules, its extras,
/// and the two hooks the service uses when the build sets them. A log
/// layer is told of each record the log writes; an alias writes a series
/// again under another name.
pub struct Parts {
    pub modules: Vec<Module>,
    pub extras: Extras,
    /// Told of each record the log writes, on the log's thread. `None`:
    /// the log writes its own lines and nothing else.
    pub layer: Option<Box<dyn log::Layer>>,
    /// Series written again under another name, the repository's name
    /// beside it. Empty: the scrape is the repository's names alone.
    pub aliases: Vec<Alias>,
    /// What whoever built it calls the build (a commit, a release): said
    /// with its events, where `listen.events` is set. `None`: nothing.
    pub build: Option<String>,
}

impl Parts {
    /// `modules`, with no extra, no log layer and no alias.
    pub fn new(modules: Vec<Module>) -> Parts {
        Parts::with_extras(modules, Extras::default())
    }

    /// `modules` and `extras`, with no log layer and no alias.
    pub fn with_extras(modules: Vec<Module>, extras: Extras) -> Parts {
        Parts {
            modules,
            extras,
            layer: None,
            aliases: Vec::new(),
            build: None,
        }
    }

    /// Told of each record the log writes.
    #[must_use]
    pub fn layer(mut self, layer: Box<dyn log::Layer>) -> Parts {
        self.layer = Some(layer);
        self
    }

    /// What whoever built it calls the build.
    #[must_use]
    pub fn build(mut self, name: impl Into<String>) -> Parts {
        self.build = Some(name.into());
        self
    }

    /// Series written again under another name.
    #[must_use]
    pub fn aliases(mut self, aliases: Vec<Alias>) -> Parts {
        self.aliases = aliases;
        self
    }
}

/// **Why the service did not start**, named.
#[derive(Debug)]
#[non_exhaustive]
pub enum Fatal {
    /// A setting the service cannot run with, or a source refused: the
    /// key, and why.
    Setting { key: &'static str, why: String },
    /// A port that could not be bound: its key, and why.
    Listen { key: &'static str, why: String },
    /// A source refused what the settings name, or could not use it: the
    /// key, and what kind of failure it was, a word of
    /// [`sources::FAILURES`] (never what the provider wrote).
    Source {
        key: &'static str,
        failure: &'static str,
    },
    /// The router did not start.
    Start(StartError),
    /// A thread or the runtime could not be made.
    Thread(String),
}

impl fmt::Display for Fatal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Fatal::Setting { key, why } => write!(f, "{key}: {why}"),
            Fatal::Listen { key, why } => write!(f, "{key} cannot be listened on: {why}"),
            Fatal::Source { key, failure } => {
                write!(f, "{key}: the provider did not take it ({failure})")
            }
            Fatal::Start(e) => write!(f, "the router does not start: {e}"),
            Fatal::Thread(why) => write!(f, "a thread could not be made: {why}"),
        }
    }
}

impl std::error::Error for Fatal {}

/// The most the stop waits for the ports' connections to end.
const PORTS_WAIT: Duration = Duration::from_secs(2);

/// **Runs the service** of `parts` with `settings` until `SIGTERM` or
/// `SIGINT`, logging to the standard output. See [the crate](crate).
pub fn run(parts: Parts, settings: Settings) -> Result<(), Fatal> {
    let log = Log::start(&settings, Box::new(std::io::stdout()))
        .map_err(|e| Fatal::Thread(e.to_string()))?;
    let halt = Halt::new();
    let given = Given {
        sources: None,
        signals: true,
        bound: None,
    };
    let result = serve(parts, settings, &log, &halt, given);
    log.stop();
    result
}

/// **The service on sources made already**, until `halt`: what [`run`]
/// does on the sources the settings name, for a program that makes its own
/// (a provider of its own, a test), logging to `log`, with no signal
/// handled. The two ports, once bound, are told to `bound`: the request
/// port's, then the metrics'.
pub fn serve_on(
    parts: Parts,
    settings: Settings,
    log: &Log,
    halt: &Halt,
    sources: Sources,
    bound: std::sync::mpsc::Sender<(u16, u16)>,
) -> Result<(), Fatal> {
    let given = Given {
        sources: Some(sources),
        signals: false,
        bound: Some(bound),
    };
    serve(parts, settings, log, halt, given)
}

/// **The binary's `main`**: [`run`] with the modules `modules` gives and
/// the settings of this process; no argument is taken.
pub fn main(modules: impl FnOnce() -> Vec<Module>) -> ExitCode {
    if std::env::args_os().len() > 1 {
        line(Record::new(Level::Error, "refused").text(
            "why",
            "the router takes no argument: its settings are the file DAD_ROUTER_SETTINGS names \
             and the variables DAD_ROUTER_*",
        ));
        return ExitCode::FAILURE;
    }
    let settings = match Settings::load() {
        Ok(settings) => settings,
        Err(e) => {
            line(refused(&e));
            return ExitCode::FAILURE;
        }
    };
    match run(Parts::new(modules()), settings) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

/// One line on the standard output, with no log yet.
fn line(record: Record) {
    let mut text = String::new();
    log::json(&record, &Scrub::default(), &mut text);
    text.push('\n');
    let mut out = std::io::stdout();
    let _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
}

/// **Settings that do not read**, as a line: where (the line's number,
/// the variable, the file), the key where the line named one, and what is
/// wrong, in the router's words, with every quoted text of the line taken
/// out. Neither the line's text nor its value is repeated: a line may hold
/// an address or a key, under any key or none.
pub fn refused(e: &SettingsError) -> Record {
    let record = Record::new(Level::Error, "settings_refused");
    let record = match &e.from {
        Place::Line(n) => record.u64("line", *n as u64),
        Place::Variable(name) => record.text("variable", name.clone()),
        Place::File(path) => record.text("file", path.display().to_string()),
    };
    if let Some(key) = &e.key {
        return record
            .text("key", key.clone())
            .text("why", unquoted(&e.why));
    }
    let (shape, sentence) = shape(&e.why);
    let mut record = record.word("shape", shape);
    if shape == "no_such_key" {
        // `[<section>] has no key <key>`: the section, where it is one.
        let named = e.why.strip_prefix('[').and_then(|w| w.split_once(']'));
        if let Some(section) = named.and_then(|(n, _)| KEYS.iter().find(|k| k.section == n)) {
            record = record.word("section", section.section);
        }
    }
    match sentence {
        Some(sentence) => record.text("why", sentence),
        None => record.text("why", unquoted(&e.why)),
    }
}

/// What a settings error with no key is, a word, and its sentence; none
/// where the error's own words name nothing of the line.
fn shape(why: &str) -> (&'static str, Option<&'static str>) {
    if why.ends_with(" is no section") {
        ("not_a_section", Some("a [section] that is no section"))
    } else if why.ends_with(" is neither a [section] nor key = value") {
        (
            "not_a_setting",
            Some("a line that is neither a [section] nor key = value"),
        )
    } else if why.ends_with(" is set before any [section]") {
        (
            "before_any_section",
            Some("a key = value before any [section]"),
        )
    } else if why.starts_with('[') && why.contains("] has no key ") {
        ("no_such_key", Some("a key its [section] does not have"))
    } else if why.starts_with("names no setting") {
        (
            "no_such_variable",
            Some("a variable DAD_ROUTER_* that names no setting (see docs/settings.md)"),
        )
    } else if why == "is not text" {
        ("not_text", None)
    } else if why.starts_with("cannot be read") {
        ("unreadable_file", None)
    } else {
        ("does_not_read", Some("the settings do not read"))
    }
}

/// `why` with each text it quotes (a value, as an error writes it) as
/// `***`.
fn unquoted(why: &str) -> String {
    let mut out = String::new();
    let mut quoted = false;
    let mut chars = why.chars();
    while let Some(c) = chars.next() {
        match (quoted, c) {
            (false, '"') => {
                quoted = true;
                out.push_str("***");
            }
            (true, '\\') => {
                chars.next();
            }
            (true, '"') => quoted = false,
            (true, _) => {}
            (false, c) => out.push(c),
        }
    }
    out
}

/// What a test of this crate gives a service instead of what [`run`]
/// makes.
pub(crate) struct Given {
    /// Sources made already: the settings' are not built.
    pub sources: Option<Sources>,
    /// Whether `SIGTERM` and `SIGINT` halt it.
    pub signals: bool,
    /// Told the ports once bound: the request port's, the metrics'.
    pub bound: Option<std::sync::mpsc::Sender<(u16, u16)>>,
}

/// **The stack of a serve worker**: a search and a build run on it, whole.
/// A quote with its build took between 1.75 and 2 MiB of it in a debug
/// build, the size a worker had by default, and a split of up to four
/// routes more: twice that is room. A page is charged only where it is
/// touched.
const SERVE_STACK: usize = 4 << 20;

/// The serve runtime: the machine's cores less two, one at least, as the
/// router charges their memory ([`dad_router::threads::serve_workers`]),
/// each with [`SERVE_STACK`].
fn runtime() -> std::io::Result<Runtime> {
    let cores = std::thread::available_parallelism().map_or(1, NonZeroUsize::get);
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(dad_router::threads::serve_workers(cores))
        .thread_stack_size(SERVE_STACK)
        .thread_name("dad-serve")
        .max_blocking_threads(4)
        .enable_all()
        .build()
}

fn bind(rt: &Runtime, at: SocketAddr, key: &'static str) -> Result<TcpListener, Fatal> {
    let listen = |e: std::io::Error| Fatal::Listen {
        key,
        why: e.to_string(),
    };
    let socket = std::net::TcpListener::bind(at).map_err(listen)?;
    socket.set_nonblocking(true).map_err(listen)?;
    let _inside = rt.enter();
    TcpListener::from_std(socket).map_err(listen)
}

fn port(l: &TcpListener) -> u16 {
    l.local_addr().map_or(0, |a| a.port())
}

/// **The service**, on the calling thread, until `halt`. See [the
/// crate](crate). Every stop is logged, a start that failed too: `fatal`
/// with why, then `stopped`.
pub(crate) fn serve(
    mut parts: Parts,
    settings: Settings,
    log: &Log,
    halt: &Halt,
    given: Given,
) -> Result<(), Fatal> {
    if let Some(layer) = parts.layer.take() {
        log.set_layer(layer);
    }
    log.event(
        Record::new(Level::Info, "start")
            .word("version", env!("CARGO_PKG_VERSION"))
            .u64("modules", parts.modules.len() as u64),
    );
    for record in log::settings_records(&settings) {
        log.event(record);
    }
    let mut router = None;
    let result = serving(parts, settings, log, halt, given, &mut router);
    if let Err(e) = &result {
        log.event(Record::new(Level::Error, "fatal").text("why", e.to_string()));
    }
    let record = Record::new(Level::Info, "stopped");
    let record = match router {
        Some(stopped) => {
            let stopped: dad_router::Stopped = stopped;
            let mut record = record
                .bool("router", true)
                .bool("writer", stopped.writer.is_some())
                .list("left");
            for name in stopped.left {
                record = record.text("", name);
            }
            record.end()
        }
        None => record.bool("router", false),
    };
    log.event(record);
    result
}

/// [`serve`] but its first and last lines; how the router stopped, where
/// it started, in `router`.
fn serving(
    mut parts: Parts,
    settings: Settings,
    log: &Log,
    halt: &Halt,
    given: Given,
    router: &mut Option<dad_router::Stopped>,
) -> Result<(), Fatal> {
    if given.sources.is_none() {
        sources::check(&settings)?;
    }
    let rt = runtime().map_err(|e| Fatal::Thread(e.to_string()))?;
    let api = bind(&rt, settings.listen.api, "listen.api")?;
    let metrics = bind(&rt, settings.listen.metrics, "listen.metrics")?;
    let events = match settings.listen.events {
        Some(at) => Some(bind(&rt, at, "listen.events")?),
        None => None,
    };
    let ports = (port(&api), port(&metrics));
    let listening = Record::new(Level::Info, "listening")
        .u64("api_port", u64::from(ports.0))
        .u64("metrics_port", u64::from(ports.1));
    log.event(match &events {
        Some(events) => listening.u64("events_port", u64::from(port(events))),
        None => listening,
    });
    if let Some(bound) = &given.bound {
        let _ = bound.send(ports);
    }
    if given.signals {
        signals::listen(&rt, halt, log).map_err(|e| Fatal::Thread(e.to_string()))?;
    }
    let ops = Arc::new(Ops::new(log.clone()));
    ops.know_venues(parts.modules.iter().map(|m| m.venue()).collect());
    ops.know_aliases(std::mem::take(&mut parts.aliases));
    if given.signals {
        let ops = ops.clone();
        let save = move || match ops.router() {
            Some(router) if router.save_snapshot() => "asked",
            Some(_) => "no_state_dir",
            None => "not_started",
        };
        signals::on_snapshot(&rt, log, save).map_err(|e| Fatal::Thread(e.to_string()))?;
    }
    let most = settings.listen.max_connections as usize;
    let servers = [
        rt.spawn(ops::serve(api, Port::Api, ops.clone(), halt.clone(), most)),
        rt.spawn(ops::serve(
            metrics,
            Port::Metrics,
            ops.clone(),
            halt.clone(),
            most,
        )),
    ];
    let events = events.map(|listener| {
        let venues = dad_router::chosen_names(&parts.modules, &settings.profile);
        let events = events::Events::new(venues, parts.build.take());
        parts.extras.parts.push(events::PART);
        parts.extras.observers.push(Box::new(events.clone()));
        let (ops, halt) = (ops.clone(), halt.clone());
        rt.spawn(events::watch(ops.clone(), events.clone(), halt.clone()));
        rt.spawn(events::serve(listener, events.clone(), ops, halt, most));
        events
    });
    let started = start(parts, settings, log, halt, given.sources, &rt, &ops);
    if let (Some(events), Some(router)) = (events, ops.router()) {
        let index = router.index().clone();
        events.started(router.ledger(), move |mint| {
            let known = index.mint(mint).map(|mint| index.mint_info(mint));
            known.and_then(|info| info.mint.ok()).map(|m| m.decimals)
        });
    }
    if let Ok(true) = started {
        rt.spawn(ops::watch_ready(ops.clone(), halt.clone()));
        halt.wait();
    }
    halt.halt();
    let _ = rt.block_on(async {
        tokio::time::timeout(PORTS_WAIT, async {
            for server in servers {
                let _ = server.await;
            }
        })
        .await
    });
    *router = ops.take().map(Router::stop);
    rt.shutdown_timeout(PORTS_WAIT);
    started.map(|_| ())
}

/// The sources and the router on them, kept in `ops`; `false` where
/// halted first.
fn start(
    parts: Parts,
    settings: Settings,
    log: &Log,
    halt: &Halt,
    given: Option<Sources>,
    rt: &Runtime,
    ops: &Ops,
) -> Result<bool, Fatal> {
    let sources = match given {
        Some(sources) => sources,
        None => match sources::build_for_modules(&settings, rt, halt, log, &parts.modules)? {
            Some(sources) => sources,
            None => return Ok(false),
        },
    };
    if let Some(watch) = sources.watch {
        ops.watch(watch);
    }
    let Parts {
        modules,
        mut extras,
        ..
    } = parts;
    extras.parts.push(log::PART);
    // A served quote needs the build's record (if configured), then the
    // log's, without waiting on a serving thread for either. A step names
    // its venue by its place among the modules the router keeps, which
    // leaves out an experimental one not turned on.
    let venues = dad_router::chosen_names(&modules, &settings.profile);
    let (count, feeds) = (venues.len(), sources.feeds.len());
    extras.chain_journal(Box::new(journal::Journal::new(log.clone(), venues)));
    let router = Router::start(
        modules,
        settings,
        sources.feeds,
        sources.reader,
        None,
        extras,
    )
    .map_err(Fatal::Start)?;
    log.attach(router.ledger().clone());
    log.event(
        Record::new(Level::Info, "started")
            .u64("modules", count as u64)
            .u64("feeds", feeds as u64),
    );
    ops.started(router);
    Ok(!halt.is_halted())
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::io::Read as _;
    use std::net::TcpStream;
    use std::sync::atomic::Ordering;
    use std::sync::mpsc;
    use std::time::Instant;

    use dad_source::{
        Abilities, Blockhash, Feed, Lane, PoolNote, Read, ReadError, Reader, Reading, ScanFilter,
    };
    use dad_testkit::accounts;
    use dad_testkit::deploy::{self, Deploy};
    use dad_testkit::feed::Script;
    use dad_testkit::{KIT_CURVE, KIT_VAULTS, KIT_WALK};
    use dad_venue::Address;

    use crate::log::tests::Gate;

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
        fn accounts<'a>(&'a self, keys: &'a [Address], _: Lane) -> Reading<'a, Vec<Read>> {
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
        fn block_writes<'a>(&'a self, _: u64) -> Reading<'a, Option<Vec<Address>>> {
            none()
        }
        fn scan<'a>(&'a self, _: &'a ScanFilter) -> Reading<'a, Vec<Address>> {
            none()
        }
        fn pools_of<'a>(&'a self, _: &'a Address) -> Reading<'a, Option<Vec<PoolNote>>> {
            none()
        }
        fn blockhash<'a>(&'a self) -> Reading<'a, Blockhash> {
            none()
        }
        fn priority_fees<'a>(&'a self, _: &'a [Address]) -> Reading<'a, Vec<u64>> {
            none()
        }
    }

    const CLOCK: Address = Address::from_str_const("SysvarC1ock11111111111111111111111111111111");

    /// The `Clock` sysvar's account, which every router subscribes to.
    fn clock() -> dad_venue::Account {
        accounts::account(
            Address::from_str_const("Sysvar1111111111111111111111111111111111111"),
            vec![0; 40],
            1_169_280,
        )
    }

    const RENT: Address = Address::from_str_const("SysvarRent111111111111111111111111111111111");

    /// The `Rent` sysvar's account at mainnet's rate, which every router
    /// subscribes to: without one, readiness is red `rent_unreadable`.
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

    fn kit() -> Vec<Module> {
        vec![
            Module::new(&KIT_CURVE),
            Module::new(&KIT_VAULTS),
            Module::new(&KIT_WALK),
        ]
    }

    /// Settings on loopback ports of the system's choosing, the kit's
    /// build of the `swap` program accepted, and `env`.
    fn settings(env: &[(&str, &str)]) -> Settings {
        let build: String = deploy::build().iter().map(|b| format!("{b:02x}")).collect();
        let mut vars = vec![
            ("DAD_ROUTER_LISTEN_API", "127.0.0.1:0"),
            ("DAD_ROUTER_LISTEN_METRICS", "127.0.0.1:0"),
            ("DAD_ROUTER_SWAP_ACCEPT_BUILDS", build.as_str()),
            // Every request's record, which the tests read.
            ("DAD_ROUTER_LOG_QUOTES", "all"),
        ];
        vars.extend_from_slice(env);
        Settings::read("", vars).expect("settings")
    }

    /// A service running on its own thread.
    struct Running {
        halt: Halt,
        ports: (u16, u16),
        thread: std::thread::JoinHandle<Result<(), Fatal>>,
    }

    impl Running {
        fn stop(self) -> Result<(), Fatal> {
            self.halt.halt();
            self.thread.join().expect("the service's thread")
        }
    }

    fn start(settings: Settings, log: &Log, sources: Option<Sources>) -> Running {
        let halt = Halt::new();
        let (tx, rx) = mpsc::channel();
        let (log, h) = (log.clone(), halt.clone());
        let thread = std::thread::spawn(move || {
            let given = Given {
                sources,
                signals: false,
                bound: Some(tx),
            };
            serve(Parts::new(kit()), settings, &log, &h, given)
        });
        let ports = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("the ports are bound");
        Running {
            halt,
            ports,
            thread,
        }
    }

    /// What the made-up feed can do: the baseline, and transactions, which
    /// a full profile follows its vaults through.
    fn streams() -> Abilities {
        Abilities {
            transactions: true,
            ..Abilities::baseline()
        }
    }

    fn made(feed: Script) -> Sources {
        Sources {
            feeds: vec![Box::new(feed) as Box<dyn Feed>],
            reader: Arc::new(NoNode),
            watch: None,
        }
    }

    /// A request to `port`: its status and its body.
    fn get(port: u16, method: &str, path: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("the port");
        let ask = format!("{method} {path} HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n");
        stream.write_all(ask.as_bytes()).expect("sent");
        let mut answer = String::new();
        stream.read_to_string(&mut answer).expect("answered");
        let status = answer[9..12].parse().expect("a status");
        let body = answer
            .split_once("\r\n\r\n")
            .map_or(String::new(), |(_, b)| b.to_string());
        (status, body)
    }

    /// `get` until `until` holds of its answer, 5 s at most.
    fn get_until(port: u16, path: &str, until: impl Fn(u16, &str) -> bool) -> (u16, String) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let (status, body) = get(port, "GET", path);
            if until(status, &body) || Instant::now() >= deadline {
                return (status, body);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// **`/health` is ok; `/ready` is 503 on both ports until the feed
    /// wrote the store, then 200 on both**, and `/metrics` says so.
    #[test]
    fn health_is_ok_and_ready_is_503_then_200_on_both_ports() {
        let gate = Gate::opened();
        let s = settings(&[]);
        let log = Log::start(&s, Box::new(gate.clone())).expect("the log");
        let feed = Script::new(streams())
            .silent(Duration::from_millis(2_000))
            .write(CLOCK, &clock(), 11)
            .write(RENT, &rent(), 11);
        let service = start(s, &log, Some(made(feed)));
        let (api, metrics) = service.ports;
        assert_eq!(get(api, "GET", "/health"), (200, "ok".to_string()));
        assert_eq!(get(api, "HEAD", "/health"), (200, String::new()));
        for port in [api, metrics] {
            // The router started, its feed not written yet, its deploy and
            // its venues' programs read from the node at its start: what a
            // router says before its feed wrote the store, not what the
            // service says while the router starts.
            let (status, body) = get_until(port, "/ready", |_, body| {
                body.contains("\"codes\":[\"store_cold\",\"clock_missing\",\"rent_unreadable\"]")
            });
            assert_eq!(status, 503, "{body}");
            assert!(
                body.starts_with("{\"ready\":false,\"reasons\":[\"store cold"),
                "{body}"
            );
            assert!(
                body.contains("\"codes\":[\"store_cold\",\"clock_missing\",\"rent_unreadable\"]"),
                "{body}"
            );
        }
        for port in [api, metrics] {
            let (status, body) = get_until(port, "/ready", |s, _| s == 200);
            assert_eq!(status, 200, "{body}");
            assert!(body.starts_with("{\"ready\":true,\"reasons\":[]"), "{body}");
            assert!(body.contains("\"codes\":[]"), "{body}");
        }
        let (status, text) = get(metrics, "GET", "/metrics");
        assert_eq!(status, 200);
        assert!(text.contains("\ndad_router_ready 1\n"), "{text}");
        assert!(text.contains("\ndad_router_ready_checks_total "), "{text}");
        let refused: u64 = text
            .split("\ndad_router_ready_refused_total ")
            .nth(1)
            .and_then(|t| t.lines().next())
            .and_then(|n| n.parse().ok())
            .expect("the probes answered 503");
        assert!(refused >= 2, "{text}");
        assert!(text.contains("dad_router_part_bound_bytes{part=\"log.ring\"} 8388608\n"));
        assert_eq!(get(api, "POST", "/health").0, 405);
        assert_eq!(get(metrics, "PUT", "/ready").0, 405);
        assert_eq!(get(metrics, "GET", "/health"), (404, String::new()));
        assert_eq!(
            get(api, "GET", "/nothing?x=1"),
            (
                404,
                "{\"error\":\"not_found\",\"reason\":\"no such route\"}".to_string()
            )
        );
        // The log says the change within a turn of its watch.
        let green = "\"event\":\"ready\",\"ready\":true,\"codes\":[]";
        let deadline = Instant::now() + Duration::from_secs(5);
        while !gate.lines().iter().any(|l| l.contains(green)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(service.stop().is_ok());
        log.stop();
        let lines = gate.lines().join("\n");
        for event in [
            "start",
            "settings",
            "listening",
            "started",
            "ready",
            "stopped",
        ] {
            assert!(
                lines.contains(&format!("\"event\":\"{event}\"")),
                "{event}: {lines}"
            );
        }
        assert!(lines.contains(green), "{lines}");
    }

    /// **The log's ring, end to end.** The log's output stuck, its ring
    /// fills; a request then waits 2 ms and is answered 503 `log_behind`,
    /// `/ready` warns `log_behind`; once the output moves, every answer
    /// that was served has its record, and none of those refused has one.
    #[test]
    fn a_full_ring_answers_a_request_503_after_two_ms_and_no_record_is_lost() {
        let gate = Gate::opened();
        let s = settings(&[]);
        let block = Record::new(Level::Info, "request").bytes();
        let log = Log::with(
            &s,
            Box::new(gate.clone()),
            log::RESERVE + 6 * block,
            log::WAIT,
        )
        .expect("the log");
        let feed = Script::new(streams())
            .write(CLOCK, &clock(), 11)
            .write(RENT, &rent(), 11);
        let service = start(s, &log, Some(made(feed)));
        let (api, metrics) = service.ports;
        get_until(metrics, "/ready", |s, _| s == 200);
        let mut served = 0;
        for _ in 0..3 {
            assert_eq!(get(api, "GET", "/nothing").0, 404);
            served += 1;
        }
        gate.close();
        // Taken by the writer, which waits on the output.
        assert_eq!(get(api, "GET", "/nothing").0, 404);
        served += 1;
        let deadline = Instant::now() + Duration::from_secs(5);
        while !gate.waiting.load(Ordering::Acquire) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        let (mut refused, mut waited) = (0, Duration::MAX);
        for _ in 0..20 {
            let asked = Instant::now();
            let (status, body) = get(api, "GET", "/nothing");
            match status {
                404 => served += 1,
                503 => {
                    refused += 1;
                    waited = waited.min(asked.elapsed());
                    assert_eq!(
                        body,
                        "{\"error\":\"not_ready\",\"reasons\":[\"log behind\"],\"codes\":[\"log_behind\"]}"
                    );
                }
                other => panic!("{other}: {body}"),
            }
        }
        assert!(refused > 0, "the ring never filled");
        assert!(waited >= Duration::from_millis(2), "{waited:?}");
        let (status, body) = get(metrics, "GET", "/ready");
        assert_eq!(status, 200, "{body}");
        let warned = body.split("\"warning_codes\":").nth(1).unwrap_or("");
        assert!(warned.contains("\"log_behind\""), "{body}");
        gate.open();
        assert!(service.stop().is_ok());
        log.stop();
        let lines = gate.lines();
        let records = lines
            .iter()
            .filter(|l| l.contains("\"event\":\"request\",\"status\":404,\"code\":\"not_found\""))
            .count();
        assert_eq!(records, served, "{refused} refused");
    }

    /// The sources the settings name, built: a node that answers, a feed
    /// that cannot be reached, asked again and logged, never by its
    /// address or its key; a halt ends the wait.
    #[test]
    fn a_feed_not_reached_is_asked_again_and_named_by_no_host_or_key() {
        let node = sources::tests::node();
        let closed = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let feed_at = closed.local_addr().expect("its address");
        drop(closed);
        let rpc = format!("http://{node}/keyinthepath0123");
        let feed = format!("http://{feed_at}");
        let s = settings(&[
            ("DAD_ROUTER_RPC_URL", &rpc),
            ("DAD_ROUTER_FEED_URL", &feed),
            ("DAD_ROUTER_FEED_TOKEN", "feedtoken0123456789"),
            ("DAD_ROUTER_RPC_CALLS_PER_SECOND", "100"),
        ]);
        let gate = Gate::opened();
        let log = Log::start(&s, Box::new(gate.clone())).expect("the log");
        let service = start(s, &log, None);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !gate
            .lines()
            .iter()
            .any(|l| l.contains("\"source\":\"feed\",\"attempt\":2"))
        {
            assert!(Instant::now() < deadline, "{:?}", gate.lines());
            std::thread::sleep(Duration::from_millis(20));
        }
        let (status, body) = get(service.ports.0, "GET", "/ready");
        assert_eq!(status, 503);
        assert!(body.contains("\"codes\":[\"store_cold\"]"), "{body}");
        let halted = Instant::now();
        assert!(service.stop().is_ok());
        assert!(
            halted.elapsed() < Duration::from_secs(5),
            "{:?}",
            halted.elapsed()
        );
        log.stop();
        let lines = gate.lines();
        assert!(lines
            .iter()
            .any(|l| l.contains("\"event\":\"source\",\"source\":\"node\"")));
        for line in &lines {
            for word in [
                "127.0.0.1",
                &node.port().to_string(),
                &feed_at.port().to_string(),
                "keyinthepath0123",
                "feedtoken0123456789",
            ] {
                assert!(!line.contains(word), "{word} in {line}");
            }
        }
    }

    #[test]
    fn a_port_that_cannot_be_bound_or_a_kind_not_linked_stops_the_start_named() {
        let taken = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let at = taken.local_addr().expect("its address").to_string();
        let s = settings(&[("DAD_ROUTER_LISTEN_METRICS", &at)]);
        let gate = Gate::opened();
        let log = Log::start(&s, Box::new(gate.clone())).expect("the log");
        let given = Given {
            sources: None,
            signals: false,
            bound: None,
        };
        let e = serve(Parts::new(kit()), s, &log, &Halt::new(), given).expect_err("refused");
        assert!(
            matches!(
                e,
                Fatal::Listen {
                    key: "listen.metrics",
                    ..
                }
            ),
            "{e}"
        );
        let s = settings(&[("DAD_ROUTER_FEED_KIND", "carrier-pigeon")]);
        let given = Given {
            sources: None,
            signals: false,
            bound: None,
        };
        let e = serve(Parts::new(kit()), s, &log, &Halt::new(), given).expect_err("refused");
        assert!(
            matches!(
                e,
                Fatal::Setting {
                    key: "feed.kind",
                    ..
                }
            ),
            "{e}"
        );
        log.stop();
        // Each start that failed says why, then that it stopped.
        let ends: Vec<String> = gate
            .lines()
            .into_iter()
            .filter(|l| l.contains("\"event\":\"fatal\"") || l.contains("\"event\":\"stopped\""))
            .collect();
        assert_eq!(ends.len(), 4, "{ends:?}");
        for pair in ends.chunks(2) {
            assert!(pair[0].contains("\"event\":\"fatal\""), "{pair:?}");
            assert!(
                pair[1].contains("\"event\":\"stopped\",\"router\":false"),
                "{pair:?}"
            );
        }
    }

    /// The line `refused` writes of the settings `text` and `env`.
    fn refusal(text: &str, env: &[(&str, &str)]) -> String {
        let e = Settings::read(text, env.iter().map(|(k, v)| (*k, *v))).expect_err("refused");
        let mut line = String::new();
        log::json(&refused(&e), &Scrub::default(), &mut line);
        line
    }

    /// **A settings line that does not read is named by its number and
    /// its shape, never repeated**: an address pasted under a section
    /// without its key, as a section, before any section, or as no
    /// setting at all; a value quoted in its error; an address's value.
    #[test]
    fn settings_that_do_not_read_are_one_line_with_no_address_or_key() {
        let url = "https://node-hidden.example/pathkeyMADEUP0123";
        let cases = [
            (
                format!("[rpc]\n{url}?x=1\n"),
                "\"line\":2,\"shape\":\"no_such_key\",\"section\":\"rpc\"",
            ),
            (
                format!("[{url}]\n"),
                "\"line\":1,\"shape\":\"not_a_section\"",
            ),
            (
                format!("{url}?a=b\n"),
                "\"line\":1,\"shape\":\"before_any_section\"",
            ),
            (
                format!("[rpc]\n{url}\n"),
                "\"line\":2,\"shape\":\"not_a_setting\"",
            ),
            (
                format!("[swap]\nprogram = {url}\n"),
                "\"line\":2,\"key\":\"swap.program\",\"why\":\"*** is not an address",
            ),
            (
                format!("[rpc]\nurl = {url} x\n"),
                "\"line\":2,\"key\":\"rpc.url\",\"why\":\"is not an address of the web",
            ),
        ];
        for (text, said) in &cases {
            let line = refusal(text, &[]);
            assert!(line.contains(said), "{said}: {line}");
            for word in ["node-hidden", "pathkey", "MADEUP"] {
                assert!(!line.contains(word), "{word} in {line}");
            }
        }
        let line = refusal("", &[("DAD_ROUTER_RPC_URL", "ftp://node-hidden.example/k")]);
        assert!(
            line.contains("\"variable\":\"DAD_ROUTER_RPC_URL\",\"key\":\"rpc.url\""),
            "{line}"
        );
        assert!(!line.contains("node-hidden"), "{line}");
        let line = refusal("[route]\nmax_steps = 9\n", &[]);
        assert!(line.contains("\"line\":2,\"key\":\"route.max_steps\",\"why\":\"is not a whole number from 1 to 4"), "{line}");
        let line = refusal("", &[("DAD_ROUTER_NO_SUCH", "x")]);
        assert!(
            line.contains("\"variable\":\"DAD_ROUTER_NO_SUCH\",\"shape\":\"no_such_variable\""),
            "{line}"
        );
    }
}
