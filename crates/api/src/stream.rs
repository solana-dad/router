//! **`GET /quote/stream`, as a state machine**: what a client sends, what
//! is sent back, when each subscription's quote is due again and when it
//! is pushed. No socket and no clock: the caller gives the text a client
//! sent, the time, and each quote it made; this module answers the frames
//! to send.
//!
//! # The protocol, as it has always been
//!
//! Over a WebSocket, JSON text frames:
//!
//! ```text
//! → {"op":"subscribe","id":"s1","minIntervalMs"?:250, …every field of /quote…}
//!   (a subscribe on a live id replaces it: that is how an amount changes)
//! → {"op":"unsubscribe","id":"s1"}  → {"op":"ping"}
//! ← {"op":"subscribed","id":"s1"}
//! ← {"op":"quote","id":"s1","seq":3,"slot":…,"data":{…/quote's body…}}
//! ← {"op":"no_quote","id":"s1","seq":4,"slot":…,"status":422,"data":{…its error body…}}
//! ← {"op":"unsubscribed","id":"s1"} · {"op":"pong"} · {"op":"error","id"?:…,"message":…}
//! ```
//!
//! Over SSE (no upgrade), one subscription from the query, read as `GET
//! /quote` reads one ([`Connection::sse`]); each event is named by its
//! frame's `op` ([`Frame::op`]) and carries the frame as its data.
//!
//! A quote's `data` is the body `/quote` answers, byte for byte, so a
//! client parses it with what it has. A message that does not read is
//! answered `bad message: …`; a subscription whose fields do not read as
//! a quote request `bad subscribe: …`; past [`Rules::per_connection`]
//! subscriptions on a connection, or [`Rules::in_all`] in the process
//! ([`Seats`]), the subscription is refused with its id.
//!
//! # When a quote is due, and when it is pushed
//!
//! A subscription is due **as soon as it is made**: a late subscriber, or
//! one that replaced its id, gets the current quote at once, whether or
//! not anything moved since another subscriber got it. Then it is due
//! again when the caller rings it (a pool of its route was written again:
//! [`Due::Reprice`]) or at the refresh interval (a full search, so that the
//! route may move to a pool it does not watch yet, [`Due::Search`]), and
//! never sooner than its step after its last quote started: the
//! subscription's `minIntervalMs`, never under [`Rules::min_interval_ms`]
//! nor over five seconds.
//!
//! # A quote made: started, then answered
//!
//! The caller starts a due subscription's quote ([`Connection::start`]),
//! which hands it a [`Run`], and gives the run back with what the quote
//! gave ([`Connection::answered`]). While its quote is being made, a
//! subscription is not due again ([`Connection::due`] and
//! [`Connection::next_due`] skip it), and a ring that comes then is kept
//! for after it. A run belongs to the subscription it was started for,
//! not to its id, and not to a subscription of another connection (a
//! subscription's serial is the process's, from its [`Seats`]): a
//! subscription that replaced the id, or that was made with it after an
//! unsubscribe, is another one, so the answer of a run started before is
//! dropped. Nothing of an ask the client changed is
//! pushed after its `subscribed`, a replacement's first quote is due at
//! once, and an old ask's 400 ends nothing. Every run started is to be
//! answered: until then its subscription is not due.
//!
//! A quote is pushed when what the client sees of it changed, at least
//! once a [`Rules::heartbeat_ms`] so that "still" is told from "dead", and
//! always the first time. Each push takes the subscription's next `seq`.
//! What is looked at is what the stream has always looked at (the amounts,
//! the threshold, the impact, the integrator's fee, each step's pool,
//! amounts and share), and the flags a build must acknowledge with
//! `migrating`. Not its id, ticket, time or slots, which change with every
//! quote of the same offer; and, as before, nothing else the answer says
//! (a step's `unverified`, `refusals`, `declinedRoutes`, `fetching`): a
//! change of those alone goes out with the next push, at the latest at
//! the heartbeat.
//!
//! **A subscription that names its wallet** (`userPublicKey`, alias
//! `wallet`) is answered as `/quote` with its wallet is: its fields are
//! read as a build of its pair too ([`Subscription::build`]), and each
//! quote carries its build. A cycle's caller watches, beside its route,
//! the pools around its mint, a route or none (by pair with its
//! `middleMints`, the only way for a hub such as SOL), so that a write
//! that makes the cycle pay rings it.
//!
//! **A 400 ends its subscription**: a request that is wrong stays wrong,
//! so its `no_quote` is pushed and the subscription is gone. Every other
//! refusal (503 not ready, 422 no route) keeps it, and it is asked again.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use serde_json::value::RawValue;

