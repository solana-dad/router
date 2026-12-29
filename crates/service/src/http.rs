//! **The request surface**: the paths of the request port beside
//! `/health` and `/ready`, each answered by the router's library and
//! written by the wire's pure functions ([`dad_api`]).
//!
//! | Path | Answers |
//! |---|---|
//! | `GET /quote` (the query), `POST /quote` (a JSON body) | [`dad_router::Router::quote_request`], written by [`dad_api::quote`] |
//! | `POST /swap-instructions`, `POST /swap` | [`dad_router::Router::build`], written by [`dad_api::build`] |
//! | `/quote` naming `userPublicKey` | the pair quoted and built by one [`dad_router::Router::build`], the quote written by [`dad_api::quote`] with the build in its `build` |
//! | `POST /tx/v1` | [`dad_api::txv1`]: no state, answered ready or not |
//! | `GET /venues` | [`dad_router::Router::venue_facts`], written by [`dad_api::venues`] |
//! | `GET /quote/stream` | the quote stream (`ws.rs`) |
//!
//! The paths and their methods are [`dad_api::paths::PATHS`]: another
//! method on one of them is 405 with no body, a path not there is 404
//! `{"error":"not_found","reason":"no such route"}`.
//!
//! **What is read first.** A request that does not read is its 400
//! whether or not the router is ready, as it has always been: a client's
//! mistake does not change by waiting. Then a router that is not ready
//! answers 503 `not_ready` with every red. A request refused before its
//! quote was made carries a new quote id, but a body that is not the
//! request's shape at all, which carries none.
//!
//! **Limits** ([`crate::limits`]): at most `request.in_flight` requests
//! of this surface at once, past them 503 `not_ready` `overloaded`; a
//! quote answered within `request.quote_ms`, a build within
//! `request.build_ms`, else 503 `not_ready` `request_deadline`.
//!
//! **`Server-Timing`.** `/quote` and the builds answer each stage they
//! ran with its milliseconds (`read`, `quote`, `build`, `write`) and the
//! whole request's (`total`), whatever the answer.
//!
//! **One line a request.** A quote's line is its record, which the router
//! keeps in the log's ring before it answers (the journal): `/quote` writes
//! no line of its own beside it. Every other answer of this surface (a
//! build, a 400, a 503, `/venues`, `/tx/v1`) is the line `request`, its
//! path, status and code, the quote id it carries and the microseconds,
//! put in the ring before the answer is sent (`ops.rs`).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dad_api::build::{BuildAsk, Context};
use dad_api::codes::{Body, Reason};
use dad_api::labels::Venues;
use dad_api::parse::{self, Refused};
use dad_api::paths::{self, Path, Port};
use dad_api::quote::Stamp;
use dad_api::shapes::{BuildRequest, ErrorBody, QuoteRequest, QuoteResponse};
use dad_api::{Code, Dialect, English, Plan};
use dad_metrics::{Counter, Family, Histogram, Metric, Report};
use dad_router::{Quoted, Router};
use dad_venue::Address;

use crate::log::{Level, Record};
use crate::ops::{Answer, Ops, Request, JSON, TEXT};

/// **What the surface counts, and how many requests it holds.**
pub struct Surface {
    in_flight: AtomicUsize,
    /// `request.in_flight`, once the router has started.
    most: AtomicUsize,
    declines: Family<Counter>,
    build_declines: Family<Counter>,
    builds: Counter,
    overloaded: Counter,
    /// Answered 503 before the router had started.
    early: Counter,
    deadlines: Family<Counter>,
    quote_latency: Histogram,
    build_latency: Histogram,
    /// Quote requests: every `/quote` read as a request, whatever its
    /// answer, and every quote of a stream.
    quotes: Counter,
}

/// The bounds of the requests' times, in microseconds, as they have always
/// been.
pub const LATENCY_US: [u64; 12] = [
    50, 100, 200, 500, 1_000, 2_000, 5_000, 10_000, 25_000, 100_000, 250_000, 1_000_000,
];

