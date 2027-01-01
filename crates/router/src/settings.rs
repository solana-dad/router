//! **The router's settings**: one file of `key = value` lines in sections,
//! each key overridden by a variable of the environment.
//!
//! ```text
//! # A comment.
//! [feed]
//! url = https://grpc.solana.dad
//!
//! [memory]
//! max_gb = 8
//! ```
//!
//! The file is read by the lines of this module: a section is `[name]` on
//! a line of its own, a setting `key = value`, its value the text after the
//! first `=` with the white space around it taken off; a line that is
//! empty or starts with `#` says nothing. Each key of [`KEYS`] can be
//! overridden by the variable `DAD_ROUTER_<SECTION>_<KEY>` in capitals
//! (`DAD_ROUTER_MEMORY_MAX_GB` for `max_gb` of `[memory]`), which wins over
//! the file; [`SETTINGS_FILE`] names the file. A key that is not one of
//! [`KEYS`], a section that is no section, a key set twice in the file, a
//! variable `DAD_ROUTER_*` that names no key and **a value that does not
//! read stop the start, named** ([`SettingsError`]): nothing falls back to
//! its default. A key the file and the environment leave out has its
//! default.
//!
//! Values: a number is decimal digits alone (no sign, no separator, no
//! unit); a switch is `on` or `off` (also `true`/`false`, `yes`/`no`,
//! `1`/`0`); a list is words separated by commas; `none` (or nothing after
//! the `=`) leaves a key that may be unset unset, but the memory's limit,
//! which an empty value does not unset. A token or a secret is never
//! shown: [`Settings::lines`], what the start prints, and every error
//! write `***`; of an address, a user and password before its host and
//! anything after its host are masked as well, where a provider may hold
//! a key; a value that is not text is never shown.
//!
//! What every key means, with its default, is `docs/settings.md`; each
//! constant that is not a setting is on its crate's page.

use std::ffi::OsString;
use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;

use dad_budget::{Limit, GIB};
use dad_venue::Address;

use crate::tasks::verify::hex;

/// The variable naming the settings file. Unset: no file, every key its
/// default or its variable.
pub const SETTINGS_FILE: &str = "DAD_ROUTER_SETTINGS";

/// What every variable of the router's settings starts with.
pub const PREFIX: &str = "DAD_ROUTER_";

/// The public endpoint the router reads the chain from by default: its
/// JSON-RPC, which answers with no token.
pub const DEFAULT_PROVIDER: &str = "https://solana.dad";

/// The gRPC endpoint of the same provider, the feed's default: it asks for
/// a token (`feed.token`).
pub const DEFAULT_FEED: &str = "https://grpc.solana.dad";

/// **One key**: its section, its name, and its default as the file would
/// write it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub section: &'static str,
    pub key: &'static str,
    pub default: &'static str,
}

const fn key(section: &'static str, key: &'static str, default: &'static str) -> Key {
    Key {
        section,
        key,
        default,
    }
}

/// **Every key there is**, in the order of `docs/settings.md` and of what
/// the start prints.
pub const KEYS: [Key; 70] = [
    key("feed", "kind", "yellowstone"),
    key("feed", "url", DEFAULT_FEED),
    key("feed", "token", "none"),
    key("feed", "standby_url", "none"),
    key("feed", "standby_token", "none"),
    key("feed", "max_keys", "none"),
    key("feed", "transactions", "none"),
    key("feed", "zstd", "off"),
    key("rpc", "url", DEFAULT_PROVIDER),
    key("rpc", "token", "none"),
    key("rpc", "token_in", "path"),
    key("rpc", "calls_per_second", "1"),
    key("rpc", "first_byte_ms", "6000"),
    key("rpc", "body_ms", "12000"),
    key("rpc", "market_lookup", "none"),
    key("rpc", "blocks", "none"),
    key("rpc", "block_stats", "none"),
    key("rpc", "program_scan", "none"),
    key("profile", "kind", "full"),
    key("profile", "venues", "all"),
    key("profile", "exclude_venues", "none"),
    key("profile", "experimental", "none"),
    key("profile", "mints", "none"),
    key("profile", "pools", "none"),
    key("profile", "reread_limit", "64"),
    key("memory", "max_gb", "none"),
    key("state", "dir", "none"),
    key("snapshot", "every_s", "300"),
    key("snapshot", "max_gb", "none"),
    key("directory", "max_gb", "2"),
    key("listen", "api", "127.0.0.1:4700"),
    key("listen", "metrics", "127.0.0.1:9104"),
    key("listen", "events", "none"),
    key("listen", "max_connections", "4096"),
    key(
        "swap",
        "program",
        "DADMMjfNnY6z8H9h9RfHZ9tfarBySsj4Yb65qLyKJDAD",
    ),
    key("swap", "accept_builds", "repository"),
    key("swap", "on_unverified", "stop"),
    key("route", "max_steps", "4"),
    key(
        "route",
        "hubs",
        "So11111111111111111111111111111111111111112,\
         EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v,\
         Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB,\
         J1toso1uCk3RLmjorhTtrVwY9HJ7X8V9yYac6Y7kGCPn,\
         mSoLzYCxHdYgdzU2g81QPfoGhUqx6sxu7vmfRBs4WmY",
    ),
    key("route", "split", "on"),
    key("route", "max_routes", "5"),
    key("route", "work", "1024"),
    key("route", "helpers", "0"),
    key("route", "between_busy", "on"),
    key("guard", "fee_bps", "1000"),
    key("guard", "impact_bps", "1000"),
    key("guard", "unknown_impact", "decline"),
    key("guard", "stopped_slots", "1500"),
    key("build", "read_wallet", "on"),
    key("build", "jit_routing", "off"),
    key("build", "jit_bins", "on"),
    key(
        "build",
        "tip_account",
        "96gYZGLnJYVFmbjzopPSU6QiEV5fGqZNyN9nmNhvrZU5",
    ),
    key("ticket", "secret", "none"),
    key("ticket", "ttl_s", "60"),
    key("request", "quote_ms", "2000"),
    key("request", "build_ms", "5000"),
    key("request", "cold_ms", "500"),
    key("request", "in_flight", "4096"),
    key("stream", "max", "1024"),
    key("stream", "per_connection", "16"),
    key("selfcheck", "sample", "16"),
    key("selfcheck", "kept_mib", "8"),
    key("selfcheck", "stop_on_red", "on"),
    key("verify", "on_unverified", "stop"),
    key("verify", "accept", "none"),
    key("verify", "accept_file", "none"),
    key("verify", "own_proof", "on"),
    key("log", "level", "info"),
    key("log", "quotes", "none"),
    key("log", "format", "json"),
];

