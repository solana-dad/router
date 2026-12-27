//! **The router's events**, for a program beside it that keeps or shows
//! them (the dashboard is one): a stream of lines on a port of its own,
//! off unless `listen.events` names it.
//!
//! `GET /events` answers `application/x-ndjson`, one JSON object a line,
//! until the reader goes:
//!
//! - `{"hello":{..}}`, once, first: the format's number, the run (a word
//!   that changes at every start) and every table with its columns, so
//!   that a reader needs no list of its own;
//! - `{"n":12,"at":1766666666123456,"rows":{"quotes":[{..}],"steps":[{..}]}}`:
//!   event 12 of the run, when it was made (Unix microseconds) and the rows
//!   it adds to each table. A column with no value is left out;
//! - `{"lost":{"from":3,"to":11}}`: these events were let go before this
//!   reader took them;
//! - `{"beat":{"n":12,"at":..}}`: nothing new for [`BEAT`]; the last event.
//!
//! It is asked by the port's address, or by a name with no dot: a name of a
//! site is refused.
//!
//! `GET /events?after=<run>:<n>` goes on after event `n`, where the run is
//! this one; else, and with no `after`, the stream begins at the oldest
//! event held.
//!
//! **Nothing waits for a reader.** An event is put in a ring of
//! [`RING_BYTES`], a part of the ledger, off the threads that answer
//! ([`dad_router::Observer`]); full, it lets its oldest go. A reader that is
//! slow loses events and is told which, one that stopped is let go; a quote
//! is never refused or held for them. Where the setting is off there is no
//! ring, no port and no observer.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dad_api::Code;
use dad_budget::{Bound, Ledger, PartId, PartSpec, Tier};
use dad_router::{BuildRecord, Observer, Record, TradeRecord};
use dad_search::route::{Flags, NoAnswer, PoolRefusal};
use dad_venue::{Address, Mode};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, Semaphore};

use crate::limits::{HEAD_IN, HEAD_MOST};
use crate::ops::Ops;
use crate::signals::Halt;

mod tables;
mod watch;

pub use tables::TABLES;
pub use watch::{watch, AGAIN, SERIES};

/// The number of the format the hello says.
pub const FORMAT: u32 = 1;

/// The most bytes of events the ring holds.
pub const RING_BYTES: u64 = 8 << 20;

/// What the ring lets its oldest go past. It is full by design, and
/// readiness warns of a part that holds 90 % of its bound: it stops short.
const KEPT: u64 = RING_BYTES / 8 * 7;

/// The ring, as the ledger knows it.
pub const PART: PartSpec = PartSpec {
    name: "events.ring",
    tier: Tier::Fixed,
    bound: Bound::Bytes(RING_BYTES),
};

/// A stream with nothing to say says so this often.
pub const BEAT: Duration = Duration::from_secs(1);

/// The most readers at once.
pub const READERS: usize = 8;

/// The most bytes of lines a reader is handed at a time.
const HANDED: usize = 256 << 10;

/// What comes within this goes to a reader in one write: a write an event
/// is a wake of both programs, hundreds of times a second.
const GATHERS: Duration = Duration::from_millis(100);

/// The time it has to take them: one that stopped does not keep the place
/// of another.
const TAKES: Duration = Duration::from_secs(30);

/// What an event costs beside its text.
const LINE: u64 = 64;

/// **A table of the events**: its name, what a row is, its columns.
#[derive(Debug, Clone, Copy)]
pub struct Table {
    pub name: &'static str,
    pub about: &'static str,
    pub columns: &'static [Column],
}

/// **A column**: its name, its type (`text`, `u64`, `i64`, `f64`, `bool`,
/// `time`), its unit (empty: none) and what it says.
#[derive(Debug, Clone, Copy)]
pub struct Column {
    pub name: &'static str,
    pub kind: &'static str,
    pub unit: &'static str,
    pub about: &'static str,
}

const fn column(
    name: &'static str,
    kind: &'static str,
    unit: &'static str,
    about: &'static str,
) -> Column {
    Column {
        name,
        kind,
        unit,
        about,
    }
}

