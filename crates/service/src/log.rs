//! **The log**: one line a record, through a bounded ring and one thread.
//!
//! A [`Record`] is a fixed block: when it was made, its level, its event
//! (a word of a fixed list), the id of the request it is of where it is of
//! one, and up to [`FIELDS`] typed fields (numbers, switches, words,
//! addresses, text, and objects and lists of them). Whoever logs puts the
//! block into the ring; the thread `dad-log` takes the blocks out in their
//! order, writes each as one line (one JSON object, or text for a person,
//! `log.format`) and flushes. Nothing formats on the thread that logs.
//!
//! **The ring is bounded**, [`RING_BYTES`], a part of the router's ledger
//! of bytes (`log.ring`, [`PART`]) once the router has started:
//!
//! - **a request's record** ([`Log::request_async`]) is taken while the
//!   ring holds less than its bound less [`RESERVE`]. Full, the request
//!   waits [`WAIT`] for room, and is then refused ([`Behind`]): the caller
//!   answers it 503 `log_behind`, so that no answer is served without its
//!   record, and none is dropped. Readiness warns `log_behind` while one
//!   was refused within [`BEHIND_WARNS`], or while the ring is half full;
//! - **an event of the process** ([`Log::event`]: a start, a source that
//!   failed, a signal, a stop) may take the reserve, and waits
//!   [`EVENT_WAIT`] for room: a process whose output is stuck that long
//!   counts it lost (`log_lost_total`) rather than stop.
//!
//! A task of a runtime waits for room as a future ([`Log::request_async`],
//! [`Log::event_async`]): the thread that runs it serves others meanwhile.
//! The writer takes [`BATCH`] records at a time, and a batch is counted in
//! the ring until it is written: the log holds its bound at most, and the
//! text of one batch.
//!
//! **No line names a host or a key.** The settings are printed with every
//! provider's address as its scheme and `***`, and the listening
//! addresses as their ports ([`settings_records`]). What a provider
//! writes is never logged: a source's failure is a word of what kind it
//! was (`crate::sources::FAILURES`), and settings that do not read are
//! named by their line and shape, not repeated (`crate::refused`). Every
//! text a record carries is written all the same with each host, path,
//! query and user of the provider's addresses and each token and secret
//! of the settings replaced by `***` ([`Scrub`]). A request's record
//! carries no address of whoever asked.
//!
//! An event below the level of `log.level` is not kept. A request's
//! record is kept by `log.quotes` alone, whatever the level: with `all`
//! every one, with `none` none, and no request waits for the ring.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::io::Write;
use std::pin::pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dad_budget::{Bound, Ledger, PartId, PartSpec, Tier};
use dad_metrics::Report;
use dad_router::settings::{LogFormat, LogLevel, LogQuotes, KEYS};
use dad_router::Settings;
use dad_venue::Address;
use tokio::sync::Notify;

/// The bytes the ring holds at most.
pub const RING_BYTES: u64 = 8 << 20;

/// What of the ring only events may take: a request's record finds the
/// ring full this much before an event does.
pub const RESERVE: u64 = 256 << 10;

/// **How long a request waits for room** in a full ring before it is
/// refused, and answered 503 `log_behind`.
pub const WAIT: Duration = Duration::from_millis(2);

/// How long an event waits for room before it is counted lost.
pub const EVENT_WAIT: Duration = Duration::from_secs(1);

/// How long readiness warns `log_behind` after a request was refused.
pub const BEHIND_WARNS: Duration = Duration::from_secs(10);

/// The most a stop waits for the ring to be written.
pub const STOP_WAIT: Duration = Duration::from_secs(2);

/// The most records the writer takes out of the ring at once.
pub const BATCH: usize = 64;

/// The bytes of text the writer keeps its buffer at between batches.
pub const LINE_KEEP: usize = 64 << 10;

/// The most fields a record carries: past them, it is written with
/// `"cut":true`.
pub const FIELDS: usize = 64;

/// How deep objects and lists nest in a record.
pub const DEPTH: usize = 16;

/// **The ring's part of the ledger**: fixed, [`RING_BYTES`]. Forgetting
/// costs a request its answer: it waits, then is answered 503.
pub const PART: PartSpec = PartSpec {
    name: "log.ring",
    tier: Tier::Fixed,
    bound: Bound::Bytes(RING_BYTES),
};

/// The most a record's texts are written with: longer, they are cut.
const TEXT_MOST: usize = 1_024;

/// The shortest host, path piece or token the log looks for to mask: a
/// shorter one would mask words of the log's own.
const SCRUB_LEAST: usize = 3;

/// The shortest piece of a provider's path or query the log masks: the
/// words of a path (`rpc`, `api`, `v1`) are not keys.
const SCRUB_PIECE_LEAST: usize = 8;

/// **A record's level.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    Error,
    Warn,
    Info,
    Debug,
}

impl Level {
    pub fn word(self) -> &'static str {
        match self {
            Level::Error => "error",
            Level::Warn => "warn",
            Level::Info => "info",
            Level::Debug => "debug",
        }
    }

    fn of(level: LogLevel) -> Level {
        match level {
            LogLevel::Error => Level::Error,
            LogLevel::Warn => Level::Warn,
            LogLevel::Info => Level::Info,
            LogLevel::Debug => Level::Debug,
        }
    }
}

/// **A field's value.**
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    U64(u64),
    I64(i64),
    Bool(bool),
    /// A word of a fixed list (a code, a kind): written as a string.
    Word(&'static str),
    /// An address, in base58.
    Address(Address),
    /// Free text: written with every host and key masked, cut at 1 KiB.
    Text(Box<str>),
    /// Opens an object: the fields until its [`Value::End`] are its.
    Object,
    /// Opens a list: the values until its [`Value::End`] are its items,
    /// their names not written.
    List,
    /// Closes the last object or list opened.
    End,
}

