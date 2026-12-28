//! The recorder and the doubles: a recording of the doubles has the
//! content of what they serve; and the store digest does not hash the
//! slot.

use std::fs;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use dad_replay::digest::{Class, Digest};
use dad_replay::record::grpc::{self, GET_VERSION};
use dad_replay::record::rpc::{self, CALL};
use dad_replay::record::Recorder;
use dad_replay::serve::{GrpcDouble, RpcDouble};
use dad_source::{
    AccountWrite, Event, Feed, Lane, OwnerFilter, Read, Reader, SessionOpened, SlotSeen,
    SlotStatus, Stop, Want, WantCell, WriteOrder,
};
use dad_source_replay::{
    Ending, Exchange, Frame, Header, Pace, Record, Recording, Replay, SessionMark, Tape, Writer,
};
use dad_venue::{Account, Address};
use yellowstone_grpc_proto::geyser::subscribe_update::UpdateOneof;
use yellowstone_grpc_proto::geyser::{
    GetVersionResponse, SubscribeRequest, SubscribeRequestPing, SubscribeUpdate,
    SubscribeUpdateAccount, SubscribeUpdateAccountInfo, SubscribeUpdatePing, SubscribeUpdateSlot,
};
use yellowstone_grpc_proto::prost::Message;

fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

fn dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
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

fn update(u: UpdateOneof) -> Vec<u8> {
    SubscribeUpdate {
        filters: vec!["made-up".to_string()],
        update_oneof: Some(u),
        ..Default::default()
    }
    .encode_to_vec()
}

fn slot(n: u64) -> Vec<u8> {
    update(UpdateOneof::Slot(SubscribeUpdateSlot {
        slot: n,
        parent: Some(n - 1),
        ..Default::default()
    }))
}

/// The subscription the recorder asks the doubles for: one filter of
/// each kind, so that its bytes are one encoding.
fn subscription() -> Vec<u8> {
    grpc::want(&[key(2)], &[], &[key(3)], true).encode_to_vec()
}

/// The keys the recorder reads beside the feed: two blocks.
fn seed_keys() -> Vec<Address> {
    (0..150u32)
        .map(|i| {
            let mut b = [7; 32];
            b[..4].copy_from_slice(&i.to_le_bytes());
            Address::new_from_array(b)
        })
        .collect()
}

/// A recording as the recorder writes one: the version, three sessions
/// (one cut with an error, one refused, one that ends clean), frames the
/// published types wrote and one with a field they do not know, and two
/// blocks of accounts read, the second limited.
fn provider(dir: &Path) -> Recording {
    let mut w = Writer::create(dir, &Header::default()).expect("a writer");
    let mut put = |r| w.put(&r).expect("written");
    put(Record::Exchange(Exchange {
        at_us: 0,
        took_us: 10,
        call: GET_VERSION.to_string(),
        request: Vec::new(),
        status: 0,
        headers: Vec::new(),
        response: GetVersionResponse {
            version: "{\"version\":\"made-up\"}".to_string(),
        }
        .encode_to_vec(),
    }));
    let mark = |session, ended| {
        Record::Session(SessionMark {
            at_us: 1,
            session,
            ended,
        })
    };
    let asked = |session, bytes| {
        Record::Asked(Frame {
            at_us: 1,
            session,
            bytes,
        })
    };
    let ended = |code, message: &str| {
        Some(Ending {
            code,
            message: message.to_string(),
            recorder: false,
        })
    };
    let ping = SubscribeRequest {
        ping: Some(SubscribeRequestPing { id: 1 }),
        ..Default::default()
    }
    .encode_to_vec();
    let frame = |session, bytes| {
        Record::Frame(Frame {
            at_us: 2,
            session,
            bytes,
        })
    };
    let mut unknown = slot(101);
    unknown.extend_from_slice(&[0x98, 0x06, 0x01]); // field 99, a varint
    let account = update(UpdateOneof::Account(SubscribeUpdateAccount {
        account: Some(SubscribeUpdateAccountInfo {
            pubkey: key(1).to_bytes().to_vec(),
            lamports: 5,
            owner: key(2).to_bytes().to_vec(),
            data: vec![1, 2, 3],
            write_version: 9,
            ..Default::default()
        }),
        slot: 100,
        ..Default::default()
    }));
    put(asked(1, subscription()));
    put(mark(1, None));
    put(frame(1, slot(100)));
    put(frame(1, account));
    put(frame(1, update(UpdateOneof::Ping(SubscribeUpdatePing {}))));
    put(asked(1, ping));
    put(frame(1, unknown));
    put(mark(1, ended(14, "cut")));
    put(asked(2, subscription()));
    put(mark(2, ended(7, "not now")));
    put(asked(3, subscription()));
    put(mark(3, None));
    put(frame(3, slot(102)));
    put(mark(3, ended(0, "")));
    let keys = seed_keys();
    for (i, (block, status, header, body)) in [
        (
            &keys[..100],
            200,
            ("content-type", "application/json"),
            &b"{\"jsonrpc\":\"2.0\",\"result\":{\"context\":{\"slot\":101},\"value\":[]},\"id\":1}"
                [..],
        ),
        (&keys[100..], 429, ("retry-after", "1"), &b"limited"[..]),
    ]
    .into_iter()
    .enumerate()
    {
        put(Record::Exchange(Exchange {
            at_us: 3,
            took_us: 4,
            call: CALL.to_string(),
            request: rpc::get_multiple_accounts(block, i as u64 + 1),
            status,
            headers: vec![
                (header.0.to_string(), header.1.to_string()),
                ("content-length".to_string(), body.len().to_string()),
            ],
            response: body.to_vec(),
        }));
    }
    Recording::open(&w.finish().expect("finished")).expect("it opens")
}

