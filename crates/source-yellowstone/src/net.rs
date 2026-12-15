//! **gRPC over HTTP/2**, as far as the feed speaks it: a connection to an
//! endpoint over TCP or TLS, kept alive by HTTP/2 pings, a unary call, and
//! a stream both ways whose messages are framed by a byte that says they
//! are not compressed and four that give their length.

use std::future::Future;
use std::io::Cursor;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use h2::client::SendRequest;
use h2::{Ping, RecvStream, SendStream};
use http::{HeaderMap, HeaderValue, Request};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::task::JoinHandle;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{ClientConfig, RootCertStore};
use tokio_rustls::TlsConnector;

use crate::proto::Unreadable;
use crate::update::{account_key, read, Update};

/// The longest answer to a call read: an endpoint's version is a few
/// hundred bytes.
pub const ANSWER_MOST: usize = 1 << 20;

/// What the feed sends a message as.
pub type Message = Cursor<Vec<u8>>;

/// Where an endpoint is: `http://host:port` or `https://host[:port]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub tls: bool,
    pub host: String,
    pub port: u16,
}

impl Endpoint {
    /// Reads an endpoint's address: a scheme, a host and a port, and
    /// nothing after but a `/`.
    pub fn parse(url: &str) -> Result<Endpoint, String> {
        let (tls, rest) = if let Some(rest) = url.strip_prefix("https://") {
            (true, rest)
        } else if let Some(rest) = url.strip_prefix("http://") {
            (false, rest)
        } else {
            return Err("the endpoint is not http:// or https://".to_string());
        };
        let authority = rest.strip_suffix('/').unwrap_or(rest);
        if authority.is_empty() || authority.contains(['/', '@', '?', '#', ' ']) {
            return Err("an endpoint is a host and a port, nothing more".to_string());
        }
        let default = if tls { 443 } else { 80 };
        let port = |p: &str| {
            p.parse::<u16>()
                .map_err(|_| "the endpoint's port is not a number".to_string())
        };
        let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
            let (host, after) = rest
                .split_once(']')
                .ok_or_else(|| "the endpoint's address in brackets is not closed".to_string())?;
            match after {
                "" => (host, default),
                _ => (
                    host,
                    port(
                        after
                            .strip_prefix(':')
                            .ok_or_else(|| "no port after the endpoint's address".to_string())?,
                    )?,
                ),
            }
        } else {
            match authority.split_once(':') {
                Some((host, p)) => (host, port(p)?),
                None => (authority, default),
            }
        };
        if host.is_empty() {
            return Err("the endpoint has no host".to_string());
        }
        Ok(Endpoint {
            tls,
            host: host.to_string(),
            port,
        })
    }

    fn uri(&self, path: &str) -> String {
        let scheme = if self.tls { "https" } else { "http" };
        if self.host.contains(':') {
            format!("{scheme}://[{}]:{}{path}", self.host, self.port)
        } else {
            format!("{scheme}://{}:{}{path}", self.host, self.port)
        }
    }
}

/// A gRPC status: its code and its message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub code: u32,
    pub message: String,
}

impl Status {
    fn local(message: impl Into<String>) -> Status {
        // A failure of the transport: what gRPC calls `UNAVAILABLE`.
        Status {
            code: 14,
            message: message.into(),
        }
    }

    /// The status the headers or the trailers of an answer carry, if any.
    fn of(headers: &HeaderMap) -> Option<Status> {
        let code = headers
            .get("grpc-status")?
            .to_str()
            .ok()?
            .trim()
            .parse()
            .ok()?;
        let message = headers
            .get("grpc-message")
            .and_then(|m| m.to_str().ok())
            .map(percent_decoded)
            .unwrap_or_default()
            .chars()
            .take(256)
            .collect();
        Some(Status { code, message })
    }
}

/// `grpc-message` as the provider wrote it: the header carries it
/// percent-encoded (gRPC over HTTP/2; tonic sends a space as `%20`), and
/// the feed reads the provider's words in it. A `%` that starts no pair of
/// hex digits is kept as it is.
fn percent_decoded(raw: &str) -> String {
    let b = raw.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push(u8::try_from(h * 16 + l).unwrap_or(b'?'));
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

/// A connection to an endpoint, kept alive until it is dropped.
pub struct Connection {
    endpoint: Endpoint,
    token: Option<HeaderValue>,
    send: SendRequest<Message>,
    driver: JoinHandle<()>,
    alive: JoinHandle<()>,
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.driver.abort();
        self.alive.abort();
    }
}

fn tls() -> Result<TlsConnector, String> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS: {e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"h2".to_vec()];
    Ok(TlsConnector::from(Arc::new(config)))
}

