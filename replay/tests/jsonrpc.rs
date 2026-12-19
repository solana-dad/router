//! The JSON-RPC reader against the double, which answers each request's
//! body with the answers a recording holds for it, the n-th asking the
//! n-th: what the reader asks is the bytes it is proved on, and an asking
//! the recording does not hold is a counted miss.

use std::fs;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::task::Poll;
use std::time::{Duration, Instant};

use dad_replay::record::rpc::CALL;
use dad_replay::serve::RpcDouble;
use dad_source::{Abilities, Blockhash, Lane, Read, ReadError, Reader, ScanFilter};
use dad_source_jsonrpc::{JsonRpc, OpenError, Settings, FLIGHTS_MOST, USER_AGENT};
use dad_source_replay::{Exchange, Header, Pace, Record, Recording, Writer};
use dad_venue::{Account, Address};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn key(n: u32) -> Address {
    let mut b = [3; 32];
    b[..4].copy_from_slice(&n.to_le_bytes());
    Address::new_from_array(b)
}

fn dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("jsonrpc-{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a folder");
    dir
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a runtime")
}

/// An answer as the endpoint sent it: its status, headers and body.
struct Answer {
    status: u32,
    headers: Vec<(&'static str, String)>,
    body: String,
    took_us: u64,
}

fn ok(body: String) -> Answer {
    Answer {
        status: 200,
        headers: vec![("content-type", "application/json".to_string())],
        body,
        took_us: 0,
    }
}

fn error(code: i64) -> Answer {
    ok(format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":1,\"error\":{{\"code\":{code},\"message\":\"made-up\"}}}}"
    ))
}

/// A recording of `exchanges`, in their order: a request asked again is
/// answered by its next answer.
fn recording(name: &str, exchanges: Vec<(Vec<u8>, Answer)>) -> Recording {
    let mut w = Writer::create(&dir(name), &Header::default()).expect("a writer");
    for (request, a) in exchanges {
        w.put(&Record::Exchange(Exchange {
            at_us: 0,
            took_us: a.took_us,
            call: CALL.to_string(),
            request,
            status: a.status,
            headers: a
                .headers
                .into_iter()
                .map(|(n, v)| (n.to_string(), v))
                .collect(),
            response: a.body.into_bytes(),
        }))
        .expect("written");
    }
    Recording::open(&w.finish().expect("finished")).expect("a recording")
}

fn reader(endpoint: String, abilities: Abilities) -> JsonRpc {
    JsonRpc::new(Settings {
        abilities: Some(abilities),
        ..Settings::new(endpoint)
    })
    .expect("a reader")
}

/// What the reader is to ask for `keys`, written here as the wire has it.
fn multiple(keys: &[Address]) -> Vec<u8> {
    let keys: Vec<String> = keys.iter().map(|k| format!("\"{k}\"")).collect();
    format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"getMultipleAccounts\",\"params\":[[{}],\
         {{\"commitment\":\"processed\",\"encoding\":\"base64\"}}]}}",
        keys.join(",")
    )
    .into_bytes()
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
        let n = b(0) << 16 | b(1) << 8 | b(2);
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                char::from(ALPHABET[(n >> (18 - 6 * i) & 63) as usize])
            } else {
                '='
            });
        }
    }
    out
}

/// The made-up chain: every seventh key is not on it, and an account's
/// bytes are its key's.
fn chain(k: &Address) -> Option<Account> {
    let n = u32::from_le_bytes(k.to_bytes()[..4].try_into().expect("four bytes"));
    (n % 7 != 0).then(|| Account {
        data: k.to_bytes()[..(n % 33) as usize].into(),
        owner: key(1 << 30),
        lamports: u64::from(n) * 1_000,
    })
}

fn value(a: Option<Account>) -> String {
    match a {
        None => "null".to_string(),
        Some(a) => format!(
            "{{\"data\":[\"{}\",\"base64\"],\"executable\":false,\"lamports\":{},\"owner\":\"{}\",\
             \"rentEpoch\":18446744073709551615,\"space\":{}}}",
            base64(&a.data),
            a.lamports,
            a.owner,
            a.data.len()
        ),
    }
}

fn answered(slot: u64, values: &[String]) -> String {
    format!(
        "{{\"jsonrpc\":\"2.0\",\"result\":{{\"context\":{{\"apiVersion\":\"made-up\",\"slot\":{slot}}},\
         \"value\":[{}]}},\"id\":1}}",
        values.join(",")
    )
}

/// The chain's answer for `keys` at `slot`.
fn truth(keys: &[Address], slot: u64) -> Answer {
    let values: Vec<String> = keys.iter().map(|k| value(chain(k))).collect();
    ok(answered(slot, &values))
}

fn reads(keys: &[Address], slot: u64) -> Vec<Read> {
    keys.iter()
        .map(|k| Read {
            key: *k,
            slot,
            account: chain(k),
        })
        .collect()
}

#[test]
fn a_limited_answer_waits_as_asked_and_the_block_is_asked_again() {
    let keys: Vec<Address> = (1..=3).map(key).collect();
    let limited = || Answer {
        status: 429,
        headers: vec![
            ("x-made-up-retry-after-ms", "600".to_string()),
            ("retry-after", "2".to_string()),
        ],
        body: "too many".to_string(),
        took_us: 0,
    };
    let rec = recording(
        "limited",
        vec![
            (multiple(&keys), limited()),
            (multiple(&keys), truth(&keys, 41)),
        ],
    );
    let ms = Abilities {
        retry_after_ms: true,
        ..Abilities::baseline()
    };
    runtime().block_on(async {
        // With the ability, the header of milliseconds is the wait.
        let double = RpcDouble::start(&rec, Pace::Fast).await.expect("serving");
        let r = reader(double.endpoint(), ms.clone());
        let asked = Instant::now();
        let got = r.accounts(&keys, Lane::Background).await;
        let took = asked.elapsed();
        assert_eq!(got, Ok(reads(&keys, 41)));
        assert!(
            took >= Duration::from_millis(600) && took < Duration::from_secs(2),
            "{took:?}"
        );
        assert_eq!((double.asked(), double.misses()), (2, 0));

        // Without it, the standard header's seconds.
        let double = RpcDouble::start(&rec, Pace::Fast).await.expect("serving");
        let r = reader(double.endpoint(), Abilities::baseline());
        let asked = Instant::now();
        let got = r.accounts(&keys, Lane::Background).await;
        let took = asked.elapsed();
        assert_eq!(got, Ok(reads(&keys, 41)));
        assert!(took >= Duration::from_secs(2), "{took:?}");
        assert_eq!((double.asked(), double.misses()), (2, 0));

        // An immediate call is not asked again; the pacer is closed for
        // the wait, to both lanes: an immediate call is refused unasked,
        // a background one waits the rest of it.
        let double = RpcDouble::start(&rec, Pace::Fast).await.expect("serving");
        let r = reader(double.endpoint(), ms.clone());
        let asked = Instant::now();
        assert_eq!(
            r.accounts(&keys, Lane::Immediate).await,
            Err(ReadError::Limited { wait_ms: 600 })
        );
        assert_eq!(
            r.accounts(&keys, Lane::Immediate).await,
            Err(ReadError::Busy)
        );
        assert_eq!(double.asked(), 1);
        assert_eq!(
            r.accounts(&keys, Lane::Background).await,
            Ok(reads(&keys, 41))
        );
        assert!(asked.elapsed() >= Duration::from_millis(600));
        assert_eq!((double.asked(), double.misses()), (2, 0));
    });
}