/// A record with its times at 0.
fn timeless(r: Record) -> Record {
    match r {
        Record::Frame(f) => Record::Frame(Frame { at_us: 0, ..f }),
        Record::Asked(f) => Record::Asked(Frame { at_us: 0, ..f }),
        Record::Session(s) => Record::Session(SessionMark { at_us: 0, ..s }),
        Record::Exchange(x) => Record::Exchange(Exchange {
            at_us: 0,
            took_us: 0,
            ..x
        }),
        Record::Event { event, .. } => Record::Event { at_us: 0, event },
        Record::Seed { read, .. } => Record::Seed { at_us: 0, read },
    }
}

fn records(r: &Recording) -> Vec<Record> {
    r.records().map(timeless).collect()
}

#[test]
fn a_recording_of_the_doubles_has_the_content_they_serve() {
    let dir = dir("doubles");
    let served = provider(&dir);
    let out = dir.join("again");
    fs::create_dir_all(&out).expect("a folder");
    let rt = runtime();
    let (again, subscriptions, misses, sent) = rt.block_on(async {
        let g = GrpcDouble::start(&served, Pace::Fast)
            .await
            .expect("serving");
        let r = RpcDouble::start(&served, Pace::Fast)
            .await
            .expect("serving");
        let recorder = Recorder::create(&out).expect("a recorder");
        let put = recorder.put();
        let sub = grpc::Subscription {
            endpoint: g.endpoint(),
            token: Some("made-up".to_string()),
            request: grpc::want(&[key(2)], &[], &[key(3)], true),
            sessions: Some(3),
            frames: None,
            until: Some(Duration::from_secs(60)),
            start_timeout: grpc::START_TIMEOUT,
            pause: Duration::from_millis(10),
            opened: None,
        };
        let done = grpc::record(&sub, &put).await.expect("recorded");
        assert_eq!((done.sessions, done.frames), (3, 5));
        let mut client = rpc::Client::new(&r.endpoint()).expect("a client");
        let rate = NonZeroU32::new(1_000).expect("a rate");
        let calls = rpc::dump(&mut client, &seed_keys(), rate, &put)
            .await
            .expect("read");
        assert_eq!(calls, 2);
        drop(put);
        let path = recorder.finish().expect("finished");
        (
            Recording::open(&path).expect("it opens"),
            g.subscriptions(),
            r.misses() + g.misses(),
            [g.sent(0), g.sent(1), g.sent(2)],
        )
    });
    assert_eq!((subscriptions, misses), (3, 0));
    // What the recorder subscribed with reached the double, as recorded.
    assert_eq!(sent[0].first().map(|m| m.to_vec()), Some(subscription()));
    assert!(sent[1].is_empty(), "refused before it was read");
    assert_eq!(sent[2].first().map(|m| m.to_vec()), Some(subscription()));
    assert_eq!(
        records(&again),
        records(&served),
        "record by record, times aside"
    );
    assert_eq!(again.content(), served.content());
}