/// **A secret**: a token or a key. Its `Debug` and every line the router
/// prints show `***`.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(text: impl Into<String>) -> Secret {
        Secret(text.into())
    }

    /// The secret itself, for the one call that sends it.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(***)")
    }
}

/// **The address of an endpoint**, `http://` or `https://`. Its `Debug`
/// masks its path and query, where a provider may hold a key.
#[derive(Clone, PartialEq, Eq)]
pub struct Endpoint(String);

impl Endpoint {
    /// The address itself, for the one call that opens it.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Endpoint({})", masked(&self.0))
    }
}

/// Where a provider's token goes on a read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenIn {
    /// The last segment of the address's path.
    Path,
    /// A header of the request.
    Header,
    /// A parameter of the address's query.
    Query,
}

/// What the router follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileKind {
    /// Every venue of the build, every pool the feed brings.
    Full,
    /// The venues and coins the profile names alone.
    Light,
}

/// The builds of a program the router accepts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Builds {
    /// The builds the repository lists.
    Repository,
    /// The repository's, and these, by the SHA-256 of their executable.
    These(Vec<[u8; 32]>),
}

/// What a build no list accepts does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnUnverified {
    /// Routes through it stop until it is proved.
    Stop,
    /// It is warned of, and routes go on.
    Warn,
}

/// What a route whose impact nothing measures does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnknownImpact {
    Decline,
    Serve,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    Error,
    Warn,
    Info,
    Debug,
}

/// Which quotes the log writes a record of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogQuotes {
    All,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {
    Json,
    Text,
}

/// `[feed]`: the stream of what the chain writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Feed {
    /// The source the shell builds (`yellowstone`): one of those it links,
    /// which it checks.
    pub kind: String,
    pub url: Endpoint,
    pub token: Option<Secret>,
    /// A second feed, followed for its slots alone while the first speaks.
    pub standby_url: Option<Endpoint>,
    pub standby_token: Option<Secret>,
    /// The most keys a subscription names; unset, what the provider says.
    pub max_keys: Option<u32>,
    /// Whether the feed streams transactions, stated for an endpoint that
    /// does not say; unset, what the provider says.
    pub transactions: Option<bool>,
    /// The feeds are asked to compress what they stream.
    pub zstd: bool,
}

/// `[rpc]`: the node the router reads from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rpc {
    pub url: Endpoint,
    pub token: Option<Secret>,
    pub token_in: TokenIn,
    pub calls_per_second: u32,
    pub first_byte_ms: u32,
    pub body_ms: u32,
    /// State support for `getMarket`, or ask `rpc.discover` when unset.
    pub market_lookup: Option<bool>,
    /// State support for `getBlock`, or ask `rpc.discover` when unset.
    pub blocks: Option<bool>,
    /// State support for `getBlockStats`, or ask `rpc.discover` when
    /// unset.
    pub block_stats: Option<bool>,
    /// State support for `getProgramAccounts`, or ask `rpc.discover` when
    /// unset.
    pub program_scan: Option<bool>,
}

/// `[profile]`: what the router follows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub kind: ProfileKind,
    /// The venues by any of their spellings; `None`: all.
    pub venues: Option<Vec<String>>,
    /// The venues left out, by any of their spellings.
    pub exclude_venues: Vec<String>,
    /// The experimental modules turned on, by any of their venues'
    /// spellings.
    pub experimental: Vec<String>,
    /// The light profile's chosen coins; the full profile's allowlist of
    /// mints (a pool is followed where both its mints are listed).
    pub mints: Vec<Address>,
    /// The full profile's allowlist of pools, by address.
    pub pools: Vec<Address>,
    /// Under the light profile, the most pools behind the gate one
    /// request reads.
    pub reread_limit: u32,
}

/// `[memory]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Memory {
    /// The most memory the process holds; `None`: no limit.
    pub max_gb: Option<Limit>,
}

/// `[state]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    /// The folder of the snapshot and the directory of pools; `None`:
    /// nothing kept on disk.
    pub dir: Option<PathBuf>,
}

/// `[snapshot]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// Seconds between two saves; 0: none but the one at shutdown.
    pub every_s: u32,
    /// The most bytes a snapshot writes (`max_gb`); `None`: no bound.
    pub max_bytes: Option<u64>,
}

/// `[directory]`: the pools noted on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Directory {
    /// The most bytes the directory keeps (`max_gb`).
    pub max_bytes: u64,
}

/// `[listen]`: where the service answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listen {
    pub api: SocketAddr,
    pub metrics: SocketAddr,
    /// Where the service streams its events; `None`: it keeps none.
    pub events: Option<SocketAddr>,
    /// The most connections open at once on each port: past it, one
    /// accepted is closed at once.
    pub max_connections: u32,
}

/// `[swap]`: the deploy of the `swap` program routes are built through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Swap {
    pub program: Address,
    pub accept_builds: Builds,
    pub on_unverified: OnUnverified,
}

/// `[route]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    pub max_steps: u8,
    /// The mints most routes cross, the first three the core ones.
    pub hubs: Vec<Address>,
    /// Whether a quote may be split over up to four routes, where the
    /// request does not say otherwise.
    pub split: bool,
    pub max_routes: u8,
    /// The pool quotes one ask may spend.
    pub work: u32,
    /// The threads that run ahead of an ask: none unless set; `None`
    /// (`auto`), uses the core table ([`crate::CREW_OF_CORES`]) and only
    /// runs ahead when the host has enough idle cores.
    pub helpers: Option<u8>,
    /// Whether the index keeps what each busy mint's pools with each
    /// neighbour pay, so that the look at every middle reads every middle
    /// between two busy mints; off, the hubs there.
    pub between_busy: bool,
}

/// `[guard]`: what a served trade is held to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Guard {
    pub fee_bps: u16,
    pub impact_bps: u16,
    pub unknown_impact: UnknownImpact,
    /// How long a stopped pool's last state is a reference.
    pub stopped_slots: u64,
}