/// The events held, oldest first: each its text after its number.
#[derive(Default)]
struct Ring {
    lines: VecDeque<Arc<str>>,
    /// The number of the oldest held, or of the next where none is.
    first: u64,
    /// The bytes of the events, and of what is remembered beside them.
    bytes: u64,
    beside: u64,
    ledger: Option<(Arc<Ledger>, PartId)>,
}

impl Ring {
    /// The number of the next event.
    fn next(&self) -> u64 {
        self.first + self.lines.len() as u64
    }

    fn put(&mut self, line: Arc<str>) {
        let cost = line.len() as u64 + LINE;
        self.bytes += cost;
        self.lines.push_back(line);
        if let Some((ledger, part)) = &self.ledger {
            ledger.charge(*part, 1, cost);
        }
        self.let_go();
    }

    /// Counts `bytes` as what is remembered beside the events.
    fn beside(&mut self, bytes: u64) {
        if let Some((ledger, part)) = &self.ledger {
            ledger.charge(*part, 0, bytes);
            ledger.credit(*part, 0, self.beside);
        }
        self.bytes = self.bytes - self.beside + bytes;
        self.beside = bytes;
        self.let_go();
    }

    /// Lets the oldest go, down to [`KEPT`].
    fn let_go(&mut self) {
        while self.bytes > KEPT {
            let Some(old) = self.lines.pop_front() else {
                break;
            };
            let cost = old.len() as u64 + LINE;
            self.first += 1;
            self.bytes -= cost;
            if let Some((ledger, part)) = &self.ledger {
                ledger.evicted(*part, 1, cost);
            }
        }
    }

    /// Counts the ring in `ledger`'s part from now on, what it holds now
    /// included.
    fn attach(&mut self, ledger: &Arc<Ledger>) {
        let Some(part) = ledger.part(PART.name) else {
            return;
        };
        let entries = u32::try_from(self.lines.len()).unwrap_or(u32::MAX);
        ledger.charge(part, entries, self.bytes);
        self.ledger = Some((ledger.clone(), part));
    }
}

/// The decimals of a mint, where the router holds it.
type Decimals = Box<dyn Fn(&Address) -> Option<u8> + Send + Sync>;

struct Shared {
    run: String,
    ring: Mutex<Ring>,
    news: Notify,
    readers: Arc<Semaphore>,
    /// The venues' names, by their place in the registry.
    venues: Vec<&'static str>,
    build: Option<String>,
    decimals: OnceLock<Decimals>,
}

/// **The events of a router**: its observer, and what its port reads.
#[derive(Clone)]
pub struct Events(Arc<Shared>);

fn unix_micros() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_micros()).unwrap_or(u64::MAX))
}

impl Events {
    /// The events of a router of the venues `venues`, none yet; `build` is
    /// what whoever built it calls it.
    pub fn new(venues: Vec<&'static str>, build: Option<String>) -> Events {
        Events(Arc::new(Shared {
            run: format!("{:x}", unix_micros()),
            ring: Mutex::new(Ring {
                first: 1,
                ..Ring::default()
            }),
            news: Notify::new(),
            readers: Arc::new(Semaphore::new(READERS)),
            venues,
            build,
            decimals: OnceLock::new(),
        }))
    }

    /// The router started: its ledger, and what it knows of a mint.
    pub fn started(
        &self,
        ledger: &Arc<Ledger>,
        decimals: impl Fn(&Address) -> Option<u8> + Send + Sync + 'static,
    ) {
        let _ = self.0.decimals.set(Box::new(decimals));
        self.ring().attach(ledger);
    }

    fn ring(&self) -> std::sync::MutexGuard<'_, Ring> {
        self.0.ring.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// **Puts an event**: `rows`, a JSON object of the rows it adds to each
    /// table. It never waits for a reader.
    pub fn put(&self, rows: &str) {
        let line = format!("\"at\":{},\"rows\":{rows}}}\n", unix_micros());
        self.ring().put(line.into());
        self.0.news.notify_waiters();
    }

    /// Counts what a task of the events remembers in their part.
    fn beside(&self, bytes: u64) {
        self.ring().beside(bytes);
    }