/// **The words a decline is counted by**: the `reason` of each code an
/// answer is declined with, each once, in the order of the codes.
pub fn decline_reasons() -> Vec<&'static str> {
    let mut words: Vec<&'static str> = Vec::new();
    for code in Code::ALL {
        let row = code.row();
        if row.error != "declined" {
            continue;
        }
        if let Reason::Word(word) = row.reason {
            if !words.contains(&word) {
                words.push(word);
            }
        }
    }
    words
}

/// The paths a deadline is counted by.
const TIMED: [&str; 2] = ["quote", "build"];

impl Default for Surface {
    fn default() -> Surface {
        Surface::new()
    }
}

impl Surface {
    pub fn new() -> Surface {
        let reasons = decline_reasons();
        let family = |key| {
            Family::new(key, &reasons, Counter::new).unwrap_or_else(|_| {
                Family::new(key, &[], Counter::new).unwrap_or_else(|_| unreachable!())
            })
        };
        Surface {
            in_flight: AtomicUsize::new(0),
            most: AtomicUsize::new(crate::limits::IN_FLIGHT),
            declines: family("reason"),
            build_declines: family("reason"),
            builds: Counter::new(),
            overloaded: Counter::new(),
            early: Counter::new(),
            deadlines: Family::new("path", &TIMED, Counter::new)
                .unwrap_or_else(|_| unreachable!("two values, a valid key")),
            quote_latency: Histogram::new(&LATENCY_US)
                .unwrap_or_else(|_| unreachable!("bounds that go up")),
            build_latency: Histogram::new(&LATENCY_US)
                .unwrap_or_else(|_| unreachable!("bounds that go up")),
            quotes: Counter::new(),
        }
    }

    /// A quote request counted: a `/quote` read as one, or a stream's.
    pub fn quote_counted(&self) {
        self.quotes.inc();
    }

    /// The most requests held at once: `request.in_flight`.
    pub fn hold_at_most(&self, most: u32) {
        self.most.store(most as usize, Ordering::Relaxed);
    }

    /// **A request held**, or `None` past the most: it is answered 503
    /// `overloaded`.
    fn hold(&self) -> Option<Held<'_>> {
        let most = self.most.load(Ordering::Relaxed);
        let now = self.in_flight.fetch_add(1, Ordering::AcqRel) + 1;
        if now > most {
            self.in_flight.fetch_sub(1, Ordering::AcqRel);
            self.overloaded.inc();
            return None;
        }
        Some(Held(self))
    }

    /// **The requests refused with no quote's record**, since the start, by
    /// the code they were refused with: what no row of `quotes` says.
    pub(crate) fn unrecorded(&self) -> [(Code, u64); 3] {
        // A build past its own may have the record of its quote.
        let late = self.deadlines.get("quote").map_or(0, Counter::get);
        [
            (Code::StoreCold, self.early.get()),
            (Code::Overloaded, self.overloaded.get()),
            (Code::RequestDeadline, late),
        ]
    }

    /// Reports the surface's series: `declines_total{reason}`,
    /// `build_declines_total{reason}`, `builds_total`,
    /// `requests_in_flight`, `requests_overloaded_total`,
    /// `requests_deadline_total{path}`, `quote_latency_us`,
    /// `build_latency_us`.
    pub fn report(&self, out: &mut dyn Report) {
        self.quotes.report(
            out,
            "quotes_total",
            "Quote requests: every /quote read as a request, whatever its answer, and every quote of a stream.",
        );
        self.declines.report(
            out,
            "declines_total",
            "Quotes declined, by the reason the answer says.",
        );
        self.build_declines.report(
            out,
            "build_declines_total",
            "Builds declined, by the reason the answer says.",
        );
        self.builds
            .report(out, "builds_total", "Builds answered with a transaction.");
        out.gauge(
            "requests_in_flight",
            "Requests of the request surface being answered.",
            &[],
            i64::try_from(self.in_flight.load(Ordering::Relaxed)).unwrap_or(i64::MAX),
        );
        self.overloaded.report(
            out,
            "requests_overloaded_total",
            "Requests answered 503 overloaded: request.in_flight were being answered.",
        );
        self.deadlines.report(
            out,
            "requests_deadline_total",
            "Quotes and builds answered 503 request_deadline: not answered within request.quote_ms or request.build_ms.",
        );
        self.quote_latency.report(
            out,
            "quote_latency_us",
            "The time of a /quote request, every answer, in microseconds.",
        );
        self.build_latency.report(
            out,
            "build_latency_us",
            "The time of a /swap-instructions or /swap request, every answer, in microseconds.",
        );
    }

    fn declined(&self, family: &Family<Counter>, code: Code) {
        if let Reason::Word(word) = code.reason() {
            if let Some(counter) = family.get(word) {
                counter.inc();
            }
        }
    }
}

