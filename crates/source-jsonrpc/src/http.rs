//! HTTP/1.1, as much as a JSON-RPC call needs: one POST of a body and its
//! answer, framed by its length, in chunks or by the connection's end;
//! [`FLIGHTS_MOST`] calls at once, the others waiting their place;
//! connections kept open and used again, but one that holds bytes no call
//! asked for; TLS with the web's roots for an `https://` endpoint.

use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, Waker};

use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::Semaphore;
use tokio::time::{timeout_at, Instant};
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{self, ClientConfig, RootCertStore};
use tokio_rustls::TlsConnector;

/// The most an answer's head may take.
pub(crate) const HEAD_MOST: usize = 64 << 10;
/// The most connections kept open, idle, for the calls to come.
pub(crate) const IDLE_MOST: usize = 32;
/// The most calls an endpoint has in flight, each on a connection of its
/// own; the others wait their place.
pub const FLIGHTS_MOST: usize = 64;
/// The room a body takes before its bytes come: it grows as they do.
const BODY_FIRST: usize = 64 << 10;

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

type Conn = BufReader<Box<dyn Io>>;

/// An answer, as it came.
#[derive(Debug)]
pub(crate) struct Answer {
    pub(crate) status: u32,
    /// Names in lower case.
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: Vec<u8>,
}

impl Answer {
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        header(&self.headers, name)
    }
}

/// Why a call has no answer.
#[derive(Debug)]
pub(crate) enum Failure {
    /// The connection failed: worth asking again.
    Io(io::Error),
    /// No answer by its time.
    Timeout,
    /// An answer that is not HTTP: asking again will not change it.
    Garbled(String),
    /// An answer past its most.
    TooBig(String),
}

/// When an answer is due, and how much of it is taken.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    /// The answer's head by then.
    pub(crate) head_by: Instant,
    /// Its body by then.
    pub(crate) end_by: Instant,
    /// The most its body may take.
    pub(crate) most: usize,
}

/// An endpoint: where it is, and its connections kept open.
pub(crate) struct Endpoint {
    tls: Option<TlsConnector>,
    host: String,
    port: u16,
    /// What the `host` header says: the address's host and port as given.
    authority: String,
    path: String,
    /// What the `user-agent` header says; none where empty.
    agent: String,
    idle: Mutex<Vec<Conn>>,
    flights: Semaphore,
}

fn invalid(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_string())
}

/// The value of the header `name`, in lower case.
pub(crate) fn header<'h>(headers: &'h [(String, String)], name: &str) -> Option<&'h str> {
    headers
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

/// A line, to its end, of `most` bytes at most; empty where the stream
/// ended before it.
async fn line<R: AsyncBufRead + Unpin>(r: &mut R, most: usize) -> io::Result<Vec<u8>> {
    let mut line = Vec::new();
    (&mut *r)
        .take(most as u64 + 1)
        .read_until(b'\n', &mut line)
        .await?;
    if line.len() > most {
        return Err(invalid("a line past its most"));
    }
    Ok(line)
}

/// An answer's first line and its headers, names in lower case; `None`
/// where the stream ended before a byte of it.
async fn read_head<R: AsyncBufRead + Unpin>(
    r: &mut R,
) -> io::Result<Option<(String, Vec<(String, String)>)>> {
    let first = line(r, HEAD_MOST).await?;
    if first.is_empty() {
        return Ok(None);
    }
    let mut taken = first.len();
    let mut headers = Vec::new();
    loop {
        let raw = line(r, HEAD_MOST - taken.min(HEAD_MOST)).await?;
        if raw.is_empty() {
            return Err(invalid("a head that ends before its blank line"));
        }
        taken += raw.len();
        let text = String::from_utf8_lossy(&raw);
        let text = text.trim_end_matches(['\r', '\n']);
        if text.is_empty() {
            break;
        }
        let (name, value) = text
            .split_once(':')
            .ok_or_else(|| invalid("a header with no colon"))?;
        headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
    }
    let first = String::from_utf8_lossy(&first)
        .trim_end_matches(['\r', '\n'])
        .to_string();
    Ok(Some((first, headers)))
}

