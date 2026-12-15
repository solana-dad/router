//! **The quote stream**: `GET /quote/stream` on the request port, over a
//! WebSocket where the request asks for one, else as server-sent events
//! (SSE) of the one subscription its query reads. The protocol is the
//! state machine of [`dad_api::stream`]; this module gives it its socket,
//! its clock, and each quote it starts.
//!
//! - **A quote of a subscription** is the router's live quote
//!   ([`dad_router::Router::reprice`]): priced from what the router holds,
//!   no read of the node, its record kept as every quote's. Once served,
//!   its route is watched ([`dad_router::Router::watch`]): a write of an
//!   account the route reads rings the subscription, and its quote is due
//!   again (at its step at the soonest); at the protocol's refresh it is
//!   searched again whether rung or not.
//! - **A cycle** (the input mint again) is also watched around its mint
//!   ([`dad_router::Router::around_cycle`]), with a route or none, so a
//!   write that makes it pay rings it; **a subscription that names its
//!   wallet** is quoted and built in one call, as `/quote` with its wallet
//!   is, its build in the quote's `build`.
//! - **Every quote started is answered.** A quote not made within
//!   `request.quote_ms` is answered 503 `request_deadline`, one whose task
//!   was lost (it panicked) 500 `internal`: the subscription is never left
//!   waiting for an answer that will not come, and is due again.
//! - **The WebSocket** is RFC 6455's, read and written here: text frames
//!   carry the protocol, a ping is answered its pong, a close is answered
//!   and ends the connection; a message is 256 KiB at most, in frames
//!   continued or not, and one larger ends the connection.
//! - **SSE**: `200`, `text/event-stream`, in chunks; each frame an event
//!   named by its `op`, the frame as its data; a comment every 15 s while
//!   nothing else is sent. A query that does not read is its 400, and a
//!   process at its most subscriptions 503 `stream_capacity`, before any
//!   event.
//!
//! At most `stream.per_connection` subscriptions a connection and
//! `stream.max` in the process ([`dad_api::stream::Seats`]).

use std::collections::HashMap;
use std::sync::{Arc, Weak};
use std::time::Duration;

use dad_api::parse::{self, Refused, Reply};
use dad_api::shapes::{BuildRequest, QuoteRequest, QuoteResponse};
use dad_api::stream::{Connection, Frame, Priced, Rules, Run, Seats};
use dad_api::{Code, English};
use dad_router::{Router, Watch};
use dad_search::route::Route;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

use crate::limits::BODY_MOST;
use crate::ops::{Ops, JSON, TEXT};
use crate::signals::Halt;

/// The WebSocket's own key, which a handshake's answer hashes with the
/// client's.
const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/// How often an SSE stream with nothing to send says it is alive.
pub const KEEP_ALIVE: Duration = Duration::from_secs(15);

/// How long a frame may take to be written before the connection ends.
const WRITE_WAIT: Duration = Duration::from_secs(10);

/// **The stream's rules and the process's seats**, made when the router
/// starts.
pub struct Streams {
    pub rules: Rules,
    pub seats: Arc<Seats>,
}

impl Streams {
    /// The rules of the protocol, with `stream.per_connection` and
    /// `stream.max` of `router`'s settings.
    pub fn of(router: &Router) -> Streams {
        let settings = router.settings();
        let rules = Rules {
            per_connection: settings.stream.per_connection as usize,
            in_all: settings.stream.max as usize,
            ..Rules::DEFAULT
        };
        Streams {
            rules,
            seats: Seats::new(rules.in_all),
        }
    }
}

// --------------------------------------------------------- the handshake

/// SHA-1 of `data` (FIPS 180-4): what a WebSocket handshake answers with,
/// and nothing else.
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let mut message = data.to_vec();
    let bits = (data.len() as u64).wrapping_mul(8);
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bits.to_be_bytes());
    for block in message.chunks(64) {
        let mut w = [0u32; 80];
        for (i, word) in block.chunks(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let t = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = t;
        }
        for (hi, v) in h.iter_mut().zip([a, b, c, d, e]) {
            *hi = hi.wrapping_add(v);
        }
    }
    let mut out = [0u8; 20];
    for (i, word) in h.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// `bytes` in standard base64, padded.
fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// **The `Sec-WebSocket-Accept` of a client's key.**
pub fn accept(key: &str) -> String {
    base64(&sha1(format!("{key}{GUID}").as_bytes()))
}

// ------------------------------------------------------------ the frames

/// What the client sent.
enum Event {
    /// A text message, whole.
    Message(String),
    /// A ping, to answer with its payload.
    Ping(Vec<u8>),
    /// The client closed, with the code it gave; or the connection ended.
    Closed(Option<u16>),
    /// What the client sent breaks the protocol: the connection fails, with
    /// this close code (1002 a protocol error, 1007 a text that is not
    /// UTF-8, 1009 a message past the most).
    Fail(u16),
    /// A write of an account a subscription's route reads.
    Rung(String),
    /// A quote started for a subscription, answered.
    Quoted(Run, Done),
}

/// A WebSocket frame's opcodes.
const CONTINUATION: u8 = 0x0;
const TEXT_FRAME: u8 = 0x1;
const BINARY: u8 = 0x2;
const CLOSE: u8 = 0x8;
const PING: u8 = 0x9;
const PONG: u8 = 0xA;

/// The close codes this side sends: a normal close, going away (the
/// service stops), a protocol error, a text that is not UTF-8, a message
/// past the most.
pub const NORMAL: u16 = 1000;
pub const GOING_AWAY: u16 = 1001;
pub const PROTOCOL_ERROR: u16 = 1002;
pub const NOT_UTF8: u16 = 1007;
pub const TOO_BIG: u16 = 1009;

/// The most a control frame carries.
const CONTROL_MOST: u64 = 125;

/// Whether a close code a client sends is one a client may send.
fn valid_close(code: u16) -> bool {
    matches!(code, 1000..=1003 | 1007..=1011 | 3000..=4999)
}

/// **Reads the client's frames** into `events` until it closes, sends
/// what breaks the protocol (its close code), or the connection ends.
async fn read_frames(mut reader: OwnedReadHalf, mut buf: Vec<u8>, events: mpsc::Sender<Event>) {
    let mut message: Vec<u8> = Vec::new();
    let mut kind = None::<u8>;
    loop {
        let event = match next_frame(&mut reader, &mut buf).await {
            None => Event::Closed(None),
            Some(Err(code)) => Event::Fail(code),
            Some(Ok((fin, opcode, payload))) => match opcode {
                PING => Event::Ping(payload),
                PONG => continue,
                CLOSE => match payload.len() {
                    0 => Event::Closed(None),
                    1 => Event::Fail(PROTOCOL_ERROR),
                    _ => {
                        let code = u16::from_be_bytes([payload[0], payload[1]]);
                        if !valid_close(code) {
                            Event::Fail(PROTOCOL_ERROR)
                        } else if std::str::from_utf8(&payload[2..]).is_err() {
                            Event::Fail(NOT_UTF8)
                        } else {
                            Event::Closed(Some(code))
                        }
                    }
                },
                TEXT_FRAME | BINARY | CONTINUATION => {
                    // A message is begun only when none is, and continued
                    // only when one is.
                    match (opcode, kind) {
                        (CONTINUATION, None) | (TEXT_FRAME | BINARY, Some(_)) => {
                            Event::Fail(PROTOCOL_ERROR)
                        }
                        _ => {
                            if opcode != CONTINUATION {
                                kind = Some(opcode);
                                message.clear();
                            }
                            message.extend_from_slice(&payload);
                            if message.len() > BODY_MOST {
                                Event::Fail(TOO_BIG)
                            } else if !fin {
                                continue;
                            } else {
                                match kind.take() {
                                    Some(TEXT_FRAME) => {
                                        match String::from_utf8(std::mem::take(&mut message)) {
                                            Ok(text) => Event::Message(text),
                                            Err(_) => Event::Fail(NOT_UTF8),
                                        }
                                    }
                                    // A binary message is not the protocol's: let go.
                                    _ => continue,
                                }
                            }
                        }
                    }
                }
                _ => Event::Fail(PROTOCOL_ERROR),
            },
        };
        let ends = matches!(event, Event::Closed(_) | Event::Fail(_));
        if events.send(event).await.is_err() || ends {
            return;
        }
    }
}

