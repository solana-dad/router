//! **The service's two ports**, and what they answer of the router's
//! state.
//!
//! | Path | Port | Answers |
//! |---|---|---|
//! | `GET /health` | `listen.api` | `ok`, 200, while the process serves |
//! | `GET /ready` | both | the verdict: 200 green, 503 red; its body every red and warning, a code beside each sentence |
//! | `GET /metrics` | `listen.metrics` | every series, in the text a scrape reads |
//!
//! `HEAD` is answered as `GET` without its body; another method on these
//! paths is 405. On the request port every other path is the request
//! surface's (`http.rs`); on the metrics port it is 404 with no
//! body.
//!
//! **No answer of the request surface is sent before its record is in the
//! log's ring**: an answer that carries a record waits for the ring, and
//! where it stays full for [`crate::log::WAIT`] the answer is 503
//! `not_ready` with the code `log_behind` instead, the request id beside
//! it.
//!
//! **`/ready`** is the router's verdict ([`dad_router::Router::ready`]),
//! with what only the service sees among the warnings: `log_behind`, and
//! the feed's `keys_left_out` and `subscription_narrowed`. Before the
//! router has started (its sources are connecting) it is red,
//! `store_cold`. The body: `ready`, `reasons`, then `warming`, `red_pass`,
//! `probation` and `warnings` where there are some, `codes` (one a reason,
//! in the same order), `warning_codes` beside `warnings`, and `memory`;
//! the sentences are the build's dialect. Each probe is counted
//! (`ready_checks_total`), and each answered 503 (`ready_refused_total`).
//!
//! **`/metrics`** is the router's report, the log's, the probes' and the
//! feed's, under the prefix `dad_router_`; see `docs/metrics.md`. A
//! build's alias is written beside its series, the same value and the
//! same labels.
//!
//! The ports speak HTTP/1.1 (and 1.0), with keep-alive: a request's head
//! within [`HEAD_IN`] of its first byte and [`HEAD_MOST`] at most, a
//! connection idle [`IDLE`] at most, a body of [`BODY_MOST`] at most (413
//! past it; a body sent in chunks, its sizes and trailers counted, 413
//! past twice that), a body sent in chunks answered and its connection
//! closed. A
//! head that does not read is 400, and its connection closed. Each port
//! holds `listen.max_connections` connections open at once at most
//! ([`crate::limits::CONNECTIONS`]): one accepted past it is closed at
//! once, unread, and counted (`connections_refused_total{port}`). No header
//! of a request is read but those that frame it.

use std::sync::{Arc, OnceLock, PoisonError, RwLock};
use std::time::Duration;

use dad_api::codes::written;
use dad_api::shapes::{NotReadyBody, ReadyBody};
use dad_api::{Code, Dialect, English, ReadyView, Said, Warning};
use dad_metrics::{Alias, Counter, Family, Metric, Text};
use dad_router::Router;
use dad_source_yellowstone::Watch;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::limits::{BODY_MOST, CONNECTIONS, HEAD_IN, HEAD_MOST, IDLE};
use crate::log::{Level, Log, Record};
use crate::signals::Halt;

/// Every series' prefix.
pub const PREFIX: &str = "dad_router_";

/// What a JSON body is.
pub const JSON: &str = "application/json";

/// What a text body is.
pub const TEXT: &str = "text/plain; charset=utf-8";

/// What `/metrics` is.
pub const METRICS: &str = "text/plain; version=0.0.4; charset=utf-8";

/// The most [`Ops::take`] waits for the requests that hold the router.
const TAKE_WAIT: Duration = Duration::from_secs(5);

/// The router's own help of `dad_router_ready`, said before it started.
const READY_HELP: &str = "1 ready, 0 not: every quote and build is answered 503.";

/// **Which port** a request came on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Port {
    /// `listen.api`: the request surface, `/health`, `/ready`.
    Api,
    /// `listen.metrics`: `/metrics`, `/ready`.
    Metrics,
}

/// **A request**, as its head and body were read.
#[derive(Debug, Clone, Copy)]
pub struct Request<'a> {
    pub method: &'a str,
    pub path: &'a str,
    /// After the `?`, empty with none.
    pub query: &'a str,
    pub body: &'a [u8],
}

/// **An answer**, and the record it is logged with before it is sent.
#[derive(Debug, Clone)]
pub struct Answer {
    pub status: u16,
    /// Its `content-type`; empty with no body.
    pub kind: &'static str,
    pub body: Vec<u8>,
    pub record: Option<Record>,
    /// Its record is put in the ring at once, or dropped: the answer never
    /// waits for the log (`/venues`, which is always answered).
    pub at_once: bool,
    /// A 405's `Allow`: the methods the path takes.
    pub allow: Option<String>,
    /// `Server-Timing`: the request's stages, each with its time.
    pub timing: Option<String>,
}

impl Answer {
    pub fn new(status: u16, kind: &'static str, body: Vec<u8>) -> Answer {
        Answer {
            status,
            kind,
            body,
            record: None,
            at_once: false,
            allow: None,
            timing: None,
        }
    }

    /// An answer with no body.
    pub fn empty(status: u16) -> Answer {
        Answer::new(status, "", Vec::new())
    }

    /// The same, logged with `record` before it is sent.
    pub fn logged(mut self, record: Record) -> Answer {
        self.record = Some(record);
        self
    }
}

/// **What the ports answer from**: the log, the router once started, the
/// feed's report, the probes' counts.
pub struct Ops {
    log: Log,
    router: RwLock<Option<Arc<Router>>>,
    /// The build's venues, known before the router has started.
    venues: OnceLock<Vec<&'static dyn dad_venue::Venue>>,
    surface: crate::http::Surface,
    streams: OnceLock<crate::ws::Streams>,
    feed: OnceLock<Watch>,
    ready_checks: Counter,
    ready_refused: Counter,
    /// Connections closed at once, past `listen.max_connections`, by port.
    connections_refused: Family<Counter>,
    /// Series written again under another name. Empty until the build's
    /// are told, and where it set none.
    aliases: OnceLock<Vec<Alias>>,
}

impl Ops {
    pub fn new(log: Log) -> Ops {
        Ops {
            log,
            router: RwLock::new(None),
            venues: OnceLock::new(),
            surface: crate::http::Surface::new(),
            streams: OnceLock::new(),
            feed: OnceLock::new(),
            ready_checks: Counter::new(),
            ready_refused: Counter::new(),
            connections_refused: Family::new("port", &["api", "events", "metrics"], Counter::new)
                .unwrap_or_else(|_| unreachable!("three values, a valid key")),
            aliases: OnceLock::new(),
        }
    }

    /// A connection to `port` closed at once.
    pub(crate) fn refused(&self, port: &str) {
        if let Some(refused) = self.connections_refused.get(port) {
            refused.inc();
        }
    }

    #[cfg(test)]
    pub(crate) fn refused_on(&self, port: &str) -> Option<u64> {
        self.connections_refused.get(port).map(Counter::get)
    }

    /// The build's aliases, told before the ports answer.
    pub fn know_aliases(&self, aliases: Vec<Alias>) {
        let _ = self.aliases.set(aliases);
    }