use crate::codes::Code;
use crate::parse::{self, echoed, Refused, Reply, Written};
use crate::shapes::{BuildRequest, Notice, QuoteFrame, QuoteRequest, QuoteResponse, StreamAsk};

/// The keys that name a subscription's wallet.
const WALLET: [&str; 2] = ["userPublicKey", "wallet"];

/// The longest step a client may ask for, in milliseconds.
pub const STEP_MOST_MS: u64 = 5_000;

/// The id of the one subscription of an SSE stream.
pub const SSE_ID: &str = "sse";

/// **The stream's settings.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rules {
    /// The least time between two quotes of a subscription: rings within it
    /// make one quote. A client may ask for more, not for less.
    pub min_interval_ms: u64,
    /// A full search at least this often, rung or not.
    pub refresh_ms: u64,
    /// An unchanged quote is pushed again after this long.
    pub heartbeat_ms: u64,
    /// Subscriptions a connection may hold.
    pub per_connection: usize,
    /// Subscriptions the process may hold.
    pub in_all: usize,
}

impl Rules {
    pub const DEFAULT: Rules = Rules {
        min_interval_ms: 150,
        refresh_ms: 1_000,
        heartbeat_ms: 5_000,
        per_connection: 16,
        in_all: 1_024,
    };

    /// **A subscription's step**: the one asked, never under the floor and
    /// never over [`STEP_MOST_MS`] (or the floor, where it is higher).
    pub fn step_ms(&self, asked: Option<u64>) -> u64 {
        let floor = self.min_interval_ms;
        asked.unwrap_or(floor).clamp(floor, STEP_MOST_MS.max(floor))
    }
}

impl Default for Rules {
    fn default() -> Rules {
        Rules::DEFAULT
    }
}

// ------------------------------------------------------------- the seats

/// **The process's subscriptions, counted**: at most [`Rules::in_all`]
/// seats are taken, each given back when its subscription ends; and the
/// serial each subscription of the process takes, none twice, so that a
/// run reaches no subscription of another connection either.
#[derive(Debug)]
pub struct Seats {
    taken: AtomicUsize,
    most: usize,
    serial: AtomicU64,
}

impl Seats {
    pub fn new(most: usize) -> Arc<Seats> {
        Arc::new(Seats {
            taken: AtomicUsize::new(0),
            most,
            serial: AtomicU64::new(0),
        })
    }

    /// The seats taken now.
    pub fn taken(&self) -> usize {
        self.taken.load(Ordering::Relaxed)
    }

    /// A seat, or none when every one is taken.
    pub fn take(self: &Arc<Seats>) -> Option<Seat> {
        self.taken
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |taken| {
                (taken < self.most).then_some(taken + 1)
            })
            .ok()
            .map(|_| Seat(Arc::clone(self)))
    }

    /// The next subscription's serial.
    fn serial(&self) -> u64 {
        self.serial.fetch_add(1, Ordering::Relaxed) + 1
    }
}

/// A seat among the process's subscriptions, given back when it drops.
#[derive(Debug)]
pub struct Seat(Arc<Seats>);

impl Drop for Seat {
    fn drop(&mut self) {
        self.0.taken.fetch_sub(1, Ordering::AcqRel);
    }
}

// ------------------------------------------------------------ the frames

/// **A frame to send**: its text, and its `op`, the name an SSE event
/// carries it under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub op: &'static str,
    pub text: String,
}

impl Frame {
    fn notice(op: &'static str, id: Option<&str>, message: Option<String>) -> Frame {
        let notice = Notice {
            op: op.to_string(),
            id: id.map(str::to_string),
            message,
        };
        Frame {
            op,
            text: serde_json::to_string(&notice).unwrap_or_default(),
        }
    }