/// The next frame of the client's, unmasked: whether it ends a message,
/// its opcode and its payload; `None` where the connection ended; the
/// close code where it breaks the protocol: reserved bits set, no mask, a
/// reserved opcode, a control frame fragmented or past 125 bytes, a frame
/// past the most a message holds.
async fn next_frame(
    reader: &mut OwnedReadHalf,
    buf: &mut Vec<u8>,
) -> Option<Result<(bool, u8, Vec<u8>), u16>> {
    let need = |buf: &Vec<u8>| -> Option<Result<(usize, usize, u64), u16>> {
        if buf.len() < 2 {
            return None;
        }
        let (fin, opcode) = (buf[0] & 0x80 != 0, buf[0] & 0x0f);
        if buf[0] & 0x70 != 0 || buf[1] & 0x80 == 0 {
            return Some(Err(PROTOCOL_ERROR));
        }
        if !matches!(
            opcode,
            CONTINUATION | TEXT_FRAME | BINARY | CLOSE | PING | PONG
        ) {
            return Some(Err(PROTOCOL_ERROR));
        }
        let control = opcode >= CLOSE;
        let (len, at) = match buf[1] & 0x7f {
            126 => {
                if buf.len() < 4 {
                    return None;
                }
                (u64::from(u16::from_be_bytes([buf[2], buf[3]])), 4)
            }
            127 => {
                if buf.len() < 10 {
                    return None;
                }
                let mut b = [0u8; 8];
                b.copy_from_slice(&buf[2..10]);
                (u64::from_be_bytes(b), 10)
            }
            n => (u64::from(n), 2),
        };
        if control && (!fin || len > CONTROL_MOST) {
            return Some(Err(PROTOCOL_ERROR));
        }
        if len > BODY_MOST as u64 {
            return Some(Err(TOO_BIG));
        }
        Some(Ok((at, at + 4, len)))
    };
    loop {
        if let Some(read) = need(buf) {
            let (mask_at, payload_at, len) = match read {
                Ok(read) => read,
                Err(code) => return Some(Err(code)),
            };
            let end = payload_at + len as usize;
            if buf.len() >= end {
                let (fin, opcode) = (buf[0] & 0x80 != 0, buf[0] & 0x0f);
                let mask = [
                    buf[mask_at],
                    buf[mask_at + 1],
                    buf[mask_at + 2],
                    buf[mask_at + 3],
                ];
                let payload: Vec<u8> = buf[payload_at..end]
                    .iter()
                    .enumerate()
                    .map(|(i, b)| b ^ mask[i % 4])
                    .collect();
                buf.drain(..end);
                return Some(Ok((fin, opcode, payload)));
            }
        }
        let mut chunk = [0u8; 8192];
        match reader.read(&mut chunk).await {
            Ok(n) if n > 0 => buf.extend_from_slice(&chunk[..n]),
            _ => return None,
        }
    }
}

/// A frame of the server's, unmasked: `opcode`, `payload`, whole.
fn frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 10);
    out.push(0x80 | opcode);
    match payload.len() {
        n if n < 126 => out.push(n as u8),
        n if n <= usize::from(u16::MAX) => {
            out.push(126);
            out.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            out.push(127);
            out.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    out.extend_from_slice(payload);
    out
}

/// **How frames go out**: WebSocket messages, or SSE events in chunks.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wire {
    WebSocket,
    Sse,
}

impl Wire {
    fn bytes(self, frame: &Frame) -> Vec<u8> {
        match self {
            Wire::WebSocket => self::frame(TEXT_FRAME, frame.text.as_bytes()),
            Wire::Sse => chunk(&format!("event: {}\ndata: {}\n\n", frame.op, frame.text)),
        }
    }
}

/// `text` as one chunk of a body in chunks.
fn chunk(text: &str) -> Vec<u8> {
    format!("{:x}\r\n{text}\r\n", text.len()).into_bytes()
}

async fn write(writer: &mut OwnedWriteHalf, bytes: &[u8]) -> bool {
    matches!(
        tokio::time::timeout(WRITE_WAIT, writer.write_all(bytes)).await,
        Ok(Ok(()))
    )
}

// ------------------------------------------------------------ a quote

/// **What a quote of a subscription gave**: the answer `/quote` would have
/// written and the routes to watch, or the refusal it would have answered;
/// the slot the router stood at.
enum Done {
    Quote {
        answer: Box<QuoteResponse>,
        routes: Vec<Route>,
        slot: u64,
    },
    Refused {
        reply: Reply,
        slot: u64,
    },
}