/// A request held: let go when dropped.
struct Held<'a>(&'a Surface);

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.0.in_flight.fetch_sub(1, Ordering::AcqRel);
    }
}

/// **The answer to `request`** on the request port: see [the
/// module](self).
pub(crate) async fn answer(ops: &Ops, request: &Request<'_>) -> Answer {
    let begun = Instant::now();
    let Some(path) = paths::find(Port::Api, request.path) else {
        return not_found(begun);
    };
    if !path.takes(request.method) {
        let mut answer = Answer::empty(Code::MethodNotAllowed.status()).logged(line(
            path,
            Code::MethodNotAllowed.status(),
            Some(Code::MethodNotAllowed),
            None,
            begun,
        ));
        answer.allow = Some(path.allow());
        return answer;
    }
    // `/venues` is always answered: it reads what is known, and waits on
    // nothing.
    if path.path == "/venues" {
        return venues(ops, path, begun);
    }
    let Some(_held) = ops.surface().hold() else {
        let router = ops.router();
        let id = router.as_deref().map(Router::next_quote_id);
        let dialect = dialect(router.as_deref());
        return refusal(
            path,
            &Refused::new(Code::Overloaded, ""),
            dialect,
            id,
            begun,
        );
    };
    match path.path {
        "/quote" => {
            let mut timing = Timing::new(begun);
            let mut answer = quote(ops, path, request, begun, &mut timing).await;
            ops.surface().quote_latency.observe(micros(begun));
            answer.timing = Some(timing.header());
            answer
        }
        "/swap-instructions" | "/swap" => {
            let mut timing = Timing::new(begun);
            let mut answer = build(ops, path, request, begun, &mut timing).await;
            ops.surface().build_latency.observe(micros(begun));
            answer.timing = Some(timing.header());
            answer
        }
        "/tx/v1" => tx(ops, path, request, begun),
        "/venues" => venues(ops, path, begun),
        _ => not_found(begun),
    }
}

fn dialect(router: Option<&Router>) -> &dyn Dialect {
    match router {
        Some(router) => router.dialect(),
        None => &English,
    }
}

/// 404, the path is not one of the surface's.
fn not_found(begun: Instant) -> Answer {
    let code = Code::NotFound;
    let body = ErrorBody {
        error: code.error().to_string(),
        reason: "no such route".to_string(),
        quote_id: None,
        code: None,
        account: None,
        accounts: None,
        venue: None,
        measure: None,
        limit: None,
        against: None,
    };
    let body = serde_json::to_vec(&body).unwrap_or_default();
    let record = Record::new(Level::Info, "request")
        .u64("status", u64::from(code.status()))
        .word("code", code.code())
        .u64("us", micros(begun));
    Answer::new(code.status(), JSON, body).logged(record)
}