    /// The events from number `from` on, [`HANDED`] bytes at most, written
    /// to `out`, those let go first said lost; the number of the next.
    fn take(&self, from: u64, out: &mut String) -> u64 {
        let ring = self.ring();
        let mut at = from.min(ring.next());
        if at < ring.first {
            let _ = writeln!(
                out,
                "{{\"lost\":{{\"from\":{at},\"to\":{}}}}}",
                ring.first - 1
            );
            at = ring.first;
        }
        let skip = usize::try_from(at - ring.first).unwrap_or(usize::MAX);
        for line in ring.lines.iter().skip(skip) {
            if out.len() >= HANDED {
                break;
            }
            let _ = write!(out, "{{\"n\":{at},{line}");
            at += 1;
        }
        at
    }

    /// Where a stream asked `after` begins: past the event it names of this
    /// run, else at the oldest held.
    fn begins(&self, after: Option<&str>) -> u64 {
        after
            .and_then(|a| a.split_once(':'))
            .filter(|(run, _)| *run == self.0.run)
            .and_then(|(_, n)| n.parse::<u64>().ok())
            .map_or_else(|| self.ring().first, |n| n.saturating_add(1))
    }

    /// The first line of a stream.
    pub fn hello(&self) -> String {
        let mut out = format!(
            "{{\"hello\":{{\"format\":{FORMAT},\"version\":\"{}\",\"run\":\"{}\",\"tables\":[",
            env!("CARGO_PKG_VERSION"),
            self.0.run
        );
        for (i, table) in TABLES.iter().enumerate() {
            let comma = if i == 0 { "" } else { "," };
            let _ = write!(
                out,
                "{comma}{{\"name\":\"{}\",\"about\":\"{}\",\"columns\":[",
                table.name, table.about
            );
            for (i, c) in table.columns.iter().enumerate() {
                let comma = if i == 0 { "" } else { "," };
                let _ = write!(
                    out,
                    "{comma}{{\"name\":\"{}\",\"type\":\"{}\",\"unit\":\"{}\",\"about\":\"{}\"}}",
                    c.name, c.kind, c.unit, c.about
                );
            }
            out.push_str("]}");
        }
        out.push_str("]}}\n");
        out
    }

    /// The rows of a quote's record.
    fn quote(&self, quote: &Record) -> String {
        let decimals = |mint: &Address| {
            let known = self.0.decimals.get().and_then(|of| of(mint));
            known.map(u64::from)
        };
        let ask = &quote.ask;
        let id = format!("{:016x}", quote.quote_id);
        let mut row = Row::new();
        row.word("quote_id", &id);
        row.word("kind", quote.kind.label());
        let code = quote.refused();
        row.number("status", u64::from(code.map_or(200, Code::status)));
        if let Some(code) = code {
            row.word("code", code.code());
        }
        row.word("input", &ask.input.to_string());
        row.word("output", &ask.output.to_string());
        row.known("input_decimals", decimals(&ask.input));
        row.known("output_decimals", decimals(&ask.output));
        row.word("mode", mode_word(ask.mode));
        row.number("amount", ask.amount);
        row.number("slippage_bps", u64::from(ask.slippage_bps));
        let mut steps = String::new();
        if let Ok(found) = &quote.answer {
            row.number("amount_in", found.amount_in);
            row.number("amount_out", found.amount_out);
            row.number("threshold", found.threshold);
            row.number("fee_bps", u64::from(found.measured.fee_bps));
            if let Some(impact) = found.measured.impact {
                row.number("impact_bps", u64::from(impact.bps));
                row.word("impact_against", impact.against.label());
            }
            if found.flags != Flags::NONE {
                row.word("flags", &found.flags.labels().collect::<Vec<_>>().join(","));
            }
            row.number("routes", found.routes.len() as u64);
            let mut count = 0u64;
            for (r, route) in found.routes.iter().enumerate() {
                for (s, step) in route.steps.iter().enumerate() {
                    let venue = self.0.venues.get(usize::from(step.venue.0));
                    let mut row = Row::new();
                    row.word("quote_id", &id);
                    row.number("route", r as u64);
                    row.number("share_bps", u64::from(route.share_bps));
                    row.number("step", s as u64);
                    row.word("venue", venue.copied().unwrap_or(""));
                    row.word("pool", &step.pool.to_string());
                    row.word("input", &step.input.to_string());
                    row.word("output", &step.output.to_string());
                    row.number("amount_in", step.amount_in);
                    row.number("amount_out", step.amount_out);
                    row.number("fee_bps", u64::from(Record::step_fee_bps(step)));
                    row.number("state_slot", step.state_slot);
                    if count > 0 {
                        steps.push(',');
                    }
                    steps.push_str(&row.end());
                    count += 1;
                }
            }
            row.number("steps", count);
            row.number("pool_quotes", u64::from(found.spent.quotes));
            row.bool("memo", found.spent.memo);
        }
        // The slot the answer itself says: the store may have moved on
        // since it was priced.
        let slot = quote.answer.as_ref().map(|found| found.context_slot);
        row.number("slot", slot.unwrap_or(quote.head));
        row.number("micros", quote.micros);
        let unpriced: &[PoolRefusal] = match &quote.answer {
            Ok(found) => &found.refusals,
            Err(NoAnswer::Refused(pool)) => std::slice::from_ref(pool),
            Err(_) => &[],
        };
        let refusals: Vec<String> = unpriced
            .iter()
            .map(|pool| {
                let venue = self.0.venues.get(usize::from(pool.venue.0));
                let mut row = Row::new();
                row.word("quote_id", &id);
                row.word("venue", venue.copied().unwrap_or(""));
                row.word("pool", &pool.pool.to_string());
                row.word("why", pool.why.label());
                row.end()
            })
            .collect();
        format!(
            "{{\"quotes\":[{}],\"steps\":[{steps}],\"refusals\":[{}]}}",
            row.end(),
            refusals.join(",")
        )
    }
}

