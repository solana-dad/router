//! A Yellowstone gRPC endpoint on loopback that serves a recording: the
//! n-th subscription is the recording's n-th session, its frames sent as
//! their bytes, ended as the provider ended it and, at a recorded pace,
//! when; a session the recorder ended itself, or the recording ends
//! inside, stays open and silent; a session refused is refused again; a
//! call is answered as it was, the n-th time with the n-th answer. What
//! each client sent is kept.

use std::collections::HashMap;
use std::convert::Infallible;
use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use dad_source_replay::{Ending, Pace, Record, Recording};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tonic::codegen::tokio_stream::wrappers::ReceiverStream;
use tonic::codegen::{http, Body, BoxFuture, Bytes, Context, Poll, Service, StdError};
use tonic::server::{NamedService, StreamingService, UnaryService};
use tonic::transport::server::TcpIncoming;
use tonic::transport::Server;
use tonic::{Code, Status, Streaming};

use crate::record::grpc::SUBSCRIBE;
use crate::record::raw::Raw;
use crate::serve::Answers;

/// One session of the recording.
#[derive(Debug, Default)]
struct Session {
    /// Where it began, in the recording's time; `None`: refused.
    began: Option<u64>,
    frames: Vec<(u64, Bytes)>,
    /// How it ended, and when.
    ended: Option<(u64, Ending)>,
}

/// Each call's answers, a code and a body, by its method and request.
type Calls = HashMap<(String, Vec<u8>), Answers<(u32, Bytes)>>;

#[derive(Debug)]
struct State {
    sessions: Vec<Session>,
    next: AtomicUsize,
    /// Each call's answers by its method and request, in their order; the
    /// last is given again once the others were.
    calls: Mutex<Calls>,
    pace: Pace,
    asked: AtomicU64,
    misses: AtomicU64,
    /// What the client of each subscription sent, in its order.
    sent: Mutex<Vec<Vec<Bytes>>>,
}

fn status(e: &Ending) -> Status {
    Status::new(Code::from(e.code as i32), e.message.clone())
}

impl State {
    fn load(recording: &Recording, pace: Pace) -> Result<State, String> {
        let mut sessions: Vec<Session> = Vec::new();
        let mut by_number: HashMap<u16, usize> = HashMap::new();
        let mut calls = Calls::new();
        for record in recording.records() {
            match record {
                Record::Session(mark) => {
                    let at = *by_number.entry(mark.session).or_insert_with(|| {
                        sessions.push(Session::default());
                        sessions.len() - 1
                    });
                    match mark.ended {
                        None => sessions[at].began = Some(mark.at_us),
                        Some(e) => sessions[at].ended = Some((mark.at_us, e)),
                    }
                }
                Record::Frame(f) => {
                    let Some(&at) = by_number.get(&f.session) else {
                        return Err(format!("a frame of session {}, never begun", f.session));
                    };
                    sessions[at].frames.push((f.at_us, Bytes::from(f.bytes)));
                }
                Record::Exchange(x) if x.call.starts_with('/') => {
                    calls
                        .entry((x.call, x.request))
                        .or_insert_with(Answers::new)
                        .push((x.status, Bytes::from(x.response)));
                }
                _ => {}
            }
        }
        Ok(State {
            sessions,
            next: AtomicUsize::new(0),
            calls: Mutex::new(calls),
            pace,
            asked: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            sent: Mutex::new(Vec::new()),
        })
    }

    /// The recorded answer to `path` with `request`, the n-th time the
    /// n-th; one never recorded, or asked once more than recorded, is a
    /// miss.
    fn answer(&self, path: &str, request: &[u8]) -> Result<Bytes, Status> {
        let mut calls = self.calls.lock().unwrap_or_else(PoisonError::into_inner);
        let Some((code, body)) = calls
            .get_mut(&(path.to_string(), request.to_vec()))
            .and_then(Answers::next)
        else {
            self.misses.fetch_add(1, Ordering::Relaxed);
            return Err(Status::unimplemented(
                "the recording holds no answer to this call",
            ));
        };
        if code == 0 {
            Ok(body)
        } else {
            Err(Status::new(
                Code::from(code as i32),
                String::from_utf8_lossy(&body).into_owned(),
            ))
        }
    }

    /// The next session, streamed.
    fn subscribe(
        self: &Arc<Self>,
        mut asked: Streaming<Bytes>,
    ) -> Result<ReceiverStream<Result<Bytes, Status>>, Status> {
        let n = self.next.fetch_add(1, Ordering::Relaxed);
        {
            let mut sent = self.sent.lock().unwrap_or_else(PoisonError::into_inner);
            if sent.len() <= n {
                sent.resize(n + 1, Vec::new());
            }
        }
        let Some(session) = self.sessions.get(n) else {
            return Err(Status::unavailable("the recording has no more sessions"));
        };
        let Some(began) = session.began else {
            return Err(session
                .ended
                .as_ref()
                .map_or_else(|| Status::unavailable("refused"), |(_, e)| status(e)));
        };
        // What the client sends is read and counted: its pings, its
        // changes of the request.
        let counted = self.clone();
        tokio::spawn(async move {
            while let Ok(Some(message)) = asked.message().await {
                counted.asked.fetch_add(1, Ordering::Relaxed);
                counted.sent.lock().unwrap_or_else(PoisonError::into_inner)[n].push(message);
            }
        });
        let (tx, rx) = tokio::sync::mpsc::channel(64);
        let state = self.clone();
        tokio::spawn(async move {
            let session = &state.sessions[n];
            let started = tokio::time::Instant::now();
            // At a recorded pace, what came at `at_us` comes as long after
            // the session's start.
            let pace = state.pace;
            let until = move |at_us: u64| async move {
                if let Pace::Recorded { speed } = pace {
                    let due =
                        Duration::from_micros(at_us.saturating_sub(began) / u64::from(speed.get()));
                    tokio::time::sleep_until(started + due).await;
                }
            };
            for (at_us, bytes) in &session.frames {
                until(*at_us).await;
                if tx.send(Ok(bytes.clone())).await.is_err() {
                    return;
                }
            }
            match &session.ended {
                // The provider ended it, when it did: clean, the stream
                // closes; else with its status.
                Some((at_us, e)) if !e.recorder => {
                    until(*at_us).await;
                    if e.code != 0 {
                        let _ = tx.send(Err(status(e))).await;
                    }
                }
                // The recorder ended it, or the recording ends inside it:
                // the provider was still streaming, and the session stays
                // open, silent, until the client goes.
                _ => tx.closed().await,
            }
        });
        Ok(ReceiverStream::new(rx))
    }
}