fn micros(begun: Instant) -> u64 {
    u64::try_from(begun.elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// The line `request` of an answer of `path`.
fn line(path: &Path, status: u16, code: Option<Code>, id: Option<u64>, begun: Instant) -> Record {
    let mut record = Record::new(Level::Info, "request");
    if let Some(id) = id {
        record = record.quote_id(id);
    }
    record = record
        .word("path", path.path)
        .u64("status", u64::from(status));
    if let Some(code) = code {
        record = record.word("code", code.code());
    }
    record.u64("us", micros(begun))
}

/// **A refusal, as the wire writes it**, with `id` as its `quoteId`, and
/// its line.
fn refusal(
    path: &Path,
    refused: &Refused,
    dialect: &dyn Dialect,
    id: Option<u64>,
    begun: Instant,
) -> Answer {
    reply(refused, dialect, id).logged(line(
        path,
        refused.code.status(),
        Some(refused.code),
        id,
        begun,
    ))
}

/// A refusal's answer, with no line.
fn reply(refused: &Refused, dialect: &dyn Dialect, id: Option<u64>) -> Answer {
    let id = id.map(parse::quote_id);
    let reply = refused.reply(dialect, id.as_deref());
    let kind = match refused.code.body() {
        Body::Text => TEXT,
        Body::Empty => "",
        Body::Envelope | Body::NotReady | Body::LowLiquidity => JSON,
    };
    Answer::new(reply.status, kind, reply.to_vec())
}

/// 503 `not_ready` before the router has started: its sources are being
/// reached.
pub(crate) fn starting(ops: &Ops) -> Refused {
    ops.surface().early.inc();
    Refused::not_ready(vec![dad_api::Said {
        code: Code::StoreCold,
        name: None,
        detail: "the router is starting".to_string(),
    }])
}

/// A query string's pairs, decoded as a form is: `+` a space, `%xx` its
/// byte, text that is not UTF-8 read with a replacement.
pub fn query_pairs(query: &str) -> Vec<(String, String)> {
    fn decode(text: &str) -> String {
        let bytes = text.as_bytes();
        // Nothing encoded, as a mint or an amount is: the text itself.
        if !bytes.iter().any(|b| matches!(b, b'+' | b'%')) {
            return text.to_owned();
        }
        let mut out = Vec::with_capacity(bytes.len());
        let mut at = 0;
        while at < bytes.len() {
            match bytes[at] {
                b'+' => out.push(b' '),
                b'%' if at + 2 < bytes.len() => {
                    let hex = |b: u8| (b as char).to_digit(16);
                    match (hex(bytes[at + 1]), hex(bytes[at + 2])) {
                        (Some(h), Some(l)) => {
                            out.push((h * 16 + l) as u8);
                            at += 2;
                        }
                        _ => out.push(b'%'),
                    }
                }
                b => out.push(b),
            }
            at += 1;
        }
        String::from_utf8(out)
            .unwrap_or_else(|text| String::from_utf8_lossy(text.as_bytes()).into_owned())
    }
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (decode(key), decode(value))
        })
        .collect()
}

