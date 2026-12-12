//! JSON-RPC calls, recorded: each request's body and the answer's status,
//! headers and body as they came. The accounts read beside a feed are
//! asked `getMultipleAccounts`, in blocks of 100, at a pace.

use std::io;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dad_source_replay::{Exchange, Record};
use dad_venue::Address;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{self, ClientConfig, RootCertStore};
use tokio_rustls::TlsConnector;

use super::http;
use super::Put;

/// What a call's record names it.
pub const CALL: &str = "jsonrpc";
/// The most keys one `getMultipleAccounts` asks.
pub const KEYS_A_CALL: usize = 100;
/// A call with no answer for this long fails.
pub const ANSWER_IN: Duration = Duration::from_secs(12);

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

/// An answer, as it came.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub status: u32,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// A JSON-RPC endpoint over HTTP/1.1, one connection kept open.
pub struct Client {
    tls: Option<TlsConnector>,
    host: String,
    port: u16,
    path: String,
    conn: Option<BufReader<Box<dyn Io>>>,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The address may hold a key: it is not shown.
        f.write_str("Client")
    }
}

impl Client {
    /// The endpoint at `url`, `http://` or `https://`.
    pub fn new(url: &str) -> Result<Client, String> {
        let (tls, rest) = if let Some(rest) = url.strip_prefix("https://") {
            (true, rest)
        } else if let Some(rest) = url.strip_prefix("http://") {
            (false, rest)
        } else {
            return Err("the endpoint is not http:// or https://".to_string());
        };
        let (authority, path) = rest.find('/').map_or((rest, "/"), |at| rest.split_at(at));
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) => (
                host,
                port.parse()
                    .map_err(|_| "the endpoint's port is not a number".to_string())?,
            ),
            None => (authority, if tls { 443 } else { 80 }),
        };
        if host.is_empty() {
            return Err("the endpoint names no host".to_string());
        }
        let tls = tls.then(|| {
            let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let config = ClientConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .expect("the ring provider's versions")
            .with_root_certificates(roots)
            .with_no_client_auth();
            TlsConnector::from(Arc::new(config))
        });
        Ok(Client {
            tls,
            host: host.to_string(),
            port,
            path: path.to_string(),
            conn: None,
        })
    }

    async fn connect(&self) -> io::Result<BufReader<Box<dyn Io>>> {
        let tcp = TcpStream::connect((self.host.as_str(), self.port)).await?;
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

    async fn exchange(&mut self, body: &[u8]) -> io::Result<Answer> {
        if self.conn.is_none() {
            self.conn = Some(self.connect().await?);
        }
        let conn = self.conn.as_mut().expect("connected");
        let head = format!(
            "POST {} HTTP/1.1\r\nhost: {}\r\ncontent-type: application/json\r\n\
             accept: application/json\r\naccept-encoding: identity\r\n\
             user-agent: dad-router-record\r\ncontent-length: {}\r\n\r\n",
            self.path,
            self.host,
            body.len()
        );
        let stream = conn.get_mut();
        stream.write_all(head.as_bytes()).await?;
        stream.write_all(body).await?;
        stream.flush().await?;
        let (status, headers) = http::read_head(conn)
            .await?
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "no answer"))?;
        let status: u32 = status
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "a status line"))?;
        let close =
            http::header(&headers, "connection").is_some_and(|c| c.eq_ignore_ascii_case("close"));
        let body = http::read_body(conn, &headers, true).await?;
        if close {
            self.conn = None;
        }
        Ok(Answer {
            status,
            headers,
            body,
        })
    }

    /// Posts `body` and waits for the answer, once again on a new
    /// connection where the one kept open had closed.
    pub async fn post(&mut self, body: &[u8]) -> io::Result<Answer> {
        let reused = self.conn.is_some();
        let first = tokio::time::timeout(ANSWER_IN, self.exchange(body)).await;
        let answer = match first {
            Ok(Err(e)) if reused => {
                let _ = e;
                self.conn = None;
                tokio::time::timeout(ANSWER_IN, self.exchange(body)).await
            }
            other => other,
        };
        answer
            .unwrap_or_else(|_| Err(io::Error::new(io::ErrorKind::TimedOut, "no answer in 12 s")))
            .inspect_err(|_| self.conn = None)
    }
}

/// Posts `body` and records the exchange, the answer as it came, whatever
/// its status. A call that had no answer (the connection failed, or no
/// answer came in time) is not recorded: its error is returned.
pub async fn call(client: &mut Client, body: Vec<u8>, out: &Put) -> io::Result<Answer> {
    let at_us = out.at_us();
    let asked = Instant::now();
    let answer = client.post(&body).await?;
    out.put(Record::Exchange(Exchange {
        at_us,
        took_us: asked.elapsed().as_micros() as u64,
        call: CALL.to_string(),
        request: body,
        status: answer.status,
        headers: answer.headers.clone(),
        response: answer.body.clone(),
    }));
    Ok(answer)
}

/// The body of `getMultipleAccounts` for `keys`, at `processed`, in
/// base64, as the recorder asks it.
pub fn get_multiple_accounts(keys: &[Address], id: u64) -> Vec<u8> {
    let keys: Vec<String> = keys.iter().map(|k| format!("\"{k}\"")).collect();
    format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"getMultipleAccounts\",\"params\":[[{}],\
         {{\"encoding\":\"base64\",\"commitment\":\"processed\"}}]}}",
        keys.join(",")
    )
    .into_bytes()
}

/// Reads every key of `keys` in blocks of [`KEYS_A_CALL`], `per_second`
/// calls a second at most, and records each answer: the calls made. A
/// block the endpoint answers with an error is recorded as answered; one
/// with no answer ends the reads with its error.
pub async fn dump(
    client: &mut Client,
    keys: &[Address],
    per_second: NonZeroU32,
    out: &Put,
) -> Result<u64, String> {
    let every = Duration::from_secs(1) / per_second.get();
    let mut next = Instant::now();
    let mut calls = 0;
    for (i, block) in keys.chunks(KEYS_A_CALL).enumerate() {
        if let Some(wait) = next.checked_duration_since(Instant::now()) {
            tokio::time::sleep(wait).await;
        }
        next = Instant::now() + every;
        call(client, get_multiple_accounts(block, i as u64 + 1), out)
            .await
            .map_err(|e| format!("block {}: {e}", i + 1))?;
        calls += 1;
    }
    Ok(calls)
}