impl Done {
    fn refused(refused: &Refused, router: &Router, id: Option<u64>) -> Done {
        let id = id.map(parse::quote_id);
        Done::Refused {
            reply: refused.reply(router.dialect(), id.as_deref()),
            slot: router.store().head(),
        }
    }
}

/// **A subscription's quote**, as `/quote` writes it: its ask read on the
/// router's venues, priced from memory.
async fn quote_once(router: Arc<Router>, ask: QuoteRequest) -> Done {
    let venues = router.wire_venues();
    let settings = router.settings();
    let read =
        dad_api::quote::read_with(&ask, &venues, settings.route.work, settings.guard.limits())
            .and_then(|asked| match ask.next.is_empty() {
                true => Ok(asked),
                false => Err(Refused::bad("next: a stream quotes one swap")),
            });
    let asked = match read {
        Ok(asked) => asked,
        Err(refused) => return Done::refused(&refused, &router, Some(router.next_quote_id())),
    };
    match router.reprice(&asked).await {
        Ok(quoted) => {
            let id = Some(quoted.quote_id);
            match &quoted.answer {
                Ok(found) => {
                    match dad_api::quote::answer(found, &quoted.asked, &venues, &quoted.stamp()) {
                        Ok(answer) => Done::Quote {
                            answer: Box::new(answer),
                            routes: found.routes.to_vec(),
                            slot: found.context_slot,
                        },
                        Err(refused) => Done::refused(&refused, &router, id),
                    }
                }
                Err(none) => Done::refused(&dad_api::quote::refused(none, &venues), &router, id),
            }
        }
        Err(refused) => Done::refused(&refused, &router, Some(router.next_quote_id())),
    }
}

/// **A subscription's quote and its build**, where it names its wallet:
/// as `/quote` with its wallet answers, the pair quoted and built by one
/// [`Router::build`], the build in the quote's `build`.
async fn built_once(router: Arc<Router>, ask: QuoteRequest, build: BuildRequest) -> Done {
    let venues = router.wire_venues();
    let read = {
        let tickets = router.tickets(crate::http::now_unix());
        dad_api::build::read_quote(&ask, build, &crate::http::context(&router, &tickets))
    };
    let asked = match read {
        Ok(asked) => asked,
        Err(refused) => return Done::refused(&refused, &router, Some(router.next_quote_id())),
    };
    if let Some(refused) = crate::http::no_tip_account(&router, &asked) {
        return Done::refused(&refused, &router, Some(router.next_quote_id()));
    }
    // The build's future is large: held apart from the stream's own.
    let building = match Box::pin(router.build(&asked)).await {
        Ok(building) => building,
        Err(refused) => return Done::refused(&refused, &router, Some(router.next_quote_id())),
    };
    let Some(quoted) = building.quoted.as_ref() else {
        let refused = Refused::new(Code::Internal, "a pair built with no quote");
        return Done::refused(&refused, &router, Some(router.next_quote_id()));
    };
    let id = Some(quoted.quote_id);
    let found = match &quoted.answer {
        Ok(found) => found,
        Err(none) => return Done::refused(&dad_api::quote::refused(none, &venues), &router, id),
    };
    let written = dad_api::quote::answer(found, &quoted.asked, &venues, &quoted.stamp()).and_then(
        |mut written| {
            let built = dad_api::build::answer(
                &building.built,
                &asked,
                &building.routes,
                &venues,
                &building.stamp,
            )?;
            written.build = Some(Box::new(built));
            Ok(written)
        },
    );
    match written {
        Ok(answer) => Done::Quote {
            answer: Box::new(answer),
            routes: found.routes.to_vec(),
            slot: found.context_slot,
        },
        Err(refused) => Done::refused(&refused, &router, id),
    }
}