#[test]
fn only_null_is_absent() {
    let keys = [key(1), key(7), key(2)];
    let one = |k: &Address| value(chain(k));
    let rec = recording(
        "absent",
        vec![
            // The block's answer is short: two values for three keys. It
            // is no absence of the third: each key is asked alone.
            (
                multiple(&keys),
                ok(answered(50, &[one(&keys[0]), one(&keys[1])])),
            ),
            (multiple(&keys[..1]), truth(&keys[..1], 51)),
            (multiple(&keys[1..2]), truth(&keys[1..2], 52)),
            (multiple(&keys[2..]), truth(&keys[2..], 53)),
            // One key, answered with no value, or one that is no account.
            (multiple(&[key(3)]), ok(answered(54, &[]))),
            (multiple(&[key(4)]), ok(answered(55, &["{}".to_string()]))),
            // Short again, to an immediate read: an error, asked once.
            (
                multiple(&keys),
                ok(answered(56, &[one(&keys[0]), one(&keys[1])])),
            ),
        ],
    );
    runtime().block_on(async {
        let double = RpcDouble::start(&rec, Pace::Fast).await.expect("serving");
        let r = reader(double.endpoint(), Abilities::baseline());
        let got = r.accounts(&keys, Lane::Background).await.expect("read");
        assert_eq!(
            got,
            [
                reads(&keys[..1], 51),
                reads(&keys[1..2], 52),
                reads(&keys[2..], 53)
            ]
            .concat()
        );
        assert_eq!(got[1].account, None, "a null is an absence");
        assert!(got[2].account.is_some());
        assert_eq!((double.asked(), double.misses()), (4, 0));
        for k in [key(3), key(4)] {
            assert!(matches!(
                r.accounts(&[k], Lane::Background).await,
                Err(ReadError::Failed(_))
            ));
        }
        assert_eq!((double.asked(), double.misses()), (6, 0));
        assert!(matches!(
            r.accounts(&keys, Lane::Immediate).await,
            Err(ReadError::Failed(_))
        ));
        assert_eq!((double.asked(), double.misses()), (7, 0));
    });
}