#[test]
fn the_doubles_answer_what_was_recorded_and_count_the_rest() {
    let dir = dir("misses");
    let served = provider(&dir);
    let rt = runtime();
    rt.block_on(async {
        let r = RpcDouble::start(&served, Pace::Fast)
            .await
            .expect("serving");
        let mut client = rpc::Client::new(&r.endpoint()).expect("a client");
        let keys = seed_keys();
        let first = rpc::get_multiple_accounts(&keys[..100], 1);
        let a = client.post(&first).await.expect("an answer");
        assert_eq!(a.status, 200);
        assert!(a.body.starts_with(b"{\"jsonrpc\""));
        let limited = client
            .post(&rpc::get_multiple_accounts(&keys[100..], 2))
            .await
            .expect("an answer");
        assert_eq!(limited.status, 429);
        assert_eq!(
            dad_replay::record::http::header(&limited.headers, "retry-after"),
            Some("1")
        );
        let miss = client
            .post(&rpc::get_multiple_accounts(&keys[..1], 1))
            .await
            .expect("an answer");
        assert_eq!((miss.status, r.misses(), r.asked()), (404, 1, 3));
        // Asked once more than recorded: a miss too.
        let again = client.post(&first).await.expect("an answer");
        assert_eq!((again.status, r.misses(), r.asked()), (404, 2, 4));

        let g = GrpcDouble::start(&served, Pace::Fast)
            .await
            .expect("serving");
        let sub = grpc::Subscription {
            endpoint: g.endpoint(),
            token: None,
            request: grpc::want(&[], &[], &[], false),
            sessions: Some(4),
            frames: None,
            until: Some(Duration::from_secs(60)),
            start_timeout: grpc::START_TIMEOUT,
            pause: Duration::from_millis(10),
            opened: None,
        };
        let out = dir.join("four");
        fs::create_dir_all(&out).expect("a folder");
        let recorder = Recorder::create(&out).expect("a recorder");
        grpc::record(&sub, &recorder.put()).await.expect("recorded");
        let path = recorder.finish().expect("finished");
        // A fourth session: no more in the recording, refused so.
        let last = records(&Recording::open(&path).expect("it opens"))
            .pop()
            .expect("records");
        assert_eq!(
            last,
            Record::Session(SessionMark {
                at_us: 0,
                session: 4,
                ended: Some(Ending {
                    code: 14,
                    message: "the recording has no more sessions".to_string(),
                    recorder: false,
                })
            })
        );
        g.stop().await;
    });
}

const OWNER: u8 = 200;

/// A token account of the SPL Token program: mint, wallet, amount, an
/// initialized state.
fn token_account(mint: u8, wallet: u8, amount: u64) -> Vec<u8> {
    let mut data = vec![0u8; 165];
    data[..32].fill(mint);
    data[32..64].fill(wallet);
    data[64..72].copy_from_slice(&amount.to_le_bytes());
    data[108] = 1;
    data
}