/// **One record**: a fixed block. See [the module](self).
#[derive(Debug, Clone)]
pub struct Record {
    /// Milliseconds since 1970, when it was made.
    at_ms: u64,
    level: Level,
    event: &'static str,
    quote_id: Option<u64>,
    len: usize,
    cut: bool,
    fields: [(&'static str, Value); FIELDS],
}

impl Record {
    /// A record of `event`, made now.
    pub fn new(level: Level, event: &'static str) -> Record {
        let at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        Record {
            at_ms,
            level,
            event,
            quote_id: None,
            len: 0,
            cut: false,
            fields: std::array::from_fn(|_| ("", Value::End)),
        }
    }

    pub fn level(&self) -> Level {
        self.level
    }

    pub fn event(&self) -> &'static str {
        self.event
    }

    /// The id of the request it is of.
    pub fn id(&self) -> Option<u64> {
        self.quote_id
    }

    /// The request it is of: written `quoteId`, 16 hexadecimal digits.
    pub fn quote_id(mut self, id: u64) -> Record {
        self.quote_id = Some(id);
        self
    }

    /// `key` = `value`. Past [`FIELDS`], the record is written cut.
    pub fn with(mut self, key: &'static str, value: Value) -> Record {
        self.push(key, value);
        self
    }

    /// Adds a field without moving the fixed record.
    pub(crate) fn push(&mut self, key: &'static str, value: Value) {
        match self.fields.get_mut(self.len) {
            Some(slot) => {
                *slot = (key, value);
                self.len += 1;
            }
            None => self.cut = true,
        }
    }

    pub fn u64(self, key: &'static str, v: u64) -> Record {
        self.with(key, Value::U64(v))
    }

    pub fn i64(self, key: &'static str, v: i64) -> Record {
        self.with(key, Value::I64(v))
    }

    pub fn bool(self, key: &'static str, v: bool) -> Record {
        self.with(key, Value::Bool(v))
    }

    pub fn word(self, key: &'static str, v: &'static str) -> Record {
        self.with(key, Value::Word(v))
    }

    pub fn address(self, key: &'static str, v: Address) -> Record {
        self.with(key, Value::Address(v))
    }

    pub fn text(self, key: &'static str, v: impl Into<String>) -> Record {
        self.with(key, Value::Text(v.into().into_boxed_str()))
    }

    /// Opens an object named `key`: close it with [`Record::end`].
    pub fn object(self, key: &'static str) -> Record {
        self.with(key, Value::Object)
    }

    /// Opens a list named `key`: close it with [`Record::end`].
    pub fn list(self, key: &'static str) -> Record {
        self.with(key, Value::List)
    }

    pub fn end(self) -> Record {
        self.with("", Value::End)
    }

    /// Its fields, in order.
    pub fn fields(&self) -> &[(&'static str, Value)] {
        &self.fields[..self.len]
    }

    /// What it holds in the ring: its block and its texts.
    pub(crate) fn bytes(&self) -> u64 {
        let texts: usize = self
            .fields()
            .iter()
            .map(|(_, v)| match v {
                Value::Text(t) => t.len(),
                _ => 0,
            })
            .sum();
        (size_of::<Record>() + texts) as u64
    }
}

/// **Why a request's record was not taken**: the ring stayed full for
/// [`WAIT`]. The request is answered 503 `log_behind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Behind;

/// **What no line shows**: the hosts, paths, queries and users of the
/// provider's addresses, the tokens and the secret of the settings, and
/// the hosts the service listens on, each written `***`.
#[derive(Debug, Clone, Default)]
pub struct Scrub {
    /// Longest first, so that a host is masked whole before a piece of it.
    needles: Vec<String>,
}

impl Scrub {
    /// What `settings` name that no line may show.
    pub fn of(settings: &Settings) -> Scrub {
        let mut scrub = Scrub::default();
        let urls = [
            Some(settings.feed.url.as_str()),
            settings.feed.standby_url.as_ref().map(|u| u.as_str()),
            Some(settings.rpc.url.as_str()),
        ];
        for url in urls.into_iter().flatten() {
            scrub.url(url);
        }
        let secrets = [
            &settings.feed.token,
            &settings.feed.standby_token,
            &settings.rpc.token,
            &settings.ticket.secret,
        ];
        for secret in secrets.into_iter().flatten() {
            scrub.add(secret.expose(), SCRUB_LEAST);
        }
        let listen = &settings.listen;
        for at in [listen.api, listen.metrics].iter().chain(&listen.events) {
            scrub.add(&at.ip().to_string(), SCRUB_LEAST);
        }
        scrub
            .needles
            .sort_by(|a, b| b.len().cmp(&a.len()).then(a.cmp(b)));
        scrub.needles.dedup();
        scrub
    }

    fn add(&mut self, needle: &str, least: usize) {
        if needle.len() >= least {
            self.needles.push(needle.to_string());
        }
    }

    /// The pieces of `url` a line may not show: the address whole, its
    /// user, its host with and without its port, and each piece of its
    /// path and query.
    fn url(&mut self, url: &str) {
        self.add(url, SCRUB_LEAST);
        let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
        let (authority, after) = match rest.find(['/', '?', '#']) {
            Some(at) => rest.split_at(at),
            None => (rest, ""),
        };
        let host_port = match authority.rsplit_once('@') {
            Some((user, host)) => {
                self.add(user, SCRUB_LEAST);
                host
            }
            None => authority,
        };
        self.add(host_port, SCRUB_LEAST);
        let host = if let Some(v6) = host_port.strip_prefix('[') {
            v6.split(']').next().unwrap_or(v6)
        } else {
            host_port.rsplit_once(':').map_or(host_port, |(h, _)| h)
        };
        self.add(host, SCRUB_LEAST);
        self.add(after, SCRUB_PIECE_LEAST);
        for piece in after.split(['/', '?', '&', '=', '#']) {
            self.add(piece, SCRUB_PIECE_LEAST);
        }
    }

    /// `text`, with each of what no line shows as `***`.
    pub fn clean(&self, text: &str) -> String {
        let mut out = text.to_string();
        for needle in &self.needles {
            if out.contains(needle.as_str()) {
                out = out.replace(needle.as_str(), "***");
            }
        }
        out
    }
}

/// **The settings as the log prints them**, one record a section: each key
/// with its value as [`Settings::shown`] writes it, but a provider's
/// address, written as its scheme and `***`, and a listening address,
/// written `***:` and its port. A token or a secret is `***` there
/// already.
pub fn settings_records(settings: &Settings) -> Vec<Record> {
    let mut out: Vec<Record> = Vec::new();
    let mut section = "";
    for k in KEYS.iter() {
        if k.section != section {
            section = k.section;
            out.push(Record::new(Level::Info, "settings").word("section", section));
        }
        let shown = settings.shown(k);
        let value = match (k.section, k.key) {
            ("feed", "url") | ("feed", "standby_url") | ("rpc", "url") => scheme_only(&shown),
            ("listen", "api" | "metrics" | "events") => match shown.rsplit_once(':') {
                Some((_, port)) => format!("***:{port}"),
                None => "***".to_string(),
            },
            _ => shown,
        };
        if let Some(last) = out.pop() {
            out.push(last.text(k.key, value));
        }
    }
    out
}

/// An address as its scheme and `***`; `none` as itself.
fn scheme_only(shown: &str) -> String {
    match shown.split_once("://") {
        Some((scheme, _)) => format!("{scheme}://***"),
        None if shown == "none" => shown.to_string(),
        None => "***".to_string(),
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the ring holds.
struct Held {
    records: VecDeque<Record>,
    /// The records in the ring and in the batch the writer took and has
    /// not written yet, and their bytes.
    entries: u32,
    bytes: u64,
    /// Stopped: nothing more is taken; what is held is still written.
    closed: bool,
    /// The writer has written the last of it and ended.
    done: bool,
    /// The router's ledger and the ring's part, once the router started.
    ledger: Option<(Arc<Ledger>, PartId)>,
}

/// The ring, its thread's settings and its counts.
struct Shared {
    held: Mutex<Held>,
    /// Woken as the writer has written a batch, for a thread that waits.
    room: Condvar,
    /// The same, for a task of a runtime that waits.
    room_async: Notify,
    /// Woken as records come in, and at the stop.
    work: Condvar,
    bound: u64,
    /// How long a request waits for room: [`WAIT`].
    wait: Duration,
    keep: Level,
    quotes: bool,
    format: LogFormat,
    scrub: Scrub,
    born: Instant,
    written: AtomicU64,
    behind: AtomicU64,
    /// When a request was last refused, in milliseconds since `born`, plus
    /// one; 0: never.
    behind_at: AtomicU64,
    lost: AtomicU64,
    failed: AtomicU64,
    /// Told of each record as it is written, when a build set one.
    layer: Mutex<Option<Arc<dyn Layer>>>,
}

/// What a record found in the ring.
enum Put {
    Taken,
    /// No room: the record is left where it was.
    Full,
    Closed,
}

/// **Told of each record the log writes**, on the log's thread, by its
/// event code ([`Record::event`]), before the line is written. The log
/// still writes its own line. A layer writes to its own output: it does
/// not call the log (it is running on the thread that frees the ring) and
/// it does not panic.
pub trait Layer: Send + Sync {
    fn record(&self, record: &Record);
}

/// **The log**: the ring and its thread. A clone is a handle to the same.
#[derive(Clone)]
pub struct Log {
    shared: Arc<Shared>,
    thread: Arc<Mutex<Option<JoinHandle<()>>>>,
}

impl Log {
    /// **The log of `settings`**, written to `out` by the thread `dad-log`,
    /// with a ring of [`RING_BYTES`].
    pub fn start(settings: &Settings, out: Box<dyn Write + Send>) -> std::io::Result<Log> {
        Log::with(settings, out, RING_BYTES, WAIT)
    }

    /// [`Log::start`], with a ring of `bound` bytes and a request's wait
    /// of `wait`: a ring other than the service's, for a program that
    /// embeds it, or a test.
    pub fn with(
        settings: &Settings,
        out: Box<dyn Write + Send>,
        bound: u64,
        wait: Duration,
    ) -> std::io::Result<Log> {
        let shared = Arc::new(Shared {
            held: Mutex::new(Held {
                records: VecDeque::new(),
                entries: 0,
                bytes: 0,
                closed: false,
                done: false,
                ledger: None,
            }),
            room: Condvar::new(),
            room_async: Notify::new(),
            work: Condvar::new(),
            bound,
            wait,
            keep: Level::of(settings.log.level),
            quotes: settings.log.quotes == LogQuotes::All,
            format: settings.log.format,
            scrub: Scrub::of(settings),
            born: Instant::now(),
            written: AtomicU64::new(0),
            behind: AtomicU64::new(0),
            behind_at: AtomicU64::new(0),
            lost: AtomicU64::new(0),
            failed: AtomicU64::new(0),
            layer: Mutex::new(None),
        });
        let writer = shared.clone();
        let thread = std::thread::Builder::new()
            .name("dad-log".to_string())
            .spawn(move || write_all(&writer, out))?;
        Ok(Log {
            shared,
            thread: Arc::new(Mutex::new(Some(thread))),
        })
    }

    /// **`layer` is told of each record** this log writes from now on, on
    /// the log's thread. A later call replaces the one set before.
    pub fn set_layer(&self, layer: Box<dyn Layer>) {
        *lock(&self.shared.layer) = Some(Arc::from(layer));
    }

    /// **A request's record**, before its answer is sent, from a task of
    /// a runtime: taken, or, with the ring full for [`WAIT`], [`Behind`],
    /// and the request is answered 503 `log_behind`. The wait is a
    /// future: the thread that awaits it serves other requests meanwhile.
    /// Kept whatever `log.level` says; not kept, and taken at once, with
    /// `log.quotes = none`.
    pub async fn request_async(&self, record: Record) -> Result<(), Behind> {
        let s = &self.shared;
        if !s.quotes {
            return Ok(());
        }
        let most = s.bound.saturating_sub(RESERVE);
        if self.put_async(record, most, s.wait).await {
            return Ok(());
        }
        self.refused();
        Err(Behind)
    }

    /// [`Log::request_async`], from a thread that may wait.
    pub fn request(&self, record: Record) -> Result<(), Behind> {
        let s = &self.shared;
        if !s.quotes {
            return Ok(());
        }
        if self.put(record, s.bound.saturating_sub(RESERVE), s.wait) {
            return Ok(());
        }
        self.refused();
        Err(Behind)
    }

    /// **A quote's record, taken at once or [`Behind`]**: never waits, so
    /// a serving thread never blocks on the ring (the router waits for
    /// room itself, off that thread). Kept whatever `log.level` says; not
    /// kept, and taken, with `log.quotes = none`.
    pub(crate) fn request_now(&self, record: Record) -> Result<(), Behind> {
        let s = &self.shared;
        if !s.quotes {
            return Ok(());
        }
        let mut slot = Some(record);
        let put = self.offer(
            &mut lock(&s.held),
            &mut slot,
            s.bound.saturating_sub(RESERVE),
        );
        match put {
            Put::Taken => {
                s.work.notify_one();
                Ok(())
            }
            Put::Full | Put::Closed => Err(Behind),
        }
    }

    /// Whether no more than `room` bytes are left for requests' records:
    /// the room the ring keeps for served quotes.
    pub(crate) fn within(&self, room: u64) -> bool {
        let s = &self.shared;
        s.quotes && lock(&s.held).bytes.saturating_add(room) >= s.bound.saturating_sub(RESERVE)
    }

    /// A request answered 503 `log_behind` by whoever waited for the
    /// ring: counted, and readiness warns.
    pub(crate) fn refused(&self) {
        let s = &self.shared;
        s.behind.fetch_add(1, Ordering::Relaxed);
        let at = u64::try_from(s.born.elapsed().as_millis()).unwrap_or(u64::MAX);
        s.behind_at.store(at.saturating_add(1), Ordering::Relaxed);
    }

    /// **An event of the process**, from a thread that may wait: taken,
    /// or, with the ring full for [`EVENT_WAIT`], counted lost. Not kept
    /// under the level of `log.level`.
    pub fn event(&self, record: Record) {
        let s = &self.shared;
        if record.level > s.keep {
            return;
        }
        if !self.put(record, s.bound, EVENT_WAIT) {
            s.lost.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// [`Log::event`], from a task of a runtime: the wait is a future.
    pub async fn event_async(&self, record: Record) {
        let s = &self.shared;
        if record.level > s.keep {
            return;
        }
        if !self.put_async(record, s.bound, EVENT_WAIT).await {
            s.lost.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// The record in `slot` into the ring, where it holds `most` bytes
    /// with it. A ring that holds nothing takes any record, so that one
    /// larger than the ring is not refused for ever.
    fn offer(&self, held: &mut Held, slot: &mut Option<Record>, most: u64) -> Put {
        if held.closed {
            return Put::Closed;
        }
        let cost = slot.as_ref().map_or(0, Record::bytes);
        if held.bytes != 0 && held.bytes.saturating_add(cost) > most {
            return Put::Full;
        }
        let Some(record) = slot.take() else {
            return Put::Taken;
        };
        held.entries = held.entries.saturating_add(1);
        held.bytes += cost;
        held.records.push_back(record);
        if let Some((ledger, part)) = &held.ledger {
            ledger.charge(*part, 1, cost);
        }
        Put::Taken
    }

    /// Puts `record`, waiting `wait` at most for room on this thread;
    /// whether it was taken.
    fn put(&self, record: Record, most: u64, wait: Duration) -> bool {
        let s = &self.shared;
        let until = Instant::now() + wait;
        let mut slot = Some(record);
        let mut held = lock(&s.held);
        loop {
            match self.offer(&mut held, &mut slot, most) {
                Put::Taken => {
                    drop(held);
                    s.work.notify_one();
                    return true;
                }
                Put::Closed => return false,
                Put::Full => {}
            }
            let now = Instant::now();
            if now >= until {
                return false;
            }
            held = s
                .room
                .wait_timeout(held, until - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Puts `record`, its wait for room, `wait` at most, a future; whether
    /// it was taken.
    async fn put_async(&self, record: Record, most: u64, wait: Duration) -> bool {
        let s = &self.shared;
        let until = tokio::time::Instant::now() + wait;
        let mut slot = Some(record);
        loop {
            let room = s.room_async.notified();
            let mut room = pin!(room);
            // Woken by any batch written from here on, awaited yet or not.
            room.as_mut().enable();
            let put = self.offer(&mut lock(&s.held), &mut slot, most);
            match put {
                Put::Taken => {
                    s.work.notify_one();
                    return true;
                }
                Put::Closed => return false,
                Put::Full => {}
            }
            if tokio::time::timeout_at(until, room).await.is_err() {
                return false;
            }
        }
    }

    /// **Counts the ring in `ledger`'s part `log.ring`** from now on, what
    /// it holds now included; nothing where the ledger declares no such
    /// part.
    pub fn attach(&self, ledger: Arc<Ledger>) {
        let Some(part) = ledger.part(PART.name) else {
            return;
        };
        let mut held = lock(&self.shared.held);
        ledger.charge(part, held.entries, held.bytes);
        held.ledger = Some((ledger, part));
    }

    /// Whether readiness warns `log_behind`: a request was refused within
    /// [`BEHIND_WARNS`], or the ring holds half its bound or more. With
    /// what it says.
    pub fn behind(&self) -> Option<String> {
        let s = &self.shared;
        let at = s.behind_at.load(Ordering::Relaxed);
        let now = u64::try_from(s.born.elapsed().as_millis()).unwrap_or(u64::MAX);
        let warns = u64::try_from(BEHIND_WARNS.as_millis()).unwrap_or(u64::MAX);
        let held = lock(&s.held).bytes;
        let refused = at > 0 && now.saturating_sub(at - 1) < warns;
        (refused || held >= s.bound / 2).then(|| {
            format!(
                "{} requests answered 503 since the start; the ring holds {held} of {} bytes",
                s.behind.load(Ordering::Relaxed),
                s.bound
            )
        })
    }

    /// Reports `log_records_total`, `log_behind_total`, `log_lost_total`,
    /// `log_failed_total`.
    pub fn report(&self, out: &mut dyn Report) {
        let s = &self.shared;
        out.counter(
            "log_records_total",
            "Records the log wrote.",
            &[],
            s.written.load(Ordering::Relaxed),
        );
        out.counter(
            "log_behind_total",
            "Requests answered 503 because the log's ring stayed full: none was served without its record.",
            &[],
            s.behind.load(Ordering::Relaxed),
        );
        out.counter(
            "log_lost_total",
            "Events of the process the log's ring did not take within a second.",
            &[],
            s.lost.load(Ordering::Relaxed),
        );
        out.counter(
            "log_failed_total",
            "Records whose line the output refused.",
            &[],
            s.failed.load(Ordering::Relaxed),
        );
    }

    /// **Stops the log**: nothing more is taken, what the ring holds is
    /// written, [`STOP_WAIT`] at most; a thread stuck in its output is left
    /// to end by itself.
    pub fn stop(&self) {
        let s = &self.shared;
        let until = Instant::now() + STOP_WAIT;
        let mut held = lock(&s.held);
        held.closed = true;
        s.work.notify_all();
        s.room.notify_all();
        s.room_async.notify_waiters();
        while !held.done {
            let now = Instant::now();
            if now >= until {
                return;
            }
            held = s
                .room
                .wait_timeout(held, until - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        drop(held);
        let thread = lock(&self.thread).take();
        if let Some(thread) = thread {
            let _ = thread.join();
        }
    }
}

/// The thread `dad-log`: takes [`BATCH`] records at most from the ring,
/// writes them, flushes, then frees their room, until stopped and empty.
/// A batch is counted in the ring until it is written: what the log holds
/// is its bound at most, and the text of one batch, whose buffer is given
/// back past [`LINE_KEEP`].
fn write_all(s: &Shared, mut out: Box<dyn Write + Send>) {
    let mut line = String::new();
    let mut batch: Vec<Record> = Vec::with_capacity(BATCH);
    loop {
        {
            let mut held = lock(&s.held);
            while held.records.is_empty() && !held.closed {
                held = s.work.wait(held).unwrap_or_else(PoisonError::into_inner);
            }
            if held.records.is_empty() {
                held.done = true;
                drop(held);
                s.room.notify_all();
                s.room_async.notify_waiters();
                return;
            }
            while batch.len() < BATCH {
                match held.records.pop_front() {
                    Some(record) => batch.push(record),
                    None => break,
                }
            }
        }
        let entries = u32::try_from(batch.len()).unwrap_or(u32::MAX);
        let bytes: u64 = batch.iter().map(Record::bytes).sum();
        let layer = lock(&s.layer).clone();
        if let Some(layer) = layer {
            for record in &batch {
                layer.record(record);
            }
        }
        line.clear();
        for record in &batch {
            match s.format {
                LogFormat::Json => json(record, &s.scrub, &mut line),
                LogFormat::Text => text(record, &s.scrub, &mut line),
            }
            line.push('\n');
        }
        batch.clear();
        match out.write_all(line.as_bytes()).and_then(|()| out.flush()) {
            Ok(()) => s.written.fetch_add(u64::from(entries), Ordering::Relaxed),
            Err(_) => s.failed.fetch_add(u64::from(entries), Ordering::Relaxed),
        };
        if line.capacity() > LINE_KEEP {
            line.clear();
            line.shrink_to(LINE_KEEP);
        }
        {
            let mut held = lock(&s.held);
            held.entries = held.entries.saturating_sub(entries);
            held.bytes = held.bytes.saturating_sub(bytes);
            if let Some((ledger, part)) = &held.ledger {
                ledger.credit(*part, entries, bytes);
            }
        }
        s.room.notify_all();
        s.room_async.notify_waiters();
    }
}

/// **A record as one JSON object**: `ts`, `level`, `event`, `quoteId`
/// where it has one, then its fields in order.
pub fn json(record: &Record, scrub: &Scrub, out: &mut String) {
    out.push_str("{\"ts\":\"");
    utc(record.at_ms, out);
    out.push_str("\",\"level\":\"");
    out.push_str(record.level.word());
    out.push_str("\",\"event\":");
    string(record.event, out);
    if let Some(id) = record.quote_id {
        let _ = write!(out, ",\"quoteId\":\"{id:016x}\"");
    }
    let mut nest = Nest::default();
    for (key, value) in record.fields() {
        nest.field(key, value, scrub, out, true);
    }
    nest.close_all(out);
    if record.cut {
        out.push_str(",\"cut\":true");
    }
    out.push('}');
}

/// **A record as text for a person**: the time, the level and the event,
/// then `key=value` a field, a nested value as JSON.
pub fn text(record: &Record, scrub: &Scrub, out: &mut String) {
    utc(record.at_ms, out);
    out.push(' ');
    out.push_str(record.level.word());
    out.push(' ');
    out.push_str(record.event);
    if let Some(id) = record.quote_id {
        let _ = write!(out, " quoteId={id:016x}");
    }
    let mut nest = Nest::default();
    for (key, value) in record.fields() {
        nest.field(key, value, scrub, out, false);
    }
    nest.close_all(out);
    if record.cut {
        out.push_str(" cut=true");
    }
}

/// Where a record's fields are: in which objects and lists, and whether
/// each has an item written yet. Depth 0 is the record itself.
#[derive(Default)]
struct Nest {
    depth: usize,
    /// For each depth past 0: a list.
    list: [bool; DEPTH + 1],
    /// For each depth past 0: an item written.
    some: [bool; DEPTH + 1],
    /// Opened past [`DEPTH`] and not written, to be closed unwritten.
    over: usize,
}

impl Nest {
    fn field(&mut self, key: &str, value: &Value, scrub: &Scrub, out: &mut String, json: bool) {
        if self.over > 0 {
            match value {
                Value::Object | Value::List => self.over += 1,
                Value::End => self.over -= 1,
                _ => {}
            }
            return;
        }
        if let Value::End = value {
            self.close(out);
            return;
        }
        if self.depth == 0 {
            if json {
                out.push(',');
                string(key, out);
                out.push(':');
            } else {
                out.push(' ');
                out.push_str(key);
                out.push('=');
            }
        } else {
            if self.some[self.depth] {
                out.push(',');
            }
            self.some[self.depth] = true;
            if !self.list[self.depth] {
                string(key, out);
                out.push(':');
            }
        }
        match value {
            Value::U64(v) => {
                let _ = write!(out, "{v}");
            }
            Value::I64(v) => {
                let _ = write!(out, "{v}");
            }
            Value::Bool(v) => out.push_str(if *v { "true" } else { "false" }),
            Value::Word(w) => string(w, out),
            Value::Address(a) => string(&a.to_string(), out),
            Value::Text(t) => {
                let clean = scrub.clean(t);
                string(cut(&clean, TEXT_MOST), out);
            }
            Value::Object | Value::List => {
                let list = matches!(value, Value::List);
                if self.depth == DEPTH {
                    // Too deep: written empty, its fields skipped.
                    out.push_str(if list { "[]" } else { "{}" });
                    self.over = 1;
                    return;
                }
                out.push(if list { '[' } else { '{' });
                self.depth += 1;
                self.list[self.depth] = list;
                self.some[self.depth] = false;
            }
            Value::End => {}
        }
    }

    fn close(&mut self, out: &mut String) {
        if self.depth == 0 {
            return;
        }
        out.push(if self.list[self.depth] { ']' } else { '}' });
        self.depth -= 1;
    }

    fn close_all(&mut self, out: &mut String) {
        while self.depth > 0 {
            self.close(out);
        }
    }
}

/// `text`'s first `most` bytes, at a character's boundary.
fn cut(text: &str, most: usize) -> &str {
    if text.len() <= most {
        return text;
    }
    let mut end = most;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// `text` as a JSON string.
fn string(text: &str, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// `ms` since 1970 as `YYYY-MM-DDTHH:MM:SS.mmmZ`.
pub fn utc(ms: u64, out: &mut String) {
    let secs = ms / 1_000;
    let days = secs / 86_400;
    let rest = secs % 86_400;
    let (year, month, day) = civil(days);
    let _ = write!(
        out,
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60,
        ms % 1_000
    );
}

/// The date of `days` since 1970-01-01, in the proleptic Gregorian
/// calendar: the year, the month (1 to 12), the day (1 to 31).
fn civil(days: u64) -> (u64, u64, u64) {
    // Days since 0000-03-01, in eras of 400 years of 146,097 days.
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The settings by default, every request's record kept: what these
    /// tests read.
    fn quoting() -> Settings {
        let mut settings = Settings::default();
        settings.log.quotes = LogQuotes::All;
        settings
    }

    use std::sync::atomic::AtomicBool;

    /// An output a test opens and closes: while closed, a write waits.
    #[derive(Clone, Default)]
    pub(crate) struct Gate {
        open: Arc<(Mutex<bool>, Condvar)>,
        pub lines: Arc<Mutex<String>>,
        /// A write is waiting on the gate.
        pub waiting: Arc<AtomicBool>,
    }

    impl Gate {
        pub fn closed() -> Gate {
            Gate::default()
        }

        pub fn opened() -> Gate {
            let gate = Gate::default();
            gate.open();
            gate
        }

        pub fn open(&self) {
            *lock(&self.open.0) = true;
            self.open.1.notify_all();
        }

        pub fn close(&self) {
            self.waiting.store(false, Ordering::Release);
            *lock(&self.open.0) = false;
        }

        pub fn lines(&self) -> Vec<String> {
            lock(&self.lines).lines().map(str::to_string).collect()
        }
    }

    impl Write for Gate {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let mut open = lock(&self.open.0);
            while !*open {
                self.waiting.store(true, Ordering::Release);
                open = self
                    .open
                    .1
                    .wait(open)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            lock(&self.lines).push_str(&String::from_utf8_lossy(buf));
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn record(n: u64) -> Record {
        Record::new(Level::Info, "request")
            .quote_id(n)
            .u64("status", 200)
            .word("code", "ok")
            .object("route")
            .list("steps")
            .object("")
            .u64("in", n)
            .u64("out", n + 1)
            .end()
            .end()
            .end()
    }

    /// Until `f` holds, 5 s at most.
    fn until(f: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !f() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(f(), "not within 5 s");
    }

    #[test]
    fn a_record_is_one_json_line_with_its_fields_in_order() {
        let mut line = String::new();
        let r = record(7)
            .text("why", "a \"quoted\"\nline")
            .bool("hit", true);
        json(&r, &Scrub::default(), &mut line);
        let tail = "\",\"level\":\"info\",\"event\":\"request\",\"quoteId\":\"0000000000000007\",\
            \"status\":200,\"code\":\"ok\",\"route\":{\"steps\":[{\"in\":7,\"out\":8}]},\
            \"why\":\"a \\\"quoted\\\"\\nline\",\"hit\":true}";
        assert!(line.ends_with(tail), "{line}");
        assert!(line.starts_with("{\"ts\":\""), "{line}");
    }

    #[test]
    fn a_record_past_its_fields_is_written_cut_and_an_open_value_closed() {
        let mut r = Record::new(Level::Warn, "x").object("o");
        for _ in 0..FIELDS {
            r = r.u64("n", 1);
        }
        let mut line = String::new();
        json(&r, &Scrub::default(), &mut line);
        assert!(line.ends_with(",\"n\":1},\"cut\":true}"), "{line}");
        assert_eq!(line.matches('{').count(), line.matches('}').count());
    }

    #[test]
    fn the_time_is_utc_to_the_millisecond() {
        let mut out = String::new();
        utc(0, &mut out);
        assert_eq!(out, "1970-01-01T00:00:00.000Z");
        out.clear();
        // 2000-02-29, a leap day of a year divisible by 400.
        utc(951_782_400_123, &mut out);
        assert_eq!(out, "2000-02-29T00:00:00.123Z");
        out.clear();
        utc(4_102_444_799_999, &mut out);
        assert_eq!(out, "2099-12-31T23:59:59.999Z");
    }

    /// **The ring.** The output stuck, the ring fills; a request
    /// then waits [`WAIT`] and is refused, never dropped in silence; the
    /// output open again, every record taken is written once, in order,
    /// with its fields.
    #[test]
    fn a_full_ring_makes_a_request_wait_two_ms_then_refuses_it_and_none_is_lost() {
        let gate = Gate::closed();
        let block = Record::new(Level::Info, "request").bytes();
        let log = Log::with(
            &quoting(),
            Box::new(gate.clone()),
            RESERVE + 8 * block,
            WAIT,
        )
        .expect("the log starts");
        // The first is taken by the writer, which waits on the gate: it is
        // still counted in the ring, until written.
        assert_eq!(log.request(record(0)), Ok(()));
        until(|| gate.waiting.load(Ordering::Acquire));
        let mut taken = vec![0u64];
        for n in 1..=7 {
            assert_eq!(log.request(record(n)), Ok(()), "record {n}");
            taken.push(n);
        }
        let asked = Instant::now();
        assert_eq!(log.request(record(8)), Err(Behind));
        let waited = asked.elapsed();
        assert!(waited >= Duration::from_millis(2), "{waited:?}");
        assert!(waited < WAIT * 50, "{waited:?}");
        assert!(log.behind().is_some());
        // An event takes the reserve.
        log.event(Record::new(Level::Info, "signal").word("signal", "SIGTERM"));
        gate.open();
        log.stop();
        let lines = gate.lines();
        let ids: Vec<u64> = lines
            .iter()
            .filter_map(|l| l.split("\"quoteId\":\"").nth(1))
            .map(|l| u64::from_str_radix(&l[..16], 16).expect("hex"))
            .collect();
        assert_eq!(ids, taken);
        assert!(lines.iter().all(|l| !l.contains("0000000000000008")));
        assert!(lines.iter().any(|l| l.contains("\"event\":\"signal\"")));
        for l in lines.iter().filter(|l| l.contains("quoteId")) {
            assert!(l.contains("\"route\":{\"steps\":[{\"in\":"), "{l}");
        }
        let mut text = dad_metrics::Text::new("dad_router_");
        log.report(&mut text);
        let text = text.finish().expect("the text");
        assert!(text.contains("dad_router_log_behind_total 1\n"), "{text}");
        assert!(text.contains("dad_router_log_records_total 9\n"), "{text}");
        assert!(text.contains("dad_router_log_lost_total 0\n"), "{text}");
    }

    /// The ids of the requests the lines of `gate` are records of.
    fn ids(gate: &Gate) -> Vec<u64> {
        gate.lines()
            .iter()
            .filter(|l| l.contains("\"steps\":[{\"in\":"))
            .filter_map(|l| l.split("\"quoteId\":\"").nth(1))
            .map(|l| u64::from_str_radix(&l[..16], 16).expect("hex"))
            .collect()
    }

    /// `n` requests from four threads; the ids each thread had taken.
    fn requests(log: &Log, n: u64) -> Vec<u64> {
        let threads: Vec<_> = (0..4u64)
            .map(|t| {
                let log = log.clone();
                std::thread::spawn(move || {
                    (0..n / 4)
                        .map(|i| t * (n / 4) + i)
                        .filter(|id| log.request(record(*id)).is_ok())
                        .collect::<Vec<u64>>()
                })
            })
            .collect();
        let mut taken: Vec<u64> = threads
            .into_iter()
            .flat_map(|t| t.join().expect("a thread"))
            .collect();
        taken.sort_unstable();
        taken
    }

    /// **10,000 requests, 10,000 records**, from four threads, each with
    /// its id and its fields, none twice. With a ring that fills, every
    /// request taken is written and every other was refused: none is
    /// written that was refused, none taken is missing.
    #[test]
    fn ten_thousand_requests_are_ten_thousand_records() {
        let block = record(0).bytes();
        let gate = Gate::opened();
        let log = Log::with(
            &quoting(),
            Box::new(gate.clone()),
            RESERVE + 10_001 * block,
            WAIT,
        )
        .expect("the log");
        let taken = requests(&log, 10_000);
        log.stop();
        assert_eq!(taken, (0..10_000).collect::<Vec<_>>());
        let mut written = ids(&gate);
        written.sort_unstable();
        assert_eq!(written, taken);

        let gate = Gate::opened();
        let log = Log::with(
            &quoting(),
            Box::new(gate.clone()),
            RESERVE + 16 * block,
            WAIT,
        )
        .expect("the log");
        let taken = requests(&log, 10_000);
        log.stop();
        let mut written = ids(&gate);
        written.sort_unstable();
        assert_eq!(written, taken);
        let mut text = dad_metrics::Text::new("dad_router_");
        log.report(&mut text);
        let refused = 10_000 - taken.len();
        assert!(
            text.finish()
                .expect("the text")
                .contains(&format!("dad_router_log_behind_total {refused}\n")),
            "{refused}"
        );
    }

    /// An event that finds the ring full waits a second, then is counted
    /// lost: the process goes on.
    #[test]
    fn an_event_waits_a_second_for_a_full_ring_then_is_counted_lost() {
        let gate = Gate::closed();
        let block = Record::new(Level::Info, "x").bytes();
        let log = Log::with(&quoting(), Box::new(gate.clone()), 4 * block, WAIT).expect("the log");
        log.event(Record::new(Level::Info, "x"));
        until(|| gate.waiting.load(Ordering::Acquire));
        for _ in 0..3 {
            log.event(Record::new(Level::Info, "x"));
        }
        let asked = Instant::now();
        log.event(Record::new(Level::Info, "lost"));
        let waited = asked.elapsed();
        assert!(waited >= Duration::from_secs(1), "{waited:?}");
        assert!(waited < Duration::from_secs(3), "{waited:?}");
        gate.open();
        log.stop();
        assert_eq!(gate.lines().len(), 4);
        let mut text = dad_metrics::Text::new("dad_router_");
        log.report(&mut text);
        let text = text.finish().expect("the text");
        assert!(text.contains("dad_router_log_lost_total 1\n"), "{text}");
    }

    #[test]
    fn the_ring_is_counted_in_its_part_of_the_ledger_once_attached() {
        let gate = Gate::closed();
        let log = Log::start(&quoting(), Box::new(gate.clone())).expect("the log");
        assert_eq!(log.request(record(0)), Ok(()));
        until(|| gate.waiting.load(Ordering::Acquire));
        assert_eq!(log.request(record(1)), Ok(()));
        let (ledger, _) = Ledger::new(None, &[PART]).expect("a ledger");
        let ledger = Arc::new(ledger);
        log.attach(ledger.clone());
        let part = |l: &Ledger| {
            let r = l.report();
            let p = r.part(PART.name).expect("declared");
            (p.entries, p.bytes)
        };
        // The one the writer holds, not written yet, and the one in the
        // ring.
        let one = record(2).bytes();
        assert_eq!(part(&ledger), (2, 2 * one));
        assert_eq!(log.request(record(2)), Ok(()));
        assert_eq!(part(&ledger), (3, 3 * one));
        gate.open();
        log.stop();
        assert_eq!(part(&ledger), (0, 0));
    }

    #[test]
    fn an_event_under_the_level_or_a_request_with_quotes_off_is_not_kept() {
        // A request's record is kept by `log.quotes` alone: at `warn`, an
        // event of `info` is not, a request's is.
        let text = "[log]\nlevel = warn\nquotes = all\n";
        let settings = Settings::read(text, Vec::<(String, String)>::new()).expect("settings");
        let gate = Gate::opened();
        let log = Log::start(&settings, Box::new(gate.clone())).expect("the log");
        log.event(Record::new(Level::Info, "kept_not"));
        log.event(Record::new(Level::Warn, "kept"));
        assert_eq!(log.request(record(1)), Ok(()));
        log.stop();
        let lines = gate.lines();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].contains("\"event\":\"kept\""));
        assert!(lines[1].contains("\"event\":\"request\""), "{lines:?}");

        let text = "[log]\nquotes = none\nformat = text\n";
        let settings = Settings::read(text, Vec::<(String, String)>::new()).expect("settings");
        let gate = Gate::opened();
        let log = Log::start(&settings, Box::new(gate.clone())).expect("the log");
        assert_eq!(log.request(record(1)), Ok(()));
        log.event(Record::new(Level::Info, "start").u64("modules", 3));
        log.stop();
        let lines = gate.lines();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].ends_with(" info start modules=3"), "{lines:?}");
    }

    /// No line shows a host, a path's key, a token or a listening host:
    /// not the settings as printed, not a text that carries them.
    #[test]
    fn no_line_names_a_host_or_a_key() {
        let host = "node-made-up.example";
        let key = "pathkey0123456789";
        let token = "feedtoken0123456789";
        let env = [
            (
                "DAD_ROUTER_RPC_URL",
                format!("https://{host}:8899/{key}?a=b"),
            ),
            ("DAD_ROUTER_FEED_URL", format!("http://grpc.{host}:10000")),
            ("DAD_ROUTER_FEED_TOKEN", token.to_string()),
            ("DAD_ROUTER_LISTEN_API", "0.0.0.0:4700".to_string()),
        ];
        let settings = Settings::read("", env).expect("settings");
        let gate = Gate::opened();
        let log = Log::start(&settings, Box::new(gate.clone())).expect("the log");
        for r in settings_records(&settings) {
            log.event(r);
        }
        log.event(Record::new(Level::Warn, "source_failed").text(
            "why",
            format!("grpc.{host}: not a name TLS can check; https://{host}:8899/{key} {token}"),
        ));
        log.stop();
        let lines = gate.lines();
        assert_eq!(lines.len(), 19, "{lines:?}");
        for line in &lines {
            for word in [host, key, token, "0.0.0.0", "127.0.0.1", "8899"] {
                assert!(!line.contains(word), "{word} in {line}");
            }
        }
        let all = lines.join("\n");
        assert!(all.contains("\"url\":\"https://***\""), "{all}");
        assert!(all.contains("\"url\":\"http://***\""), "{all}");
        assert!(all.contains("\"token\":\"***\""), "{all}");
        assert!(all.contains("\"api\":\"***:4700\""), "{all}");
        assert!(
            all.contains("\"why\":\"***: not a name TLS can check; https://***/*** ***\""),
            "{all}"
        );
    }

    /// **A layer is told of each record the log writes**, by its event
    /// code, and the line is written all the same. A record under the
    /// level is not one the log writes, and the layer is not told of it.
    #[test]
    fn a_layer_is_told_of_each_record_by_its_event_and_the_line_is_still_written() {
        struct Seen(Arc<Mutex<Vec<&'static str>>>);
        impl Layer for Seen {
            fn record(&self, record: &Record) {
                lock(&self.0).push(record.event());
            }
        }
        let gate = Gate::opened();
        let log = Log::with(&quoting(), Box::new(gate.clone()), RING_BYTES, WAIT).expect("the log");
        let seen = Arc::new(Mutex::new(Vec::new()));
        log.set_layer(Box::new(Seen(Arc::clone(&seen))));
        log.event(Record::new(Level::Debug, "under"));
        log.event(Record::new(Level::Info, "feed_lost"));
        log.stop();
        let events = lock(&seen).clone();
        assert_eq!(events, vec!["feed_lost"]);
        let lines = gate.lines();
        assert!(lines.iter().any(|l| l.contains("feed_lost")), "{lines:?}");
        assert!(lines.iter().all(|l| !l.contains("under")), "{lines:?}");
    }
}