impl Guard {
    /// **What a request that names no limit is held to**: these, each in
    /// place of the default ([`Limits::DEFAULT`]), for every quote, build
    /// and subscription that does not name its own.
    ///
    /// [`Limits::DEFAULT`]: dad_search::guard::Limits::DEFAULT
    pub fn limits(&self) -> dad_search::guard::Limits {
        dad_search::guard::Limits {
            fee_bps: self.fee_bps,
            impact_bps: self.impact_bps,
            unknown_impact: self.unknown_impact == UnknownImpact::Serve,
        }
    }
}

/// `[build]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Build {
    /// Whether a build reads the wallet's accounts it was not told of.
    pub read_wallet: bool,
    /// `off`, `auto` or `on`: whether a split is sent as one `JIT` group,
    /// where a request does not say (`jitRouting`), and whether a request
    /// may ask for it at all: `off` until the deploy runs a build with
    /// `JIT` (SPEC §4.6.1).
    pub jit_routing: dad_api::build::JitRouting,
    /// `on`, the default: a group may hold a pair of liquidity bins (`JIT`
    /// kernel 4) where the config's row lets the program set its minimum;
    /// `off` folds no split that names one.
    pub jit_bins: bool,
    pub tip_account: Option<Address>,
}

/// **The account a tip named only by its lamports goes to** where the
/// settings name none other: the first of the public tip accounts of the
/// block engine bundles are sent to, as the router has always tipped.
pub const PUBLIC_TIP_ACCOUNT: Address =
    Address::from_str_const("96gYZGLnJYVFmbjzopPSU6QiEV5fGqZNyN9nmNhvrZU5");

/// `[ticket]`: route tickets; none without a secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ticket {
    pub secret: Option<Secret>,
    pub ttl_s: u32,
}

/// `[request]`: deadlines and how many requests are in flight.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub quote_ms: u32,
    pub build_ms: u32,
    pub cold_ms: u32,
    pub in_flight: u32,
}

/// `[stream]`: the live quote streams.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stream {
    pub max: u32,
    pub per_connection: u32,
}

/// `[selfcheck]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelfCheck {
    /// One trade in this many is checked.
    pub sample: u32,
    /// The memory the states kept before trades take, in MiB: the bound
    /// of the ledger's part `index.before`.
    pub kept_mib: u64,
    /// Whether a venue the check finds wrong is held out of routes.
    pub stop_on_red: bool,
}

/// `[verify]`: the venues' programs as they run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verify {
    pub on_unverified: OnUnverified,
    /// More builds accepted beside those each module was proved on.
    pub accept: Vec<[u8; 32]>,
    /// A file of more builds accepted, read again while the router runs
    /// whenever what it holds changes.
    pub accept_file: Option<PathBuf>,
    /// Whether a venue held for a build no list names comes back once the
    /// router has proved it itself.
    pub own_proof: bool,
}

/// `[log]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Log {
    pub level: LogLevel,
    pub quotes: LogQuotes,
    pub format: LogFormat,
}

/// **The router's settings.** See [the module](self).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub feed: Feed,
    pub rpc: Rpc,
    pub profile: Profile,
    pub memory: Memory,
    pub state: State,
    pub snapshot: Snapshot,
    pub directory: Directory,
    pub listen: Listen,
    pub swap: Swap,
    pub route: Route,
    pub guard: Guard,
    pub build: Build,
    pub ticket: Ticket,
    pub request: Request,
    pub stream: Stream,
    pub selfcheck: SelfCheck,
    pub verify: Verify,
    pub log: Log,
}

/// The wrapped mint of SOL, USDC and USDT, the core hubs, then two staked
/// SOL mints.
const HUBS: [Address; 5] = [
    Address::from_str_const("So11111111111111111111111111111111111111112"),
    Address::from_str_const("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"),
    Address::from_str_const("Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB"),
    Address::from_str_const("J1toso1uCk3RLmjorhTtrVwY9HJ7X8V9yYac6Y7kGCPn"),
    Address::from_str_const("mSoLzYCxHdYgdzU2g81QPfoGhUqx6sxu7vmfRBs4WmY"),
];

impl Default for Settings {
    /// Every key at its default ([`KEYS`]).
    fn default() -> Settings {
        Settings {
            feed: Feed {
                kind: "yellowstone".to_string(),
                url: Endpoint(DEFAULT_FEED.to_string()),
                token: None,
                standby_url: None,
                standby_token: None,
                max_keys: None,
                transactions: None,
                zstd: false,
            },
            rpc: Rpc {
                url: Endpoint(DEFAULT_PROVIDER.to_string()),
                token: None,
                token_in: TokenIn::Path,
                calls_per_second: 1,
                first_byte_ms: 6_000,
                body_ms: 12_000,
                market_lookup: None,
                blocks: None,
                block_stats: None,
                program_scan: None,
            },
            profile: Profile {
                kind: ProfileKind::Full,
                venues: None,
                exclude_venues: Vec::new(),
                experimental: Vec::new(),
                mints: Vec::new(),
                pools: Vec::new(),
                reread_limit: 64,
            },
            memory: Memory { max_gb: None },
            state: State { dir: None },
            snapshot: Snapshot {
                every_s: 300,
                max_bytes: None,
            },
            directory: Directory { max_bytes: 2 * GIB },
            listen: Listen {
                api: SocketAddr::from(([127, 0, 0, 1], 4700)),
                metrics: SocketAddr::from(([127, 0, 0, 1], 9104)),
                events: None,
                max_connections: 4_096,
            },
            swap: Swap {
                program: Address::new_from_array(dad_wire::consts::PROGRAM_ID),
                accept_builds: Builds::Repository,
                on_unverified: OnUnverified::Stop,
            },
            route: Route {
                max_steps: 4,
                hubs: HUBS.to_vec(),
                split: true,
                max_routes: 5,
                work: 1_024,
                helpers: Some(0),
                between_busy: true,
            },
            guard: Guard {
                fee_bps: 1_000,
                impact_bps: 1_000,
                unknown_impact: UnknownImpact::Decline,
                stopped_slots: 1_500,
            },
            build: Build {
                read_wallet: true,
                jit_routing: dad_api::build::JitRouting::Off,
                jit_bins: true,
                tip_account: Some(PUBLIC_TIP_ACCOUNT),
            },
            ticket: Ticket {
                secret: None,
                ttl_s: dad_api::ticket::TTL_S as u32,
            },
            request: Request {
                quote_ms: 2_000,
                build_ms: 5_000,
                cold_ms: 500,
                in_flight: 4_096,
            },
            stream: Stream {
                max: 1_024,
                per_connection: 16,
            },
            selfcheck: SelfCheck {
                sample: 16,
                kept_mib: 8,
                stop_on_red: true,
            },
            verify: Verify {
                on_unverified: OnUnverified::Stop,
                accept: Vec::new(),
                accept_file: None,
                own_proof: true,
            },
            log: Log {
                level: LogLevel::Info,
                quotes: LogQuotes::None,
                format: LogFormat::Json,
            },
        }
    }
}