/// The rows of one table, as [`Events::put`] takes them.
fn rows_of(table: &str, rows: &[String]) -> String {
    format!("{{\"{table}\":[{}]}}", rows.join(","))
}

impl Observer for Events {
    fn recorded(&self, quote: &Record) {
        self.put(&self.quote(quote));
    }

    fn built(&self, build: &BuildRecord) {
        let mut row = Row::new();
        if let Some(id) = build.quote_id {
            row.word("quote_id", &format!("{id:016x}"));
        }
        row.bool("serialized", build.serialized);
        match &build.made {
            Ok(made) => {
                row.number("status", 200);
                row.known("bytes", made.bytes);
                row.number("accounts", made.accounts);
                row.number("compute_units", u64::from(made.compute_units));
            }
            Err(code) => {
                row.number("status", u64::from(code.status()));
                row.word("code", code.code());
            }
        }
        row.number("slot", build.head);
        row.number("micros", build.micros);
        self.put(&rows_of("builds", &[row.end()]));
    }

    fn judged(&self, trade: &TradeRecord) {
        let mut row = Row::new();
        row.word("signature", &trade.signature);
        row.number("slot", trade.slot);
        row.word("venue", trade.venue);
        row.word("pool", &trade.pool.to_string());
        if let Some([(input, gave), (output, took)]) = &trade.fill {
            row.word("input", &input.to_string());
            row.word("output", &output.to_string());
            row.number("amount_in", *gave);
            row.number("amount_out", *took);
        }
        if let Some((mode, quoted)) = trade.quoted {
            row.word("mode", mode_word(mode));
            row.number("quoted", quoted);
        }
        if let Some(bps) = trade.bps {
            row.signed("bps", bps);
        }
        row.word("verdict", trade.verdict);
        self.put(&rows_of("trades", &[row.end()]));
    }
}

fn mode_word(mode: Mode) -> &'static str {
    match mode {
        Mode::ExactIn => "ExactIn",
        Mode::ExactOut => "ExactOut",
    }
}

/// A row, written as a JSON object.
struct Row(String);

impl Row {
    fn new() -> Row {
        Row(String::from("{"))
    }

    fn name(&mut self, name: &str) {
        let comma = if self.0.len() > 1 { "," } else { "" };
        let _ = write!(self.0, "{comma}\"{name}\":");
    }

