//! A JSON-RPC endpoint on loopback that serves a recording: a request is
//! answered with the answer the same body had, the n-th time with the
//! n-th, its status, headers and body as they came. A body the recording
//! never saw, or asked once more than it was, is a miss, answered 404 and
//! counted.
//!
//! But for its id: a call's id is its client's, so a body is the same
//! whatever its id, and an answer that has one says the id it was asked
//! with, as a provider's does. The id is found where JSON puts the member
//! `id` of the body's object, as bytes; nothing else is read.

use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use dad_source_replay::{Exchange, Pace, Record, Recording};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

use crate::record::http;
use crate::record::rpc::CALL;
use crate::serve::Answers;

/// Headers that frame a message, written by the double itself.
const FRAMING: [&str; 4] = [
    "content-length",
    "transfer-encoding",
    "connection",
    "keep-alive",
];

#[derive(Debug)]
struct State {
    answers: Mutex<HashMap<Vec<u8>, Answers<Exchange>>>,
    pace: Pace,
    asked: AtomicU64,
    misses: AtomicU64,
}

impl State {
    fn answer(&self, body: &[u8]) -> Option<Exchange> {
        let mut answers = self.answers.lock().unwrap_or_else(PoisonError::into_inner);
        answers.get_mut(&without_id(body))?.next()
    }
}

/// The end of the string that begins at `at`, past its closing quote.
fn string_end(body: &[u8], at: usize) -> Option<usize> {
    let mut i = at + 1;
    while i < body.len() {
        match body[i] {
            b'\\' => i += 2,
            b'"' => return Some(i + 1),
            _ => i += 1,
        }
    }
    None
}

/// Where the value of the member `id` of the object `body` is: a number,
/// a string or `null`, of the object itself and not of one inside it.
fn id_at(body: &[u8]) -> Option<Range<usize>> {
    let blank = |i: &mut usize| {
        while body.get(*i).is_some_and(u8::is_ascii_whitespace) {
            *i += 1;
        }
    };
    let (mut depth, mut i) = (0usize, 0);
    while i < body.len() {
        match body[i] {
            b'"' => {
                let start = i;
                i = string_end(body, i)?;
                if depth == 1 && body[start..i] == *b"\"id\"" {
                    let mut at = i;
                    blank(&mut at);
                    if body.get(at) != Some(&b':') {
                        continue;
                    }
                    at += 1;
                    blank(&mut at);
                    let end = if body.get(at) == Some(&b'"') {
                        string_end(body, at)?
                    } else {
                        let mut end = at;
                        while body
                            .get(end)
                            .is_some_and(|b| !b.is_ascii_whitespace() && !b",}]".contains(b))
                        {
                            end += 1;
                        }
                        end
                    };
                    return (end > at).then_some(at..end);
                }
                continue;
            }
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth = depth.checked_sub(1)?,
            _ => {}
        }
        i += 1;
    }
    None
}

/// `body` without its id's value: what its answers are found by.
fn without_id(body: &[u8]) -> Vec<u8> {
    match id_at(body) {
        Some(at) => [&body[..at.start], &body[at.end..]].concat(),
        None => body.to_vec(),
    }
}

/// `answer` saying the id `asked` has, where both have one.
fn with_id(answer: &[u8], asked: &[u8]) -> Vec<u8> {
    match (id_at(answer), id_at(asked)) {
        (Some(theirs), Some(ours)) => {
            [&answer[..theirs.start], &asked[ours], &answer[theirs.end..]].concat()
        }
        _ => answer.to_vec(),
    }
}