/// **Each account carries the slot of its own call**, and the calls of
/// one read go out together. The slots are proved on the double, whose
/// three answers carry three slots out of order. That the calls go out
/// together is counted, not timed: an endpoint holds every answer until
/// it read all three calls, which a reader that sends a call only once
/// the last is answered never gets to (red: one call read, in
/// [`AT_LAST`]).
#[test]
fn each_account_carries_the_slot_of_its_own_call() {
    let keys: Vec<Address> = (1..=250).map(key).collect();
    let slots = [7_003, 7_001, 7_002];
    let rec = recording(
        "slots",
        keys.chunks(100)
            .zip(slots)
            .map(|(block, slot)| (multiple(block), truth(block, slot)))
            .collect(),
    );
    runtime().block_on(async {
        let double = RpcDouble::start(&rec, Pace::Fast).await.expect("serving");
        let r = reader(double.endpoint(), Abilities::baseline());
        let got = r.accounts(&keys, Lane::Background).await.expect("read");
        let want: Vec<Read> = keys
            .chunks(100)
            .zip(slots)
            .flat_map(|(block, slot)| reads(block, slot))
            .collect();
        assert_eq!(got, want);
        assert_eq!((double.asked(), double.misses()), (3, 0));

        let nulls = vec!["null"; 100].join(",");
        let answer = format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{{id}},\"result\":{{\"context\":{{\"slot\":5}},\"value\":[{nulls}]}}}}"
        );
        let answers = Arc::new(tokio::sync::Semaphore::new(0));
        let (endpoint, asked, answered) = held(answer, answers.clone()).await;
        // Nothing times out, so that no call is sent again: what the
        // endpoint reads is the read's three calls.
        let r = Arc::new(
            JsonRpc::new(Settings {
                abilities: Some(Abilities::baseline()),
                head_in: Duration::from_secs(600),
                answer_in: Duration::from_secs(600),
                ..Settings::new(endpoint)
            })
            .expect("a reader"),
        );
        let reading = r.clone();
        // Three whole calls, each answered with its hundred.
        let read = tokio::spawn(async move {
            let keys: Vec<Address> = (1..=300).map(key).collect();
            reading.accounts(&keys, Lane::Background).await
        });
        let together = tokio::time::timeout(AT_LAST, async {
            while asked.load(Ordering::SeqCst) < 3 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await;
        assert!(
            together.is_ok(),
            "{} calls read with none answered, in {AT_LAST:?}",
            asked.load(Ordering::SeqCst)
        );
        assert_eq!(answered.load(Ordering::SeqCst), 0);
        answers.add_permits(3);
        let reads = tokio::time::timeout(AT_LAST, read)
            .await
            .expect("the read ends")
            .expect("its task")
            .expect("every block read");
        assert_eq!(reads.len(), 300);
        assert_eq!(asked.load(Ordering::SeqCst), 3);
    });
}

#[test]
fn a_block_a_smaller_one_gets_past_is_asked_in_tens_then_in_ones() {
    let keys: Vec<Address> = (1..=100).map(key).collect();
    // The block's answer is past the reader's most; one ten is refused
    // for its keys, and another holds a value that is no account.
    let mut exchanges = vec![(multiple(&keys), truth(&keys, 7_999))];
    for (i, ten) in keys.chunks(10).enumerate() {
        let answer = match i {
            3 => error(-32_602),
            6 => {
                let mut values: Vec<String> = ten.iter().map(|k| value(chain(k))).collect();
                values[4] = "{\"lamports\":1}".to_string();
                ok(answered(8_006, &values))
            }
            _ => truth(ten, 8_000 + i as u64),
        };
        exchanges.push((multiple(ten), answer));
    }
    for i in [3, 6] {
        for (j, one) in keys[i * 10..i * 10 + 10].chunks(1).enumerate() {
            exchanges.push((multiple(one), truth(one, 9_000 + 10 * i as u64 + j as u64)));
        }
    }
    let rec = recording("split", exchanges);
    runtime().block_on(async {
        let double = RpcDouble::start(&rec, Pace::Fast).await.expect("serving");
        let r = JsonRpc::new(Settings {
            answer_most: 8 << 10,
            abilities: Some(Abilities::baseline()),
            ..Settings::new(double.endpoint())
        })
        .expect("a reader");
        let got = r.accounts(&keys, Lane::Background).await.expect("read");
        let mut want = Vec::new();
        for (i, ten) in keys.chunks(10).enumerate() {
            if i == 3 || i == 6 {
                for (j, one) in ten.chunks(1).enumerate() {
                    want.extend(reads(one, 9_000 + 10 * i as u64 + j as u64));
                }
            } else {
                want.extend(reads(ten, 8_000 + i as u64));
            }
        }
        assert_eq!(got, want);
        assert_eq!((double.asked(), double.misses()), (1 + 10 + 20, 0));
    });
}

#[test]
fn what_is_the_endpoints_and_not_its_keys_is_never_split() {
    let keys: Vec<Address> = (1..=100).map(key).collect();
    let forbidden = || Answer {
        status: 403,
        headers: vec![("content-type", "text/plain".to_string())],
        body: "forbidden".to_string(),
        took_us: 0,
    };
    let rec = recording(
        "unsplit",
        vec![
            (multiple(&keys), forbidden()),
            (multiple(&keys), forbidden()),
            (multiple(&keys), error(-32_005)),
        ],
    );
    runtime().block_on(async {
        let double = RpcDouble::start(&rec, Pace::Fast).await.expect("serving");
        let r = reader(double.endpoint(), Abilities::baseline());
        // A refusal of the endpoint, to either lane, and one of its own
        // errors: each asked once, as a smaller block gets past none.
        for lane in [Lane::Immediate, Lane::Background, Lane::Background] {
            assert!(matches!(
                r.accounts(&keys, lane).await,
                Err(ReadError::Failed(_))
            ));
        }
        assert_eq!((double.asked(), double.misses()), (3, 0));
    });
}

#[test]
fn background_attempts_end_and_the_endpoints_failures_are_not_split() {
    let keys = |from: u32| -> Vec<Address> { (from..from + 20).map(key).collect() };
    let (down, slow, late) = (keys(1), keys(101), keys(201));
    let status = |status: u32| Answer {
        status,
        headers: Vec::new(),
        body: String::new(),
        took_us: 0,
    };
    let fast = recording(
        "attempts",
        (0..6)
            .flat_map(|_| {
                [
                    (multiple(&down), status(503)),
                    (multiple(&slow), status(408)),
                ]
            })
            .collect(),
    );
    let paced = recording(
        "attempts-late",
        (0..6)
            .map(|_| {
                let answer = Answer {
                    took_us: 600_000,
                    ..truth(&late, 1)
                };
                (multiple(&late), answer)
            })
            .collect(),
    );
    runtime().block_on(async {
        let fast = RpcDouble::start(&fast, Pace::Fast).await.expect("serving");
        let paced = RpcDouble::start(
            &paced,
            Pace::Recorded {
                speed: NonZeroU32::MIN,
            },
        )
        .await
        .expect("serving");
        let at = |endpoint: String| {
            Arc::new(
                JsonRpc::new(Settings {
                    head_in: Duration::from_millis(150),
                    abilities: Some(Abilities::baseline()),
                    ..Settings::new(endpoint)
                })
                .expect("a reader"),
            )
        };
        let reads = [
            (at(fast.endpoint()), down),
            (at(fast.endpoint()), slow),
            (at(paced.endpoint()), late),
        ]
        .map(|(r, keys)| {
            tokio::spawn(async move {
                tokio::time::timeout(Duration::from_secs(20), r.accounts(&keys, Lane::Background))
                    .await
            })
        });
        let mut got = Vec::new();
        for read in reads {
            got.push(read.await.expect("the read's task").expect("the read ends"));
        }
        assert!(
            matches!(got[0], Err(ReadError::Transient(_))),
            "{:?}",
            got[0]
        );
        assert_eq!(got[1], Err(ReadError::Timeout));
        assert_eq!(got[2], Err(ReadError::Timeout));
        // Six attempts each, and none of a piece.
        assert_eq!((fast.asked(), fast.misses()), (12, 0));
        assert_eq!((paced.asked(), paced.misses()), (6, 0));
    });
}

/// Settings of `endpoint` at `per_second`, with the baseline stated.
fn settings(endpoint: String, per_second: u32) -> Settings {
    Settings {
        per_second: NonZeroU32::new(per_second).expect("not zero"),
        abilities: Some(Abilities::baseline()),
        ..Settings::new(endpoint)
    }
}

/// An endpoint on loopback that answers each request with `answer`,
/// `{id}` in it the request's id, `copies` times, the copies `gap` after
/// it: its address, and how many requests and connections it had.
async fn server(
    answer: String,
    copies: usize,
    gap: Duration,
) -> (String, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let at = listener.local_addr().expect("its address");
    let requests = Arc::new(AtomicUsize::new(0));
    let conns = Arc::new(AtomicUsize::new(0));
    let (asked, opened) = (requests.clone(), conns.clone());
    tokio::spawn(async move {
        while let Ok((mut conn, _)) = listener.accept().await {
            opened.fetch_add(1, Ordering::SeqCst);
            let (asked, answer) = (asked.clone(), answer.clone());
            tokio::spawn(async move {
                let mut got = Vec::new();
                let mut buf = [0; 65_536];
                loop {
                    let (head, len) = loop {
                        if let Some(end) = got.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&got[..end]).to_string();
                            let len = head
                                .lines()
                                .find_map(|l| l.strip_prefix("content-length: "))
                                .and_then(|v| v.parse().ok())
                                .unwrap_or(0);
                            break (end + 4, len);
                        }
                        match conn.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => got.extend_from_slice(&buf[..n]),
                        }
                    };
                    while got.len() < head + len {
                        match conn.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => got.extend_from_slice(&buf[..n]),
                        }
                    }
                    let body = String::from_utf8_lossy(&got[head..head + len]).to_string();
                    got.drain(..head + len);
                    asked.fetch_add(1, Ordering::SeqCst);
                    let id: String = body
                        .split_once("\"id\":")
                        .map(|(_, rest)| rest.chars().take_while(char::is_ascii_digit).collect())
                        .unwrap_or_default();
                    let answer = answer.replace("{id}", &id);
                    let one = format!(
                        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{answer}",
                        answer.len()
                    );
                    if conn.write_all(one.as_bytes()).await.is_err() {
                        return;
                    }
                    if copies > 1 {
                        tokio::time::sleep(gap).await;
                        let more = one.repeat(copies - 1);
                        if conn.write_all(more.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                }
            });
        }
    });
    (format!("http://{at}/"), requests, conns)
}