/// **Starts `run`'s quote**, and answers it into `events` whatever comes:
/// its answer; 503 `request_deadline` past `within`; 500 `internal` where
/// its task was lost.
fn start_quote(
    router: Arc<Router>,
    (ask, build): (QuoteRequest, Option<BuildRequest>),
    run: Run,
    within: Duration,
    events: mpsc::Sender<Event>,
) {
    let held = router.clone();
    let refuse = move |code: Code| {
        let detail = if code == Code::Internal {
            "the quote was lost"
        } else {
            ""
        };
        Done::refused(
            &Refused::new(code, detail),
            &held,
            Some(held.next_quote_id()),
        )
    };
    match build {
        Some(build) => answer_within(built_once(router, ask, build), run, within, events, refuse),
        None => answer_within(quote_once(router, ask), run, within, events, refuse),
    }
}

/// **`work`, answered into `events` as `run`'s quote whatever comes**: what
/// it gives; else, past `within`, `refuse(request_deadline)`, and where its
/// task ended without an answer (it panicked), `refuse(internal)`. Every
/// run started is answered: its subscription is never left waiting.
fn answer_within<F, R>(work: F, run: Run, within: Duration, events: mpsc::Sender<Event>, refuse: R)
where
    F: std::future::Future<Output = Done> + Send + 'static,
    R: FnOnce(Code) -> Done + Send + 'static,
{
    tokio::spawn(async move {
        let mut task = tokio::spawn(work);
        let done = match tokio::time::timeout(within, &mut task).await {
            Ok(Ok(done)) => done,
            Ok(Err(_)) => refuse(Code::Internal),
            Err(_) => {
                task.abort();
                refuse(Code::RequestDeadline)
            }
        };
        let _ = events.send(Event::Quoted(run, done)).await;
    });
}

/// **What a cycle's subscription watches beside its route**: the pools
/// around its mint on the venues it asks for, by pair with its
/// `middleMints` where it names any ([`Router::around_cycle`]); nothing
/// for a subscription that is no cycle, or does not read.
fn around_cycle(router: &Router, ask: &QuoteRequest) -> Vec<dad_venue::Address> {
    if ask.input_mint != ask.output_mint {
        return Vec::new();
    }
    let Ok(mint) = ask.input_mint.parse::<dad_venue::Address>() else {
        return Vec::new();
    };
    let venues = router.wire_venues();
    let bundle = ask.for_jito_bundle == Some(true);
    let (Ok(set), Ok(middles)) = (
        dad_api::quote::venue_set(&venues, &ask.include_dex, &ask.exclude_dex, bundle),
        dad_api::quote::middles(ask),
    ) else {
        return Vec::new();
    };
    router.around_cycle(&mint, set, &middles)
}

// ------------------------------------------------------ the connection