    pub fn log(&self) -> &Log {
        &self.log
    }

    /// The router started: what the ports answer from now on.
    pub fn started(&self, router: Router) {
        self.surface
            .hold_at_most(router.settings().request.in_flight);
        let _ = self.streams.set(crate::ws::Streams::of(&router));
        *self.router.write().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(router));
    }

    /// **The router, taken back to be stopped**, once the requests that
    /// hold it are answered, five seconds at most; past it, its tasks' last
    /// work is done all the same (the snapshot saved), and the router is
    /// let go by the last of them, its threads told to stop.
    pub fn take(&self) -> Option<Router> {
        let mut router = self
            .router
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .take()?;
        let until = std::time::Instant::now() + TAKE_WAIT;
        loop {
            match Arc::try_unwrap(router) {
                Ok(router) => return Some(router),
                Err(held) if std::time::Instant::now() < until => {
                    router = held;
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(held) => {
                    held.stopping();
                    return None;
                }
            }
        }
    }

    /// The router, once started.
    pub fn router(&self) -> Option<Arc<Router>> {
        self.router
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The build's venues, told before the router starts.
    pub fn know_venues(&self, venues: Vec<&'static dyn dad_venue::Venue>) {
        let _ = self.venues.set(venues);
    }

    /// The build's venues, where they were told.
    pub(crate) fn known_venues(&self) -> &[&'static dyn dad_venue::Venue] {
        self.venues.get().map_or(&[], Vec::as_slice)
    }

    /// The quote stream's rules and seats, once the router started.
    pub(crate) fn streams(&self) -> Option<&crate::ws::Streams> {
        self.streams.get()
    }

    /// What the request surface counts.
    pub(crate) fn surface(&self) -> &crate::http::Surface {
        &self.surface
    }

    /// The feed of record's report, read for `/ready` and `/metrics`.
    pub fn watch(&self, feed: Watch) {
        let _ = self.feed.set(feed);
    }

    /// `f` of the router, if it started, and of the build's dialect.
    fn with<T>(&self, f: impl FnOnce(Option<&Router>, &dyn Dialect) -> T) -> T {
        let router = self.router.read().unwrap_or_else(PoisonError::into_inner);
        match router.as_ref() {
            Some(r) => f(Some(&**r), r.dialect()),
            None => f(None, &English),
        }
    }

    /// The verdict as the ports say it: the router's, or red `store_cold`
    /// before it started; then the service's own warnings.
    fn view(&self, router: Option<&Router>) -> ReadyView {
        let mut view = match router {
            Some(r) => (*r.ready()).clone(),
            None => ReadyView {
                reds: vec![Said {
                    code: Code::StoreCold,
                    name: None,
                    detail: "the router is starting".to_string(),
                }],
                ..ReadyView::default()
            },
        };
        if let Some(detail) = self.log.behind() {
            view.warnings.push(Said {
                code: Warning::LogBehind,
                name: None,
                detail,
            });
        }
        if let Some(feed) = self.feed.get() {
            let report = feed.report();
            if !report.left_out.is_empty() {
                view.warnings.push(Said {
                    code: Warning::KeysLeftOut,
                    name: None,
                    detail: format!("{} keys", report.left_out.len()),
                });
            }
            if report.narrowed {
                view.warnings.push(Said {
                    code: Warning::SubscriptionNarrowed,
                    name: None,
                    detail: String::new(),
                });
            }
            // Refused narrowed too: the feed asks again after each wait,
            // and the red lasts until a session holds.
            if report.refused && !view.reds.iter().any(|r| r.code == Code::FeedRefused) {
                view.reds.push(Said {
                    code: Code::FeedRefused,
                    name: None,
                    detail: report.refused_why.unwrap_or_default(),
                });
            }
        }
        view
    }

    /// Whether ready, the codes of its reds and of its warnings: what the
    /// log says when it changes.
    /// **The router's violations numbered past `seq`**, oldest first;
    /// none before it started.
    pub fn violations_since(&self, seq: u64) -> Vec<dad_router::venues::Violation> {
        self.with(|router, _| router.map(|r| r.violations_since(seq)).unwrap_or_default())
    }

    pub fn codes(&self) -> (bool, Vec<String>, Vec<String>) {
        self.with(|router, _| {
            let view = self.view(router);
            let body = ready_body(&view, &English);
            (
                body.ready,
                body.codes.unwrap_or_default(),
                body.warning_codes.unwrap_or_default(),
            )
        })
    }

    /// **The answer to `request` on `port`**, its record in the log's
    /// ring first, or 503 `log_behind` where the ring stayed full. An
    /// answer with no record (`/health`, `/ready`, `/metrics`) never waits
    /// for the log, and one that waits does not hold its thread.
    pub async fn answer(&self, port: Port, request: &Request<'_>) -> Answer {
        let answer = self.answered(port, request).await;
        // What a path answers is the table's (`dad_api::paths`), which the
        // OpenAPI file is held to.
        let table = match port {
            Port::Api => dad_api::paths::Port::Api,
            Port::Metrics => dad_api::paths::Port::Metrics,
        };
        if let Some(path) = dad_api::paths::find(table, request.path) {
            debug_assert!(
                path.answers().contains(&answer.status),
                "{} answered {}, not in the table",
                request.path,
                answer.status
            );
        }
        answer
    }

    async fn answered(&self, port: Port, request: &Request<'_>) -> Answer {
        let mut answer = match self.route(port, request) {
            Some(answer) => answer,
            None => crate::http::answer(self, request).await,
        };
        let Some(record) = answer.record.take() else {
            return answer;
        };
        let id = record.id();
        if answer.at_once {
            let _ = self.log.request_now(record);
            return answer;
        }
        if self.log.request_async(record).await.is_ok() {
            return answer;
        }
        self.with(|_, dialect| {
            let body = NotReadyBody {
                error: Code::LogBehind.error().to_string(),
                reasons: vec![dialect.sentence(Code::LogBehind, "")],
                quote_id: id.map(|id| format!("{id:016x}")),
                codes: Some(vec![Code::LogBehind.code().to_string()]),
            };
            let body = serde_json::to_vec(&body).unwrap_or_default();
            Answer::new(Code::LogBehind.status(), JSON, body)
        })
    }

    /// The answer of what the ports answer themselves; `None`: the
    /// request surface's (`http.rs`).
    fn route(&self, port: Port, request: &Request<'_>) -> Option<Answer> {
        let get = matches!(request.method, "GET" | "HEAD");
        Some(match (port, request.path) {
            (_, "/ready") if get => self.ready(),
            (Port::Api, "/health") if get => Answer::new(200, TEXT, b"ok".to_vec()),
            (Port::Metrics, "/metrics") if get => self.metrics(),
            (_, "/ready") | (Port::Api, "/health") | (Port::Metrics, "/metrics") => {
                let mut answer = Answer::empty(Code::MethodNotAllowed.status());
                answer.allow = Some("GET,HEAD".to_string());
                answer
            }
            (Port::Api, _) => return None,
            (Port::Metrics, _) => Answer::empty(404),
        })
    }

    fn ready(&self) -> Answer {
        self.ready_checks.inc();
        let body = self.with(|router, dialect| ready_body(&self.view(router), dialect));
        let status = if body.ready {
            200
        } else {
            self.ready_refused.inc();
            503
        };
        Answer::new(status, JSON, serde_json::to_vec(&body).unwrap_or_default())
    }

    /// **Every series of `/metrics`**, told to `out`: but the aliases,
    /// which are the same ones again.
    pub fn report(&self, out: &mut dyn dad_metrics::Report) {
        self.with(|router, _| match router {
            Some(r) => r.report(out),
            None => out.gauge("ready", READY_HELP, &[], 0),
        });
        self.log.report(out);
        self.surface.report(out);
        self.ready_checks
            .report(out, "ready_checks_total", "/ready probes");
        self.ready_refused
            .report(out, "ready_refused_total", "/ready probes answered 503");
        self.connections_refused.report(
            out,
            "connections_refused_total",
            "Connections closed at once, unread: listen.max_connections were open on the port.",
        );
        if let Some(feed) = self.feed.get() {
            feed_report(&feed.report(), out);
        }
    }

    fn metrics(&self) -> Answer {
        let mut text = Text::new(PREFIX);
        self.report(&mut text);
        let aliases = self.aliases.get().map(Vec::as_slice).unwrap_or(&[]);
        match text.finish_with_aliases(aliases) {
            Ok(text) => Answer::new(200, METRICS, text.into_bytes()),
            Err(e) => Answer::new(
                500,
                TEXT,
                format!("the metrics do not write: {e}").into_bytes(),
            ),
        }
    }
}

/// The feed's subscription, as series.
fn feed_report(r: &dad_source_yellowstone::Report, out: &mut dyn dad_metrics::Report) {
    let n = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
    out.counter(
        "feed_sessions_total",
        "Sessions the feed opened.",
        &[],
        r.sessions,
    );
    out.gauge(
        "feed_keys",
        "Keys the feed's last subscription named.",
        &[],
        n(r.keys),
    );
    out.gauge(
        "feed_owner_filters",
        "Owner filters the feed's last subscription named.",
        &[],
        n(r.owner_filters),
    );
    out.gauge(
        "feed_keys_left_out",
        "Keys asked for and left out of the subscription, over the provider's limit.",
        &[],
        n(r.left_out.len()),
    );
    out.gauge(
        "feed_too_large",
        "Accounts over the feed's message limit, never subscribed by key again.",
        &[],
        n(r.too_large.len()),
    );
    out.counter(
        "feed_unreadable_total",
        "Frames of the feed that did not read: each ended its session.",
        &[],
        r.unreadable,
    );
}

/// What a said thing's sentence is written with: what it names, then its
/// detail.
fn detail<C>(said: &Said<C>) -> String {
    match (said.name.as_deref(), said.detail.as_str()) {
        (Some(name), "") => name.to_string(),
        (Some(name), detail) => format!("{name}: {detail}"),
        (None, detail) => detail.to_string(),
    }
}

/// **`/ready`'s body** of `view`, in `dialect`.
pub fn ready_body(view: &ReadyView, dialect: &dyn Dialect) -> ReadyBody {
    let reasons = view
        .reds
        .iter()
        .map(|s| dialect.sentence(s.code, &detail(s)))
        .collect();
    let codes = view
        .reds
        .iter()
        .map(|s| written(s.code.code(), s.code.about(), s.name.as_deref()))
        .collect();
    let warnings: Vec<String> = view
        .warnings
        .iter()
        .map(|s| dialect.warning(s.code, &detail(s)))
        .collect();
    let warning_codes: Vec<String> = view
        .warnings
        .iter()
        .map(|s| written(s.code.code(), s.code.about(), s.name.as_deref()))
        .collect();
    ReadyBody {
        ready: view.ready(),
        reasons,
        warming: view.warming,
        red_pass: view.red_pass.clone(),
        probation: view.probation.clone(),
        codes: Some(codes),
        warning_codes: (!warnings.is_empty()).then_some(warning_codes),
        warnings,
        memory: view.memory,
    }
}

/// The warnings of the self-check that are alarms: a venue's trades it
/// cannot route, a venue it is blind to, trades it drops.
const ALARMS: [&str; 3] = ["unroutable:", "selfcheck_blind:", "selfcheck_dropping"];

/// **The self-check's alarms that turned on or off** between two lists of
/// warning codes, each once, in the order of the lists: on first, then off.
fn alarms_turned(before: &[String], now: &[String]) -> Vec<(String, bool)> {
    let alarm = |code: &&String| ALARMS.iter().any(|a| code.starts_with(a));
    let on = now
        .iter()
        .filter(alarm)
        .filter(|c| !before.contains(c))
        .map(|c| (c.clone(), true));
    let off = before
        .iter()
        .filter(alarm)
        .filter(|c| !now.contains(c))
        .map(|c| (c.clone(), false));
    on.chain(off).collect()
}

/// **The readiness the log says**: a line each time the verdict, its reds'
/// codes or its warnings' change, checked every 250 ms until halted; and
/// a line at `warn` each time an alarm of the self-check turns on or off
/// (`selfcheck_alarm`, its code and whether it is on), never one a trade;
/// and a line at `warn` for each fill that passed a bar the router acts on
/// (`oracle_violation`: the venue, the pool, the transaction, its slot, the
/// axis, what was quoted, what the chain did and the basis points between),
/// once each.
pub async fn watch_ready(ops: Arc<Ops>, halt: Halt) {
    let mut last: Option<(bool, Vec<String>, Vec<String>)> = None;
    let mut violated = 0u64;
    loop {
        for v in ops.violations_since(violated) {
            violated = violated.max(v.seq);
            let record = Record::new(Level::Warn, "oracle_violation")
                .text("venue", v.venue)
                .text("pool", v.pool.to_string())
                .text("signature", v.signature)
                .u64("slot", v.slot)
                .text("axis", v.axis)
                .text("quoted", v.quoted.to_string())
                .text("real", v.real.to_string())
                .i64("bps", v.bps);
            ops.log().event_async(record).await;
        }
        let now = ops.codes();
        let before: &[String] = last.as_ref().map_or(&[], |l| &l.2);
        for (alarm, on) in alarms_turned(before, &now.2) {
            let record = Record::new(Level::Warn, "selfcheck_alarm")
                .text("alarm", alarm)
                .bool("on", on);
            ops.log().event_async(record).await;
        }
        if last.as_ref() != Some(&now) {
            let (ready, codes, warnings) = &now;
            let mut record = Record::new(if *ready { Level::Info } else { Level::Warn }, "ready")
                .bool("ready", *ready)
                .list("codes");
            for code in codes {
                record = record.text("", code.clone());
            }
            record = record.end().list("warning_codes");
            for code in warnings {
                record = record.text("", code.clone());
            }
            ops.log().event_async(record.end()).await;
            last = Some(now);
        }
        let turn = tokio::time::sleep(dad_router::ready::EVERY);
        if halt.unless(turn).await.is_none() {
            return;
        }
    }
}

/// **What a connection may take**: [`crate::limits`]' figures, which a
/// test of this crate makes shorter.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Bounds {
    pub head_most: usize,
    /// A request's head and its body arrive within this of its first byte.
    pub head_in: Duration,
    pub idle: Duration,
    pub body_most: usize,
    /// Connections open at once at most: `listen.max_connections`.
    pub connections: usize,
}