    fn word(&mut self, name: &str, value: &str) {
        self.name(name);
        let _ = write!(self.0, "{}", serde_json::Value::from(value));
    }

    fn number(&mut self, name: &str, value: u64) {
        self.name(name);
        let _ = write!(self.0, "{value}");
    }

    fn signed(&mut self, name: &str, value: i64) {
        self.written(name, &value.to_string());
    }

    /// A number, written already.
    fn written(&mut self, name: &str, value: &str) {
        self.name(name);
        self.0.push_str(value);
    }

    fn known(&mut self, name: &str, value: Option<u64>) {
        if let Some(value) = value {
            self.number(name, value);
        }
    }

    fn bool(&mut self, name: &str, value: bool) {
        self.name(name);
        let _ = write!(self.0, "{value}");
    }

    fn end(mut self) -> String {
        self.0.push('}');
        self.0
    }
}

/// **Serves the events on `listener`** until halted: a task a connection,
/// `connections` open at once at most (`listen.max_connections`), and
/// [`READERS`] of them read.
pub async fn serve(
    listener: TcpListener,
    events: Events,
    ops: Arc<Ops>,
    halt: Halt,
    connections: usize,
) {
    let open = Arc::new(Semaphore::new(connections));
    loop {
        match halt.unless(listener.accept()).await {
            None => return,
            Some(Ok((stream, _))) => {
                // Past the most open, closed at once.
                let Ok(seat) = open.clone().try_acquire_owned() else {
                    ops.refused("events");
                    continue;
                };
                let (events, halt) = (events.clone(), halt.clone());
                tokio::spawn(async move {
                    let _seat = seat;
                    let _ = halt.unless(answer(stream, &events)).await;
                });
            }
            // Out of descriptors, say: a moment, then again.
            Some(Err(_)) => {
                let pause = tokio::time::sleep(Duration::from_millis(10));
                if halt.unless(pause).await.is_none() {
                    return;
                }
            }
        }
    }
}

/// The request's target and its host, its head read whole.
async fn asked(stream: &mut TcpStream) -> Option<(String, String)> {
    let mut head = Vec::new();
    let read = async {
        let mut some = [0u8; 1_024];
        while !head.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = stream.read(&mut some).await.ok().filter(|n| *n > 0)?;
            head.extend_from_slice(&some[..n]);
            if head.len() > HEAD_MOST {
                return None;
            }
        }
        Some(())
    };
    tokio::time::timeout(HEAD_IN, read).await.ok()??;
    let text = String::from_utf8(head).ok()?;
    let mut lines = text.lines();
    let mut first = lines.next()?.split(' ');
    let get = first.next()? == "GET";
    let target = first.next().filter(|_| get)?;
    let named = |l: &str| Some(l.split_once(':')?.0.eq_ignore_ascii_case("host"));
    let host = lines.find(|l| named(l) == Some(true))?.split_once(':')?.1;
    Some((target.to_owned(), host.trim().to_owned()))
}

/// Whether `host` is an address, or a name of a network of one's own: a
/// page open in a browser reaches the port by a name of its site alone,
/// which has a dot.
fn is_near(host: &str) -> bool {
    let name = host.rsplit_once(':').map_or(host, |(name, _)| name);
    let is_ip = |of: &str| of.parse::<std::net::IpAddr>().is_ok();
    !name.contains('.') || is_ip(name)
}

async fn answer(mut stream: TcpStream, events: &Events) -> std::io::Result<()> {
    let Some((target, host)) = asked(&mut stream).await else {
        return refuse(&mut stream, "400 Bad Request").await;
    };
    if !is_near(&host) {
        return refuse(&mut stream, "403 Forbidden").await;
    }
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    if path != "/events" {
        return refuse(&mut stream, "404 Not Found").await;
    }
    let Ok(_seat) = events.0.readers.clone().try_acquire_owned() else {
        return refuse(&mut stream, "503 Service Unavailable").await;
    };
    let after = query.split('&').find_map(|p| p.strip_prefix("after="));
    let mut at = events.begins(after);
    let mut out = String::from(
        "HTTP/1.1 200 OK\r\ncontent-type: application/x-ndjson\r\n\
         cache-control: no-store\r\nconnection: close\r\n\r\n",
    );
    out.push_str(&events.hello());
    loop {
        tokio::time::timeout(TAKES, stream.write_all(out.as_bytes())).await??;
        if out.len() < HANDED {
            tokio::time::sleep(GATHERS).await;
        }
        out.clear();
        // Asked to be told before it looks, so that no event falls between.
        let news = events.0.news.notified();
        at = events.take(at, &mut out);
        if out.is_empty() && tokio::time::timeout(BEAT, news).await.is_err() {
            let _ = writeln!(
                out,
                "{{\"beat\":{{\"n\":{},\"at\":{}}}}}",
                at - 1,
                unix_micros()
            );
        }
    }
}