/// The windows and frames the client asks of the server: room for a
/// large account in few frames.
const STREAM_WINDOW: u32 = 8 << 20;
const CONNECTION_WINDOW: u32 = 16 << 20;
const FRAME_MOST: u32 = 1 << 20;

impl Connection {
    /// Connects to `endpoint` within `within`: the socket, TLS for
    /// `https`, and HTTP/2's greeting; then pings it every `every`, and
    /// takes it as dead when an answer takes longer than `timeout`.
    pub async fn open(
        endpoint: &Endpoint,
        token: Option<&str>,
        within: Duration,
        every: Duration,
        timeout: Duration,
    ) -> Result<Connection, String> {
        let token = token
            .map(|t| {
                let mut v = HeaderValue::from_str(t)
                    .map_err(|_| "the token is not a header's text".to_string())?;
                v.set_sensitive(true);
                Ok::<_, String>(v)
            })
            .transpose()?;
        let connect = async {
            let tcp = TcpStream::connect((endpoint.host.as_str(), endpoint.port))
                .await
                .map_err(|e| format!("the endpoint cannot be reached: {e}"))?;
            tcp.set_nodelay(true)
                .map_err(|e| format!("the socket: {e}"))?;
            let io: Box<dyn Io> = if endpoint.tls {
                let name = ServerName::try_from(endpoint.host.clone())
                    .map_err(|_| format!("{}: not a name TLS can check", endpoint.host))?;
                Box::new(
                    tls()?
                        .connect(name, tcp)
                        .await
                        .map_err(|e| format!("TLS: {e}"))?,
                )
            } else {
                Box::new(tcp)
            };
            h2::client::Builder::new()
                .initial_window_size(STREAM_WINDOW)
                .initial_connection_window_size(CONNECTION_WINDOW)
                .max_frame_size(FRAME_MOST)
                .enable_push(false)
                .handshake::<Box<dyn Io>, Message>(io)
                .await
                .map_err(|e| format!("HTTP/2: {e}"))
        };
        let (send, mut connection) = tokio::time::timeout(within, connect)
            .await
            .map_err(|_| format!("the endpoint did not answer within {within:?}"))??;
        let mut pings = connection
            .ping_pong()
            .ok_or_else(|| "HTTP/2: no pings".to_string())?;
        let driver = tokio::spawn(async move {
            let _ = connection.await;
        });
        // Ends only when an answer to a ping is late or the connection is
        // gone: whoever polls it knows the connection is dead.
        let alive = tokio::spawn(async move {
            loop {
                tokio::time::sleep(every).await;
                match tokio::time::timeout(timeout, pings.ping(Ping::opaque())).await {
                    Ok(Ok(_)) => continue,
                    _ => return,
                }
            }
        });
        Ok(Connection {
            endpoint: endpoint.clone(),
            token,
            send,
            driver,
            alive,
        })
    }

    fn request(&self, path: &str) -> Result<Request<()>, Status> {
        let mut r = Request::builder()
            .method("POST")
            .uri(self.endpoint.uri(path))
            .header("content-type", "application/grpc")
            .header("te", "trailers")
            .header(
                "user-agent",
                concat!("dad-source-yellowstone/", env!("CARGO_PKG_VERSION")),
            );
        if let Some(t) = &self.token {
            r = r.header("x-token", t.clone());
        }
        r.body(())
            .map_err(|e| Status::local(format!("a request: {e}")))
    }

    /// Opens a call: the request sent, its first message, its answer's
    /// headers within `within`. A status in the headers is the answer.
    async fn call(
        &mut self,
        path: &str,
        first: &[u8],
        end: bool,
        within: Duration,
    ) -> Result<(SendStream<Message>, RecvStream), Status> {
        let request = self.request(path)?;
        let open = async {
            let mut send = self
                .send
                .clone()
                .ready()
                .await
                .map_err(|e| Status::local(format!("HTTP/2: {e}")))?;
            let (answer, mut out) = send
                .send_request(request, false)
                .map_err(|e| Status::local(format!("HTTP/2: {e}")))?;
            out.send_data(framed(first), end)
                .map_err(|e| Status::local(format!("HTTP/2: {e}")))?;
            let answer = answer
                .await
                .map_err(|e| Status::local(format!("HTTP/2: {e}")))?;
            Ok::<_, Status>((out, answer))
        };
        let (out, answer) = tokio::time::timeout(within, open)
            .await
            .map_err(|_| Status::local(format!("no answer within {within:?}")))??;
        if let Some(s) = Status::of(answer.headers()) {
            if s.code != 0 {
                return Err(s);
            }
        }
        if !answer.status().is_success() {
            return Err(Status::local(format!("HTTP status {}", answer.status())));
        }
        Ok((out, answer.into_body()))
    }