/// **`/quote`**: the request read (400), the router ready (503), the quote
/// within `request.quote_ms` (503 `request_deadline`), written.
async fn quote(
    ops: &Ops,
    path: &Path,
    request: &Request<'_>,
    begun: Instant,
    timing: &mut Timing,
) -> Answer {
    let router = ops.router();
    let read: Result<QuoteRequest, Refused> = if request.method == "POST" {
        parse::from_body(request.body)
    } else {
        let pairs = query_pairs(request.query);
        parse::from_query(pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())))
    };
    let req = match read {
        Ok(req) => req,
        Err(refused) => return refusal(path, &refused, dialect(router.as_deref()), None, begun),
    };
    // Read as a quote request: counted, whatever its answer.
    ops.surface().quote_counted();
    let Some(router) = router else {
        return refusal(path, &starting(ops), &English, None, begun);
    };
    if names_wallet(request) {
        return Box::pin(quote_and_build(
            ops, path, request, &router, &req, begun, timing,
        ))
        .await;
    }
    let dialect = router.dialect();
    let venues = router.wire_venues();
    let settings = router.settings();
    let read =
        dad_api::quote::read_with(&req, &venues, settings.route.work, settings.guard.limits())
            .and_then(|asked| dad_api::quote::next(&req).map(|next| (asked, next)));
    let (asked, next) = match read {
        Ok(read) => read,
        Err(refused) => {
            let id = router.next_quote_id();
            return refusal(path, &refused, dialect, Some(id), begun);
        }
    };
    timing.mark("read");
    let within = Duration::from_millis(u64::from(router.settings().request.quote_ms));
    let quoted = match tokio::time::timeout(within, router.quote_request(&asked)).await {
        Ok(quoted) => quoted,
        Err(_) => {
            ops.surface().deadlines.get("quote").map(Counter::inc);
            let id = router.next_quote_id();
            return refusal(
                path,
                &Refused::new(Code::RequestDeadline, ""),
                dialect,
                Some(id),
                begun,
            );
        }
    };
    let quoted = match quoted {
        Ok(quoted) => quoted,
        Err(refused) if refused.code == Code::LogBehind => {
            // No line: the ring had no room for the quote's record.
            ops.log().refused();
            return reply(&refused, dialect, Some(router.next_quote_id()));
        }
        Err(refused) => {
            let id = router.next_quote_id();
            return refusal(path, &refused, dialect, Some(id), begun);
        }
    };
    timing.mark("quote");
    // The quote's record is its line: none of the surface's beside it.
    let id = quoted.quote_id;
    let refused = match &quoted.answer {
        Ok(found) => match written(&router, found, &quoted, next, &venues) {
            Ok(written) => {
                let body = crate::ops::quote_json(&written);
                timing.mark("write");
                return Answer::new(200, JSON, body);
            }
            Err(refused) => refused,
        },
        Err(none) => dad_api::quote::refused(none, &venues),
    };
    ops.surface()
        .declined(&ops.surface().declines, refused.code);
    reply(&refused, dialect, Some(id))
}

/// **A quote written**, with the swaps that follow it where the request
/// names some (`next`, [`Router::next`]): each written as a quote is, with
/// the quote's id and no ticket.
fn written(
    router: &Router,
    found: &dad_search::route::Answer,
    quoted: &Quoted,
    next: &[u64],
    venues: &Venues<'_>,
) -> Result<QuoteResponse, Refused> {
    let stamp = quoted.stamp();
    let mut written = dad_api::quote::answer(found, &quoted.asked, venues, &stamp)?;
    if next.is_empty() {
        return Ok(written);
    }
    let unsigned = Stamp {
        ticket: None,
        ..stamp
    };
    let mut quotes = Vec::with_capacity(next.len());
    for (answer, asked) in router.next(found, &quoted.asked, next)? {
        quotes.push(dad_api::quote::answer(&answer, &asked, venues, &unsigned)?);
    }
    written.next = Some(quotes);
    Ok(written)
}

/// The seconds since 1970.
pub(crate) fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// **`/swap-instructions` and `/swap`**: the request read (400), with the
/// router's venues and tickets; the build within `request.build_ms` (503
/// `request_deadline`), written.
async fn build(
    ops: &Ops,
    path: &Path,
    request: &Request<'_>,
    begun: Instant,
    timing: &mut Timing,
) -> Answer {
    let router = ops.router();
    let req: BuildRequest = match parse::from_body(request.body) {
        Ok(req) => req,
        Err(refused) => return refusal(path, &refused, dialect(router.as_deref()), None, begun),
    };
    let Some(router) = router else {
        return refusal(path, &starting(ops), &English, None, begun);
    };
    let dialect = router.dialect();
    let id = router.next_quote_id();
    let read = {
        let tickets = router.tickets(now_unix());
        dad_api::build::read(&req, &context(&router, &tickets))
    };
    let ask: BuildAsk = match read {
        Ok(ask) => ask,
        Err(refused) => return refusal(path, &refused, dialect, Some(id), begun),
    };
    timing.mark("read");
    let building = match built(ops, path, &router, &ask, id, begun).await {
        Ok(building) => building,
        Err(answer) => return *answer,
    };
    timing.built(&building);
    let venues = router.wire_venues();
    match dad_api::build::answer(
        &building.built,
        &ask,
        &building.routes,
        &venues,
        &building.stamp,
    ) {
        Ok(written) => {
            ops.surface().builds.inc();
            let body = crate::ops::build_json(&written);
            timing.mark("write");
            Answer::new(200, JSON, body).logged(line(
                path,
                200,
                None,
                Some(building.stamp.quote_id),
                begun,
            ))
        }
        Err(refused) => refusal(path, &refused, dialect, Some(id), begun),
    }
}