/// An endpoint that takes connections and closes each at once, or keeps
/// each and never says a byte: its address, and how many it had.
async fn mute(keep: bool) -> (std::net::SocketAddr, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let at = listener.local_addr().expect("its address");
    let conns = Arc::new(AtomicUsize::new(0));
    let opened = conns.clone();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((conn, _)) = listener.accept().await {
            opened.fetch_add(1, Ordering::SeqCst);
            if keep {
                held.push(conn);
            }
        }
    });
    (at, conns)
}

#[test]
fn an_endpoint_that_fails_before_it_answers_is_paced() {
    runtime().block_on(async {
        // Refused: each call is spent. At one a second, the bucket's call
        // and the debt of four calls go; the others are refused unasked.
        let gone = TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let at = gone.local_addr().expect("its address");
        drop(gone);
        let r = JsonRpc::new(settings(format!("http://{at}/"), 1)).expect("a reader");
        let (mut busy, mut failed) = (0, 0);
        for _ in 0..50 {
            match r.accounts(&[key(1)], Lane::Immediate).await {
                Err(ReadError::Busy) => busy += 1,
                Err(ReadError::Transient(_)) => failed += 1,
                other => panic!("{other:?}"),
            }
        }
        assert!(failed <= 6 && busy >= 44, "{failed} went, {busy} refused");

        // TLS that fails: the endpoint takes each connection and closes it.
        let (at, conns) = mute(false).await;
        let r = JsonRpc::new(settings(format!("https://{at}/"), 2)).expect("a reader");
        for _ in 0..50 {
            let _ = r.accounts(&[key(1)], Lane::Immediate).await;
        }
        let immediate = conns.load(Ordering::SeqCst);
        assert!(
            immediate <= 7,
            "{immediate} connections for 50 immediate calls at 2 a second"
        );
        let keys: Vec<Address> = (0..1_000).map(key).collect();
        let _ = tokio::time::timeout(
            Duration::from_millis(1_500),
            r.accounts(&keys, Lane::Background),
        )
        .await;
        let background = conns.load(Ordering::SeqCst) - immediate;
        assert!(
            background <= 4,
            "{background} connections in 1.5 s at 2 a second"
        );
    });
}

#[test]
fn an_answer_to_another_call_is_never_read() {
    let owner = key(1 << 30);
    let answer = |id: &str| {
        format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"context\":{{\"slot\":10}},\
             \"value\":[{{\"data\":[\"AQ==\",\"base64\"],\"lamports\":5,\"owner\":\"{owner}\"}},null]}}}}"
        )
    };
    let want = |a: Address, b: Address| {
        vec![
            Read {
                key: a,
                slot: 10,
                account: Some(Account {
                    data: vec![1].into(),
                    owner,
                    lamports: 5,
                }),
            },
            Read {
                key: b,
                slot: 10,
                account: None,
            },
        ]
    };
    runtime().block_on(async {
        // Every answer says call 1: the second call's is not its own.
        let (endpoint, requests, _) = server(answer("1"), 1, Duration::ZERO).await;
        let r = JsonRpc::new(settings(endpoint, 120)).expect("a reader");
        assert_eq!(
            r.accounts(&[key(1), key(2)], Lane::Background).await,
            Ok(want(key(1), key(2)))
        );
        assert!(matches!(
            r.accounts(&[key(3), key(4)], Lane::Background).await,
            Err(ReadError::Failed(_))
        ));
        assert_eq!(requests.load(Ordering::SeqCst), 2);

        // Each answer comes twice, the copy with it or after it: the copy
        // is no call's, and a connection that holds it is not used again.
        for gap in [Duration::ZERO, Duration::from_millis(50)] {
            let (endpoint, requests, conns) = server(answer("{id}"), 2, gap).await;
            let r = JsonRpc::new(settings(endpoint, 120)).expect("a reader");
            assert_eq!(
                r.accounts(&[key(1), key(2)], Lane::Background).await,
                Ok(want(key(1), key(2)))
            );
            tokio::time::sleep(Duration::from_millis(150)).await;
            assert_eq!(
                r.accounts(&[key(3), key(4)], Lane::Background).await,
                Ok(want(key(3), key(4))),
                "the copy came {gap:?} after its answer"
            );
            assert_eq!(
                (
                    requests.load(Ordering::SeqCst),
                    conns.load(Ordering::SeqCst)
                ),
                (2, 2)
            );
        }
    });
}