/// **`GET /quote/stream`**, the connection taken from the request port: a
/// WebSocket where `key` (the client's `Sec-WebSocket-Key`) is given, else
/// SSE of `query`. `read` is what was read past the request's head.
pub(crate) async fn serve(
    stream: TcpStream,
    read: Vec<u8>,
    key: Option<(String, Option<String>)>,
    query: String,
    ops: Arc<Ops>,
    halt: Halt,
) {
    let (reader, mut writer) = stream.into_split();
    // A WebSocket of another version than this one's: 426, and the version.
    if let Some((_, version)) = &key {
        if version.as_deref().map(str::trim) != Some("13") {
            let refused = "HTTP/1.1 426 Upgrade Required\r\nsec-websocket-version: 13\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
            let _ = halt.unless(write(&mut writer, refused.as_bytes())).await;
            return;
        }
    }
    let Some(router) = ops.router() else {
        let refused = Refused::not_ready(vec![dad_api::Said {
            code: Code::StoreCold,
            name: None,
            detail: "the router is starting".to_string(),
        }]);
        let reply = refused.reply(&English, None);
        let _ = halt
            .unless(write(
                &mut writer,
                &plain(reply.status, JSON, &reply.to_vec()),
            ))
            .await;
        return;
    };
    let Some(streams) = ops.streams() else {
        return;
    };
    let now = 0;
    let (connection, wire) = match key {
        Some((key, _)) => {
            let head = format!(
                "HTTP/1.1 101 Switching Protocols\r\nupgrade: websocket\r\nconnection: upgrade\r\nsec-websocket-accept: {}\r\n\r\n",
                accept(&key)
            );
            if !halt
                .unless(write(&mut writer, head.as_bytes()))
                .await
                .unwrap_or(false)
            {
                return;
            }
            (
                Connection::new(streams.rules, streams.seats.clone()),
                Wire::WebSocket,
            )
        }
        None => {
            let pairs = crate::http::query_pairs(&query);
            let opened = Connection::sse(
                pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())),
                streams.rules,
                streams.seats.clone(),
                now,
            );
            match opened {
                Ok(connection) => {
                    let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\ntransfer-encoding: chunked\r\n\r\n";
                    if !halt
                        .unless(write(&mut writer, head.as_bytes()))
                        .await
                        .unwrap_or(false)
                    {
                        return;
                    }
                    (connection, Wire::Sse)
                }
                Err(refused) => {
                    let id = (refused.code != Code::BadRequest).then(|| router.next_quote_id());
                    let id = id.map(parse::quote_id);
                    let reply = refused.reply(router.dialect(), id.as_deref());
                    let kind = if reply.status == 413 { TEXT } else { JSON };
                    let _ = halt
                        .unless(write(
                            &mut writer,
                            &plain(reply.status, kind, &reply.to_vec()),
                        ))
                        .await;
                    return;
                }
            }
        }
    };
    let (events, mut inbox) = mpsc::channel::<Event>(256);
    let reading = match wire {
        Wire::WebSocket => tokio::spawn(read_frames(reader, read, events.clone())),
        Wire::Sse => tokio::spawn(read_until_closed(reader, events.clone())),
    };
    let within = Duration::from_millis(u64::from(router.settings().request.quote_ms));
    let mut live = Live {
        connection,
        wire,
        writer,
        router: Arc::downgrade(&router),
        ops,
        halt,
        within,
        close: NORMAL,
        events,
        watches: HashMap::new(),
    };
    // From here on the router is held only while a quote is made.
    drop(router);
    live.run(&mut inbox).await;
    reading.abort();
    for (_, (_, ringing)) in live.watches.drain() {
        ringing.abort();
    }
    let last = match wire {
        Wire::WebSocket => frame(CLOSE, &live.close.to_be_bytes()),
        Wire::Sse => b"0\r\n\r\n".to_vec(),
    };
    // The last words, a moment at most: a client that does not read does
    // not hold the connection, nor the stop.
    let _ = tokio::time::timeout(LAST_WAIT, live.writer.write_all(&last)).await;
    let _ = tokio::time::timeout(LAST_WAIT, live.writer.shutdown()).await;
}

/// The most the close of a connection waits for its last words.
const LAST_WAIT: Duration = Duration::from_millis(200);

/// An answer with a body, its connection closed after it.
fn plain(status: u16, kind: &str, body: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "HTTP/1.1 {status} {}\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        match status {
            400 => "Bad Request",
            503 => "Service Unavailable",
            _ => "",
        },
        body.len()
    )
    .into_bytes();
    out.extend_from_slice(body);
    out
}

/// An SSE client sends nothing: its connection is read until it ends.
async fn read_until_closed(mut reader: OwnedReadHalf, events: mpsc::Sender<Event>) {
    let mut chunk = [0u8; 1024];
    while matches!(reader.read(&mut chunk).await, Ok(n) if n > 0) {}
    let _ = events.send(Event::Closed(None)).await;
}

/// **A live connection**: its subscriptions, its socket, and the watch of
/// each subscription's route.
struct Live {
    connection: Connection,
    wire: Wire,
    writer: OwnedWriteHalf,
    /// Not held between quotes: a connection never keeps the router from
    /// stopping.
    router: Weak<Router>,
    ops: Arc<Ops>,
    halt: Halt,
    within: Duration,
    /// The close code the connection ends with.
    close: u16,
    events: mpsc::Sender<Event>,
    /// A subscription's watch, and the task that tells its rings.
    watches: HashMap<String, (Arc<Watch>, tokio::task::JoinHandle<()>)>,
}

impl Live {
    async fn send(&mut self, frame: &Frame) -> bool {
        let bytes = self.wire.bytes(frame);
        self.put(&bytes).await
    }

    /// `bytes` written, or `false` where the service halts first.
    async fn put(&mut self, bytes: &[u8]) -> bool {
        let halt = self.halt.clone();
        halt.unless(write(&mut self.writer, bytes))
            .await
            .unwrap_or(false)
    }

