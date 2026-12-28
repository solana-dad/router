//! A Yellowstone gRPC subscription, recorded: each session's start and
//! end with its status, an end the recorder made itself said so, every
//! message's bytes as they came, what the recorder sent (the subscription,
//! its pings), and the endpoint's version once.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use dad_source_replay::{Ending, Exchange, Frame, Record, SessionMark};
use dad_venue::Address;
use hyper_util::client::legacy::connect::HttpConnector;
use tokio::time::{timeout_at, Instant as Deadline};
use tonic::codegen::http::uri::PathAndQuery;
use tonic::codegen::http::Uri;
use tonic::codegen::tokio_stream::wrappers::ReceiverStream;
use tonic::codegen::{BoxFuture, Bytes, Service, StdError};
use tonic::transport::{Channel, ClientTlsConfig, Endpoint};
use tonic::{Request, Status};
use yellowstone_grpc_proto::geyser::subscribe_update::UpdateOneof;
use yellowstone_grpc_proto::geyser::{
    CommitmentLevel, SubscribeRequest, SubscribeRequestFilterAccounts,
    SubscribeRequestFilterBlocksMeta, SubscribeRequestFilterSlots,
    SubscribeRequestFilterTransactions, SubscribeRequestPing, SubscribeUpdate,
};
use yellowstone_grpc_proto::prost::Message;

use super::raw::Raw;
use super::Put;

/// The subscription's method.
pub const SUBSCRIBE: &str = "/geyser.Geyser/Subscribe";
/// The method an endpoint says its version by.
pub const GET_VERSION: &str = "/geyser.Geyser/GetVersion";
/// The time to dial and open a session, including the first version call.
pub const START_TIMEOUT: Duration = Duration::from_secs(10);
/// A session with no message for this long is ended by the recorder.
pub const SILENT: Duration = Duration::from_secs(30);
/// A ping is sent this often, so that an endpoint keeps a quiet session.
pub const PING_EVERY: Duration = Duration::from_secs(10);
/// The largest message taken.
pub const MESSAGE_MOST: usize = 64 << 20;
/// A frame this short or shorter is read, with the published types, to
/// see whether it is a ping to answer.
const PING_MOST: usize = 64;
/// Consecutive attempts that can fail before the recording gives up.
const START_ATTEMPTS: u32 = 3;

/// What to record.
#[derive(Debug, Clone)]
pub struct Subscription {
    /// `http://` or `https://`, with its port.
    pub endpoint: String,
    /// Sent as `x-token`; read by the caller from the environment.
    pub token: Option<String>,
    pub request: SubscribeRequest,
    /// Stop after this many sessions, refused ones among them.
    pub sessions: Option<u32>,
    /// Stop after this many frames.
    pub frames: Option<u64>,
    /// Stop after this long.
    pub until: Option<Duration>,
    /// The time one attempt can take to open a session.
    pub start_timeout: Duration,
    /// The wait before a new session.
    pub pause: Duration,
    /// Told each time a session begins.
    pub opened: Option<Arc<tokio::sync::Notify>>,
}

/// What a recording took.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Recorded {
    pub sessions: u32,
    pub frames: u64,
}

/// The request of the router's subscription, at `processed`: accounts by
/// owner and by key, successful transactions that are not votes and name
/// one of `programs`, slots of every status, and block meta where asked.
pub fn want(
    owners: &[Address],
    keys: &[Address],
    programs: &[Address],
    blocks_meta: bool,
) -> SubscribeRequest {
    let text = |a: &[Address]| a.iter().map(Address::to_string).collect::<Vec<_>>();
    let mut accounts = HashMap::new();
    if !owners.is_empty() {
        accounts.insert(
            "owners".to_string(),
            SubscribeRequestFilterAccounts {
                owner: text(owners),
                ..Default::default()
            },
        );
    }
    if !keys.is_empty() {
        accounts.insert(
            "keys".to_string(),
            SubscribeRequestFilterAccounts {
                account: text(keys),
                ..Default::default()
            },
        );
    }
    let mut transactions = HashMap::new();
    if !programs.is_empty() {
        transactions.insert(
            "programs".to_string(),
            SubscribeRequestFilterTransactions {
                vote: Some(false),
                failed: Some(false),
                account_include: text(programs),
                ..Default::default()
            },
        );
    }
    let mut blocks = HashMap::new();
    if blocks_meta {
        blocks.insert("meta".to_string(), SubscribeRequestFilterBlocksMeta {});
    }
    SubscribeRequest {
        accounts,
        transactions,
        slots: HashMap::from([(
            "slots".to_string(),
            SubscribeRequestFilterSlots {
                filter_by_commitment: Some(false),
                interslot_updates: Some(false),
            },
        )]),
        blocks_meta: blocks,
        commitment: Some(CommitmentLevel::Processed as i32),
        ..Default::default()
    }
}

/// Dials once. A channel left to itself dials again, with no pause and no
/// end, an endpoint that accepts and closes before it is ready: a session
/// is one connection, and another is the recorder's to start.
struct Once(Option<HttpConnector>);