    fn error(id: Option<&str>, message: String) -> Frame {
        Frame::notice("error", id, Some(message))
    }
}

/// **What a quote made for a subscription gave**: the answer `/quote`
/// would have written, or the refusal it would have answered (its status
/// and body as [`Refused::reply`] writes them, `quoteId` among them).
#[derive(Debug, Clone, Copy)]
pub enum Priced<'a> {
    Quote(&'a QuoteResponse),
    Refused(&'a Reply),
}

/// **Why a subscription's quote is due.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Due {
    /// A full search: the first quote, and every refresh.
    Search,
    /// A pool of its route was written again: its route priced again.
    Reprice,
}

/// **A quote the caller is making** ([`Connection::start`]): the
/// subscription it is for, when it started, and why it was due. Only a
/// connection makes one, and only the subscription it was made for takes
/// its answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    serial: u64,
    pub started_ms: u64,
    pub due: Due,
}

// ------------------------------------------------------ a subscription

/// **One subscription**: its id, the quote it asks for, its step, and
/// what was last pushed.
#[derive(Debug)]
pub struct Subscription {
    /// Which subscription of the process it is: none other has had it.
    serial: u64,
    id: String,
    ask: QuoteRequest,
    /// Where it names its wallet: the build each quote is answered with.
    build: Option<BuildRequest>,
    step_ms: u64,
    seq: u64,
    /// What the client saw of the last quote pushed.
    last: Option<[u8; 32]>,
    pushed_ms: Option<u64>,
    subscribed_ms: u64,
    /// The last quote: when it started and when it was answered.
    started_ms: Option<u64>,
    answered_ms: u64,
    /// When the last full search was answered.
    searched_ms: Option<u64>,
    /// The first ring since the last quote started.
    rung_ms: Option<u64>,
    /// A quote of it is being made.
    in_flight: bool,
    _seat: Seat,
}

impl Subscription {
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The quote it asks for, as `/quote` would read it.
    pub fn ask(&self) -> &QuoteRequest {
        &self.ask
    }

    /// **The build it asks for**, where it names its wallet
    /// (`userPublicKey`, alias `wallet`): each quote is then answered with
    /// its build, as `/quote` with its wallet answers ([`crate::build::read_quote`]).
    pub fn build(&self) -> Option<&BuildRequest> {
        self.build.as_ref()
    }

    pub fn step_ms(&self) -> u64 {
        self.step_ms
    }

    /// The `seq` of the last frame pushed; 0 before the first.
    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// **When its quote is due, and why**: at once when it has none; else
    /// at its ring or its refresh, whichever comes first, never sooner
    /// than its step after the last quote started, nor than its last
    /// answer. `None` while a quote of it is being made.
    pub fn next(&self, rules: &Rules) -> Option<(u64, Due)> {
        if self.in_flight {
            return None;
        }
        let Some(started) = self.started_ms else {
            return Some((self.subscribed_ms, Due::Search));
        };
        let earliest = started.saturating_add(self.step_ms).max(self.answered_ms);
        let refresh = self
            .searched_ms
            .unwrap_or(self.answered_ms)
            .saturating_add(rules.refresh_ms);
        let heartbeat = self.answered_ms.saturating_add(rules.heartbeat_ms);
        let timer = refresh.min(heartbeat).max(earliest);
        Some(match self.rung_ms.map(|rung| rung.max(earliest)) {
            Some(rung) if rung < timer => (rung, Due::Reprice),
            _ => (timer, Due::Search),
        })
    }
}

// ------------------------------------------------------- a connection

/// **One client's connection**: its subscriptions, at most
/// [`Rules::per_connection`], each holding a seat of the process's.
#[derive(Debug)]
pub struct Connection {
    rules: Rules,
    seats: Arc<Seats>,
    subscriptions: Vec<Subscription>,
    /// Where a fingerprint is written.
    scratch: Vec<u8>,
}