async fn write_answer(
    stream: &mut TcpStream,
    status: u32,
    headers: &[(String, String)],
    body: &[u8],
) -> io::Result<()> {
    let mut head = format!("HTTP/1.1 {status} {}\r\n", http::reason(status));
    for (name, value) in headers {
        if !FRAMING.contains(&name.as_str()) {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
    }
    head.push_str(&format!("content-length: {}\r\n\r\n", body.len()));
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.flush().await
}

async fn serve(state: Arc<State>, stream: TcpStream) -> io::Result<()> {
    let mut conn = BufReader::new(stream);
    while let Some((line, headers)) = http::read_head(&mut conn).await? {
        let body = http::read_body(&mut conn, &headers, false).await?;
        state.asked.fetch_add(1, Ordering::Relaxed);
        let stream = conn.get_mut();
        if !line.starts_with("POST ") {
            write_answer(stream, 405, &[], b"a JSON-RPC call is a POST").await?;
            continue;
        }
        match state.answer(&body) {
            Some(x) => {
                if let Pace::Recorded { speed } = state.pace {
                    tokio::time::sleep(Duration::from_micros(x.took_us / u64::from(speed.get())))
                        .await;
                }
                let response = with_id(&x.response, &body);
                write_answer(stream, x.status, &x.headers, &response).await?;
            }
            None => {
                state.misses.fetch_add(1, Ordering::Relaxed);
                let headers = [("content-type".to_string(), "text/plain".to_string())];
                write_answer(
                    stream,
                    404,
                    &headers,
                    b"the recording holds no answer to this request",
                )
                .await?;
            }
        }
    }
    Ok(())
}

/// The double, serving until it is dropped.
#[derive(Debug)]
pub struct RpcDouble {
    addr: SocketAddr,
    state: Arc<State>,
    accepting: JoinHandle<()>,
}

impl RpcDouble {
    /// Serves the JSON-RPC calls of `recording` on a port of loopback, at
    /// `pace`: a recorded pace answers each after the time it took.
    pub async fn start(recording: &Recording, pace: Pace) -> io::Result<RpcDouble> {
        RpcDouble::bind(recording, pace, SocketAddr::from(([127, 0, 0, 1], 0))).await
    }

    /// Serves at `addr`.
    pub async fn bind(
        recording: &Recording,
        pace: Pace,
        addr: SocketAddr,
    ) -> io::Result<RpcDouble> {
        let mut answers: HashMap<Vec<u8>, Answers<Exchange>> = HashMap::new();
        for record in recording.records() {
            if let Record::Exchange(x) = record {
                if x.call == CALL {
                    answers
                        .entry(without_id(&x.request))
                        .or_insert_with(Answers::new)
                        .push(x);
                }
            }
        }
        let state = Arc::new(State {
            answers: Mutex::new(answers),
            pace,
            asked: AtomicU64::new(0),
            misses: AtomicU64::new(0),
        });
        let listener = TcpListener::bind(addr).await?;
        let addr = listener.local_addr()?;
        let served = state.clone();
        let accepting = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let _ = stream.set_nodelay(true);
                tokio::spawn(serve(served.clone(), stream));
            }
        });
        Ok(RpcDouble {
            addr,
            state,
            accepting,
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Its address as a client is given it.
    pub fn endpoint(&self) -> String {
        format!("http://{}/", self.addr)
    }

    /// The requests it was sent.
    pub fn asked(&self) -> u64 {
        self.state.asked.load(Ordering::Relaxed)
    }

    /// The requests the recording holds no answer to, or not so many.
    pub fn misses(&self) -> u64 {
        self.state.misses.load(Ordering::Relaxed)
    }
}

impl Drop for RpcDouble {
    fn drop(&mut self) {
        self.accepting.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_calls_id_is_found_where_json_puts_it_and_answered_with() {
        let asked = br#"{"jsonrpc":"2.0","id":17,"method":"id","params":[{"id":3},"\"id\":4"]}"#;
        assert_eq!(id_at(asked).map(|at| &asked[at]), Some(&b"17"[..]));
        let named = br#" { "method" : "x" , "id" : "a\"b" } "#;
        assert_eq!(id_at(named).map(|at| &named[at]), Some(&br#""a\"b""#[..]));
        let answer = br#"{"jsonrpc":"2.0","result":{"id":9,"value":[]},"id":1}"#;
        assert_eq!(
            with_id(answer, asked),
            br#"{"jsonrpc":"2.0","result":{"id":9,"value":[]},"id":17}"#.to_vec()
        );
        assert_eq!(
            without_id(asked),
            without_id(br#"{"jsonrpc":"2.0","id":1,"method":"id","params":[{"id":3},"\"id\":4"]}"#)
        );
        for none in [
            &b"limited"[..],
            br#"{"result":{"id":1}}"#,
            br#"[{"id":1}]"#,
            b"{\"id\"",
        ] {
            assert_eq!(id_at(none), None, "{}", String::from_utf8_lossy(none));
            assert_eq!(with_id(none, asked), none.to_vec());
        }
    }
}