    /// Until the client closes, the connection ends, or the service halts.
    async fn run(&mut self, inbox: &mut mpsc::Receiver<Event>) {
        let halt = self.halt.clone();
        let epoch = tokio::time::Instant::now();
        let ms = || u64::try_from(epoch.elapsed().as_millis()).unwrap_or(u64::MAX);
        let within = self.within;
        let mut alive_at = epoch + KEEP_ALIVE;
        loop {
            let now = ms();
            let due: Vec<String> = self
                .connection
                .due(now)
                .map(|(s, _)| s.id().to_string())
                .collect();
            for id in due {
                let Some(run) = self.connection.start(&id, now) else {
                    continue;
                };
                let Some(ask) = self
                    .connection
                    .of(&run)
                    .map(|s| (s.ask().clone(), s.build().cloned()))
                else {
                    continue;
                };
                // A quote holds the router while it is made, no longer.
                let Some(router) = self.router.upgrade() else {
                    return;
                };
                self.ops.surface().quote_counted();
                start_quote(router, ask, run, within, self.events.clone());
            }
            let mut wake = self
                .connection
                .next_due()
                .map_or(epoch + Duration::from_secs(3_600), |at| {
                    epoch + Duration::from_millis(at)
                });
            if self.wire == Wire::Sse {
                wake = wake.min(alive_at);
            }
            let event = match halt
                .unless(tokio::time::timeout_at(wake, inbox.recv()))
                .await
            {
                None => {
                    self.close = GOING_AWAY;
                    return;
                }
                Some(Ok(None)) => return,
                Some(Err(_)) => {
                    if self.wire == Wire::Sse && tokio::time::Instant::now() >= alive_at {
                        alive_at = tokio::time::Instant::now() + KEEP_ALIVE;
                        if !self.put(&chunk(":\n\n")).await {
                            return;
                        }
                    }
                    continue;
                }
                Some(Ok(Some(event))) => event,
            };
            let sent = match event {
                Event::Closed(code) => {
                    self.close = code.unwrap_or(NORMAL);
                    return;
                }
                Event::Fail(code) => {
                    self.close = code;
                    return;
                }
                Event::Ping(payload) => self.put(&frame(PONG, &payload)).await,
                Event::Message(text) => {
                    let answer = self.connection.receive(&text, ms());
                    self.let_go_of_the_gone();
                    self.send(&answer).await
                }
                Event::Rung(id) => {
                    self.connection.ring(&id, ms());
                    true
                }
                Event::Quoted(run, done) => self.answered(run, done, ms()).await,
            };
            if !sent {
                return;
            }
            if self.wire == Wire::Sse && self.connection.subscriptions().is_empty() {
                // The one subscription ended (a 400): so does its stream.
                return;
            }
            alive_at = alive_at.max(tokio::time::Instant::now());
        }
    }

    /// The watches of subscriptions no longer live, let go.
    fn let_go_of_the_gone(&mut self) {
        let live: Vec<String> = self
            .connection
            .subscriptions()
            .iter()
            .map(|s| s.id().to_string())
            .collect();
        self.watches.retain(|id, (_, ringing)| {
            let keep = live.contains(id);
            if !keep {
                ringing.abort();
            }
            keep
        });
    }

    /// `run`'s answer: its frame pushed where there is one; a route served
    /// watched for its subscription.
    async fn answered(&mut self, run: Run, done: Done, now: u64) -> bool {
        let id = self.connection.of(&run).map(|s| s.id().to_string());
        let (frame, routes) = match &done {
            Done::Quote {
                answer,
                routes,
                slot,
            } => (
                self.connection
                    .answered(run, Priced::Quote(answer), *slot, now),
                Some(routes),
            ),
            Done::Refused { reply, slot } => (
                self.connection
                    .answered(run, Priced::Refused(reply), *slot, now),
                None,
            ),
        };
        self.let_go_of_the_gone();
        match (id, routes) {
            (Some(id), Some(routes)) => self.watch(id, routes),
            // A cycle with no route is still watched around its mint: a
            // write that makes it pay rings it.
            (Some(id), None) => self.watch(id, &[]),
            (None, _) => {}
        }
        match frame {
            Some(frame) => self.send(&frame).await,
            None => true,
        }
    }