impl Connection {
    /// A WebSocket connection, with no subscription yet.
    pub fn new(rules: Rules, seats: Arc<Seats>) -> Connection {
        Connection {
            rules,
            seats,
            subscriptions: Vec::new(),
            scratch: Vec::new(),
        }
    }

    /// **An SSE stream**: its one subscription read from the query as `GET
    /// /quote` reads it, `minIntervalMs` beside it (a value that does not
    /// read asks for nothing). A query that does not read is its 400
    /// (`bad_request`, the reader's sentence); a full process is 503
    /// `stream_capacity`. No `subscribed` frame is sent.
    pub fn sse<'q>(
        pairs: impl IntoIterator<Item = (&'q str, &'q str)>,
        rules: Rules,
        seats: Arc<Seats>,
        now_ms: u64,
    ) -> Result<Connection, Refused> {
        let mut asked = None;
        let mut rest = Vec::new();
        for (key, value) in pairs {
            if key == "minIntervalMs" {
                asked = value.parse::<u64>().ok();
            } else {
                rest.push((key, value));
            }
        }
        let build = if rest.iter().any(|(key, _)| WALLET.contains(key)) {
            Some(
                BuildRequest::from_query(rest.iter().copied())
                    .map_err(|error| parse::unread(&error))?,
            )
        } else {
            None
        };
        let ask = parse::from_query(rest)?;
        let seat = seats
            .take()
            .ok_or_else(|| Refused::new(Code::StreamCapacity, ""))?;
        let mut connection = Connection::new(rules, seats);
        connection.add(
            SSE_ID.to_string(),
            (ask, build),
            rules.step_ms(asked),
            seat,
            now_ms,
        );
        Ok(connection)
    }

    pub fn rules(&self) -> &Rules {
        &self.rules
    }

    /// The live subscriptions, in the order they were made.
    pub fn subscriptions(&self) -> &[Subscription] {
        &self.subscriptions
    }

    /// **A message a client sent, and the frame that answers it.**
    pub fn receive(&mut self, text: &str, now_ms: u64) -> Frame {
        let ask: StreamAsk = match serde_json::from_str(text) {
            Ok(ask) => ask,
            Err(e) => {
                return Frame::error(None, format!("bad message: {}", echoed(&e.to_string())))
            }
        };
        match ask {
            StreamAsk::Ping => Frame::notice("pong", None, None),
            StreamAsk::Unsubscribe { id } => {
                self.subscriptions.retain(|s| s.id != id);
                Frame::notice("unsubscribed", Some(&id), None)
            }
            StreamAsk::Subscribe(asked) => {
                // The same id: the one before is replaced, whatever follows.
                self.subscriptions.retain(|s| s.id != asked.id);
                let ask = match asked.quote().and_then(|ask| Ok((ask, asked.build()?))) {
                    Ok(ask) => ask,
                    Err(e) => {
                        return Frame::error(
                            Some(&asked.id),
                            format!("bad subscribe: {}", echoed(&e.to_string())),
                        )
                    }
                };
                if self.subscriptions.len() >= self.rules.per_connection {
                    return Frame::error(
                        Some(&asked.id),
                        "too many subscriptions on this connection".to_string(),
                    );
                }
                let Some(seat) = self.seats.take() else {
                    return Frame::error(
                        Some(&asked.id),
                        crate::English::own(Code::StreamCapacity).to_string(),
                    );
                };
                let frame = Frame::notice("subscribed", Some(&asked.id), None);
                let step = self.rules.step_ms(asked.min_interval_ms);
                self.add(asked.id, ask, step, seat, now_ms);
                frame
            }
        }
    }

    /// A subscription, its serial the process's next.
    fn add(
        &mut self,
        id: String,
        (ask, build): (QuoteRequest, Option<BuildRequest>),
        step_ms: u64,
        seat: Seat,
        now_ms: u64,
    ) {
        self.subscriptions.push(Subscription {
            serial: self.seats.serial(),
            id,
            ask,
            build,
            step_ms,
            seq: 0,
            last: None,
            pushed_ms: None,
            subscribed_ms: now_ms,
            started_ms: None,
            answered_ms: now_ms,
            searched_ms: None,
            rung_ms: None,
            in_flight: false,
            _seat: seat,
        });
    }

    /// **The subscriptions whose quote is due at `now_ms`**, and why; none
    /// whose quote is being made.
    pub fn due(&self, now_ms: u64) -> impl Iterator<Item = (&Subscription, Due)> + '_ {
        let rules = self.rules;
        self.subscriptions.iter().filter_map(move |s| {
            let (at, due) = s.next(&rules)?;
            (at <= now_ms).then_some((s, due))
        })
    }

    /// **When the next quote is due**, for the caller's timer: never
    /// before the last answer of the subscription it is of, and never of
    /// one whose quote is being made. `None` when no subscription is to be
    /// quoted.
    pub fn next_due(&self) -> Option<u64> {
        self.subscriptions
            .iter()
            .filter_map(|s| s.next(&self.rules).map(|(at, _)| at))
            .min()
    }

    /// **`id`'s quote, started at `now_ms`**: the run to answer it with,
    /// and until then the subscription is not due. `None` for an id that
    /// is not live, not due at `now_ms`, or whose quote is being made.
    pub fn start(&mut self, id: &str, now_ms: u64) -> Option<Run> {
        let rules = self.rules;
        let s = self.subscriptions.iter_mut().find(|s| s.id == id)?;
        let (at, due) = s.next(&rules)?;
        if at > now_ms {
            return None;
        }
        s.in_flight = true;
        s.started_ms = Some(now_ms);
        // The ring this quote answers is spent; one that comes while it
        // is made is the next one's.
        s.rung_ms = None;
        Some(Run {
            serial: s.serial,
            started_ms: now_ms,
            due,
        })
    }

    /// The subscription `run` was started for, while it is live.
    pub fn of(&self, run: &Run) -> Option<&Subscription> {
        self.subscriptions.iter().find(|s| s.serial == run.serial)
    }

    /// **A pool of `id`'s route was written again** at `now_ms`: its route
    /// is due to be priced again. `false` for an id that is not live.
    pub fn ring(&mut self, id: &str, now_ms: u64) -> bool {
        match self.subscriptions.iter_mut().find(|s| s.id == id) {
            Some(s) => {
                s.rung_ms = Some(s.rung_ms.map_or(now_ms, |rung| rung.min(now_ms)));
                true
            }
            None => false,
        }
    }

    /// **The answer of a quote started as `run`, and the frame to push**,
    /// if any: see the [module](self). `slot` is the slot the router stood
    /// at. A 400 ends the subscription after its frame. `None` when the
    /// subscription the run was started for is gone (unsubscribed, or
    /// replaced on its id, while its quote was made), or nothing is to be
    /// pushed.
    pub fn answered(
        &mut self,
        run: Run,
        priced: Priced<'_>,
        slot: u64,
        now_ms: u64,
    ) -> Option<Frame> {
        let at = self
            .subscriptions
            .iter()
            .position(|s| s.serial == run.serial && s.in_flight)?;
        let (op, status, data, seen, ends) = match priced {
            Priced::Quote(quote) => (
                "quote",
                None,
                serde_json::to_vec(quote).unwrap_or_default(),
                offer(quote, &mut self.scratch),
                false,
            ),
            Priced::Refused(reply) => (
                "no_quote",
                Some(reply.status),
                reply.to_vec(),
                refusal(reply),
                reply.status == 400,
            ),
        };
        let rules = self.rules;
        let s = self.subscriptions.get_mut(at)?;
        s.in_flight = false;
        s.started_ms = Some(run.started_ms);
        s.answered_ms = now_ms;
        if run.due == Due::Search {
            s.searched_ms = Some(now_ms);
        }
        let beat = s
            .pushed_ms
            .is_none_or(|pushed| now_ms.saturating_sub(pushed) >= rules.heartbeat_ms);
        let frame = if s.last != Some(seen) || beat || ends {
            s.seq += 1;
            s.last = Some(seen);
            s.pushed_ms = Some(now_ms);
            Some(quote_frame(op, &s.id, s.seq, slot, status, data))
        } else {
            None
        };
        if ends {
            self.subscriptions.remove(at);
        }
        frame
    }
}