impl Default for Bounds {
    fn default() -> Bounds {
        Bounds {
            head_most: HEAD_MOST,
            head_in: HEAD_IN,
            idle: IDLE,
            body_most: BODY_MOST,
            connections: CONNECTIONS,
        }
    }
}

/// **Serves `port` on `listener`** until halted: a task a connection,
/// `connections` open at once at most (`listen.max_connections`).
pub async fn serve(
    listener: TcpListener,
    port: Port,
    ops: Arc<Ops>,
    halt: Halt,
    connections: usize,
) {
    let bounds = Bounds {
        connections,
        ..Bounds::default()
    };
    serve_with(listener, port, ops, halt, bounds).await;
}

pub(crate) async fn serve_with(
    listener: TcpListener,
    port: Port,
    ops: Arc<Ops>,
    halt: Halt,
    bounds: Bounds,
) {
    let seats = Arc::new(tokio::sync::Semaphore::new(bounds.connections));
    loop {
        match halt.unless(listener.accept()).await {
            None => return,
            Some(Ok((stream, _))) => {
                // Past the most open, closed at once: dropped unread.
                let Ok(seat) = seats.clone().try_acquire_owned() else {
                    ops.refused(match port {
                        Port::Api => "api",
                        Port::Metrics => "metrics",
                    });
                    continue;
                };
                let (ops, halt) = (ops.clone(), halt.clone());
                tokio::spawn(connection(stream, port, ops, halt, bounds, seat));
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

/// A request's head, as it frames the request.
struct Head<'a> {
    method: &'a str,
    target: &'a str,
    length: usize,
    chunked: bool,
    close: bool,
    /// An HTTP/1.0 request: answered in its version.
    http10: bool,
    /// It asks for `100 Continue` before its body.
    expect: bool,
    /// The key of a WebSocket the request asks to open
    /// (`Sec-WebSocket-Key`, with `Upgrade: websocket`).
    websocket: Option<&'a str>,
    /// Its `Sec-WebSocket-Version`.
    websocket_version: Option<&'a str>,
}

/// Whether `b` may be in a header's name (RFC 9110's `tchar`).
fn tchar(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

/// **The head in `bytes`**, its blank line included; `None`: it does not
/// read, and is answered 400 and its connection closed. What frames a
/// request is read strictly (RFC 9112): a header's name is a token, with
/// nothing between it and its colon (so a line folded onto the one before
/// is refused); a `Content-Length` is digits alone, given once or the same
/// each time; a `Transfer-Encoding` ends with `chunked`, and never comes
/// with a `Content-Length`.
fn head(bytes: &[u8]) -> Option<Head<'_>> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut lines = text.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, target, version) = (first.next()?, first.next()?, first.next()?);
    if first.next().is_some() || method.is_empty() || !target.starts_with('/') {
        return None;
    }
    let (mut close, http10) = match version {
        "HTTP/1.1" => (false, false),
        "HTTP/1.0" => (true, true),
        _ => return None,
    };
    let (mut length, mut chunked, mut encoded) = (None::<usize>, false, false);
    let (mut upgrade, mut key, mut ws_version, mut expect) = (false, None, None, false);
    for line in lines.filter(|l| !l.is_empty()) {
        let (name, value) = line.split_once(':')?;
        if name.is_empty() || !name.bytes().all(tchar) {
            return None;
        }
        let value = value.trim_matches([' ', '\t']);
        match name.to_ascii_lowercase().as_str() {
            "content-length" => {
                if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let n: usize = value.parse().ok()?;
                if length.is_some_and(|m| m != n) {
                    return None;
                }
                length = Some(n);
            }
            "transfer-encoding" => {
                encoded = true;
                let last = value.rsplit(',').next().unwrap_or("").trim();
                if !last.eq_ignore_ascii_case("chunked") {
                    return None;
                }
                chunked = true;
            }
            "expect" => expect = value.eq_ignore_ascii_case("100-continue"),
            "upgrade" => upgrade = value.eq_ignore_ascii_case("websocket"),
            "sec-websocket-key" => key = Some(value),
            "sec-websocket-version" => ws_version = Some(value),
            "connection" => {
                for word in value.split(',').map(str::trim) {
                    if word.eq_ignore_ascii_case("close") {
                        close = true;
                    } else if word.eq_ignore_ascii_case("keep-alive") {
                        close = false;
                    }
                }
            }
            _ => {}
        }
    }
    if encoded && length.is_some() {
        return None;
    }
    Some(Head {
        method,
        target,
        length: length.unwrap_or(0),
        chunked,
        close,
        http10,
        expect,
        websocket: key.filter(|_| upgrade),
        websocket_version: ws_version,
    })
}

/// What a body in chunks read so far gives.
#[derive(Debug, PartialEq, Eq)]
enum Chunks {
    /// Whole: the body, and the bytes it took, its trailers included.
    Whole(Vec<u8>, usize),
    /// More is to come.
    More,
    /// Past `most` bytes.
    TooLarge,
    /// It does not read.
    Bad,
}

/// **A body in chunks** at the start of `buf`, `most` bytes of data at most.
fn chunks(buf: &[u8], most: usize) -> Chunks {
    let mut body = Vec::new();
    let mut at = 0;
    loop {
        let Some(eol) = buf[at..].windows(2).position(|w| w == b"\r\n") else {
            return if buf.len() - at > 64 {
                Chunks::Bad
            } else {
                Chunks::More
            };
        };
        let line = &buf[at..at + eol];
        let size = line.split(|b| *b == b';').next().unwrap_or(&[]);
        let size = std::str::from_utf8(size).ok().map(str::trim);
        let Some(size) = size.and_then(|t| (!t.is_empty() && t.len() <= 16).then_some(t)) else {
            return Chunks::Bad;
        };
        let Ok(size) = usize::from_str_radix(size, 16) else {
            return Chunks::Bad;
        };
        at += eol + 2;
        if size == 0 {
            // Trailers, up to the blank line.
            loop {
                let Some(eol) = buf[at..].windows(2).position(|w| w == b"\r\n") else {
                    return Chunks::More;
                };
                at += eol + 2;
                if eol == 0 {
                    return Chunks::Whole(body, at);
                }
            }
        }
        if body.len().saturating_add(size) > most {
            return Chunks::TooLarge;
        }
        if buf.len() < at + size + 2 {
            return Chunks::More;
        }
        if &buf[at + size..at + size + 2] != b"\r\n" {
            return Chunks::Bad;
        }
        body.extend_from_slice(&buf[at..at + size]);
        at += size + 2;
    }
}

/// What a quote's answer and a build's weigh, about, written: the buffer
/// they are written into starts at it, where one that grows from nothing
/// is moved and copied a few times on the way.
const QUOTE_ROOM: usize = 4 * 1024;
const BUILD_ROOM: usize = 16 * 1024;

/// **A quote's answer, its JSON's bytes.**
pub fn quote_json(written: &dad_api::shapes::QuoteResponse) -> Vec<u8> {
    let mut body = Vec::with_capacity(QUOTE_ROOM);
    match serde_json::to_writer(&mut body, written) {
        Ok(()) => body,
        Err(_) => Vec::new(),
    }
}

/// **A build's answer, its JSON's bytes.**
pub fn build_json(written: &dad_api::shapes::BuildResponse) -> Vec<u8> {
    let mut body = Vec::with_capacity(BUILD_ROOM);
    match serde_json::to_writer(&mut body, written) {
        Ok(()) => body,
        Err(_) => Vec::new(),
    }
}

/// The bytes of `answer`, `HEAD` sends none of its body.
pub fn response(answer: &Answer, body: bool, close: bool) -> Vec<u8> {
    response_in(answer, body, close, false)
}

/// [`response`], in HTTP/1.0 where `http10`.
fn response_in(answer: &Answer, body: bool, close: bool, http10: bool) -> Vec<u8> {
    let phrase = match answer.status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "",
    };
    let version = if http10 { "HTTP/1.0" } else { "HTTP/1.1" };
    use std::fmt::Write as _;
    let head_room = 128
        + phrase.len()
        + answer.kind.len()
        + answer.allow.as_ref().map_or(0, |text| text.len())
        + answer.timing.as_ref().map_or(0, |text| text.len());
    let mut out = String::with_capacity(head_room + if body { answer.body.len() } else { 0 });
    write!(out, "{version} {} {phrase}\r\n", answer.status).expect("writing to a string");
    if let Some(allow) = &answer.allow {
        out.push_str("allow: ");
        out.push_str(allow);
        out.push_str("\r\n");
    }
    if let Some(timing) = &answer.timing {
        out.push_str("server-timing: ");
        out.push_str(timing);
        out.push_str("\r\n");
    }
    if !answer.kind.is_empty() {
        out.push_str("content-type: ");
        out.push_str(answer.kind);
        out.push_str("\r\n");
    }
    write!(out, "content-length: {}\r\n", answer.body.len()).expect("writing to a string");
    if close {
        out.push_str("connection: close\r\n");
    }
    out.push_str("\r\n");
    let mut bytes = out.into_bytes();
    if body {
        bytes.extend_from_slice(&answer.body);
    }
    bytes
}

/// Where a head ends in `buf`, past its blank line.
fn head_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|at| at + 4)
}