/// A body: in chunks, of its length, or to the stream's end, of `most`
/// bytes at most.
async fn read_body<R: AsyncBufRead + Unpin>(
    r: &mut R,
    headers: &[(String, String)],
    most: usize,
) -> io::Result<Vec<u8>> {
    let past = || {
        io::Error::new(
            io::ErrorKind::FileTooLarge,
            format!("an answer past {most} bytes"),
        )
    };
    let mut body = Vec::new();
    if header(headers, "transfer-encoding").is_some_and(|t| t.eq_ignore_ascii_case("chunked")) {
        loop {
            let raw = line(r, 1024).await?;
            if raw.is_empty() {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            let text = String::from_utf8_lossy(&raw);
            let size = text.trim().split(';').next().unwrap_or("");
            let size = usize::from_str_radix(size, 16).map_err(|_| invalid("a chunk's size"))?;
            if size == 0 {
                // The trailers, to their blank line.
                loop {
                    let raw = line(r, HEAD_MOST).await?;
                    if raw.is_empty() || raw.iter().all(u8::is_ascii_whitespace) {
                        return Ok(body);
                    }
                }
            }
            if size > most - body.len() {
                return Err(past());
            }
            take(r, size, &mut body).await?;
            let mut end = [0; 2];
            r.read_exact(&mut end).await?;
            if end != *b"\r\n" {
                return Err(invalid("a chunk that does not end where its size says"));
            }
        }
    }
    if let Some(len) = header(headers, "content-length") {
        let len: usize = len.parse().map_err(|_| invalid("a length"))?;
        if len > most {
            return Err(past());
        }
        body.reserve(len.min(BODY_FIRST));
        take(r, len, &mut body).await?;
    } else {
        (&mut *r)
            .take(most as u64 + 1)
            .read_to_end(&mut body)
            .await?;
        if body.len() > most {
            return Err(past());
        }
    }
    Ok(body)
}

/// `len` more bytes of `r` into `body`, which grows as they come: a
/// length is a promise, and memory is taken for the bytes kept, not for
/// the promise.
async fn take<R: AsyncBufRead + Unpin>(
    r: &mut R,
    len: usize,
    body: &mut Vec<u8>,
) -> io::Result<()> {
    let got = (&mut *r).take(len as u64).read_to_end(body).await?;
    if got != len {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(())
}

/// Whether a connection kept open is fit for another call: open, and
/// holding no byte no call asked for. Looked at without waiting.
fn fresh(conn: &mut Conn) -> bool {
    if !conn.buffer().is_empty() {
        return false;
    }
    let mut cx = Context::from_waker(Waker::noop());
    matches!(pin!(conn.fill_buf()).poll(&mut cx), Poll::Pending)
}

impl Endpoint {
    /// The endpoint at `url`, `http://` or `https://`, a path and a query
    /// as given, its calls saying `agent`. A user and password in it are
    /// refused: a key goes in the path or the query.
    pub(crate) fn new(url: &str, agent: &str) -> Result<Endpoint, String> {
        let (tls, rest) = if let Some(rest) = url.strip_prefix("https://") {
            (true, rest)
        } else if let Some(rest) = url.strip_prefix("http://") {
            (false, rest)
        } else {
            return Err("the endpoint is not http:// or https://".to_string());
        };
        let (authority, path) = rest
            .find(['/', '?'])
            .map_or((rest, "/"), |at| rest.split_at(at));
        let path = if path.starts_with('?') {
            format!("/{path}")
        } else {
            path.to_string()
        };
        if authority.contains('@') {
            return Err("the endpoint holds a user: give its key in the path or the query".into());
        }
        let (host, port) = match authority.strip_prefix('[') {
            Some(bracketed) => {
                let (host, after) = bracketed
                    .split_once(']')
                    .ok_or("the endpoint's address has no closing bracket")?;
                match after.strip_prefix(':') {
                    Some(port) => (host, Some(port)),
                    None if after.is_empty() => (host, None),
                    None => return Err("the endpoint's address does not read".into()),
                }
            }
            None => match authority.rsplit_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (authority, None),
            },
        };
        let port = match port {
            Some(port) => port
                .parse()
                .map_err(|_| "the endpoint's port is not a number".to_string())?,
            None if tls => 443,
            None => 80,
        };
        if host.is_empty() {
            return Err("the endpoint names no host".to_string());
        }
        let tls = if tls {
            let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let config = ClientConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .map_err(|e| format!("TLS: {e}"))?
            .with_root_certificates(roots)
            .with_no_client_auth();
            Some(TlsConnector::from(Arc::new(config)))
        } else {
            None
        };
        Ok(Endpoint {
            tls,
            host: host.to_string(),
            port,
            authority: authority.to_string(),
            path,
            agent: agent.to_string(),
            idle: Mutex::new(Vec::new()),
            flights: Semaphore::new(FLIGHTS_MOST),
        })
    }

    /// A new connection. An endpoint given by its address is connected to
    /// it; a name is resolved by the runtime, on its pool of blocking
    /// threads.
    async fn connect(&self) -> io::Result<Conn> {
        let tcp = match self.host.parse::<IpAddr>() {
            Ok(ip) => TcpStream::connect(SocketAddr::new(ip, self.port)).await?,
            Err(_) => TcpStream::connect((self.host.as_str(), self.port)).await?,
        };
        tcp.set_nodelay(true)?;
        let io: Box<dyn Io> = match &self.tls {
            None => Box::new(tcp),
            Some(tls) => {
                let name = ServerName::try_from(self.host.clone())
                    .map_err(|_| io::Error::other("the host is not a name TLS takes"))?;
                Box::new(tls.connect(name, tcp).await?)
            }
        };
        Ok(BufReader::new(io))
    }

    fn idle(&self) -> std::sync::MutexGuard<'_, Vec<Conn>> {
        self.idle.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A connection kept open and fit for a call, if one is.
    fn kept(&self) -> Option<Conn> {
        loop {
            let mut conn = self.idle().pop()?;
            if fresh(&mut conn) {
                return Some(conn);
            }
        }
    }

    /// Posts `body` and waits for its answer, `sent` set once the request
    /// is written. It waits its place among [`FLIGHTS_MOST`] first. A
    /// connection kept open that the endpoint had closed is left for a new
    /// one, once, where it failed before a byte of the answer.
    pub(crate) async fn post(
        &self,
        body: &[u8],
        limits: &Limits,
        sent: &mut bool,
    ) -> Result<Answer, Failure> {
        let _place = timeout_at(limits.head_by, self.flights.acquire())
            .await
            .map_err(|_| Failure::Timeout)?
            .map_err(|_| Failure::Garbled("the endpoint is closed".to_string()))?;
        let kept = self.kept();
        if let Some(conn) = kept {
            match self.exchange(conn, body, limits, sent).await {
                Err(Lost::Closed(_)) => {}
                Err(Lost::Failed(f)) => return Err(f),
                Ok(answer) => return Ok(answer),
            }
        }
        let conn = timeout_at(limits.head_by, self.connect())
            .await
            .map_err(|_| Failure::Timeout)?
            .map_err(Failure::Io)?;
        self.exchange(conn, body, limits, sent)
            .await
            .map_err(|lost| match lost {
                Lost::Closed(e) | Lost::Failed(Failure::Io(e)) => Failure::Io(e),
                Lost::Failed(f) => f,
            })
    }

    /// One exchange on `conn`.
    async fn exchange(
        &self,
        mut conn: Conn,
        body: &[u8],
        limits: &Limits,
        sent: &mut bool,
    ) -> Result<Answer, Lost> {
        let agent = if self.agent.is_empty() {
            String::new()
        } else {
            format!("user-agent: {}\r\n", self.agent)
        };
        let head = format!(
            "POST {} HTTP/1.1\r\nhost: {}\r\ncontent-type: application/json\r\n\
             accept: application/json\r\naccept-encoding: identity\r\n{agent}\
             content-length: {}\r\n\r\n",
            self.path,
            self.authority,
            body.len()
        );
        let write = async {
            let stream = conn.get_mut();
            stream.write_all(head.as_bytes()).await?;
            stream.write_all(body).await?;
            stream.flush().await
        };
        match timeout_at(limits.head_by, write).await {
            Err(_) => return Err(Lost::Failed(Failure::Timeout)),
            Ok(Err(e)) => return Err(Lost::Closed(e)),
            Ok(Ok(())) => *sent = true,
        }
        let garbled = |e: io::Error| {
            Lost::Failed(if e.kind() == io::ErrorKind::FileTooLarge {
                Failure::TooBig(e.to_string())
            } else {
                Failure::Garbled(e.to_string())
            })
        };
        let (status, headers, close) = loop {
            let (line, headers) = match timeout_at(limits.head_by, read_head(&mut conn)).await {
                Err(_) => return Err(Lost::Failed(Failure::Timeout)),
                Ok(Ok(Some(head))) => head,
                Ok(Ok(None)) => {
                    return Err(Lost::Closed(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "the connection closed before an answer",
                    )))
                }
                Ok(Err(e)) if e.kind() == io::ErrorKind::InvalidData => return Err(garbled(e)),
                Ok(Err(e)) => return Err(Lost::Closed(e)),
            };
            let mut words = line.split_whitespace();
            let version = words.next().unwrap_or("");
            let status: u32 = match words.next().and_then(|s| s.parse().ok()) {
                Some(status) if version.starts_with("HTTP/1.") => status,
                _ => return Err(garbled(invalid("an answer that is not HTTP/1"))),
            };
            // An answer that is not the last, as 103 is, is read past.
            if !(100..200).contains(&status) {
                let close = header(&headers, "connection")
                    .map_or(version == "HTTP/1.0", |c| c.eq_ignore_ascii_case("close"));
                break (status, headers, close);
            }
        };
        let body =
            match timeout_at(limits.end_by, read_body(&mut conn, &headers, limits.most)).await {
                Err(_) => return Err(Lost::Failed(Failure::Timeout)),
                Ok(Ok(body)) => body,
                Ok(Err(e))
                    if matches!(
                        e.kind(),
                        io::ErrorKind::InvalidData | io::ErrorKind::FileTooLarge
                    ) =>
                {
                    return Err(garbled(e))
                }
                Ok(Err(e)) => return Err(Lost::Failed(Failure::Io(e))),
            };
        // Bytes past the answer are no call's: the connection goes with
        // them.
        if !close && conn.buffer().is_empty() {
            let mut idle = self.idle();
            if idle.len() < IDLE_MOST {
                idle.push(conn);
            }
        }
        Ok(Answer {
            status,
            headers,
            body,
        })
    }
}