#[test]
fn the_digest_of_a_store_does_not_hash_the_slot() {
    let dir = dir("digest");
    let spl = dad_token::address::TOKEN_PROGRAM;
    let write = |k: u8, slot: u64, owner: Address, data: Vec<u8>| AccountWrite {
        key: key(k),
        owner,
        lamports: 2_000,
        data: Arc::from(data),
        slot,
        order: WriteOrder::new(1, slot).expect("an order"),
        cause: None,
    };
    let mut w = Writer::create(&dir, &Header::default()).expect("a writer");
    let mut events = vec![Event::Opened(SessionOpened {
        session: 1,
        replays_from: None,
    })];
    for slot in 100..=104 {
        events.push(Event::Account(write(
            1,
            slot,
            key(OWNER),
            vec![1, slot as u8],
        )));
        events.push(Event::Slot(SlotSeen {
            slot,
            parent: Some(slot - 1),
            status: SlotStatus::Processed,
        }));
    }
    events.push(Event::Account(write(2, 101, key(OWNER), vec![2])));
    events.push(Event::Account(write(3, 102, spl, token_account(4, 5, 77))));
    for (i, event) in events.into_iter().enumerate() {
        w.put(&Record::Event {
            at_us: i as u64,
            event,
        })
        .expect("written");
    }
    w.put(&Record::Seed {
        at_us: 99,
        read: Read {
            key: key(6),
            slot: 100,
            account: None,
        },
    })
    .expect("written");
    let recording = Recording::open(&w.finish().expect("finished")).expect("it opens");
    let (feed, reader) = Replay::new(recording).start();
    let tape = Tape::new();
    let want = Arc::new(WantCell::new(Want {
        owners: vec![
            OwnerFilter {
                owner: key(OWNER),
                prefix: vec![],
                len: None,
                at: None,
            },
            OwnerFilter {
                owner: spl,
                prefix: vec![],
                len: None,
                at: None,
            },
        ],
        ..Want::default()
    }));
    Box::new(feed)
        .run(want, Box::new(tape.clone()), Stop::new())
        .expect("it ran");
    // A store that followed the feed: each account at the slot that
    // wrote it, and the seed's absence at its read.
    let mut followed = Digest::new();
    for e in tape.events() {
        if let Event::Account(w) = e {
            let a = Account {
                data: w.data.clone(),
                owner: w.owner,
                lamports: w.lamports,
            };
            followed.account(w.key, w.slot, &a);
        }
    }
    followed.absent(key(6), 100);
    // A store that read the same accounts from the node after: each at
    // the head's slot.
    let keys = [key(1), key(2), key(3), key(6)];
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    let mut reading = reader.accounts(&keys, Lane::Background);
    let std::task::Poll::Ready(reads) = reading.as_mut().poll(&mut cx) else {
        panic!("the reader answers at once");
    };
    let reads = reads.expect("read");
    let mut read = Digest::new();
    read.reads(&reads);
    let slots = |d: &Digest| d.lines().map(|l| l.slot).collect::<Vec<_>>();
    assert_eq!(slots(&followed), [104, 101, 102, 100]);
    assert_eq!(slots(&read), [104, 104, 104, 104]);
    assert_eq!(
        read.hash(),
        followed.hash(),
        "the same accounts, at other slots"
    );
    assert!(read.differs(&followed).is_empty());
    let classes: Vec<Class> = read.lines().map(|l| l.class).collect();
    assert_eq!(
        classes,
        [Class::Data, Class::Data, Class::Vault, Class::Absent]
    );
    // One byte, one lamport, one absence more: another hash, and the line
    // named.
    let mut other = read.clone();
    let changed = Account {
        data: Arc::from(vec![2u8, 1]),
        owner: key(OWNER),
        lamports: 2_000,
    };
    other.account(key(2), 104, &changed);
    assert_ne!(other.hash(), read.hash());
    assert_eq!(other.differs(&read), [key(2)]);
    let mut more = read.clone();
    more.absent(key(9), 104);
    assert_eq!(more.differs(&read), [key(9)]);
    // A vault held from a balance alone is the vault its bytes say,
    // lamports aside.
    let mut balance = read.clone();
    balance.vault(key(3), 90, &key(4), &key(5), 77);
    assert!(balance.differs(&read).is_empty());
    balance.vault(key(3), 90, &key(4), &key(5), 78);
    assert_eq!(balance.differs(&read), [key(3)]);
    assert!(read.text().contains(" 104 vault "), "{}", read.text());
}