    /// Watches what `routes` read for the subscription `id`: a write of
    /// one rings it.
    fn watch(&mut self, id: String, routes: &[Route]) {
        let Some(ask) = self
            .connection
            .subscriptions()
            .iter()
            .find(|s| s.id() == id)
            .map(|s| s.ask())
        else {
            return;
        };
        let Some(router) = self.router.upgrade() else {
            return;
        };
        let also = around_cycle(&router, ask);
        if routes.is_empty() && also.is_empty() {
            return;
        }
        if let Some((watch, _)) = self.watches.get(&id) {
            router.rewatch_with(watch, routes, &also);
            return;
        }
        // Past `stream.max` watches the subscription is refreshed only.
        let Ok(watch) = router.watch_with(routes, &also) else {
            return;
        };
        let watch = Arc::new(watch);
        let (held, events, rung) = (watch.clone(), self.events.clone(), id.clone());
        let ringing = tokio::spawn(async move {
            loop {
                held.wait().await;
                if events.send(Event::Rung(rung.clone())).await.is_err() {
                    return;
                }
            }
        });
        self.watches.insert(id, (watch, ringing));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_handshake_answers_the_rfc_example() {
        // RFC 6455, section 1.3.
        assert_eq!(
            accept("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
        let hex: String = sha1(b"abc").iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(base64(b"hello"), "aGVsbG8=");
        assert_eq!(base64(b"hi"), "aGk=");
        assert_eq!(base64(b""), "");
    }

    /// A connection of one subscription whose quote was started: its run.
    fn started() -> (Connection, Run) {
        let mut c = Connection::new(Rules::DEFAULT, Seats::new(4));
        let subscribe = r#"{"op":"subscribe","id":"s1","inputMint":"So11111111111111111111111111111111111111112","outputMint":"So11111111111111111111111111111111111111112","amount":"1"}"#;
        assert_eq!(c.receive(subscribe, 0).op, "subscribed");
        let run = c.start("s1", 0).expect("due at once");
        (c, run)
    }

    fn refusal(code: Code) -> Done {
        Done::Refused {
            reply: Refused::new(code, "").reply(&English, None),
            slot: 0,
        }
    }

    /// **A lost quote is answered with a refusal**: one that never ends
    /// is answered 503 `request_deadline` at its deadline, one whose task
    /// panics 500 `internal`; each frame is pushed and its subscription is
    /// due again (red: a lost quote never answered, its subscription never
    /// due again).
    #[test]
    fn a_lost_quote_is_answered_with_a_refusal_and_its_subscription_due_again() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            for (status, work) in [
                (
                    503,
                    Box::pin(std::future::pending::<Done>())
                        as std::pin::Pin<Box<dyn std::future::Future<Output = Done> + Send>>,
                ),
                (500, Box::pin(async { panic!("lost") })),
            ] {
                let (mut c, run) = started();
                assert!(c.next_due().is_none(), "not due while its quote is made");
                let (tx, mut rx) = mpsc::channel(4);
                let asked = tokio::time::Instant::now();
                answer_within(work, run, Duration::from_millis(50), tx, refusal);
                let event = tokio::time::timeout(Duration::from_secs(5), rx.recv())
                    .await
                    .expect("answered")
                    .expect("an event");
                assert!(asked.elapsed() < Duration::from_secs(2));
                let Event::Quoted(run, done) = event else {
                    panic!("not the quote's answer");
                };
                let Done::Refused { reply, .. } = &done else {
                    panic!("not a refusal");
                };
                assert_eq!(reply.status, status);
                let frame = c
                    .answered(run, Priced::Refused(reply), 0, 100)
                    .expect("pushed");
                assert_eq!(frame.op, "no_quote");
                assert!(
                    frame.text.contains(&format!("\"status\":{status}")),
                    "{}",
                    frame.text
                );
                assert!(c.next_due().is_some(), "due again");
            }
        });
    }

    #[test]
    fn a_frame_is_written_with_its_length_in_its_form() {
        assert_eq!(frame(TEXT_FRAME, b"hi"), [0x81, 2, b'h', b'i']);
        let long = vec![b'a'; 300];
        let f = frame(TEXT_FRAME, &long);
        assert_eq!(&f[..4], &[0x81, 126, 1, 44]);
        let longer = vec![b'a'; 70_000];
        let f = frame(TEXT_FRAME, &longer);
        assert_eq!(f[1], 127);
        assert_eq!(&f[2..10], &70_000u64.to_be_bytes());
    }
}