#[derive(Debug, Clone)]
struct Geyser(Arc<State>);

impl NamedService for Geyser {
    const NAME: &'static str = "geyser.Geyser";
}

struct Subscribe(Arc<State>);

impl StreamingService<Bytes> for Subscribe {
    type Response = Bytes;
    type ResponseStream = ReceiverStream<Result<Bytes, Status>>;
    type Future = BoxFuture<tonic::Response<Self::ResponseStream>, Status>;

    fn call(&mut self, request: tonic::Request<Streaming<Bytes>>) -> Self::Future {
        let state = self.0.clone();
        Box::pin(async move {
            state
                .subscribe(request.into_inner())
                .map(tonic::Response::new)
        })
    }
}

struct Unary(Arc<State>, String);

impl UnaryService<Bytes> for Unary {
    type Response = Bytes;
    type Future = BoxFuture<tonic::Response<Bytes>, Status>;

    fn call(&mut self, request: tonic::Request<Bytes>) -> Self::Future {
        let answer = self.0.answer(&self.1, &request.into_inner());
        Box::pin(async move { answer.map(tonic::Response::new) })
    }
}

impl<B> Service<http::Request<B>> for Geyser
where
    B: Body + Send + 'static,
    B::Error: Into<StdError> + Send + 'static,
{
    type Response = http::Response<tonic::body::Body>;
    type Error = Infallible;
    type Future = BoxFuture<Self::Response, Infallible>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, req: http::Request<B>) -> Self::Future {
        let state = self.0.clone();
        let path = req.uri().path().to_string();
        Box::pin(async move {
            let mut grpc = tonic::server::Grpc::new(Raw)
                .apply_max_message_size_config(Some(64 << 20), Some(64 << 20));
            Ok(if path == SUBSCRIBE {
                grpc.streaming(Subscribe(state), req).await
            } else {
                grpc.unary(Unary(state, path), req).await
            })
        })
    }
}

/// The double, serving until it is stopped or dropped.
#[derive(Debug)]
pub struct GrpcDouble {
    addr: SocketAddr,
    state: Arc<State>,
    stop: Option<oneshot::Sender<()>>,
    serving: JoinHandle<Result<(), tonic::transport::Error>>,
}

impl GrpcDouble {
    /// Serves `recording` on a port of loopback, at `pace`, from within a
    /// runtime.
    pub async fn start(recording: &Recording, pace: Pace) -> io::Result<GrpcDouble> {
        GrpcDouble::bind(recording, pace, SocketAddr::from(([127, 0, 0, 1], 0))).await
    }

    /// Serves `recording` at `addr`.
    pub async fn bind(
        recording: &Recording,
        pace: Pace,
        addr: SocketAddr,
    ) -> io::Result<GrpcDouble> {
        let state = Arc::new(State::load(recording, pace).map_err(io::Error::other)?);
        let listener = TcpListener::bind(addr).await?;
        let addr = listener.local_addr()?;
        let (stop, stopped) = oneshot::channel::<()>();
        let geyser = Geyser(state.clone());
        let serving = tokio::spawn(async move {
            Server::builder()
                .add_service(geyser)
                .serve_with_incoming_shutdown(TcpIncoming::from(listener), async {
                    let _ = stopped.await;
                })
                .await
        });
        Ok(GrpcDouble {
            addr,
            state,
            stop: Some(stop),
            serving,
        })
    }

    /// Where it listens.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Its address as a client is given it.
    pub fn endpoint(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// The sessions asked for so far.
    pub fn subscriptions(&self) -> usize {
        self.state.next.load(Ordering::Relaxed)
    }

    /// The messages clients sent on their subscriptions, their first
    /// requests among them.
    pub fn asked(&self) -> u64 {
        self.state.asked.load(Ordering::Relaxed)
    }

    /// The calls the recording holds no answer to, or not so many.
    pub fn misses(&self) -> u64 {
        self.state.misses.load(Ordering::Relaxed)
    }

    /// What the client of the `n`-th subscription sent, from 0, in its
    /// order: its subscription first. A refused one sent nothing it read.
    pub fn sent(&self, n: usize) -> Vec<Bytes> {
        self.state
            .sent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(n)
            .cloned()
            .unwrap_or_default()
    }

    /// Stops serving, and waits until it has.
    pub async fn stop(mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        let _ = (&mut self.serving).await;
    }
}

impl Drop for GrpcDouble {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}