/// How an exchange ended without an answer.
enum Lost {
    /// The connection failed before a byte of the answer: one kept open
    /// that the endpoint closed does.
    Closed(io::Error),
    Failed(Failure),
}

#[cfg(test)]
mod tests {
    use std::pin::Pin;

    use tokio::io::ReadBuf;

    use super::*;

    /// A future over bytes in memory, which is done at its first poll.
    fn now<T>(f: impl Future<Output = T>) -> T {
        match pin!(f).poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(value) => value,
            Poll::Pending => panic!("bytes in memory are never waited for"),
        }
    }

    /// The answer in `bytes`, its status read from its first line.
    fn answer(bytes: &[u8], most: usize) -> io::Result<Answer> {
        let mut r = bytes;
        let (first, headers) = now(read_head(&mut r))?.ok_or_else(|| invalid("no head"))?;
        let body = now(read_body(&mut r, &headers, most))?;
        let status = first
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| invalid("no status"))?;
        Ok(Answer {
            status,
            headers,
            body,
        })
    }

    #[test]
    fn an_answer_is_framed_by_its_length_its_chunks_or_its_end() {
        let length = answer(
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nX-A:  b \r\n\r\nhello+",
            5,
        )
        .expect("an answer");
        assert_eq!(length.status, 200);
        assert_eq!(length.header("x-a"), Some("b"));
        assert_eq!(length.body, b"hello");
        let chunks = answer(
            b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n3;x=y\r\nhel\r\n2\r\nlo\r\n0\r\nt: 1\r\n\r\n",
            5,
        )
        .expect("an answer");
        assert_eq!(chunks.body, b"hello");
        let end = answer(b"HTTP/1.0 200 OK\r\n\r\nhello", 5).expect("an answer");
        assert_eq!(end.body, b"hello");
        for past in [
            &b"HTTP/1.1 200 OK\r\ncontent-length: 6\r\n\r\nhello!"[..],
            b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n3\r\nhel\r\n3\r\nlo!\r\n0\r\n\r\n",
            b"HTTP/1.1 200 OK\r\n\r\nhello!",
        ] {
            let e = answer(past, 5).expect_err("past its most");
            assert_eq!(e.kind(), io::ErrorKind::FileTooLarge);
        }
        for cut in [
            &b"HTTP/1.1 200 OK\r\ncontent-length: 6\r\n\r\nhello"[..],
            b"HTTP/1.1 200 OK\r\ncontent-length: 6",
            b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n3\r\nhe",
        ] {
            assert!(answer(cut, 64).is_err());
        }
        // A chunk that does not end where its size says: the next line is
        // read from the right place or not at all.
        let over = b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n3\r\nhelXX0\r\n\r\n";
        let e = answer(over, 64).expect_err("a chunk past its size");
        assert_eq!(e.kind(), io::ErrorKind::InvalidData);
        let long = [
            &b"HTTP/1.1 200 OK\r\nx: "[..],
            &[b'a'; HEAD_MOST],
            b"\r\n\r\n",
        ]
        .concat();
        assert!(answer(&long, 64).is_err());
    }

    /// A connection whose bytes never come.
    struct Stalled;

    impl AsyncRead for Stalled {
        fn poll_read(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            _: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            Poll::Pending
        }
    }

    impl AsyncBufRead for Stalled {
        fn poll_fill_buf(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<&[u8]>> {
            Poll::Pending
        }

        fn consume(self: Pin<&mut Self>, _: usize) {}
    }

    /// The memory the process holds, in bytes, as the kernel counts it.
    fn resident() -> u64 {
        let status = std::fs::read_to_string("/proc/self/status").expect("the process's status");
        let kib: u64 = status
            .lines()
            .find_map(|l| l.strip_prefix("VmRSS:"))
            .and_then(|v| v.trim().trim_end_matches("kB").trim().parse().ok())
            .expect("its resident size");
        kib << 10
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_body_takes_memory_as_its_bytes_come_not_as_its_length_says() {
        let most = 32 << 20;
        let headers = [("content-length".to_string(), most.to_string())];
        let mut conns: Vec<Stalled> = (0..8).map(|_| Stalled).collect();
        let before = resident();
        let mut bodies: Vec<_> = conns
            .iter_mut()
            .map(|c| Box::pin(read_body(c, &headers, most)))
            .collect();
        for body in &mut bodies {
            let mut cx = Context::from_waker(Waker::noop());
            assert!(body.as_mut().poll(&mut cx).is_pending());
        }
        let grew = resident().saturating_sub(before);
        // Eight answers that say 32 MiB, none of whose bytes came.
        assert!(grew < 32 << 20, "{} MiB for no byte", grew >> 20);
        drop(bodies);
    }

    #[test]
    fn a_connection_kept_open_is_used_again_only_fresh() {
        let mut quiet: Conn = BufReader::new(Box::new(tokio::io::join(Stalled, tokio::io::sink())));
        assert!(fresh(&mut quiet));
        let mut stale: Conn = BufReader::new(Box::new(tokio::io::join(
            &b"HTTP/1.1 200 OK"[..],
            tokio::io::sink(),
        )));
        assert!(!fresh(&mut stale), "bytes no call asked for");
        let mut closed: Conn =
            BufReader::new(Box::new(tokio::io::join(&b""[..], tokio::io::sink())));
        assert!(!fresh(&mut closed), "the endpoint closed it");
    }

    #[test]
    fn an_endpoint_reads_from_its_address() {
        let e =
            Endpoint::new("https://example.invalid/k/123?x=1", "made-up/1").expect("an endpoint");
        assert!(e.tls.is_some());
        assert_eq!((e.host.as_str(), e.port), ("example.invalid", 443));
        assert_eq!(
            (e.authority.as_str(), e.path.as_str()),
            ("example.invalid", "/k/123?x=1")
        );
        let e = Endpoint::new("http://127.0.0.1:8899", "").expect("an endpoint");
        assert!(e.tls.is_none());
        assert_eq!(
            (e.host.as_str(), e.port, e.path.as_str()),
            ("127.0.0.1", 8899, "/")
        );
        let e = Endpoint::new("http://[::1]:9?key", "").expect("an endpoint");
        assert_eq!(
            (e.host.as_str(), e.port, e.path.as_str()),
            ("::1", 9, "/?key")
        );
        assert_eq!(e.authority, "[::1]:9");
        for bad in [
            "ftp://example.invalid",
            "example.invalid",
            "http://",
            "http://:80/",
            "http://example.invalid:port/",
            "https://someone@example.invalid/",
            "http://[::1/",
        ] {
            assert!(Endpoint::new(bad, "").is_err(), "{bad}");
        }
    }
}