impl Service<Uri> for Once {
    type Response = <HttpConnector as Service<Uri>>::Response;
    type Error = StdError;
    type Future = BoxFuture<Self::Response, StdError>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), StdError>> {
        match &mut self.0 {
            Some(http) => http.poll_ready(cx).map_err(Into::into),
            None => Poll::Ready(Ok(())),
        }
    }

    fn call(&mut self, uri: Uri) -> Self::Future {
        let dialled = self.0.take().map(|mut http| http.call(uri));
        Box::pin(async move {
            match dialled {
                Some(dialled) => Ok(dialled.await?),
                None => Err("the endpoint closed the connection".into()),
            }
        })
    }
}

async fn connect(endpoint: &str) -> Result<Channel, String> {
    let mut e = Endpoint::from_shared(endpoint.to_string())
        .map_err(|_| "the endpoint is not an address".to_string())?
        .http2_keep_alive_interval(Duration::from_secs(10))
        .keep_alive_timeout(Duration::from_secs(10))
        .keep_alive_while_idle(true);
    if endpoint.starts_with("https://") {
        e = e
            .tls_config(ClientTlsConfig::new().with_webpki_roots())
            .map_err(|e| format!("TLS: {e}"))?;
    }
    let mut http = HttpConnector::new();
    http.enforce_http(false);
    http.set_nodelay(true);
    http.set_keepalive(Some(Duration::from_secs(30)));
    e.connect_with_connector(Once(Some(http)))
        .await
        .map_err(|e| format!("the endpoint cannot be reached: {e}"))
}

fn ask<T>(message: T, token: Option<&str>) -> Result<Request<T>, String> {
    let mut r = Request::new(message);
    if let Some(token) = token {
        let value = token
            .parse()
            .map_err(|_| "the token is not a header's text".to_string())?;
        r.metadata_mut().insert("x-token", value);
    }
    Ok(r)
}

fn is_ping(frame: &[u8]) -> bool {
    frame.len() <= PING_MOST
        && SubscribeUpdate::decode(frame)
            .is_ok_and(|u| matches!(u.update_oneof, Some(UpdateOneof::Ping(_))))
}

fn ping(id: i32) -> Bytes {
    Bytes::from(
        SubscribeRequest {
            ping: Some(SubscribeRequestPing { id }),
            ..Default::default()
        }
        .encode_to_vec(),
    )
}

/// The task that pings a session, ended with it: dropped, as when the
/// recording is ended from outside, it stops and lets go of what it puts
/// records into.
struct Pinger(tokio::task::JoinHandle<()>);