/// A quote's or a refusal's frame, its `data` the body's bytes as they
/// were written.
fn quote_frame(
    op: &'static str,
    id: &str,
    seq: u64,
    slot: u64,
    status: Option<u16>,
    data: Vec<u8>,
) -> Frame {
    let text = String::from_utf8(data).unwrap_or_default();
    // A body is JSON; one that is not (a text body) goes as a string.
    let data = RawValue::from_string(text.clone())
        .or_else(|_| serde_json::value::to_raw_value(&text))
        .ok();
    let text = data
        .map(|data| {
            serde_json::to_string(&QuoteFrame {
                op: op.to_string(),
                id: id.to_string(),
                seq,
                slot,
                status,
                data,
            })
            .unwrap_or_default()
        })
        .unwrap_or_default();
    Frame { op, text }
}

// ------------------------------------------------------- fingerprints

/// One field of a fingerprint: its length, then its bytes, so that no two
/// lists of fields write the same bytes.
fn field(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(bytes);
}

/// **What the client sees of a quote**, as a SHA-256: its amounts, its
/// threshold, its impact, the fee it pays, its flags, each step's pool,
/// amounts and share. Not what changes with every quote of the same offer:
/// its id, its ticket, its time, its slots.
fn offer(quote: &QuoteResponse, scratch: &mut Vec<u8>) -> [u8; 32] {
    scratch.clear();
    for text in [
        &quote.in_amount,
        &quote.out_amount,
        &quote.other_amount_threshold,
        &quote.price_impact_pct,
    ] {
        field(scratch, text.as_bytes());
    }
    let fee = quote
        .platform_fee
        .as_ref()
        .map_or("", |fee| fee.amount.as_str());
    field(scratch, fee.as_bytes());
    for word in quote.flags.iter().flatten() {
        field(scratch, word.as_bytes());
    }
    field(scratch, &[u8::from(quote.migrating == Some(true))]);
    for step in &quote.route_plan {
        let info = &step.swap_info;
        for text in [&info.amm_key, &info.in_amount, &info.out_amount] {
            field(scratch, text.as_bytes());
        }
        field(scratch, &step.bps.map_or(u32::MAX, u32::from).to_le_bytes());
        field(
            scratch,
            &step.percent.map_or(u32::MAX, u32::from).to_le_bytes(),
        );
    }
    dad_wire::pda::sha256v(&[scratch])
}