/// **Where a setting came from**, as an error names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// A line of the file.
    Line(usize),
    /// A variable of the environment.
    Variable(String),
    /// The file itself.
    File(PathBuf),
}

/// **A setting that stops the start**, named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsError {
    pub from: Place,
    /// `section.key` where there is one.
    pub key: Option<String>,
    /// What it holds, `***` for a secret.
    pub value: Option<String>,
    pub why: String,
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.from {
            Place::Line(n) => write!(f, "line {n} of the settings")?,
            Place::Variable(name) => write!(f, "{name}")?,
            Place::File(path) => write!(f, "the settings file {}", path.display())?,
        }
        if let (Some(key), Place::Line(_)) = (&self.key, &self.from) {
            write!(f, ", {key}")?;
        }
        if let Some(value) = &self.value {
            write!(f, " = {value:?}")?;
        }
        write!(f, ": {}; the router does not start", self.why)
    }
}

impl std::error::Error for SettingsError {}

/// The words a switch is written in.
fn switch(value: &str) -> Result<bool, String> {
    match value {
        "on" | "true" | "yes" | "1" => Ok(true),
        "off" | "false" | "no" | "0" => Ok(false),
        _ => Err("is not a switch: on or off (true/false, yes/no, 1/0)".to_string()),
    }
}

/// A number of decimal digits alone, from `least` to `most`.
fn number(value: &str, least: u64, most: u64) -> Result<u64, String> {
    let words = || format!("is not a whole number from {least} to {most}, in decimal digits alone");
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(words());
    }
    let mut n: u64 = 0;
    for b in value.bytes() {
        n = n
            .checked_mul(10)
            .and_then(|n| n.checked_add(u64::from(b - b'0')))
            .ok_or_else(words)?;
    }
    if n < least || n > most {
        return Err(words());
    }
    Ok(n)
}

fn small<T: TryFrom<u64>>(value: &str, least: u64, most: u64) -> Result<T, String> {
    let n = number(value, least, most)?;
    T::try_from(n).map_err(|_| format!("is past {most}"))
}

/// `none`, or nothing: unset.
fn unset(value: &str) -> bool {
    value.is_empty() || value == "none"
}

fn address(value: &str) -> Result<Address, String> {
    value
        .parse::<Address>()
        .map_err(|_| format!("{value:?} is not an address (32 bytes in base58)"))
}

fn addresses(value: &str) -> Result<Vec<Address>, String> {
    if unset(value) {
        return Ok(Vec::new());
    }
    let mut out: Vec<Address> = Vec::new();
    for word in value.split(',').map(str::trim) {
        let a = address(word)?;
        if out.contains(&a) {
            return Err(format!("names {word} twice"));
        }
        out.push(a);
    }
    Ok(out)
}

fn url(value: &str) -> Result<Endpoint, String> {
    let rest = value
        .strip_prefix("https://")
        .or_else(|| value.strip_prefix("http://"));
    match rest {
        Some(rest)
            if !rest.is_empty()
                && !rest.starts_with('/')
                && !rest.contains(char::is_whitespace) =>
        {
            Ok(Endpoint(value.to_string()))
        }
        _ => Err("is not an address of the web: http:// or https://, then a host".to_string()),
    }
}

fn secret(value: &str) -> Result<Option<Secret>, String> {
    if unset(value) {
        Ok(None)
    } else if value.contains(char::is_whitespace) {
        Err("holds white space".to_string())
    } else {
        Ok(Some(Secret::new(value)))
    }
}

fn hash(word: &str) -> Result<[u8; 32], String> {
    let bytes = word.as_bytes();
    let mut out = [0u8; 32];
    if bytes.len() != 64 {
        return Err(format!(
            "{word:?} is not a SHA-256 in 64 hexadecimal digits"
        ));
    }
    for (i, pair) in bytes.chunks(2).enumerate() {
        let digit = |b: u8| (b as char).to_digit(16);
        match (digit(pair[0]), digit(pair[1])) {
            (Some(hi), Some(lo)) => out[i] = (hi * 16 + lo) as u8,
            _ => {
                return Err(format!(
                    "{word:?} is not a SHA-256 in 64 hexadecimal digits"
                ))
            }
        }
    }
    Ok(out)
}

/// **The builds a file of accepted builds lists** (`verify.accept_file`):
/// one SHA-256 of an executable a line, in hexadecimal, with the white
/// space around it taken off; a line that is empty or starts with `#`
/// says nothing. A line that does not read is named by its number.
pub fn accepted_builds(text: &str) -> Result<Vec<[u8; 32]>, String> {
    let mut builds = Vec::new();
    for (at, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let build = hash(line).map_err(|why| format!("line {}: {why}", at + 1))?;
        if !builds.contains(&build) {
            builds.push(build);
        }
    }
    Ok(builds)
}

fn hashes(value: &str) -> Result<Vec<[u8; 32]>, String> {
    if unset(value) {
        return Ok(Vec::new());
    }
    value.split(',').map(str::trim).map(hash).collect()
}

fn gib(name: &str, value: &str) -> Result<Limit, String> {
    Limit::parse(name, value).map_err(|e| match e {
        dad_budget::BudgetError::Limit { why, .. } => {
            format!("{}: a decimal number of GiB, at least 1", why.words())
        }
        other => other.to_string(),
    })
}