    /// **A unary call**: `message` to `path`, its answer's message, of
    /// [`ANSWER_MOST`] bytes at most: a longer one is refused as it comes,
    /// with the code of a resource exhausted.
    pub async fn unary(
        &mut self,
        path: &str,
        message: &[u8],
        within: Duration,
    ) -> Result<Vec<u8>, Status> {
        let work = async {
            let (_out, mut body) = self.call(path, message, true, within).await?;
            let mut all = Vec::new();
            while let Some(chunk) = body.data().await {
                let chunk = chunk.map_err(|e| Status::local(format!("HTTP/2: {e}")))?;
                let _ = body.flow_control().release_capacity(chunk.len());
                if all.len() + chunk.len() > ANSWER_MOST + 5 {
                    return Err(Status {
                        code: 8,
                        message: "an answer over 1 MiB".to_string(),
                    });
                }
                all.extend_from_slice(&chunk);
            }
            let trailers = body
                .trailers()
                .await
                .map_err(|e| Status::local(format!("HTTP/2: {e}")))?;
            match trailers.as_ref().and_then(Status::of) {
                Some(s) if s.code != 0 => return Err(s),
                _ => {}
            }
            let mut answer = None;
            Frames::new(ANSWER_MOST).split(&all, &mut |m| {
                if let Piece::Whole(b) = m {
                    answer.get_or_insert_with(|| b.to_vec());
                }
            });
            answer.ok_or_else(|| Status::local("an answer with no message"))
        };
        tokio::time::timeout(within, work)
            .await
            .map_err(|_| Status::local(format!("no answer within {within:?}")))?
    }

    /// **A stream both ways**: `first` sent to `path`, the answer's
    /// headers within `within`.
    pub async fn stream(
        &mut self,
        path: &str,
        first: &[u8],
        within: Duration,
        message_most: usize,
    ) -> Result<Stream, Status> {
        let (out, body) = self.call(path, first, false, within).await?;
        Ok(Stream {
            out,
            body,
            frames: Frames::new(message_most),
            ended: false,
        })
    }

    /// Ready when the connection is dead: an HTTP/2 ping went unanswered
    /// in time, or the connection is gone.
    pub fn poll_dead(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        Pin::new(&mut self.alive).poll(cx).map(|_| ())
    }
}

/// `message` framed as gRPC frames it: not compressed, its length, it.
fn framed(message: &[u8]) -> Message {
    let mut out = Vec::with_capacity(5 + message.len());
    out.push(0);
    out.extend_from_slice(&(message.len() as u32).to_be_bytes());
    out.extend_from_slice(message);
    Cursor::new(out)
}

/// What a stream gave.
pub enum Next {
    /// Bytes came: the pieces they completed are in the list handed.
    Data,
    /// The stream ended, with its status.
    Ended(Status),
}

/// One stream of a subscription.
pub struct Stream {
    out: SendStream<Message>,
    body: RecvStream,
    frames: Frames,
    ended: bool,
}

impl Stream {
    /// Sends a message on the stream.
    pub fn send(&mut self, message: &[u8]) -> Result<(), Status> {
        self.out
            .send_data(framed(message), false)
            .map_err(|e| Status::local(format!("HTTP/2: {e}")))
    }

    /// Polls for what came: the updates of the bytes that came are read
    /// into `out`.
    pub fn poll_next(&mut self, cx: &mut Context<'_>, out: &mut Vec<Read>) -> Poll<Next> {
        if !self.ended {
            match self.body.poll_data(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Some(Ok(chunk))) => {
                    let n = chunk.len();
                    self.frames.split(&chunk, &mut |piece| {
                        out.push(match piece {
                            Piece::Whole(m) => match read(m) {
                                Ok(u) => Read::Update(u),
                                Err(e) => Read::Unreadable(e),
                            },
                            Piece::Over(prefix) => Read::Over(account_key(prefix)),
                            Piece::Compressed => {
                                Read::Unreadable(Unreadable("a compressed message"))
                            }
                        })
                    });
                    let _ = self.body.flow_control().release_capacity(n);
                    return Poll::Ready(Next::Data);
                }
                Poll::Ready(Some(Err(e))) => {
                    return Poll::Ready(Next::Ended(Status::local(format!("HTTP/2: {e}"))))
                }
                Poll::Ready(None) => self.ended = true,
            }
        }
        match self.body.poll_trailers(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Ok(t)) => Poll::Ready(Next::Ended(
                t.as_ref().and_then(Status::of).unwrap_or(Status {
                    code: 0,
                    message: String::new(),
                }),
            )),
            Poll::Ready(Err(e)) => Poll::Ready(Next::Ended(Status::local(format!("HTTP/2: {e}")))),
        }
    }
}