/// **What the client sees of a refusal**, as a SHA-256: its status and its
/// body without the `quoteId`, which changes with every quote.
fn refusal(reply: &Reply) -> [u8; 32] {
    let mut body = reply.body.clone();
    match &mut body {
        Written::Error(error) => error.quote_id = None,
        Written::LowLiquidity(dust) => dust.quote_id = None,
        Written::NotReady(red) => red.quote_id = None,
        Written::Text(_) | Written::Empty => {}
    }
    let bytes = Reply {
        body,
        ..reply.clone()
    }
    .to_vec();
    dad_wire::pda::sha256v(&[&reply.status.to_le_bytes(), &bytes])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_is_never_under_the_floor_nor_over_five_seconds() {
        let rules = Rules::DEFAULT;
        assert_eq!(rules.step_ms(None), 150);
        assert_eq!(rules.step_ms(Some(1)), 150);
        assert_eq!(rules.step_ms(Some(400)), 400);
        assert_eq!(rules.step_ms(Some(60_000)), 5_000);
        let slow = Rules {
            min_interval_ms: 8_000,
            ..rules
        };
        assert_eq!(slow.step_ms(Some(60_000)), 8_000);
        assert_eq!(slow.step_ms(None), 8_000);
    }

    /// The process's seats: taken up to the most, given back on drop.
    #[test]
    fn seats_are_counted_and_given_back() {
        let seats = Seats::new(2);
        let a = seats.take().unwrap();
        let b = seats.take().unwrap();
        assert!(seats.take().is_none());
        assert_eq!(seats.taken(), 2);
        drop(a);
        assert_eq!(seats.taken(), 1);
        let c = seats.take().unwrap();
        drop((b, c));
        assert_eq!(seats.taken(), 0);
    }
}