/// An endpoint on loopback that reads each request and answers it with
/// `answer`, `{id}` in it the request's id, only once `answers` gives it
/// leave: its address, and how many requests it read and answered.
async fn held(
    answer: String,
    answers: Arc<tokio::sync::Semaphore>,
) -> (String, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let at = listener.local_addr().expect("its address");
    let (asked, answered) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (asks, gives) = (asked.clone(), answered.clone());
    tokio::spawn(async move {
        while let Ok((mut conn, _)) = listener.accept().await {
            let (asks, gives, answer, answers) =
                (asks.clone(), gives.clone(), answer.clone(), answers.clone());
            tokio::spawn(async move {
                let mut got = Vec::new();
                let mut buf = [0; 65_536];
                loop {
                    let (head, len) = loop {
                        if let Some(end) = got.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&got[..end]).to_string();
                            let len = head
                                .lines()
                                .find_map(|l| l.strip_prefix("content-length: "))
                                .and_then(|v| v.parse().ok())
                                .unwrap_or(0);
                            break (end + 4, len);
                        }
                        match conn.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => got.extend_from_slice(&buf[..n]),
                        }
                    };
                    while got.len() < head + len {
                        match conn.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => got.extend_from_slice(&buf[..n]),
                        }
                    }
                    let body = String::from_utf8_lossy(&got[head..head + len]).to_string();
                    got.drain(..head + len);
                    asks.fetch_add(1, Ordering::SeqCst);
                    let id: String = body
                        .split_once("\"id\":")
                        .map(|(_, rest)| rest.chars().take_while(char::is_ascii_digit).collect())
                        .unwrap_or_default();
                    let answer = answer.replace("{id}", &id);
                    let one = format!(
                        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{answer}",
                        answer.len()
                    );
                    answers.acquire().await.expect("leave").forget();
                    // Counted before it is written: the endpoint never
                    // counts more in flight than the reader has.
                    gives.fetch_add(1, Ordering::SeqCst);
                    if conn.write_all(one.as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    (format!("http://{at}/"), asked, answered)
}

/// The time a test waits for what must come at last, however slowly the
/// machine runs it.
const AT_LAST: Duration = Duration::from_secs(30);

/// **Three hundred blocks read at once**: at most [`FLIGHTS_MOST`] calls
/// are in flight, and the others wait their place, each taking one as a
/// call before it is answered, until every block is read.
///
/// What is waited for is counted, not slept for: the endpoint answers
/// one call at a time, once as many are in flight as may be (or every
/// call left is), and at each look it has never more in flight than
/// that. A call it read and has not answered is in flight: the reader
/// has as many at least. Nothing times out (an answer may take ten
/// minutes). Red with no bound on the calls in flight (more come in
/// while the answers are held), and with the calls one at a time (never
/// as many in flight).
#[test]
fn at_most_so_many_calls_are_in_flight_and_the_others_wait() {
    let nulls = vec!["null"; 100].join(",");
    let answer = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{{id}},\"result\":{{\"context\":{{\"slot\":5}},\"value\":[{nulls}]}}}}"
    );
    runtime().block_on(async {
        let answers = Arc::new(tokio::sync::Semaphore::new(0));
        let (endpoint, asked, answered) = held(answer, answers.clone()).await;
        let r = Arc::new(
            JsonRpc::new(Settings {
                head_in: Duration::from_secs(600),
                answer_in: Duration::from_secs(600),
                ..settings(endpoint, 1_000)
            })
            .expect("a reader"),
        );
        let keys: Vec<Address> = (0..30_000).map(key).collect();
        let reading = r.clone();
        let read = tokio::spawn(async move { reading.accounts(&keys, Lane::Background).await });
        for done in 0..300 {
            let want = FLIGHTS_MOST.min(300 - done);
            let full = tokio::time::timeout(AT_LAST, async {
                loop {
                    let (gone, given) = (
                        answered.load(Ordering::SeqCst),
                        asked.load(Ordering::SeqCst),
                    );
                    let flying = given - gone;
                    assert!(
                        flying <= FLIGHTS_MOST,
                        "{flying} calls in flight, {gone} answered"
                    );
                    if gone == done && flying >= want {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            })
            .await;
            assert!(
                full.is_ok(),
                "fewer than {want} calls in flight, {done} answered, in {AT_LAST:?}"
            );
            answers.add_permits(1);
        }
        let reads = tokio::time::timeout(AT_LAST, read)
            .await
            .expect("the read ends")
            .expect("its task")
            .expect("every block read");
        assert_eq!(reads.len(), 30_000);
        assert_eq!(asked.load(Ordering::SeqCst), 300);
    });
}

#[test]
fn a_read_ends_at_its_first_failure_and_its_other_calls_are_given_back() {
    runtime().block_on(async {
        // An endpoint that keeps each connection and never answers its
        // TLS: a block that took a call waits on it with its request
        // unwritten, however soon its connection is ready.
        let (at, _) = mute(true).await;
        let keys: Vec<Address> = (0..600).map(key).collect();
        // One a second: the bucket's call and the debt of four calls, and a
        // sixth block refused, while the bucket has not filled a call: a
        // try that took a second says nothing, and is made again.
        for _ in 0..10 {
            let began = Instant::now();
            let r = JsonRpc::new(settings(format!("https://{at}/"), 1)).expect("a reader");
            let mut read = r.accounts(&keys, Lane::Immediate);
            let first = std::future::poll_fn(|cx| Poll::Ready(read.as_mut().poll(cx))).await;
            let left = r.calls_left();
            drop(read);
            if began.elapsed() >= Duration::from_secs(1) {
                continue;
            }
            assert_eq!(
                first,
                Poll::Ready(Err(ReadError::Busy)),
                "the read ends at its first poll"
            );
            assert_eq!(left, 1, "and the calls it took are given back as it ends");
            return;
        }
        panic!("no try within a second");
    });
}

#[test]
fn a_dropped_read_gives_back_its_call_and_one_that_went_does_not() {
    let one = Settings {
        per_second: NonZeroU32::MIN,
        abilities: Some(Abilities::baseline()),
        ..Settings::new("")
    };
    runtime().block_on(async {
        // An endpoint that takes the connection and never answers its
        // TLS: the call never goes.
        let silent = TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let at = silent.local_addr().expect("its address");
        let held = tokio::spawn(async move {
            let conn = silent.accept().await.expect("a connection");
            tokio::time::sleep(Duration::from_secs(30)).await;
            drop(conn);
        });
        let r = JsonRpc::new(Settings {
            endpoint: format!("https://{at}/"),
            ..one.clone()
        })
        .expect("a reader");
        assert_eq!(r.calls_left(), 1);
        let dropped = tokio::time::timeout(
            Duration::from_millis(300),
            r.accounts(&[key(1)], Lane::Immediate),
        )
        .await;
        assert!(dropped.is_err(), "the read is dropped before an answer");
        assert_eq!(r.calls_left(), 1, "the call that never went is given back");
        held.abort();

        // An endpoint that reads the request and never answers: the call
        // went, and is the endpoint's.
        let deaf = TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let at = deaf.local_addr().expect("its address");
        let (heard, request) = tokio::sync::oneshot::channel();
        let held = tokio::spawn(async move {
            let (mut conn, _) = deaf.accept().await.expect("a connection");
            let want = multiple(&[key(1)]);
            let mut got = Vec::new();
            let mut buf = [0; 4096];
            while !got.ends_with(&want) {
                let n = conn.read(&mut buf).await.expect("the request");
                if n == 0 {
                    break;
                }
                got.extend_from_slice(&buf[..n]);
            }
            let _ = heard.send(got);
            tokio::time::sleep(Duration::from_secs(30)).await;
        });
        let r = JsonRpc::new(Settings {
            endpoint: format!("http://{at}/made-up"),
            ..one
        })
        .expect("a reader");
        let dropped = tokio::time::timeout(
            Duration::from_millis(300),
            r.accounts(&[key(1)], Lane::Immediate),
        )
        .await;
        assert!(dropped.is_err(), "the read is dropped before an answer");
        let request = String::from_utf8(request.await.expect("a request")).expect("text");
        assert!(
            request.starts_with("POST /made-up HTTP/1.1\r\n"),
            "{request}"
        );
        let head = request.split("\r\n\r\n").next().unwrap_or("");
        assert!(
            head.contains(&format!("\r\nuser-agent: {USER_AGENT}\r\n")),
            "{request}"
        );
        assert_eq!(r.calls_left(), 0, "the call that went is not given back");
        held.abort();
    });
}

fn discover() -> Vec<u8> {
    b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"rpc.discover\"}".to_vec()
}

/// The block a reader asks for where discovery does not name `getBlock`.
fn probe() -> Vec<u8> {
    request(
        "getBlock",
        "[0,{\"commitment\":\"confirmed\",\"transactionDetails\":\"none\",\
         \"rewards\":false,\"maxSupportedTransactionVersion\":1}]",
    )
}

#[test]
fn abilities_are_stated_or_what_discovery_names() {
    let doc = ok("{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"openrpc\":\"1.2.6\",\"info\":{\"title\":\"made-up\",\
         \"version\":\"1\"},\"methods\":[{\"name\":\"getMultipleAccounts\",\"params\":[]},\
         {\"name\":\"getProgramAccounts\",\"params\":[]},{\"name\":\"getBlock\",\"params\":[]}]}}"
        .to_string());
    let rec = recording("discovered", vec![(discover(), doc)]);
    let none = recording(
        "undiscovered",
        vec![(discover(), error(-32_601)), (probe(), error(-32_601))],
    );
    runtime().block_on(async {
        let double = RpcDouble::start(&rec, Pace::Fast).await.expect("serving");
        let r = JsonRpc::open(Settings::new(double.endpoint()))
            .await
            .expect("open");
        assert_eq!(
            r.abilities(),
            Abilities {
                program_scan: true,
                blocks: true,
                ..Abilities::baseline()
            }
        );
        assert_eq!((double.asked(), double.misses()), (1, 0));

        let double = RpcDouble::start(&none, Pace::Fast).await.expect("serving");
        let r = JsonRpc::open(Settings::new(double.endpoint()))
            .await
            .expect("open");
        assert_eq!(r.abilities(), Abilities::baseline());
        assert_eq!((double.asked(), double.misses()), (2, 0));

        // Stated, nothing is asked. With no venue map, no pools can be used.
        let double = RpcDouble::start(&rec, Pace::Fast).await.expect("serving");
        let stated = Abilities {
            retry_after_ms: true,
            retry_codes: vec![-32_005],
            market_lookup: true,
            ..Abilities::baseline()
        };
        let r = JsonRpc::open(Settings {
            abilities: Some(stated.clone()),
            ..Settings::new(double.endpoint())
        })
        .await
        .expect("open");
        assert_eq!(
            r.abilities(),
            Abilities {
                market_lookup: false,
                ..stated
            }
        );
        assert_eq!(r.pools_of(&key(1)).await, Ok(None));
        assert_eq!(double.asked(), 0);
    });
}

fn request(method: &str, params: &str) -> Vec<u8> {
    format!("{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"{method}\",\"params\":{params}}}")
        .into_bytes()
}

#[test]
fn a_market_lookup_is_discovered_or_stated_and_gives_only_pool_hints() {
    use dad_source::PoolNote;
    use dad_venue::info::VenueId;

    let (mint, other, pool, config) = (key(1), key(2), key(3), key(4));
    let venues = [
        ("MadeUpPool", VenueId(3)),
        ("MadeUpCurve", VenueId(5)),
        ("made-up-curve", VenueId(5)),
    ];
    let ask = request(
        "getMarket",
        &format!(r#"{{"market":"{mint}","kind":"spot","include":["pools"],"poolsLimit":32}}"#),
    );
    let doc = || {
        ok(r#"{"jsonrpc":"2.0","id":1,"result":{"openrpc":"1.2.6","methods":[{"name":"getMarket"},{"name":"getBlock"}]}}"#.to_string())
    };
    let market = |rows: &str, settled: bool, truncated: bool| {
        ok(format!(
            r#"{{"jsonrpc":"2.0","id":1,"result":{{"pools":{{"settled":{settled},"truncated":{truncated},"pools":[{rows}]}}}}}}"#
        ))
    };
    let row = |pool: Address, venue: &str, base: Address| {
        format!(
            r#"{{"pool":"{pool}","venue":"{venue}","baseMint":"{base}","quoteMint":"{other}","pos":null,"closurePos":[107,1,0],"closure":{{"ammConfig":"{config}"}},"state":{{"ignored":true}}}}"#
        )
    };
    let rows = format!(
        "{},{},{}",
        row(key(6), "NotInstalled", mint),
        row(pool, "MadeUpPool", mint),
        row(key(5), "made-up-curve", mint)
    );
    let rec = recording(
        "market",
        vec![
            (discover(), doc()),
            (ask.clone(), market(&rows, false, true)),
            (ask.clone(), market("", false, false)),
            (
                ask.clone(),
                market(&row(pool, "MadeUpPool", key(17)), true, false),
            ),
            (ask.clone(), market("", true, false)),
            (
                ask.clone(),
                ok(r#"{"jsonrpc":"2.0","id":1,"result":null}"#.to_string()),
            ),
            (ask.clone(), error(-32_601)),
        ],
    );
    let plain = recording(
        "market-plain",
        vec![(discover(), error(-32_601)), (probe(), error(-32_601))],
    );
    let legacy = recording(
        "market-stated",
        vec![
            (discover(), error(-32_601)),
            (probe(), error(-32_601)),
            (ask, market(&rows, true, false)),
        ],
    );
    let notes = vec![
        PoolNote::new(pool, VenueId(3), [mint, other], [mint, other, config], 107),
        PoolNote::new(
            key(5),
            VenueId(5),
            [mint, other],
            [mint, other, config],
            107,
        ),
    ];
    runtime().block_on(async {
        let double = RpcDouble::start(&rec, Pace::Fast).await.unwrap();
        let r = JsonRpc::open(Settings {
            market_venues: venues.to_vec(),
            ..Settings::new(double.endpoint())
        })
        .await
        .unwrap();
        assert!(r.abilities().market_lookup && r.abilities().blocks);
        assert_eq!(r.pools_of(&mint).await, Ok(Some(notes.clone())));
        assert!(matches!(
            r.pools_of(&mint).await,
            Err(ReadError::Transient(_))
        ));
        assert!(matches!(
            r.pools_of(&mint).await,
            Err(ReadError::Transient(_))
        ));
        assert_eq!(r.pools_of(&mint).await, Ok(Some(Vec::new())));
        assert!(matches!(r.pools_of(&mint).await, Err(ReadError::Failed(_))));
        assert_eq!(r.pools_of(&mint).await, Ok(None));
        assert_eq!((double.asked(), double.misses()), (7, 0));

        let double = RpcDouble::start(&plain, Pace::Fast).await.unwrap();
        let r = JsonRpc::open(Settings {
            market_venues: venues.to_vec(),
            ..Settings::new(double.endpoint())
        })
        .await
        .unwrap();
        assert_eq!(r.abilities(), Abilities::baseline());
        assert_eq!(r.pools_of(&mint).await, Ok(None));
        assert_eq!((double.asked(), double.misses()), (2, 0));

        let double = RpcDouble::start(&legacy, Pace::Fast).await.unwrap();
        let r = JsonRpc::open(Settings {
            market_lookup: Some(true),
            market_venues: venues.to_vec(),
            ..Settings::new(double.endpoint())
        })
        .await
        .unwrap();
        assert!(r.abilities().market_lookup);
        assert_eq!(r.pools_of(&mint).await, Ok(Some(notes)));
        assert_eq!((double.asked(), double.misses()), (3, 0));

        let double = RpcDouble::start(&rec, Pace::Fast).await.unwrap();
        let r = JsonRpc::open(Settings {
            market_lookup: Some(false),
            market_venues: venues.to_vec(),
            ..Settings::new(double.endpoint())
        })
        .await
        .unwrap();
        assert!(!r.abilities().market_lookup && r.abilities().blocks);
        assert_eq!(r.pools_of(&mint).await, Ok(None));
        assert_eq!((double.asked(), double.misses()), (1, 0));
    });
}

/// **Blocks are stated, or asked for where discovery does not name
/// them**: solana.dad's discovery names its own methods alone, and serves
/// `getBlock` too. Not stated, one block is asked: a block, or a node's
/// word that it has no such block, says it serves them; "no such method"
/// that it does not. Stated, nothing more is asked.
#[test]
fn blocks_are_stated_or_asked_for_where_discovery_names_only_the_providers_own_methods() {
    let doc = || {
        ok(r#"{"jsonrpc":"2.0","id":1,"result":{"openrpc":"1.2.6","methods":[{"name":"getMarket"},{"name":"getQuote"}]}}"#.to_string())
    };
    let block = ok(
        r#"{"jsonrpc":"2.0","id":1,"result":{"blockhash":"4sGjMW1sUnHzSxGspuhpqLDx6wiyjNtZAMdL4VZHirAn","parentSlot":0}}"#
            .to_string(),
    );
    let gives = recording("blocks-given", vec![(discover(), doc()), (probe(), block)]);
    let cleaned = recording(
        "blocks-cleaned",
        vec![(discover(), doc()), (probe(), error(-32_001))],
    );
    let none = recording(
        "blocks-none",
        vec![(discover(), doc()), (probe(), error(-32_601))],
    );
    runtime().block_on(async {
        for (rec, stated, blocks, asked) in [
            (&gives, None, true, 2),
            (&cleaned, None, true, 2),
            (&none, None, false, 2),
            (&none, Some(true), true, 1),
            (&gives, Some(false), false, 1),
        ] {
            let double = RpcDouble::start(rec, Pace::Fast).await.unwrap();
            let r = JsonRpc::open(Settings {
                blocks: stated,
                market_venues: vec![("MadeUpPool", dad_venue::info::VenueId(3))],
                ..Settings::new(double.endpoint())
            })
            .await
            .unwrap();
            assert_eq!(r.abilities().blocks, blocks, "stated {stated:?}");
            assert!(r.abilities().market_lookup && !r.abilities().program_scan);
            assert_eq!((double.asked(), double.misses()), (asked, 0));
        }
        let double = RpcDouble::start(&gives, Pace::Fast).await.unwrap();
        let r = JsonRpc::open(Settings {
            abilities: Some(Abilities::baseline()),
            blocks: Some(true),
            ..Settings::new(double.endpoint())
        })
        .await
        .unwrap();
        assert!(r.abilities().blocks, "stated over stated abilities too");
        assert_eq!((double.asked(), double.misses()), (0, 0));
    });
}

fn block(slot: u64) -> Vec<u8> {
    request(
        "getBlock",
        &format!(
            "[{slot},{{\"commitment\":\"confirmed\",\"transactionDetails\":\"accounts\",\
             \"rewards\":false,\"maxSupportedTransactionVersion\":1}}]"
        ),
    )
}

#[test]
fn a_block_a_scan_a_blockhash_and_fees() {
    let tx = |err: &str, keys: &[(Address, bool)]| {
        let keys: Vec<String> = keys
            .iter()
            .map(|(k, w)| {
                format!(
                    "{{\"pubkey\":\"{k}\",\"signer\":false,\"source\":\"transaction\",\"writable\":{w}}}"
                )
            })
            .collect();
        format!(
            "{{\"meta\":{{\"err\":{err},\"fee\":5000}},\"transaction\":{{\"accountKeys\":[{}],\
             \"signatures\":[\"made-up\"]}},\"version\":0}}",
            keys.join(",")
        )
    };
    let written = ok(format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{\"blockHeight\":10,\"blockhash\":\"{}\",\
         \"parentSlot\":899,\"transactions\":[{},{}]}}}}",
        key(77),
        tx("null", &[(key(1), true), (key(2), false), (key(3), true)]),
        tx(
            "{\"InstructionError\":[0,{\"Custom\":1}]}",
            &[(key(4), true)]
        ),
    ));
    let scan = ScanFilter {
        program: key(9),
        data_len: Some(3),
        at: vec![(1, vec![0xfb, 0xff])],
    };
    let found = ok(format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":[{{\"account\":{{\"data\":[\"\",\"base64\"],\
         \"executable\":false,\"lamports\":1,\"owner\":\"{}\",\"rentEpoch\":0,\"space\":3}},\
         \"pubkey\":\"{}\"}},{{\"account\":{{\"data\":[\"\",\"base64\"],\"executable\":false,\
         \"lamports\":1,\"owner\":\"{}\",\"rentEpoch\":0,\"space\":3}},\"pubkey\":\"{}\"}}]}}",
        key(9),
        key(5),
        key(9),
        key(6)
    ));
    let hash = Address::new_from_array([5; 32]);
    let rec = recording(
        "calls",
        vec![
            (block(900), written),
            (block(901), error(-32_007)),
            (block(902), error(-32_004)),
            (
                block(902),
                ok("{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"transactions\":[]}}".to_string()),
            ),
            (
                request(
                    "getProgramAccounts",
                    &format!(
                        "[\"{}\",{{\"commitment\":\"processed\",\"encoding\":\"base64\",\
                         \"dataSlice\":{{\"offset\":0,\"length\":0}},\"filters\":[{{\"dataSize\":3}},\
                         {{\"memcmp\":{{\"offset\":1,\"bytes\":\"+/8=\",\"encoding\":\"base64\"}}}}]}}]",
                        key(9)
                    ),
                ),
                found,
            ),
            (
                request("getLatestBlockhash", "[{\"commitment\":\"processed\"}]"),
                ok(format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{\"context\":{{\"slot\":903}},\
                     \"value\":{{\"blockhash\":\"{hash}\",\"lastValidBlockHeight\":1150}}}}}}"
                )),
            ),
            (
                request(
                    "getRecentPrioritizationFees",
                    &format!("[[\"{}\",\"{}\"]]", key(1), key(3)),
                ),
                ok("{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":[{\"prioritizationFee\":50,\"slot\":9},\
                    {\"prioritizationFee\":20,\"slot\":8}]}"
                    .to_string()),
            ),
        ],
    );
    runtime().block_on(async {
        let double = RpcDouble::start(&rec, Pace::Fast).await.expect("serving");
        let r = reader(
            double.endpoint(),
            Abilities {
                blocks: true,
                program_scan: true,
                ..Abilities::baseline()
            },
        );
        assert_eq!(r.block_writes(900).await, Ok(Some(vec![key(1), key(3)])));
        assert_eq!(r.block_writes(901).await, Ok(None), "skipped");
        assert_eq!(r.block_writes(902).await, Ok(Some(vec![])), "not yet, then");
        assert_eq!(r.scan(&scan).await, Ok(vec![key(5), key(6)]));
        assert_eq!(
            r.blockhash().await,
            Ok(Blockhash {
                hash: [5; 32],
                last_valid_block_height: 1150,
                slot: 903,
            })
        );
        assert_eq!(r.priority_fees(&[key(1), key(3)]).await, Ok(vec![20, 50]));
        assert_eq!((double.asked(), double.misses()), (7, 0));

        // Without the abilities, neither is asked.
        let r = reader(double.endpoint(), Abilities::baseline());
        assert_eq!(r.block_writes(900).await, Err(ReadError::NotOffered));
        assert_eq!(r.scan(&scan).await, Err(ReadError::NotOffered));
        assert_eq!(double.asked(), 7);
    });
}

/// The head of the first request a reader of `s` sends, to an endpoint
/// that reads it and answers nothing.
async fn heard(s: Settings) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let at = listener.local_addr().expect("its address");
    let (tell, told) = tokio::sync::oneshot::channel();
    let held = tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.expect("a connection");
        let mut got = Vec::new();
        let mut buf = [0; 4096];
        while !got.windows(4).any(|w| w == b"\r\n\r\n") {
            match conn.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => got.extend_from_slice(&buf[..n]),
            }
        }
        let _ = tell.send(String::from_utf8_lossy(&got).to_string());
        tokio::time::sleep(Duration::from_secs(30)).await;
    });
    let r = JsonRpc::new(Settings {
        endpoint: format!("http://{at}/"),
        ..s
    })
    .expect("a reader");
    let _ = tokio::time::timeout(
        Duration::from_millis(300),
        r.accounts(&[key(1)], Lane::Immediate),
    )
    .await;
    let head = told.await.expect("a request");
    held.abort();
    head.split("\r\n\r\n").next().unwrap_or("").to_string()
}

#[test]
fn the_user_agent_names_no_one_and_is_the_callers_to_say() {
    runtime().block_on(async {
        let base = settings(String::new(), 120);
        let default = heard(base.clone()).await;
        assert!(
            default.contains("\r\nuser-agent: jsonrpc-client"),
            "{default}"
        );
        let own = heard(Settings {
            user_agent: "made-up/1.0 (a test)".to_string(),
            ..base.clone()
        })
        .await;
        assert!(
            own.contains("\r\nuser-agent: made-up/1.0 (a test)"),
            "{own}"
        );
        let none = heard(Settings {
            user_agent: String::new(),
            ..base.clone()
        })
        .await;
        assert!(!none.to_ascii_lowercase().contains("user-agent"), "{none}");
        assert!(matches!(
            JsonRpc::new(Settings {
                endpoint: "http://127.0.0.1:1/".to_string(),
                user_agent: "made-up\r\nx-more: 1".to_string(),
                ..base
            }),
            Err(OpenError::Setting(_))
        ));
    });
}