#[test]
fn the_nth_asking_gets_the_nth_answer_and_one_more_is_a_miss() {
    let dir = dir("nth");
    let body = rpc::get_multiple_accounts(&[key(1)], 1);
    let mut w = Writer::create(&dir, &Header::default()).expect("a writer");
    for answer in [&b"first"[..], &b"second"[..]] {
        w.put(&Record::Exchange(Exchange {
            at_us: 0,
            took_us: 0,
            call: CALL.to_string(),
            request: body.clone(),
            status: 200,
            headers: Vec::new(),
            response: answer.to_vec(),
        }))
        .expect("written");
    }
    let served = Recording::open(&w.finish().expect("finished")).expect("it opens");
    runtime().block_on(async {
        let r = RpcDouble::start(&served, Pace::Fast)
            .await
            .expect("serving");
        let mut client = rpc::Client::new(&r.endpoint()).expect("a client");
        let first = client.post(&body).await.expect("an answer");
        let second = client.post(&body).await.expect("an answer");
        assert_eq!(
            (first.body, second.body),
            (b"first".to_vec(), b"second".to_vec())
        );
        assert_eq!(r.misses(), 0);
        let third = client.post(&body).await.expect("an answer");
        assert_eq!(
            (third.status, r.misses()),
            (404, 1),
            "asked once more than recorded"
        );
    });
}

#[test]
fn a_chunk_too_long_for_any_body_is_an_error() {
    runtime().block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bound");
        let addr = listener.local_addr().expect("its address");
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let (mut s, _) = listener.accept().await.expect("a client");
            let mut asked = [0u8; 4096];
            let _ = s.read(&mut asked).await;
            let answer = "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n\
                          1\r\na\r\nffffffffffffffff\r\n";
            let _ = s.write_all(answer.as_bytes()).await;
            let _ = s.flush().await;
            tokio::time::sleep(Duration::from_secs(5)).await;
        });
        let mut client = rpc::Client::new(&format!("http://{addr}/")).expect("a client");
        let answer = client.post(b"{}").await;
        assert!(answer.is_err(), "{answer:?}");
    });
}

#[test]
fn a_frozen_vault_or_other_extensions_are_another_digest() {
    let spl = dad_token::address::TOKEN_PROGRAM;
    let t22 = dad_token::address::TOKEN_2022_PROGRAM;
    let digest = |owner: Address, data: Vec<u8>| {
        let mut d = Digest::new();
        d.account(
            key(3),
            10,
            &Account {
                data: Arc::from(data),
                owner,
                lamports: 2_000,
            },
        );
        d
    };
    let open = digest(spl, token_account(4, 5, 77));
    let mut frozen = token_account(4, 5, 77);
    frozen[108] = 2;
    let frozen = digest(spl, frozen);
    assert_eq!(frozen.lines().next().map(|l| l.class), Some(Class::Vault));
    assert_ne!(frozen.hash(), open.hash(), "frozen");
    assert_eq!(frozen.differs(&open), [key(3)]);
    let extended = |byte: u8| {
        let mut data = token_account(4, 5, 77);
        data.extend_from_slice(&[2, byte, 0, 0]);
        digest(t22, data)
    };
    assert_ne!(extended(1).hash(), extended(2).hash(), "its extensions");
    assert_eq!(extended(1).differs(&extended(2)), [key(3)]);
    // A vault known from a balance alone is either, as far as it knows.
    let mut balance = Digest::new();
    balance.vault(key(3), 9, &key(4), &key(5), 77);
    assert!(balance.differs(&open).is_empty() && balance.differs(&frozen).is_empty());
}

/// How long the recorder is given to exit, however slowly the machine
/// runs it: one that hangs never does.
const AT_LAST: Duration = Duration::from_secs(60);