fn on_unverified(value: &str) -> Result<OnUnverified, String> {
    match value {
        "stop" => Ok(OnUnverified::Stop),
        "warn" => Ok(OnUnverified::Warn),
        _ => Err("is not stop or warn".to_string()),
    }
}

/// Where a URL's path or query may hold a key: shown as `***`.
/// An address as the router shows it: its scheme and host, a user and
/// password before the host as `***@`, anything after the host (a path, a
/// query, a fragment, text after a space) as `/***`. Text that is no
/// address is shown as far as its host would go, by the same rule.
fn masked(url: &str) -> String {
    let (scheme, rest) = match url.split_once("://") {
        Some((scheme, rest)) => (format!("{scheme}://"), rest),
        None => (String::new(), url),
    };
    let (authority, after) = match rest.find(['/', '?', '#']) {
        Some(at) => rest.split_at(at),
        None => (rest, ""),
    };
    let (user, host) = match authority.rfind('@') {
        Some(at) => ("***@", &authority[at + 1..]),
        None => ("", authority),
    };
    let (host, beside) = match host.find(char::is_whitespace) {
        Some(at) => (&host[..at], true),
        None => (host, false),
    };
    let after = if beside || !(after.is_empty() || after == "/") {
        "/***"
    } else {
        ""
    };
    format!("{scheme}{user}{host}{after}")
}

fn listed<T>(items: &[T], each: impl Fn(&T) -> String) -> String {
    if items.is_empty() {
        "none".to_string()
    } else {
        items.iter().map(each).collect::<Vec<_>>().join(",")
    }
}