/// Reads into `buf` within `within`; whether anything came.
async fn more(stream: &mut TcpStream, buf: &mut Vec<u8>, within: Duration) -> bool {
    let mut chunk = [0u8; 4096];
    match tokio::time::timeout(within, stream.read(&mut chunk)).await {
        Ok(Ok(n)) if n > 0 => {
            buf.extend_from_slice(&chunk[..n]);
            true
        }
        _ => false,
    }
}

/// **A connection closed with its request's body unread**: its writing
/// side shut, and what the client still sends read and dropped, a second
/// and 1 MiB at most, so that the close does not reset the connection
/// before the client has read the answer.
async fn linger(stream: &mut TcpStream) {
    let _ = stream.shutdown().await;
    let mut chunk = [0u8; 16 << 10];
    let mut left = 1usize << 20;
    let until = tokio::time::Instant::now() + Duration::from_secs(1);
    while left > 0 {
        match tokio::time::timeout_at(until, stream.read(&mut chunk)).await {
            Ok(Ok(n)) if n > 0 => left = left.saturating_sub(n),
            _ => return,
        }
    }
}

async fn send(stream: &mut TcpStream, bytes: &[u8]) -> bool {
    matches!(
        tokio::time::timeout(IDLE, stream.write_all(bytes)).await,
        Ok(Ok(()))
    )
}