async fn refuse(stream: &mut TcpStream, status: &str) -> std::io::Result<()> {
    let head = format!("HTTP/1.1 {status}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
    stream.write_all(head.as_bytes()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events() -> Events {
        Events::new(vec!["kit"], Some("a build".to_string()))
    }

    fn taken(events: &Events, from: u64) -> (u64, String) {
        let mut out = String::new();
        let next = events.take(from, &mut out);
        (next, out)
    }

    #[test]
    fn a_name_of_a_site_reaches_no_event() {
        for near in ["127.0.0.1:9105", "[::1]:9105", "localhost", "router:9105"] {
            assert!(is_near(near), "{near}");
        }
        for far in [
            "site.example:9105",
            "site.example",
            "127.0.0.1.site.example:9105",
        ] {
            assert!(!is_near(far), "{far}");
        }
    }

    #[test]
    fn a_reader_takes_each_event_once_and_in_order() {
        let e = events();
        e.put("{\"a\":[]}");
        e.put("{\"b\":[]}");
        let (next, out) = taken(&e, 1);
        assert_eq!(next, 3);
        let lines: Vec<serde_json::Value> = out
            .lines()
            .map(|l| serde_json::from_str(l).expect("a line is JSON"))
            .collect();
        assert_eq!((&lines[0]["n"], &lines[1]["n"]), (&1.into(), &2.into()));
        assert!(lines[1]["rows"]["b"].is_array());
        assert_eq!(taken(&e, next), (3, String::new()));
    }

    #[test]
    fn a_full_ring_lets_its_oldest_go_and_says_which() {
        let e = events();
        let rows = format!("{{\"a\":[{{\"x\":\"{}\"}}]}}", "x".repeat(1 << 20));
        for _ in 0..20 {
            e.put(&rows);
        }
        assert!(e.ring().bytes <= KEPT);
        let first = e.ring().first;
        assert!(first > 1);
        let (_, out) = taken(&e, 1);
        assert_eq!(
            out.lines().next(),
            Some(format!("{{\"lost\":{{\"from\":1,\"to\":{}}}}}", first - 1).as_str())
        );
    }

    #[test]
    fn the_ledger_counts_what_the_ring_holds() {
        let e = events();
        e.put("{}");
        let (ledger, _) = Ledger::new(None, &[PART]).expect("a ledger");
        let ledger = Arc::new(ledger);
        e.started(&ledger, |_| None);
        let rows = format!("{{\"a\":[{{\"x\":\"{}\"}}]}}", "x".repeat(1 << 20));
        for _ in 0..20 {
            e.put(&rows);
            let report = ledger.report();
            let part = report.part(PART.name).expect("declared");
            let ring = e.ring();
            assert_eq!(
                (part.entries, part.bytes),
                (ring.lines.len() as u64, ring.bytes)
            );
            assert!(part.bytes <= KEPT);
        }
    }

    /// **A reader that stopped holds nothing up**: events go on being put
    /// while it reads nothing, and once it reads, each is either handed to
    /// it, in order, or said lost.
    #[test]
    fn a_stopped_reader_holds_nothing_up_and_is_told_what_it_lost() {
        use std::io::{BufRead as _, BufReader, Read as _, Write as _};
        const PUT: u64 = 60;
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("a runtime");
        let (e, halt) = (events(), Halt::new());
        let listener = rt
            .block_on(TcpListener::bind(("127.0.0.1", 0)))
            .expect("binds");
        let at = listener.local_addr().expect("an address");
        let log = crate::log::Log::start(&Default::default(), Box::new(std::io::sink()));
        let ops = Arc::new(Ops::new(log.expect("the log")));
        rt.spawn(serve(listener, e.clone(), ops.clone(), halt.clone(), 2));

        let mut stream = std::net::TcpStream::connect(at).expect("connects");
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .expect("a timeout");
        write!(stream, "GET /events HTTP/1.1\r\nhost: router\r\n\r\n").expect("asks");
        let mut lines = BufReader::new(stream).lines().map(|l| l.expect("a line"));
        assert!(lines.any(|l| l.starts_with("{\"hello\"")));

        // Past the most connections, one more is closed at once.
        let _idle = std::net::TcpStream::connect(at).expect("connects");
        let mut more = std::net::TcpStream::connect(at).expect("connects");
        more.set_read_timeout(Some(Duration::from_secs(30)))
            .expect("a timeout");
        assert!(matches!(more.read(&mut [0]), Ok(0)), "it stays open");
        assert_eq!(ops.refused_on("events"), Some(1));

        // It reads no more, and far more is put than the ring and the
        // socket hold.
        let rows = format!("{{\"a\":[{{\"x\":\"{}\"}}]}}", "x".repeat(1 << 20));
        for _ in 0..PUT {
            e.put(&rows);
            assert!(e.ring().bytes <= KEPT);
        }

        let (mut next, mut lost) = (1, 0);
        while next <= PUT {
            let line = lines.next().expect("the stream goes on");
            let line: serde_json::Value = serde_json::from_str(&line).expect("JSON");
            if let Some(gone) = line.get("lost") {
                assert_eq!(gone["from"], next);
                let to = gone["to"].as_u64().expect("the last lost");
                lost += to + 1 - next;
                next = to + 1;
            } else if let Some(n) = line.get("n") {
                assert_eq!(*n, next);
                next += 1;
            }
        }
        assert!(lost > 0, "nothing was let go");
        halt.halt();
    }

    #[test]
    fn a_reader_goes_on_after_the_event_it_names_of_the_same_run() {
        let e = events();
        for _ in 0..5 {
            e.put("{}");
        }
        let run = e.0.run.clone();
        assert_eq!(e.begins(Some(&format!("{run}:3"))), 4);
        assert_eq!(e.begins(Some("other:3")), 1);
        assert_eq!(e.begins(None), 1);
    }

    /// The dashboard's list of tables, which others build on, says of each
    /// what the router announces.
    #[test]
    fn the_tables_are_the_ones_the_dashboard_is_built_on() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../dashboard/crates/model/tables.json"
        );
        let text = std::fs::read_to_string(path).expect("the dashboard's list");
        let listed: Vec<serde_json::Value> = serde_json::from_str(&text).expect("reads");
        let hello: serde_json::Value = serde_json::from_str(&events().hello()).expect("reads");
        for table in hello["hello"]["tables"].as_array().expect("tables") {
            assert!(listed.contains(table), "{table}");
        }
    }

    /// The dashboard says what each code means and what to do of it.
    #[test]
    fn the_dashboard_has_words_for_every_code() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../dashboard/crates/model/codes.json"
        );
        let text = std::fs::read_to_string(path).expect("the dashboard's words");
        let words: serde_json::Value = serde_json::from_str(&text).expect("reads");
        let codes = dad_api::Code::ALL.iter().map(|c| c.code());
        let warnings = dad_api::Warning::ALL.iter().map(|w| w.code());
        for code in codes.chain(warnings) {
            assert!(words[code][0].is_string(), "{code}");
        }
    }

    #[test]
    fn the_hello_reads_and_names_each_column_once() {
        let hello: serde_json::Value =
            serde_json::from_str(&events().hello()).expect("the hello is JSON");
        let tables = hello["hello"]["tables"].as_array().expect("tables");
        assert_eq!(tables.len(), TABLES.len());
        for table in TABLES {
            let mut names: Vec<&str> = table.columns.iter().map(|c| c.name).collect();
            names.sort_unstable();
            names.dedup();
            assert_eq!(names.len(), table.columns.len(), "{}", table.name);
        }
    }
}