impl Settings {
    /// **Settings of `text`, a file's lines, with `env`'s variables over
    /// them**: each `DAD_ROUTER_*` variable but [`SETTINGS_FILE`] must name
    /// a key; others are not read.
    pub fn read<I, K, V>(text: &str, env: I) -> Result<Settings, SettingsError>
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: AsRef<str>,
    {
        let mut s = Settings::default();
        let mut seen: Vec<(&'static str, &'static str)> = Vec::new();
        let mut section: Option<&'static str> = None;
        for (i, raw) in text.lines().enumerate() {
            let n = i + 1;
            let line = raw.trim();
            let fail = |key: Option<String>, value: Option<String>, why: String| SettingsError {
                from: Place::Line(n),
                key,
                value,
                why,
            };
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                let name = name.trim();
                section = KEYS.iter().find(|k| k.section == name).map(|k| k.section);
                if section.is_none() {
                    return Err(fail(None, None, format!("[{name}] is no section")));
                }
                continue;
            }
            let Some((k, value)) = line.split_once('=') else {
                return Err(fail(
                    None,
                    None,
                    format!("{line:?} is neither a [section] nor key = value"),
                ));
            };
            let (k, value) = (k.trim(), value.trim());
            let Some(sec) = section else {
                return Err(fail(None, None, format!("{k} is set before any [section]")));
            };
            let Some(found) = KEYS.iter().find(|x| x.section == sec && x.key == k) else {
                return Err(fail(None, None, format!("[{sec}] has no key {k}")));
            };
            let name = format!("{sec}.{k}");
            if seen.contains(&(found.section, found.key)) {
                return Err(fail(Some(name), None, "is set twice".to_string()));
            }
            seen.push((found.section, found.key));
            s.set(found, &name, value)
                .map_err(|why| fail(Some(name.clone()), Some(shown_value(found, value)), why))?;
        }
        let mut vars: Vec<(String, String)> = env
            .into_iter()
            .filter(|(k, _)| k.as_ref().starts_with(PREFIX) && k.as_ref() != SETTINGS_FILE)
            .map(|(k, v)| (k.as_ref().to_string(), v.as_ref().to_string()))
            .collect();
        // In the order of the keys, whatever order the environment has.
        vars.sort();
        for (var, value) in vars {
            let fail = |key: Option<String>, value: Option<String>, why: String| SettingsError {
                from: Place::Variable(var.clone()),
                key,
                value,
                why,
            };
            let Some(found) = KEYS.iter().find(|k| variable(k) == var) else {
                return Err(fail(
                    None,
                    None,
                    "names no setting of the router (see docs/settings.md)".to_string(),
                ));
            };
            let name = format!("{}.{}", found.section, found.key);
            s.set(found, &var, value.trim())
                .map_err(|why| fail(Some(name.clone()), Some(shown_value(found, &value)), why))?;
        }
        Ok(s)
    }

    /// **The settings of this process**: the file [`SETTINGS_FILE`] names
    /// (none where it is unset), and the environment over it.
    pub fn load() -> Result<Settings, SettingsError> {
        let vars: Vec<(OsString, OsString)> = std::env::vars_os().collect();
        let file = vars
            .iter()
            .find(|(k, _)| k.as_os_str() == SETTINGS_FILE)
            .map(|(_, path)| PathBuf::from(path));
        let text = match file {
            None => String::new(),
            Some(path) => std::fs::read_to_string(&path).map_err(|e| SettingsError {
                from: Place::File(path),
                key: None,
                value: None,
                why: format!("cannot be read: {e}"),
            })?,
        };
        Settings::read_os(&text, vars)
    }

    /// [`Settings::read`], with the environment as the system gives it: a
    /// variable `DAD_ROUTER_*` whose value is not text stops the start,
    /// named, its value never shown.
    pub fn read_os<I>(text: &str, env: I) -> Result<Settings, SettingsError>
    where
        I: IntoIterator<Item = (OsString, OsString)>,
    {
        let mut vars = Vec::new();
        for (k, v) in env {
            let Some(k) = k.to_str().map(str::to_string) else {
                continue;
            };
            if !k.starts_with(PREFIX) {
                continue;
            }
            match v.into_string() {
                Ok(v) => vars.push((k, v)),
                Err(_) => {
                    return Err(SettingsError {
                        from: Place::Variable(k),
                        key: None,
                        value: None,
                        why: "is not text".to_string(),
                    })
                }
            }
        }
        Settings::read(text, vars)
    }

    /// Sets `k` to `value`, read as `name` says it (a key or a variable).
    fn set(&mut self, k: &Key, name: &str, value: &str) -> Result<(), String> {
        match (k.section, k.key) {
            ("feed", "kind") => {
                if value.is_empty()
                    || !value
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                {
                    return Err("is not the word of a kind of feed".to_string());
                }
                self.feed.kind = value.to_string();
            }
            ("feed", "url") => self.feed.url = url(value)?,
            ("feed", "token") => self.feed.token = secret(value)?,
            ("feed", "standby_url") => {
                self.feed.standby_url = if unset(value) {
                    None
                } else {
                    Some(url(value)?)
                }
            }
            ("feed", "standby_token") => self.feed.standby_token = secret(value)?,
            ("feed", "max_keys") => {
                self.feed.max_keys = if unset(value) {
                    None
                } else {
                    Some(small(value, 1, 1_000_000)?)
                }
            }
            ("feed", "transactions") => {
                self.feed.transactions = if unset(value) {
                    None
                } else {
                    Some(switch(value)?)
                }
            }
            ("feed", "zstd") => self.feed.zstd = switch(value)?,
            ("rpc", "url") => self.rpc.url = url(value)?,
            ("rpc", "token") => self.rpc.token = secret(value)?,
            ("rpc", "token_in") => {
                self.rpc.token_in = match value {
                    "path" => TokenIn::Path,
                    "header" => TokenIn::Header,
                    "query" => TokenIn::Query,
                    _ => return Err("is not path, header or query".to_string()),
                }
            }
            ("rpc", "calls_per_second") => self.rpc.calls_per_second = small(value, 1, 100_000)?,
            ("rpc", "first_byte_ms") => self.rpc.first_byte_ms = small(value, 1, 600_000)?,
            ("rpc", "body_ms") => self.rpc.body_ms = small(value, 1, 600_000)?,
            ("rpc", "market_lookup") => {
                self.rpc.market_lookup = if unset(value) {
                    None
                } else {
                    Some(switch(value)?)
                }
            }
            ("rpc", "blocks") => {
                self.rpc.blocks = if unset(value) {
                    None
                } else {
                    Some(switch(value)?)
                }
            }
            ("rpc", "block_stats") => {
                self.rpc.block_stats = if unset(value) {
                    None
                } else {
                    Some(switch(value)?)
                }
            }
            ("rpc", "program_scan") => {
                self.rpc.program_scan = if unset(value) {
                    None
                } else {
                    Some(switch(value)?)
                }
            }
            ("profile", "kind") => {
                self.profile.kind = match value {
                    "full" => ProfileKind::Full,
                    "light" => ProfileKind::Light,
                    _ => return Err("is not full or light".to_string()),
                }
            }
            ("profile", "venues") => {
                self.profile.venues = if value == "all" {
                    None
                } else {
                    let names: Vec<String> =
                        value.split(',').map(|w| w.trim().to_string()).collect();
                    if names.iter().any(String::is_empty) {
                        return Err("is not all, nor venues separated by commas".to_string());
                    }
                    Some(names)
                }
            }
            ("profile", "mints") => self.profile.mints = addresses(value)?,
            ("profile", "exclude_venues") => {
                self.profile.exclude_venues = if unset(value) {
                    Vec::new()
                } else {
                    let names: Vec<String> =
                        value.split(',').map(|w| w.trim().to_string()).collect();
                    if names.iter().any(String::is_empty) {
                        return Err("is not none, nor venues separated by commas".to_string());
                    }
                    names
                }
            }
            ("profile", "experimental") => {
                self.profile.experimental = if unset(value) {
                    Vec::new()
                } else {
                    let names: Vec<String> =
                        value.split(',').map(|w| w.trim().to_string()).collect();
                    if names.iter().any(String::is_empty) {
                        return Err("is not none, nor venues separated by commas".to_string());
                    }
                    names
                }
            }
            ("profile", "pools") => self.profile.pools = addresses(value)?,
            ("profile", "reread_limit") => self.profile.reread_limit = small(value, 1, 1_024)?,
            ("memory", "max_gb") => {
                if value.is_empty() {
                    return Err(
                        "is empty: the limit is left unset by leaving the key out, or by none"
                            .to_string(),
                    );
                }
                self.memory.max_gb = if unset(value) {
                    None
                } else {
                    Some(gib(name, value)?)
                }
            }
            ("state", "dir") => {
                self.state.dir = if unset(value) {
                    None
                } else {
                    Some(PathBuf::from(value))
                }
            }
            ("snapshot", "every_s") => self.snapshot.every_s = small(value, 0, 86_400)?,
            ("snapshot", "max_gb") => {
                self.snapshot.max_bytes = if unset(value) {
                    None
                } else {
                    Some(gib(name, value)?.bytes())
                }
            }
            ("directory", "max_gb") => self.directory.max_bytes = gib(name, value)?.bytes(),
            ("listen", "events") if unset(value) => self.listen.events = None,
            ("listen", "api" | "metrics" | "events") => {
                let at = value
                    .parse::<SocketAddr>()
                    .map_err(|_| "is not an address and a port (127.0.0.1:4700)".to_string())?;
                match k.key {
                    "api" => self.listen.api = at,
                    "metrics" => self.listen.metrics = at,
                    _ => self.listen.events = Some(at),
                }
            }
            ("listen", "max_connections") => {
                self.listen.max_connections = small(value, 1, 1_000_000)?
            }
            ("swap", "program") => self.swap.program = address(value)?,
            ("swap", "accept_builds") => {
                self.swap.accept_builds = if value == "repository" {
                    Builds::Repository
                } else {
                    let these = hashes(value)?;
                    if these.is_empty() {
                        return Err("is not repository, nor builds by their SHA-256".to_string());
                    }
                    Builds::These(these)
                }
            }
            ("swap", "on_unverified") => self.swap.on_unverified = on_unverified(value)?,
            ("route", "max_steps") => self.route.max_steps = small(value, 1, 4)?,
            ("route", "hubs") => self.route.hubs = addresses(value)?,
            ("route", "split") => self.route.split = switch(value)?,
            ("route", "between_busy") => self.route.between_busy = switch(value)?,
            ("route", "max_routes") => self.route.max_routes = small(value, 1, 16)?,
            ("route", "work") => self.route.work = small(value, 1, 1_000_000)?,
            ("route", "helpers") => {
                self.route.helpers = if value == "auto" {
                    None
                } else {
                    Some(small(value, 0, dad_index::HELPERS as u64)?)
                }
            }
            ("guard", "fee_bps") => self.guard.fee_bps = small(value, 0, 10_000)?,
            ("guard", "impact_bps") => self.guard.impact_bps = small(value, 0, 10_000)?,
            ("guard", "unknown_impact") => {
                self.guard.unknown_impact = match value {
                    "decline" => UnknownImpact::Decline,
                    "serve" => UnknownImpact::Serve,
                    _ => return Err("is not decline or serve".to_string()),
                }
            }
            ("guard", "stopped_slots") => self.guard.stopped_slots = number(value, 0, 1_000_000)?,
            ("build", "read_wallet") => self.build.read_wallet = switch(value)?,
            ("build", "jit_bins") => self.build.jit_bins = switch(value)?,
            ("build", "jit_routing") => {
                self.build.jit_routing = dad_api::build::JitRouting::of(value)
                    .ok_or_else(|| "is not off, auto or on".to_string())?
            }
            ("build", "tip_account") => {
                self.build.tip_account = if unset(value) {
                    None
                } else {
                    Some(address(value)?)
                }
            }
            ("ticket", "secret") => {
                let secret = secret(value)?;
                if secret.as_ref().is_some_and(|s| s.expose().len() < 32) {
                    return Err("is shorter than 32 characters".to_string());
                }
                self.ticket.secret = secret;
            }
            ("ticket", "ttl_s") => self.ticket.ttl_s = small(value, 1, 86_400)?,
            ("request", "quote_ms") => self.request.quote_ms = small(value, 1, 600_000)?,
            ("request", "build_ms") => self.request.build_ms = small(value, 1, 600_000)?,
            ("request", "cold_ms") => self.request.cold_ms = small(value, 0, 600_000)?,
            ("request", "in_flight") => self.request.in_flight = small(value, 1, 1_000_000)?,
            ("stream", "max") => self.stream.max = small(value, 0, 1_000_000)?,
            ("stream", "per_connection") => {
                self.stream.per_connection = small(value, 0, 1_000_000)?
            }
            ("selfcheck", "sample") => self.selfcheck.sample = small(value, 1, 1_000_000)?,
            ("selfcheck", "kept_mib") => self.selfcheck.kept_mib = small(value, 1, 65_536)?,
            ("selfcheck", "stop_on_red") => self.selfcheck.stop_on_red = switch(value)?,
            ("verify", "on_unverified") => self.verify.on_unverified = on_unverified(value)?,
            ("verify", "accept") => self.verify.accept = hashes(value)?,
            ("verify", "own_proof") => self.verify.own_proof = switch(value)?,
            ("verify", "accept_file") => {
                self.verify.accept_file = if unset(value) {
                    None
                } else {
                    Some(PathBuf::from(value))
                }
            }
            ("log", "level") => {
                self.log.level = match value {
                    "error" => LogLevel::Error,
                    "warn" => LogLevel::Warn,
                    "info" => LogLevel::Info,
                    "debug" => LogLevel::Debug,
                    _ => return Err("is not error, warn, info or debug".to_string()),
                }
            }
            ("log", "quotes") => {
                self.log.quotes = match value {
                    "all" => LogQuotes::All,
                    "none" => LogQuotes::None,
                    _ => return Err("is not all or none".to_string()),
                }
            }
            ("log", "format") => {
                self.log.format = match value {
                    "json" => LogFormat::Json,
                    "text" => LogFormat::Text,
                    _ => return Err("is not json or text".to_string()),
                }
            }
            _ => return Err("is a key this router does not read".to_string()),
        }
        Ok(())
    }

    /// **What `k` holds**, as the file would write it; a secret as `***`,
    /// the path and query of an address masked.
    pub fn shown(&self, k: &Key) -> String {
        let secret = |s: &Option<Secret>| match s {
            Some(_) => "***".to_string(),
            None => "none".to_string(),
        };
        let gib = |bytes: u64| {
            let whole = bytes / GIB;
            let rest = bytes % GIB;
            if rest == 0 {
                whole.to_string()
            } else {
                // Nine digits: a GiB is under a byte past them.
                let frac = format!("{:09}", u128::from(rest) * 1_000_000_000 / u128::from(GIB));
                format!("{whole}.{}", frac.trim_end_matches('0'))
            }
        };
        let switch = |b: bool| if b { "on" } else { "off" }.to_string();
        let unverified = |o: OnUnverified| match o {
            OnUnverified::Stop => "stop",
            OnUnverified::Warn => "warn",
        };
        match (k.section, k.key) {
            ("feed", "kind") => self.feed.kind.clone(),
            ("feed", "url") => masked(self.feed.url.as_str()),
            ("feed", "token") => secret(&self.feed.token),
            ("feed", "standby_url") => self
                .feed
                .standby_url
                .as_ref()
                .map_or("none".into(), |u| masked(u.as_str())),
            ("feed", "standby_token") => secret(&self.feed.standby_token),
            ("feed", "max_keys") => self.feed.max_keys.map_or("none".into(), |n| n.to_string()),
            ("feed", "transactions") => self
                .feed
                .transactions
                .map_or("none".into(), |on| on.to_string()),
            ("feed", "zstd") => switch(self.feed.zstd),
            ("rpc", "url") => masked(self.rpc.url.as_str()),
            ("rpc", "token") => secret(&self.rpc.token),
            ("rpc", "token_in") => match self.rpc.token_in {
                TokenIn::Path => "path",
                TokenIn::Header => "header",
                TokenIn::Query => "query",
            }
            .to_string(),
            ("rpc", "calls_per_second") => self.rpc.calls_per_second.to_string(),
            ("rpc", "first_byte_ms") => self.rpc.first_byte_ms.to_string(),
            ("rpc", "body_ms") => self.rpc.body_ms.to_string(),
            ("rpc", "market_lookup") => self
                .rpc
                .market_lookup
                .map_or_else(|| "none".to_string(), |b| b.to_string()),
            ("rpc", "blocks") => self
                .rpc
                .blocks
                .map_or_else(|| "none".to_string(), |b| b.to_string()),
            ("rpc", "block_stats") => self
                .rpc
                .block_stats
                .map_or_else(|| "none".to_string(), |b| b.to_string()),
            ("rpc", "program_scan") => self
                .rpc
                .program_scan
                .map_or_else(|| "none".to_string(), |b| b.to_string()),
            ("profile", "kind") => match self.profile.kind {
                ProfileKind::Full => "full",
                ProfileKind::Light => "light",
            }
            .to_string(),
            ("profile", "venues") => self
                .profile
                .venues
                .as_ref()
                .map_or("all".into(), |v| v.join(",")),
            ("profile", "mints") => listed(&self.profile.mints, Address::to_string),
            ("profile", "exclude_venues") => listed(&self.profile.exclude_venues, String::clone),
            ("profile", "experimental") => listed(&self.profile.experimental, String::clone),
            ("profile", "pools") => listed(&self.profile.pools, Address::to_string),
            ("profile", "reread_limit") => self.profile.reread_limit.to_string(),
            ("memory", "max_gb") => self.memory.max_gb.map_or("none".into(), |l| gib(l.bytes())),
            ("state", "dir") => self
                .state
                .dir
                .as_ref()
                .map_or("none".into(), |d| d.display().to_string()),
            ("snapshot", "every_s") => self.snapshot.every_s.to_string(),
            ("snapshot", "max_gb") => self.snapshot.max_bytes.map_or("none".into(), gib),
            ("directory", "max_gb") => gib(self.directory.max_bytes),
            ("listen", "api") => self.listen.api.to_string(),
            ("listen", "metrics") => self.listen.metrics.to_string(),
            ("listen", "events") => (self.listen.events).map_or("none".into(), |a| a.to_string()),
            ("listen", "max_connections") => self.listen.max_connections.to_string(),
            ("swap", "program") => self.swap.program.to_string(),
            ("swap", "accept_builds") => match &self.swap.accept_builds {
                Builds::Repository => "repository".to_string(),
                Builds::These(these) => listed(these, hex),
            },
            ("swap", "on_unverified") => unverified(self.swap.on_unverified).to_string(),
            ("route", "max_steps") => self.route.max_steps.to_string(),
            ("route", "hubs") => listed(&self.route.hubs, Address::to_string),
            ("route", "split") => switch(self.route.split),
            ("route", "between_busy") => switch(self.route.between_busy),
            ("route", "max_routes") => self.route.max_routes.to_string(),
            ("route", "work") => self.route.work.to_string(),
            ("route", "helpers") => self.route.helpers.map_or("auto".into(), |n| n.to_string()),
            ("guard", "fee_bps") => self.guard.fee_bps.to_string(),
            ("guard", "impact_bps") => self.guard.impact_bps.to_string(),
            ("guard", "unknown_impact") => match self.guard.unknown_impact {
                UnknownImpact::Decline => "decline",
                UnknownImpact::Serve => "serve",
            }
            .to_string(),
            ("guard", "stopped_slots") => self.guard.stopped_slots.to_string(),
            ("build", "read_wallet") => switch(self.build.read_wallet),
            ("build", "jit_bins") => switch(self.build.jit_bins),
            ("build", "jit_routing") => match self.build.jit_routing {
                dad_api::build::JitRouting::Off => "off",
                dad_api::build::JitRouting::Auto => "auto",
                dad_api::build::JitRouting::On => "on",
            }
            .to_string(),
            ("build", "tip_account") => self
                .build
                .tip_account
                .map_or("none".into(), |a| a.to_string()),
            ("ticket", "secret") => secret(&self.ticket.secret),
            ("ticket", "ttl_s") => self.ticket.ttl_s.to_string(),
            ("request", "quote_ms") => self.request.quote_ms.to_string(),
            ("request", "build_ms") => self.request.build_ms.to_string(),
            ("request", "cold_ms") => self.request.cold_ms.to_string(),
            ("request", "in_flight") => self.request.in_flight.to_string(),
            ("stream", "max") => self.stream.max.to_string(),
            ("stream", "per_connection") => self.stream.per_connection.to_string(),
            ("selfcheck", "sample") => self.selfcheck.sample.to_string(),
            ("selfcheck", "kept_mib") => self.selfcheck.kept_mib.to_string(),
            ("selfcheck", "stop_on_red") => switch(self.selfcheck.stop_on_red),
            ("verify", "on_unverified") => unverified(self.verify.on_unverified).to_string(),
            ("verify", "accept") => listed(&self.verify.accept, hex),
            ("verify", "own_proof") => switch(self.verify.own_proof),
            ("verify", "accept_file") => self
                .verify
                .accept_file
                .as_ref()
                .map_or("none".into(), |f| f.display().to_string()),
            ("log", "level") => match self.log.level {
                LogLevel::Error => "error",
                LogLevel::Warn => "warn",
                LogLevel::Info => "info",
                LogLevel::Debug => "debug",
            }
            .to_string(),
            ("log", "quotes") => match self.log.quotes {
                LogQuotes::All => "all",
                LogQuotes::None => "none",
            }
            .to_string(),
            ("log", "format") => match self.log.format {
                LogFormat::Json => "json",
                LogFormat::Text => "text",
            }
            .to_string(),
            _ => String::new(),
        }
    }

    /// **The lines the start prints**: `section.key = value` for every key,
    /// in the order of [`KEYS`], secrets masked.
    pub fn lines(&self) -> Vec<String> {
        KEYS.iter()
            .map(|k| format!("{}.{} = {}", k.section, k.key, self.shown(k)))
            .collect()
    }
}

/// **The variable that overrides `k`**: `DAD_ROUTER_<SECTION>_<KEY>`.
pub fn variable(k: &Key) -> String {
    format!("{PREFIX}{}_{}", k.section, k.key).to_ascii_uppercase()
}

/// The keys whose value is a secret.
const SECRETS: [(&str, &str); 4] = [
    ("feed", "token"),
    ("feed", "standby_token"),
    ("rpc", "token"),
    ("ticket", "secret"),
];

/// The keys whose value is an address a provider may put a key in.
const ADDRESSES: [(&str, &str); 3] = [("feed", "url"), ("feed", "standby_url"), ("rpc", "url")];

/// A value as an error shows it: a secret's never, an address's masked.
fn shown_value(k: &Key, value: &str) -> String {
    if SECRETS.contains(&(k.section, k.key)) {
        "***".to_string()
    } else if ADDRESSES.contains(&(k.section, k.key)) {
        masked(value)
    } else {
        value.to_string()
    }
}