impl Drop for Pinger {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Records `sub` into `out` until one of its limits: sessions one after
/// another, a pause between them. Connection failures, refusals and
/// sessions the provider ends without a message share a retry budget.
/// Receiving a message makes the full budget available again.
pub async fn record(sub: &Subscription, out: &Put) -> Result<Recorded, String> {
    let started = Instant::now();
    let mut done = Recorded::default();
    let pings = Arc::new(AtomicI32::new(0));
    let mut asked_version = false;
    let mut failures = 0;
    // Frames and time are left to take; and a session to start.
    let going = |done: &Recorded| {
        sub.frames.is_none_or(|n| done.frames < n)
            && sub.until.is_none_or(|u| started.elapsed() < u)
    };
    let another = |done: &Recorded| going(done) && sub.sessions.is_none_or(|n| done.sessions < n);
    let retry = async |failures: &mut u32, done: &Recorded, why: String| {
        *failures += 1;
        if *failures < START_ATTEMPTS {
            if another(done) {
                tokio::time::sleep(sub.pause).await;
            }
            // A caller's limit can end a recording that received frames
            // without the retries having been exhausted.
            if another(done) || done.frames != 0 {
                return Ok(());
            }
        }
        Err(format!("the subscription failed to start: {why}"))
    };
    while another(&done) {
        let deadline = Deadline::now() + sub.start_timeout;
        let connected = timeout_at(deadline, connect(&sub.endpoint)).await;
        let channel =
            match connected.unwrap_or_else(|_| Err("the endpoint connection timed out".into())) {
                Ok(c) => c,
                Err(e) => {
                    retry(&mut failures, &done, e).await?;
                    continue;
                }
            };
        let mut grpc = tonic::client::Grpc::new(channel).max_decoding_message_size(MESSAGE_MOST);
        if !asked_version {
            asked_version = true;
            let at_us = out.at_us();
            let asked = Instant::now();
            let path = PathAndQuery::from_static(GET_VERSION);
            let request = ask(Bytes::new(), sub.token.as_deref())?;
            let version = timeout_at(deadline, async {
                grpc.ready()
                    .await
                    .map_err(|e| Status::unavailable(e.to_string()))?;
                grpc.unary(request, path, Raw).await
            })
            .await
            .unwrap_or_else(|_| Err(Status::deadline_exceeded("GetVersion timed out")));
            let (status, response) = match version {
                Ok(r) => (0, r.into_inner().to_vec()),
                Err(s) => (s.code() as u32, s.message().as_bytes().to_vec()),
            };
            out.put(Record::Exchange(Exchange {
                at_us,
                took_us: asked.elapsed().as_micros() as u64,
                call: GET_VERSION.to_string(),
                request: Vec::new(),
                status,
                headers: Vec::new(),
                response,
            }));
        }
        done.sessions += 1;
        let session = u16::try_from(done.sessions).unwrap_or(u16::MAX);
        let (tx, rx) = tokio::sync::mpsc::channel::<Bytes>(16);
        let subscription = Bytes::from(sub.request.encode_to_vec());
        out.put(Record::Asked(Frame {
            at_us: out.at_us(),
            session,
            bytes: subscription.to_vec(),
        }));
        tx.send(subscription)
            .await
            .map_err(|_| "the request stream closed".to_string())?;
        let request = ask(ReceiverStream::new(rx), sub.token.as_deref())?;
        let path = PathAndQuery::from_static(SUBSCRIBE);
        let opened = timeout_at(deadline, async {
            grpc.ready()
                .await
                .map_err(|e| Status::unavailable(e.to_string()))?;
            grpc.streaming(request, path, Raw).await
        })
        .await;
        let opened = match opened {
            Ok(result) => result.map_err(|s| (s, false)),
            Err(_) => Err((Status::deadline_exceeded("Subscribe timed out"), true)),
        };
        let mut stream = match opened {
            Ok(r) => r.into_inner(),
            Err((s, recorder)) => {
                // Failed to open: an end with no start.
                out.put(Record::Session(SessionMark {
                    at_us: out.at_us(),
                    session,
                    ended: Some(Ending {
                        code: s.code() as u32,
                        message: s.message().to_string(),
                        recorder,
                    }),
                }));
                let why = format!("gRPC status {}: {}", s.code() as u32, s.message());
                retry(&mut failures, &done, why).await?;
                continue;
            }
        };
        out.put(Record::Session(SessionMark {
            at_us: out.at_us(),
            session,
            ended: None,
        }));
        if let Some(opened) = &sub.opened {
            opened.notify_one();
        }
        // A ping sent is recorded as asked, as the subscription was.
        let send_ping = {
            let (tx, out, pings) = (tx.clone(), out.clone(), pings.clone());
            move || {
                let id = pings.fetch_add(1, Ordering::Relaxed) + 1;
                let message = ping(id);
                out.put(Record::Asked(Frame {
                    at_us: out.at_us(),
                    session,
                    bytes: message.to_vec(),
                }));
                tx.try_send(message).is_ok()
            }
        };
        let pinger = {
            let send_ping = send_ping.clone();
            Pinger(tokio::spawn(async move {
                let mut every = tokio::time::interval(PING_EVERY);
                every.tick().await;
                loop {
                    every.tick().await;
                    if !send_ping() {
                        return;
                    }
                }
            }))
        };
        // An end the recorder makes itself says so: the provider did not
        // end the session.
        let frames_before = done.frames;
        let ending = loop {
            if !going(&done) {
                break Ending {
                    code: tonic::Code::Cancelled as u32,
                    message: "the recorder stopped".to_string(),
                    recorder: true,
                };
            }
            let wait = sub
                .until
                .map_or(SILENT, |u| u.saturating_sub(started.elapsed()).min(SILENT));
            match tokio::time::timeout(wait, stream.message()).await {
                Err(_) if wait < SILENT => continue,
                Err(_) => {
                    break Ending {
                        code: tonic::Code::DeadlineExceeded as u32,
                        message: "no message for 30 s".to_string(),
                        recorder: true,
                    }
                }
                Ok(Err(s)) => {
                    break Ending {
                        code: s.code() as u32,
                        message: s.message().to_string(),
                        recorder: false,
                    }
                }
                Ok(Ok(None)) => {
                    break Ending {
                        code: 0,
                        message: String::new(),
                        recorder: false,
                    }
                }
                Ok(Ok(Some(bytes))) => {
                    done.frames += 1;
                    out.put(Record::Frame(Frame {
                        at_us: out.at_us(),
                        session,
                        bytes: bytes.to_vec(),
                    }));
                    if is_ping(&bytes) {
                        send_ping();
                    }
                }
            }
        };
        drop(pinger);
        let failure = if done.frames != frames_before {
            failures = 0;
            None
        } else if !ending.recorder {
            Some(if ending.code == 0 {
                "the stream closed before the first message".to_string()
            } else {
                format!("gRPC status {}: {}", ending.code, ending.message)
            })
        } else {
            None
        };
        out.put(Record::Session(SessionMark {
            at_us: out.at_us(),
            session,
            ended: Some(ending),
        }));
        if let Some(why) = failure {
            retry(&mut failures, &done, why).await?;
        } else if another(&done) {
            tokio::time::sleep(sub.pause).await;
        }
    }
    Ok(done)
}