/// What a build request is read with on `router`.
pub(crate) fn context<'a>(
    router: &'a Router,
    tickets: &'a dyn dad_api::build::Tickets,
) -> Context<'a> {
    let settings = router.settings();
    Context {
        venues: router.wire_venues(),
        tickets,
        tip_account: settings.build.tip_account.unwrap_or_default(),
        work: settings.route.work,
        limits: settings.guard.limits(),
    }
}

/// **`ask` built** within `request.build_ms`, or the answer it is refused
/// with: a tip with no account to go to (400), past the deadline (503
/// `request_deadline`), the router's refusals and the assembler's
/// declines, each counted.
async fn built(
    ops: &Ops,
    path: &Path,
    router: &Router,
    ask: &BuildAsk,
    id: u64,
    begun: Instant,
) -> Result<dad_router::build::Building, Box<Answer>> {
    let dialect = router.dialect();
    let settings = router.settings();
    if let Some(refused) = no_tip_account(router, ask) {
        return Err(Box::new(refusal(path, &refused, dialect, Some(id), begun)));
    }
    let within = Duration::from_millis(u64::from(settings.request.build_ms));
    // The build's future is large: held apart, so that a request's own
    // stays small on the serving thread's stack.
    let built = match tokio::time::timeout(within, Box::pin(router.build(ask))).await {
        Ok(built) => built,
        Err(_) => {
            ops.surface().deadlines.get("build").map(Counter::inc);
            return Err(Box::new(refusal(
                path,
                &Refused::new(Code::RequestDeadline, ""),
                dialect,
                Some(id),
                begun,
            )));
        }
    };
    built.map_err(|refused| {
        if refused.code == Code::LogBehind {
            ops.log().refused();
        }
        ops.surface()
            .declined(&ops.surface().build_declines, refused.code);
        let answer = reply(&refused, dialect, Some(refused_id(ask, refused.code, id)));
        let (status, code) = (refused.code.status(), Some(refused.code));
        Box::new(answer.logged(line(path, status, code, Some(id), begun)))
    })
}

/// **The `quoteId` a refused build answers with**: where a venue does not
/// serve the wallet, or could not say, that of the quote sent back or of
/// the ticket, as its 200 has it. Any other refusal, a pair, and a plan
/// with no id that reads answer `id`, the request's own, which the line
/// of every one of them has.
fn refused_id(ask: &BuildAsk, code: Code, id: u64) -> u64 {
    if !matches!(code, Code::VenueUnavailable | Code::TraderUnread) {
        return id;
    }
    let routes = match &ask.plan {
        Plan::Pinned(routes) => routes,
        Plan::Ticket(ticket) => &ticket.routes,
        Plan::Pair(_) => return id,
    };
    let kept = routes.quote_id.as_deref();
    kept.and_then(parse::read_quote_id).unwrap_or(id)
}

/// **A tip named only by its lamports, and no tip account** to send it
/// to: the 400 it is refused with.
pub(crate) fn no_tip_account(router: &Router, ask: &BuildAsk) -> Option<Refused> {
    let unnamed = ask
        .tip
        .as_ref()
        .is_some_and(|tip| tip.to == Address::default());
    (router.settings().build.tip_account.is_none() && unnamed).then(|| {
        Refused::bad(
            "a tip named only by its lamports goes to the router's tip account, and this router has none (build.tip_account)",
        )
    })
}