/// Runs the recorder with `args`; its exit status, or `None` if it was
/// still running after [`AT_LAST`], and killed.
fn recorder(args: &[&str]) -> Option<std::process::ExitStatus> {
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_dad-router-record"))
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("it runs");
    let started = std::time::Instant::now();
    while started.elapsed() < AT_LAST {
        if let Some(status) = child.try_wait().expect("waited") {
            return Some(status);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

#[test]
fn the_recorder_exits_with_its_error_and_never_hangs() {
    let dir = dir("hangs");
    let keys = dir.join("keys");
    fs::write(&keys, format!("{}\n", key(1))).expect("written");
    let out = dir.join("out");
    fs::create_dir_all(&out).expect("a folder");
    let (out, keys) = (out.to_str().expect("text"), keys.to_str().expect("text"));
    // A port nothing listens on, and that no test can take: port 1. The
    // tests' doubles bind port 0, which is given a port of the ephemeral
    // range, never port 1, and port 1's service is long out of use. A
    // port of loopback let go after a bind could be taken by another
    // test's double, which would hold a call.
    let nowhere = std::net::SocketAddr::from(([127, 0, 0, 1], 1));
    let grpc_nowhere = format!("http://{nowhere}");
    let rpc_nowhere = format!("http://{nowhere}/");
    // The stream cannot start: the reads after it never begin.
    let status = recorder(&[
        "--out",
        out,
        "--grpc",
        &grpc_nowhere,
        "--rpc",
        &rpc_nowhere,
        "--keys",
        keys,
    ]);
    assert!(status.is_some_and(|s| !s.success()), "{status:?}");
    // The stream runs and the reads fail: the stream is ended too.
    let rt = runtime();
    let served = provider(&dir);
    let g = rt
        .block_on(GrpcDouble::start(&served, Pace::Fast))
        .expect("serving");
    let status = recorder(&[
        "--out",
        out,
        "--grpc",
        &g.endpoint(),
        "--rpc",
        &rpc_nowhere,
        "--keys",
        keys,
    ]);
    assert!(status.is_some_and(|s| !s.success()), "{status:?}");
    drop(g);
}

async fn record_until_open_fails(out: &Path, endpoint: String) -> String {
    let recorder = Recorder::create(out).expect("a recorder");
    let sub = grpc::Subscription {
        endpoint,
        token: None,
        request: grpc::want(&[], &[], &[], false),
        sessions: None,
        frames: None,
        until: None,
        start_timeout: Duration::from_millis(250),
        pause: Duration::from_millis(10),
        opened: None,
    };
    let error = tokio::time::timeout(Duration::from_secs(5), grpc::record(&sub, &recorder.put()))
        .await
        .expect("the recorder must stop on its own")
        .expect_err("the recorder did not receive a message");
    recorder.finish().expect("finished");
    error
}

#[test]
fn the_recorder_stops_when_the_socket_accepts_and_closes() {
    let dir = dir("socket-closes");
    runtime().block_on(async {
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("listening");
        let endpoint = format!("http://{}", listener.local_addr().expect("bound"));
        let accepted = Arc::new(AtomicUsize::new(0));
        let accepting = accepted.clone();
        let serve = tokio::spawn(async move {
            loop {
                let (socket, _) = listener.accept().await.expect("accepted");
                accepting.fetch_add(1, Ordering::Relaxed);
                drop(socket);
            }
        });
        let error = record_until_open_fails(&dir, endpoint).await;
        // One connection an attempt: none dialled again beneath it.
        assert_eq!(accepted.load(Ordering::Relaxed), 3);
        assert!(
            error.starts_with("the subscription failed to start:"),
            "{error}"
        );
        serve.abort();
    });
}

#[test]
fn the_recorder_stops_when_the_socket_accepts_but_never_answers() {
    let dir = dir("socket-silent");
    runtime().block_on(async {
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("listening");
        let endpoint = format!("http://{}", listener.local_addr().expect("bound"));
        let serve = tokio::spawn(async move {
            let mut sockets = Vec::new();
            loop {
                let (socket, _) = listener.accept().await.expect("accepted");
                sockets.push(socket);
            }
        });
        let error = record_until_open_fails(&dir, endpoint).await;
        assert_eq!(
            error,
            "the subscription failed to start: gRPC status 4: Subscribe timed out"
        );
        serve.abort();
    });
}

#[test]
fn the_recorder_stops_when_the_subscription_closes_without_a_message() {
    let dir = dir("stream-closes");
    let mut w = Writer::create(&dir, &Header::default()).expect("a writer");
    // Two empty sessions do not exhaust the budget. The third delivers
    // a message, so the recorder can try three more empty sessions.
    for session in 1..=7 {
        let at_us = u64::from(session);
        let mark = |ended| {
            Record::Session(SessionMark {
                at_us,
                session,
                ended,
            })
        };
        w.put(&mark(None)).expect("started");
        if session == 3 {
            w.put(&Record::Frame(Frame {
                at_us,
                session,
                bytes: slot(100),
            }))
            .expect("a frame");
        }
        w.put(&mark(Some(Ending {
            code: 0,
            message: String::new(),
            recorder: false,
        })))
        .expect("ended");
    }
    let served = Recording::open(&w.finish().expect("finished")).expect("it opens");
    runtime().block_on(async {
        let g = GrpcDouble::start(&served, Pace::Fast)
            .await
            .expect("serving");
        let error = record_until_open_fails(&dir, g.endpoint()).await;
        assert!(error.contains("closed before the first message"), "{error}");
        assert_eq!(g.subscriptions(), 6);
    });
}

#[test]
fn a_session_ends_when_and_as_the_provider_ended_it() {
    let dir = dir("endings");
    let mut w = Writer::create(&dir, &Header::default()).expect("a writer");
    let mut put = |r| w.put(&r).expect("written");
    let mark = |at_us, session, ended| {
        Record::Session(SessionMark {
            at_us,
            session,
            ended,
        })
    };
    let frame = |at_us, session, bytes| {
        Record::Frame(Frame {
            at_us,
            session,
            bytes,
        })
    };
    // The provider ended the first 300 ms after its frame; the recorder
    // stopped the second itself.
    put(mark(0, 1, None));
    put(frame(0, 1, slot(100)));
    put(mark(
        300_000,
        1,
        Some(Ending {
            code: 14,
            message: "late".to_string(),
            recorder: false,
        }),
    ));
    put(mark(400_000, 2, None));
    put(frame(400_000, 2, slot(101)));
    put(mark(
        410_000,
        2,
        Some(Ending {
            code: 1,
            message: "the recorder stopped".to_string(),
            recorder: true,
        }),
    ));
    let served = Recording::open(&w.finish().expect("finished")).expect("it opens");
    let out = dir.join("again");
    fs::create_dir_all(&out).expect("a folder");
    let again = runtime().block_on(async {
        let pace = Pace::Recorded {
            speed: NonZeroU32::MIN,
        };
        let g = GrpcDouble::start(&served, pace).await.expect("serving");
        let recorder = Recorder::create(&out).expect("a recorder");
        let sub = grpc::Subscription {
            endpoint: g.endpoint(),
            token: None,
            request: grpc::want(&[], &[], &[], false),
            sessions: Some(2),
            frames: None,
            until: Some(Duration::from_secs(2)),
            start_timeout: grpc::START_TIMEOUT,
            pause: Duration::from_millis(10),
            opened: None,
        };
        grpc::record(&sub, &recorder.put()).await.expect("recorded");
        Recording::open(&recorder.finish().expect("finished")).expect("it opens")
    });
    let marks: Vec<SessionMark> = again
        .records()
        .filter_map(|r| match r {
            Record::Session(m) => Some(m),
            _ => None,
        })
        .collect();
    assert_eq!(marks.len(), 4, "{marks:?}");
    // The first ended with its status, when it did.
    let first = marks[1].ended.as_ref().expect("an end");
    assert_eq!((first.code, first.recorder), (14, false));
    assert!(
        marks[1].at_us - marks[0].at_us >= 250_000,
        "ended {} µs after it began",
        marks[1].at_us - marks[0].at_us
    );
    // The second stayed open, silent, until the recorder stopped: its end
    // is the recorder's, never the double's.
    let second = marks[3].ended.as_ref().expect("an end");
    assert!(second.recorder, "{second:?}");
    assert_eq!(second.code, 1);
    assert!(marks[3].at_us >= 1_500_000, "at {} µs", marks[3].at_us);
}