/// A message read from a stream.
#[derive(Debug)]
pub enum Read {
    Update(Update),
    Unreadable(Unreadable),
    /// A message over the limit, skipped: the account it writes where its
    /// first bytes say.
    Over(Option<dad_venue::Address>),
}

/// The bytes of a message's start kept when it is over the limit: enough
/// for an account's address after the filters' names.
const OVER_KEPT: usize = 4096;

/// The room kept for gathering a message after one larger came.
const GATHER_KEPT: usize = 1 << 20;

/// A piece of a stream's bytes.
pub enum Piece<'a> {
    /// A message, whole.
    Whole(&'a [u8]),
    /// A message over the limit, by its first bytes.
    Over(&'a [u8]),
    /// A message compressed, which the feed never asks for.
    Compressed,
}

/// **The messages of a stream's bytes**, which come in chunks that do not
/// follow messages: a message that lies whole in one chunk is read there,
/// in place; one that spans chunks is gathered first. A message over
/// `most` bytes is skipped as it comes, but its first bytes.
#[derive(Debug)]
pub struct Frames {
    most: usize,
    /// The prefix of the next message, as far as it came.
    head: [u8; 5],
    head_len: usize,
    /// The message being gathered, and its length.
    pending: Vec<u8>,
    want: usize,
    gathering: bool,
    /// What is left to skip of a message over the limit.
    skipping: usize,
    compressed: bool,
}

impl Frames {
    pub fn new(most: usize) -> Frames {
        Frames {
            most,
            head: [0; 5],
            head_len: 0,
            pending: Vec::new(),
            want: 0,
            gathering: false,
            skipping: 0,
            compressed: false,
        }
    }

    /// Splits `chunk` into the pieces it completes, in their order.
    pub fn split(&mut self, mut chunk: &[u8], out: &mut dyn FnMut(Piece<'_>)) {
        while !chunk.is_empty() {
            if self.skipping > 0 {
                let n = self.skipping.min(chunk.len());
                let room = OVER_KEPT.saturating_sub(self.pending.len());
                self.pending.extend_from_slice(&chunk[..n.min(room)]);
                self.skipping -= n;
                chunk = &chunk[n..];
                if self.skipping == 0 {
                    out(Piece::Over(&self.pending));
                    self.pending.clear();
                }
                continue;
            }
            if self.gathering {
                let n = (self.want - self.pending.len()).min(chunk.len());
                self.pending.extend_from_slice(&chunk[..n]);
                chunk = &chunk[n..];
                if self.pending.len() == self.want {
                    self.gathering = false;
                    self.done(out);
                }
                continue;
            }
            let n = (5 - self.head_len).min(chunk.len());
            self.head[self.head_len..self.head_len + n].copy_from_slice(&chunk[..n]);
            self.head_len += n;
            chunk = &chunk[n..];
            if self.head_len < 5 {
                continue;
            }
            self.head_len = 0;
            self.compressed = self.head[0] != 0;
            let len = u32::from_be_bytes([self.head[1], self.head[2], self.head[3], self.head[4]])
                as usize;
            if len > self.most {
                self.skipping = len;
                self.pending.clear();
            } else if chunk.len() >= len && !self.compressed {
                // Whole in this chunk: read in place.
                out(Piece::Whole(&chunk[..len]));
                chunk = &chunk[len..];
            } else {
                self.pending.clear();
                self.pending.reserve(len);
                self.want = len;
                self.gathering = true;
                if len == 0 {
                    self.gathering = false;
                    self.done(out);
                }
            }
        }
    }

    fn done(&mut self, out: &mut dyn FnMut(Piece<'_>)) {
        if self.compressed {
            out(Piece::Compressed);
        } else {
            out(Piece::Whole(&self.pending));
        }
        self.pending.clear();
        // A large message's room is not kept for the small ones after it.
        if self.pending.capacity() > GATHER_KEPT {
            self.pending = Vec::new();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::percent_decoded;

    /// **A status's words are read as the provider wrote them**: tonic
    /// sends "client too slow: 8627 updates dropped" with each space as
    /// `%20`, and the feed looks for "too slow" in it.
    #[test]
    fn a_status_message_is_percent_decoded() {
        assert_eq!(
            percent_decoded("client%20too%20slow:%208627%20updates%20dropped"),
            "client too slow: 8627 updates dropped"
        );
        assert_eq!(percent_decoded("caf%C3%A9 100%"), "café 100%");
        assert_eq!(percent_decoded("%zz%4"), "%zz%4");
        assert_eq!(percent_decoded(""), "");
    }
}