/// One connection: its requests in turn, until it closes, idles or the
/// service halts. A request's head and its body arrive within
/// `head_in` of its first byte, one clock for both. `_seat`, one of the
/// port's `listen.max_connections`, is given back as it ends.
async fn connection(
    mut stream: TcpStream,
    port: Port,
    ops: Arc<Ops>,
    halt: Halt,
    bounds: Bounds,
    _seat: tokio::sync::OwnedSemaphorePermit,
) {
    let mut buf: Vec<u8> = Vec::new();
    loop {
        // The first byte within `idle`; from it, one clock.
        if buf.is_empty()
            && !matches!(
                halt.unless(more(&mut stream, &mut buf, bounds.idle)).await,
                Some(true)
            )
        {
            return;
        }
        let first = tokio::time::Instant::now();
        let left = || bounds.head_in.saturating_sub(first.elapsed());
        let end = loop {
            let end = head_end(&buf);
            if end.unwrap_or(buf.len()) > bounds.head_most {
                let _ = send(&mut stream, &response(&Answer::empty(431), true, true)).await;
                return;
            }
            if let Some(end) = end {
                break end;
            }
            if !matches!(
                halt.unless(more(&mut stream, &mut buf, left())).await,
                Some(true)
            ) {
                return;
            }
        };
        let Some(h) = head(&buf[..end]) else {
            let _ = send(&mut stream, &response(&Answer::empty(400), true, true)).await;
            return;
        };
        let (method, target, length, chunked, close, http10, expect) = (
            h.method.to_string(),
            h.target.to_string(),
            h.length,
            h.chunked,
            h.close,
            h.http10,
            h.expect,
        );
        let websocket = h
            .websocket
            .map(|key| (key.to_string(), h.websocket_version.map(str::to_string)));
        let too_large = |ops: &Ops| {
            let body = ops.with(|_, d| d.sentence(Code::BodyTooLarge, ""));
            Answer::new(Code::BodyTooLarge.status(), TEXT, body.into_bytes())
        };
        if length > bounds.body_most {
            if send(&mut stream, &response(&too_large(&ops), true, true)).await {
                linger(&mut stream).await;
            }
            return;
        }
        // A client that waits to be told to send its body is told.
        if expect
            && (chunked || length > 0)
            && buf.len() == end
            && !send(&mut stream, b"HTTP/1.1 100 Continue\r\n\r\n").await
        {
            return;
        }
        // The body: its length, or its chunks, within the same clock.
        let (body, taken) = if chunked {
            loop {
                match chunks(&buf[end..], bounds.body_most) {
                    Chunks::Whole(body, taken) => break (body, taken),
                    // The sizes, their extensions and the trailers are
                    // held too: twice the body's most, all told. Else
                    // they grow the buffer for the whole clock, read
                    // again from the start at every piece.
                    Chunks::More if buf.len() - end > bounds.body_most.saturating_mul(2) => {
                        if send(&mut stream, &response(&too_large(&ops), true, true)).await {
                            linger(&mut stream).await;
                        }
                        return;
                    }
                    Chunks::More => {}
                    Chunks::TooLarge => {
                        if send(&mut stream, &response(&too_large(&ops), true, true)).await {
                            linger(&mut stream).await;
                        }
                        return;
                    }
                    Chunks::Bad => {
                        let _ = send(&mut stream, &response(&Answer::empty(400), true, true)).await;
                        return;
                    }
                }
                if !matches!(
                    halt.unless(more(&mut stream, &mut buf, left())).await,
                    Some(true)
                ) {
                    return;
                }
            }
        } else {
            while buf.len() < end + length {
                if !matches!(
                    halt.unless(more(&mut stream, &mut buf, left())).await,
                    Some(true)
                ) {
                    return;
                }
            }
            (buf[end..end + length].to_vec(), length)
        };
        let (path, query) = target.split_once('?').unwrap_or((&target, ""));
        // The quote stream takes the connection.
        if port == Port::Api && path == "/quote/stream" && method == "GET" {
            let read = buf.split_off(end + taken);
            let query = query.to_string();
            crate::ws::serve(stream, read, websocket, query, ops, halt).await;
            return;
        }
        let request = Request {
            method: &method,
            path,
            query,
            body: &body,
        };
        let answer = ops.answer(port, &request).await;
        let close = close || halt.is_halted();
        let bytes = response_in(&answer, method != "HEAD", close, http10);
        if !send(&mut stream, &bytes).await || close {
            return;
        }
        buf.drain(..end + taken);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The settings by default, every request's record kept: what these
    /// tests read.
    fn quoting() -> dad_router::Settings {
        let mut settings = dad_router::Settings::default();
        settings.log.quotes = dad_router::settings::LogQuotes::All;
        settings
    }

    use std::io::{Read, Write};
    use std::time::Instant;

    use crate::log::tests::Gate;

    /// **An alarm of the self-check is a line when it turns on and when it
    /// turns off**, once each; other warnings, and an alarm still on, are
    /// none.
    #[test]
    fn an_alarm_is_said_when_it_turns_on_and_off() {
        let codes = |c: &[&str]| c.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let first = codes(&["memory_unlimited", "unroutable:VenueA"]);
        assert_eq!(
            alarms_turned(&[], &first),
            [("unroutable:VenueA".to_string(), true)]
        );
        let second = codes(&[
            "memory_unlimited",
            "unroutable:VenueA",
            "selfcheck_blind:VenueB",
            "selfcheck_dropping",
        ]);
        assert_eq!(
            alarms_turned(&first, &second),
            [
                ("selfcheck_blind:VenueB".to_string(), true),
                ("selfcheck_dropping".to_string(), true)
            ]
        );
        assert!(alarms_turned(&second, &second).is_empty());
        let third = codes(&["selfcheck_dropping", "selfcheck_off"]);
        assert_eq!(
            alarms_turned(&second, &third),
            [
                ("unroutable:VenueA".to_string(), false),
                ("selfcheck_blind:VenueB".to_string(), false)
            ]
        );
    }

    /// A port served on a runtime of one worker, as `bounds` say.
    struct Served {
        port: u16,
        halt: Halt,
        rt: tokio::runtime::Runtime,
    }

    impl Drop for Served {
        fn drop(&mut self) {
            self.halt.halt();
        }
    }

    fn served(log: &Log, bounds: Bounds) -> Served {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("a runtime");
        let ops = Arc::new(Ops::new(log.clone()));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let port = listener.local_addr().expect("its address").port();
        listener.set_nonblocking(true).expect("non-blocking");
        let halt = Halt::new();
        {
            let _inside = rt.enter();
            let listener = TcpListener::from_std(listener).expect("a listener");
            rt.spawn(serve_with(listener, Port::Api, ops, halt.clone(), bounds));
        }
        Served { port, halt, rt }
    }

    fn quiet() -> Log {
        Log::start(&quoting(), Box::new(std::io::sink())).expect("the log")
    }

    /// `pieces` written to `port` `pause` apart, and what came back until
    /// the server closed.
    fn ask(port: u16, pieces: &[&[u8]], pause: Duration) -> String {
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).expect("the port");
        for (i, piece) in pieces.iter().enumerate() {
            if i > 0 {
                std::thread::sleep(pause);
            }
            if stream.write_all(piece).is_err() {
                break;
            }
        }
        let mut answer = Vec::new();
        let _ = stream.read_to_end(&mut answer);
        String::from_utf8_lossy(&answer).to_string()
    }

    /// A GET of `/health` whose head is `size` bytes, its blank line
    /// included.
    fn head_of(size: usize) -> Vec<u8> {
        let start = "GET /health HTTP/1.1\r\nconnection: close\r\nx: ";
        let filler = size - start.len() - 4;
        format!("{start}{}\r\n\r\n", "a".repeat(filler)).into_bytes()
    }

    /// **A port holds `listen.max_connections` connections at most**: past
    /// them one accepted is closed at once, unread, and counted; one that
    /// closes gives its seat back (red: the third answered, every
    /// connection held).
    #[test]
    fn a_port_holds_its_most_connections_and_closes_the_next() {
        let log = quiet();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("a runtime");
        let ops = Arc::new(Ops::new(log.clone()));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let port = listener.local_addr().expect("its address").port();
        listener.set_nonblocking(true).expect("non-blocking");
        let halt = Halt::new();
        let bounds = Bounds {
            connections: 2,
            ..Bounds::default()
        };
        {
            let _inside = rt.enter();
            let listener = TcpListener::from_std(listener).expect("a listener");
            rt.spawn(serve_with(
                listener,
                Port::Api,
                ops.clone(),
                halt.clone(),
                bounds,
            ));
        }
        let health = b"GET /health HTTP/1.1\r\nconnection: close\r\n\r\n";
        let connect = || std::net::TcpStream::connect(("127.0.0.1", port)).expect("the port");
        // Two held open, each answered once and kept alive.
        let mut held: Vec<std::net::TcpStream> = (0..2)
            .map(|_| {
                let mut c = connect();
                c.write_all(b"GET /health HTTP/1.1\r\n\r\n")
                    .expect("written");
                let mut buf = [0u8; 256];
                let n = c.read(&mut buf).expect("an answer");
                assert!(buf[..n].starts_with(b"HTTP/1.1 200 "));
                c
            })
            .collect();
        let begun = Instant::now();
        let third = ask(port, &[health], Duration::ZERO);
        assert_eq!(third, "", "the third is closed unread");
        assert!(begun.elapsed() < Duration::from_secs(2));
        assert_eq!(ops.refused_on("api"), Some(1));
        assert_eq!(ops.refused_on("metrics"), Some(0));
        drop(held.pop());
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            let answer = ask(port, &[health], Duration::ZERO);
            if answer.starts_with("HTTP/1.1 200 ") {
                break;
            }
            assert!(Instant::now() < until, "the seat never came back");
            std::thread::sleep(Duration::from_millis(20));
        }
        let text = String::from_utf8(ops.metrics().body).expect("text");
        assert!(
            text.contains("dad_router_connections_refused_total{port=\"api\"} "),
            "{text}"
        );
        drop(held);
        halt.halt();
        drop(rt);
        log.stop();
    }

    /// A head of 16 KiB is read, one byte more is 431, in one piece or
    /// split before its end; a body of 256 KiB is read, one byte more is
    /// 413 with today's words.
    #[test]
    fn the_head_and_the_body_are_held_at_their_most() {
        let log = quiet();
        let s = served(&log, Bounds::default());
        let pause = Duration::from_millis(20);
        let most = head_of(HEAD_MOST);
        let over = head_of(HEAD_MOST + 1);
        assert!(ask(s.port, &[&most], pause).starts_with("HTTP/1.1 200 OK"));
        assert!(ask(s.port, &[&most[..9000], &most[9000..]], pause).ends_with("\r\n\r\nok"));
        assert!(ask(s.port, &[&over], pause).starts_with("HTTP/1.1 431 "));
        let split = ask(s.port, &[&over[..9000], &over[9000..]], pause);
        assert!(split.starts_with("HTTP/1.1 431 "), "{split}");
        let post = |n: usize| {
            let head =
                format!("POST /x HTTP/1.1\r\ncontent-length: {n}\r\nconnection: close\r\n\r\n");
            let mut bytes = head.into_bytes();
            bytes.extend(std::iter::repeat_n(b'a', n));
            bytes
        };
        let read = ask(s.port, &[&post(BODY_MOST)], pause);
        assert!(
            read.starts_with("HTTP/1.1 404 "),
            "{}",
            &read[..40.min(read.len())]
        );
        let refused = ask(s.port, &[&post(BODY_MOST + 1)], pause);
        assert!(refused.starts_with("HTTP/1.1 413 "), "{refused}");
        assert!(refused.ends_with("Failed to buffer the request body: length limit exceeded"));
        drop(s);
        log.stop();
    }

    /// **A body in chunks is read**, its trailers too, and the connection
    /// goes on: the request after it is answered; past 256 KiB of data it
    /// is 413, and chunks that do not read are 400 (red: a body in chunks
    /// taken as empty and its connection closed).
    #[test]
    fn a_body_in_chunks_is_read_and_its_connection_goes_on() {
        let log = quiet();
        let s = served(&log, Bounds::default());
        let chunked = b"POST /x HTTP/1.1\r\ntransfer-encoding: chunked\r\n\r\n5;x=1\r\nhello\r\n6\r\n world\r\n0\r\na-trailer: 1\r\n\r\nGET /health HTTP/1.1\r\nconnection: close\r\n\r\n";
        let answer = ask(s.port, &[chunked], Duration::ZERO);
        assert!(answer.starts_with("HTTP/1.1 404 "), "{answer}");
        assert_eq!(answer.matches("HTTP/1.1 ").count(), 2, "{answer}");
        assert!(answer.ends_with("\r\n\r\nok"), "{answer}");
        assert_eq!(
            chunks(b"5\r\nhello\r\n0\r\n\r\n", 1 << 10),
            Chunks::Whole(b"hello".to_vec(), 15)
        );
        assert_eq!(chunks(b"5\r\nhel", 1 << 10), Chunks::More);
        assert_eq!(chunks(b"zz\r\n", 1 << 10), Chunks::Bad);
        assert_eq!(chunks(b"5\r\nhelloXX0\r\n\r\n", 1 << 10), Chunks::Bad);
        assert_eq!(chunks(b"401\r\n", 1 << 10), Chunks::TooLarge);
        let mut over = format!("{:x}\r\n", (256 << 10) + 1).into_bytes();
        over.extend(std::iter::repeat_n(b'a', (256 << 10) + 1));
        let mut head = b"POST /x HTTP/1.1\r\ntransfer-encoding: chunked\r\n\r\n".to_vec();
        head.extend(over);
        let refused = ask(s.port, &[&head], Duration::ZERO);
        assert!(
            refused.starts_with("HTTP/1.1 413 "),
            "{}",
            &refused[..40.min(refused.len())]
        );
        drop(s);
        log.stop();
    }

    /// **A body in chunks is held with its framing**: sizes with long
    /// extensions, or trailers that never end, are 413 once they pass
    /// twice the body's most, not read for the whole clock (red: no
    /// answer, the connection read until `head_in`).
    #[test]
    fn the_framing_of_a_body_in_chunks_is_held_too() {
        let log = quiet();
        let bounds = Bounds {
            body_most: 1 << 10,
            ..Bounds::default()
        };
        let s = served(&log, bounds);
        let start =
            b"POST /x HTTP/1.1\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n".to_vec();
        let mut trailers = start.clone();
        trailers.extend_from_slice(b"1\r\na\r\n0\r\n");
        trailers.extend(b"x: y\r\n".iter().copied().cycle().take(6 << 10));
        let mut extended = start.clone();
        for _ in 0..8 {
            extended.extend_from_slice(b"1;");
            extended.extend(std::iter::repeat_n(b'e', 1000));
            extended.extend_from_slice(b"\r\na\r\n");
        }
        for (what, bytes) in [("trailers", &trailers), ("extensions", &extended)] {
            let begun = Instant::now();
            let answer = ask(s.port, &[bytes], Duration::ZERO);
            assert!(
                answer.starts_with("HTTP/1.1 413 "),
                "{what}: {}",
                &answer[..40.min(answer.len())]
            );
            assert!(
                begun.elapsed() < Duration::from_secs(3),
                "{what}: answered at once"
            );
        }
        // Small chunks within the bound are read.
        let mut small = start;
        for _ in 0..100 {
            small.extend_from_slice(b"1\r\na\r\n");
        }
        small.extend_from_slice(b"0\r\n\r\n");
        let answer = ask(s.port, &[&small], Duration::ZERO);
        assert!(answer.starts_with("HTTP/1.1 404 "), "{answer}");
        drop(s);
        log.stop();
    }

    /// **A client that waits to send its body is told `100 Continue`**, and
    /// then answered; a 405 says what its path takes (`Allow`); an
    /// HTTP/1.0 request is answered in HTTP/1.0 (red: none of the three).
    #[test]
    fn continue_allow_and_the_version_are_said() {
        let log = quiet();
        let s = served(&log, Bounds::default());
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", s.port)).expect("the port");
        stream
            .write_all(b"POST /x HTTP/1.1\r\ncontent-length: 2\r\nexpect: 100-continue\r\nconnection: close\r\n\r\n")
            .expect("sent");
        let mut first = [0u8; 25];
        stream.read_exact(&mut first).expect("told to go on");
        assert_eq!(&first, b"HTTP/1.1 100 Continue\r\n\r\n");
        stream.write_all(b"{}").expect("the body");
        let mut rest = String::new();
        let _ = stream.read_to_string(&mut rest);
        assert!(rest.starts_with("HTTP/1.1 404 "), "{rest}");
        let answer = ask(
            s.port,
            &[b"POST /health HTTP/1.1\r\nconnection: close\r\n\r\n"],
            Duration::ZERO,
        );
        assert!(answer.contains("\r\nallow: GET,HEAD\r\n"), "{answer}");
        let answer = ask(s.port, &[b"GET /health HTTP/1.0\r\n\r\n"], Duration::ZERO);
        assert!(answer.starts_with("HTTP/1.0 200 OK\r\n"), "{answer}");
        drop(s);
        log.stop();
    }

    /// A connection with no request is closed after `idle`; a request's
    /// head and its body arrive within `head_in` of its first byte, one
    /// clock for both.
    #[test]
    fn a_connection_idles_its_while_and_a_request_arrives_within_one_clock() {
        let log = quiet();
        let bounds = Bounds {
            idle: Duration::from_millis(300),
            head_in: Duration::from_millis(400),
            ..Bounds::default()
        };
        let s = served(&log, bounds);
        let opened = Instant::now();
        assert_eq!(ask(s.port, &[], Duration::ZERO), "");
        let idled = opened.elapsed();
        assert!(idled >= Duration::from_millis(250), "{idled:?}");
        assert!(idled < Duration::from_secs(3), "{idled:?}");
        let pause = Duration::from_millis(150);
        let head = b"POST /x HTTP/1.1\r\ncontent-length: 5\r\nconnection: close\r\n\r\n";
        // Head and body within 400 ms of the first byte: answered.
        let answered = ask(s.port, &[&head[..], b"hello"], pause);
        assert!(answered.starts_with("HTTP/1.1 404 "), "{answered}");
        // The head over 300 ms, its body 300 ms later: within 400 ms of
        // the head's end, past 400 ms of its first byte: closed unanswered.
        let late = ask(
            s.port,
            &[&head[..10], &head[10..30], &head[30..], b"hello"],
            pause,
        );
        assert_eq!(late, "");
        drop(s);
        log.stop();
    }

    /// **A request that waits for the log does not hold its thread**: on
    /// a runtime of one worker, `/health` is answered while a request
    /// waits for a full ring.
    /// **`/venues` is answered 200 before the router has started**, with
    /// what the modules say, in the order of their identifiers, nothing
    /// served yet (red: 503 while the sources connect).
    #[test]
    fn the_venues_are_answered_before_the_router_has_started() {
        let log = quiet();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("a runtime");
        let ops = Arc::new(Ops::new(log.clone()));
        ops.know_venues(vec![
            &dad_testkit::KIT_WALK,
            &dad_testkit::KIT_CURVE,
            &dad_testkit::KIT_VAULTS,
        ]);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let port = listener.local_addr().expect("its address").port();
        listener.set_nonblocking(true).expect("non-blocking");
        let halt = Halt::new();
        {
            let _inside = rt.enter();
            let listener = TcpListener::from_std(listener).expect("a listener");
            rt.spawn(serve(listener, Port::Api, ops, halt.clone(), CONNECTIONS));
        }
        let answer = ask(
            port,
            &[b"GET /venues HTTP/1.1\r\nconnection: close\r\n\r\n"],
            Duration::ZERO,
        );
        assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");
        let body: serde_json::Value =
            serde_json::from_str(answer.split_once("\r\n\r\n").unwrap().1).unwrap();
        let rows = body["venues"].as_array().unwrap();
        let dex: Vec<&str> = rows.iter().map(|r| r["dex"].as_str().unwrap()).collect();
        assert_eq!(dex, ["Kit Curve", "Kit Vaults", "Kit Walk"]);
        for row in rows {
            // As a router not ready has always answered: built and served,
            // nothing declined.
            assert_eq!(
                (row["buildable"].clone(), row["servable"].clone()),
                (true.into(), true.into()),
                "{row}"
            );
            assert!(row.get("declined").is_none(), "{row}");
            assert_eq!(row["indexedPools"], 0);
            assert_eq!(row["oracle"]["verdict"], "nodata");
        }
        halt.halt();
        drop(rt);
        log.stop();
    }

    #[test]
    fn health_is_answered_while_a_request_waits_for_the_log() {
        let gate = Gate::closed();
        let block = Record::new(Level::Info, "x").bytes();
        let settings = quoting();
        let log = Log::with(
            &settings,
            Box::new(gate.clone()),
            crate::log::RESERVE + 2 * block,
            Duration::from_millis(600),
        )
        .expect("the log");
        for _ in 0..3 {
            log.event(Record::new(Level::Info, "x"));
        }
        let s = served(&log, Bounds::default());
        let port = s.port;
        let waiting = std::thread::spawn(move || {
            let asked = Instant::now();
            let answer = ask(
                port,
                &[b"GET /quote HTTP/1.1\r\nconnection: close\r\n\r\n"],
                Duration::ZERO,
            );
            (answer, asked.elapsed())
        });
        std::thread::sleep(Duration::from_millis(100));
        let asked = Instant::now();
        let health = ask(
            port,
            &[b"GET /health HTTP/1.1\r\nconnection: close\r\n\r\n"],
            Duration::ZERO,
        );
        let health_took = asked.elapsed();
        let (answer, waited) = waiting.join().expect("the request");
        assert!(health.ends_with("\r\n\r\nok"), "{health}");
        assert!(health_took < Duration::from_millis(300), "{health_took:?}");
        assert!(answer.starts_with("HTTP/1.1 503 "), "{answer}");
        assert!(waited >= Duration::from_millis(600), "{waited:?}");
        gate.open();
        let _ = &s.rt;
        drop(s);
        log.stop();
    }

    #[test]
    fn a_head_frames_its_request_and_one_that_does_not_read_is_none() {
        let h = head(b"GET /ready?x=1 HTTP/1.1\r\nHost: a\r\nContent-Length: 3\r\n\r\n")
            .expect("reads");
        assert_eq!(
            (h.method, h.target, h.length, h.close),
            ("GET", "/ready?x=1", 3, false)
        );
        let h = head(b"GET / HTTP/1.0\r\n\r\n").expect("reads");
        assert!(h.close && h.http10);
        let h = head(b"POST / HTTP/1.1\r\nContent-Length: 2\r\ncontent-length: 2\r\n\r\n")
            .expect("the same length twice reads");
        assert_eq!(h.length, 2);
        let h = head(b"GET / HTTP/1.1\r\nConnection: Close\r\n\r\n").expect("reads");
        assert!(h.close);
        for bad in [
            &b"GET /\r\n\r\n"[..],
            b"GET / HTTP/2\r\n\r\n",
            b"GET nothing HTTP/1.1\r\n\r\n",
            b"GET / HTTP/1.1\r\nno colon\r\n\r\n",
            b"POST / HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\n",
            b"POST / HTTP/1.1\r\nContent-Length: -1\r\n\r\n",
            // Whitespace before the colon, an empty name, a name of more
            // than a token.
            b"POST / HTTP/1.1\r\nContent-Length : 2\r\n\r\n",
            b"POST / HTTP/1.1\r\n: 2\r\n\r\n",
            b"POST / HTTP/1.1\r\nContent Length: 2\r\n\r\n",
            // A line folded onto the one before.
            b"POST / HTTP/1.1\r\nx: 1\r\n content-length: 2\r\n\r\n",
            b"POST / HTTP/1.1\r\nx: 1\r\n\tcontent-length: 2\r\n\r\n",
            // A length that is not digits alone.
            b"POST / HTTP/1.1\r\nContent-Length: +2\r\n\r\n",
            b"POST / HTTP/1.1\r\nContent-Length: 0x2\r\n\r\n",
            b"POST / HTTP/1.1\r\nContent-Length: \r\n\r\n",
            // Chunks and a length together; a coding that is not chunks.
            b"POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\nContent-Length: 2\r\n\r\n",
            b"POST / HTTP/1.1\r\nContent-Length: 2\r\nTransfer-Encoding: chunked\r\n\r\n",
            b"POST / HTTP/1.1\r\nTransfer-Encoding: gzip\r\n\r\n",
        ] {
            assert!(head(bad).is_none(), "{}", String::from_utf8_lossy(bad));
        }
    }
}