/// **A request's `Server-Timing`**: each stage that ran, in order, with
/// its milliseconds (`read`: the request read; `quote`: the search, the
/// read of what its coins miss among it; `build`: the transaction made,
/// the read of the wallet among it; `write`: the answer written), then
/// the whole request's, `total`. A request refused before a stage says
/// the stages it ran, and its `total`.
pub(crate) struct Timing {
    begun: Instant,
    last: Instant,
    stages: String,
}

impl Timing {
    pub(crate) fn new(begun: Instant) -> Timing {
        Timing {
            begun,
            last: begun,
            stages: String::new(),
        }
    }

    /// The stage `name`, from the last mark to now.
    pub(crate) fn mark(&mut self, name: &str) {
        let now = Instant::now();
        self.add(name, now.saturating_duration_since(self.last));
        self.last = now;
    }

    /// A build's stages: where it quoted its pair, the quote's own time,
    /// then the build's, the rest since the last mark.
    fn built(&mut self, building: &dad_router::build::Building) {
        let now = Instant::now();
        let since = now.saturating_duration_since(self.last);
        if let Some(quoted) = &building.quoted {
            let quote = Duration::from_micros(quoted.micros).min(since);
            self.add("quote", quote);
            self.add("build", since - quote);
        } else {
            self.add("build", since);
        }
        self.last = now;
    }

    fn add(&mut self, name: &str, took: Duration) {
        use std::fmt::Write as _;
        let _ = write!(self.stages, "{name};dur={:.3}, ", took.as_secs_f64() * 1e3);
    }

    /// The header's value.
    pub(crate) fn header(&self) -> String {
        format!(
            "{}total;dur={:.3}",
            self.stages,
            self.begun.elapsed().as_secs_f64() * 1e3
        )
    }
}

/// **Whether a `/quote` request names its wallet** (`userPublicKey`, alias
/// `wallet`): then it is answered with its build.
fn names_wallet(request: &Request<'_>) -> bool {
    if request.method == "POST" {
        let has = |key: &[u8]| request.body.windows(key.len()).any(|w| w == key);
        has(b"\"userPublicKey\"") || has(b"\"wallet\"")
    } else {
        request
            .query
            .split('&')
            .map(|pair| pair.split_once('=').map_or(pair, |(key, _)| key))
            .any(|key| key == "userPublicKey" || key == "wallet")
    }
}

/// **`/quote` with its wallet**: the quote and its build in one call. The
/// request read as `/quote` reads it and as the build of its pair
/// ([`dad_api::build::read_quote`]), the pair quoted and built by one
/// [`Router::build`], within `request.build_ms`; the quote written as
/// `/quote` writes it, the build as `/swap-instructions` writes it in
/// its `build`, both of the one quote, on the state it was priced on.
async fn quote_and_build(
    ops: &Ops,
    path: &Path,
    request: &Request<'_>,
    router: &Router,
    quoted: &QuoteRequest,
    begun: Instant,
    timing: &mut Timing,
) -> Answer {
    let dialect = router.dialect();
    let read: Result<BuildRequest, Refused> = if request.method == "POST" {
        parse::from_body(request.body)
    } else {
        let pairs = query_pairs(request.query);
        BuildRequest::from_query(pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .map_err(|error| parse::unread(&error))
    };
    let id = router.next_quote_id();
    let read = read.and_then(|req| {
        let tickets = router.tickets(now_unix());
        dad_api::build::read_quote(quoted, req, &context(router, &tickets))
    });
    let ask = match read {
        Ok(ask) => ask,
        Err(refused) => return refusal(path, &refused, dialect, Some(id), begun),
    };
    timing.mark("read");
    let building = match built(ops, path, router, &ask, id, begun).await {
        Ok(building) => building,
        Err(answer) => return *answer,
    };
    timing.built(&building);
    let venues = router.wire_venues();
    let Some(quote) = building.quoted.as_ref() else {
        let refused = Refused::new(Code::Internal, "a pair built with no quote");
        return refusal(path, &refused, dialect, Some(id), begun);
    };
    let written = match &quote.answer {
        Ok(found) => dad_api::quote::answer(found, &quote.asked, &venues, &quote.stamp()).and_then(
            |mut written| {
                let build = dad_api::build::answer(
                    &building.built,
                    &ask,
                    &building.routes,
                    &venues,
                    &building.stamp,
                )?;
                written.build = Some(Box::new(build));
                Ok(written)
            },
        ),
        Err(none) => Err(dad_api::quote::refused(none, &venues)),
    };
    match written {
        Ok(written) => {
            ops.surface().builds.inc();
            let body = serde_json::to_vec(&written).unwrap_or_default();
            timing.mark("write");
            Answer::new(200, JSON, body).logged(line(
                path,
                200,
                None,
                Some(building.stamp.quote_id),
                begun,
            ))
        }
        Err(refused) => refusal(path, &refused, dialect, Some(id), begun),
    }
}

/// **`/tx/v1`**: no state read, answered whether or not the router is
/// ready, or started.
fn tx(ops: &Ops, path: &Path, request: &Request<'_>, begun: Instant) -> Answer {
    let router = ops.router();
    let dialect = dialect(router.as_deref());
    let answered = dad_api::txv1::read(request.body).and_then(|req| dad_api::txv1::answer(&req));
    match answered {
        Ok(written) => {
            let body = serde_json::to_vec(&written).unwrap_or_default();
            Answer::new(200, JSON, body).logged(line(path, 200, None, None, begun))
        }
        Err(refused) => refusal(path, &refused, dialect, None, begun),
    }
}

/// **`/venues`**: a row a venue, in the order of their identifiers, what
/// the router knows of each now; 503 before the router has started.
fn venues(ops: &Ops, path: &Path, begun: Instant) -> Answer {
    let body = match ops.router() {
        Some(router) => {
            let rows = router.venue_facts();
            dad_api::venues::body(
                rows.iter().map(|(info, facts)| (*info, facts)),
                router.dialect(),
            )
        }
        // Not started yet: what the modules say, nothing served yet.
        None => {
            let rows = dad_router::venues::starting_rows(ops.known_venues());
            dad_api::venues::body(rows.iter().map(|(info, facts)| (*info, facts)), &English)
        }
    };
    let mut answer = Answer::new(200, JSON, dad_api::venues::to_vec(&body))
        .logged(line(path, 200, None, None, begun));
    answer.at_once = true;
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_query_is_decoded_as_a_form() {
        assert_eq!(
            query_pairs("a=1&b=x+y&c=%41%2C%zz&&d&e=%"),
            [
                ("a".to_string(), "1".to_string()),
                ("b".to_string(), "x y".to_string()),
                ("c".to_string(), "A,%zz".to_string()),
                ("d".to_string(), String::new()),
                ("e".to_string(), "%".to_string()),
            ]
        );
        // Bytes that are not UTF-8 are read with a replacement.
        assert_eq!(
            query_pairs("f=%FFa&%C3%A9=%e2%82"),
            [
                ("f".to_string(), "\u{FFFD}a".to_string()),
                ("\u{e9}".to_string(), "\u{FFFD}".to_string()),
            ]
        );
    }

    #[test]
    fn every_decline_word_of_the_codes_is_counted_and_stale_among_them() {
        let words = decline_reasons();
        for word in [
            "stale",
            "no_route",
            "no_depth",
            "cold_unresolved",
            "missing_account",
            "low_liquidity",
            "unsupported",
            "unbuildable",
        ] {
            assert!(words.contains(&word), "{word}: {words:?}");
        }
    }
}
