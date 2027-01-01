//! **The feed's sessions against a provider played back**: the gRPC
//! double serves a recording byte for byte and ends each session as the
//! provider did, and the feed follows it as it would a live endpoint.
//! Its times are shortened here; their values are held by the crate's
//! own tests, as functions of time.
//!
//! - what a session reads, with the abilities the endpoint's version
//!   says, the keys over its limit left out and listed, a
//!   server's ping answered, an account over the message limit skipped
//!   and never asked by key again;
//! - a session silent ends, though pings come; a detach is said when it
//!   happens, and the hole each leaves is said at the next session's first
//!   slot;
//! - a missing parent is a gap and a skipped slot none;
//! - a refused subscription is halved once, then the feed stops, red;
//! - a provider that closes a stream whose client does not answer its
//!   pings keeps the feed's session;
//! - a changed want is asked again on the same stream.

use std::convert::Infallible;
use std::fs;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use dad_replay::record::grpc::{GET_VERSION, SUBSCRIBE};
use dad_replay::record::raw::Raw;
use dad_replay::serve::GrpcDouble;
use dad_source::{
    Abilities, Event, Feed, FeedError, Gap, GapCause, Heard, OwnerFilter, Pushed, SessionOpened,
    Sink, SlotSeen, SlotStatus, Stop, Want, WantCell, Why, WriteOrder,
};
use dad_source_replay::{
    Ending, Exchange, Fault, Frame, Header, Pace, Record, Recording, SessionMark, Writer,
};
use dad_source_yellowstone::request::keys_number;
use dad_source_yellowstone::version::protocol;
use dad_source_yellowstone::{Report, Settings, Timing, Watch, Yellowstone};
use dad_venue::Address;
use tokio::net::TcpListener;
use tonic::codegen::tokio_stream::wrappers::ReceiverStream;
use tonic::codegen::{http, Body, BoxFuture, Bytes, Context, Poll, Service, StdError};
use tonic::server::{NamedService, StreamingService};
use tonic::transport::server::TcpIncoming;
use tonic::transport::Server;
use tonic::{Status, Streaming};
use yellowstone_grpc_proto::geyser::subscribe_update::UpdateOneof;
use yellowstone_grpc_proto::geyser::{
    GetVersionResponse, SubscribeRequest, SubscribeRequestPing, SubscribeUpdate,
    SubscribeUpdateAccount, SubscribeUpdateAccountInfo, SubscribeUpdateBlockMeta,
    SubscribeUpdatePing, SubscribeUpdateSlot, SubscribeUpdateTransaction,
    SubscribeUpdateTransactionInfo,
};
use yellowstone_grpc_proto::prost::Message as _;
use yellowstone_grpc_proto::solana::storage::confirmed_block::{
    BlockHeight, Message, MessageHeader, Transaction, TransactionStatusMeta,
};

fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

fn dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("yellowstone-{name}"));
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

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// The times of these tests: short, and the rules' own.
fn timing() -> Timing {
    Timing {
        silent: ms(300),
        backoff_first: ms(50),
        backoff_most: ms(200),
        backoff_kept: ms(200),
        resubscribe: ms(200),
        full: ms(200),
        ..Timing::default()
    }
}

fn update(u: UpdateOneof) -> Vec<u8> {
    SubscribeUpdate {
        filters: vec!["made-up".to_string()],
        update_oneof: Some(u),
        ..Default::default()
    }
    .encode_to_vec()
}

fn status(n: u64, parent: u64, status: SlotStatus) -> Vec<u8> {
    let number = match status {
        SlotStatus::Processed => 0,
        SlotStatus::Confirmed => 1,
        SlotStatus::Finalized => 2,
        SlotStatus::Dead => 6,
    };
    update(UpdateOneof::Slot(SubscribeUpdateSlot {
        slot: n,
        parent: Some(parent),
        status: number,
        ..Default::default()
    }))
}

fn slot(n: u64, parent: u64) -> Vec<u8> {
    update(UpdateOneof::Slot(SubscribeUpdateSlot {
        slot: n,
        parent: Some(parent),
        ..Default::default()
    }))
}

fn account(k: u8, slot: u64, data: usize) -> Vec<u8> {
    update(UpdateOneof::Account(SubscribeUpdateAccount {
        account: Some(SubscribeUpdateAccountInfo {
            pubkey: key(k).to_bytes().to_vec(),
            lamports: 5,
            owner: key(2).to_bytes().to_vec(),
            data: vec![7; data],
            write_version: 9,
            txn_signature: Some(vec![4; 64]),
            ..Default::default()
        }),
        slot,
        ..Default::default()
    }))
}

fn ping() -> Vec<u8> {
    update(UpdateOneof::Ping(SubscribeUpdatePing {}))
}

/// One session of a recording: its frames, each at its time from the
/// session's start, and how it ends.
struct Session {
    frames: Vec<(u64, Vec<u8>)>,
    end: End,
}

enum End {
    /// The recorder ended it: the double keeps it open, silent.
    Open,
    /// The provider ended it with a status, at a time from its start.
    Provider(u32, u64),
    /// The same, in the provider's own words.
    Said(u32, u64, &'static str),
}

fn at(frames: Vec<Vec<u8>>) -> Vec<(u64, Vec<u8>)> {
    frames.into_iter().map(|f| (0, f)).collect()
}

/// A recording as the recorder writes one: the version, then each
/// session at a second of its own.
fn recording(dir: &Path, version: Option<&str>, sessions: Vec<Session>) -> Recording {
    let mut w = Writer::create(dir, &Header::default()).expect("a writer");
    let mut put = |r| w.put(&r).expect("written");
    if let Some(text) = version {
        put(Record::Exchange(Exchange {
            at_us: 0,
            took_us: 10,
            call: GET_VERSION.to_string(),
            request: Vec::new(),
            status: 0,
            headers: Vec::new(),
            response: GetVersionResponse {
                version: text.to_string(),
            }
            .encode_to_vec(),
        }));
    }
    for (i, s) in sessions.into_iter().enumerate() {
        let n = i as u16 + 1;
        let base = 1_000_000 * u64::from(n);
        put(Record::Session(SessionMark {
            at_us: base,
            session: n,
            ended: None,
        }));
        for (t, bytes) in s.frames {
            put(Record::Frame(Frame {
                at_us: base + t,
                session: n,
                bytes,
            }));
        }
        let (at_us, ending) = match s.end {
            End::Open => (
                base + 900_000,
                Ending {
                    code: 1,
                    message: "the recorder stopped".to_string(),
                    recorder: true,
                },
            ),
            End::Provider(code, t) => (
                base + t,
                Ending {
                    code,
                    message: "made-up".to_string(),
                    recorder: false,
                },
            ),
            End::Said(code, t, words) => (
                base + t,
                Ending {
                    code,
                    message: words.to_string(),
                    recorder: false,
                },
            ),
        };
        put(Record::Session(SessionMark {
            at_us,
            session: n,
            ended: Some(ending),
        }));
    }
    Recording::open(&w.finish().expect("finished")).expect("it opens")
}

/// A sink that keeps each event with when it came, and takes none of
/// those `refuses` says: a router that never takes them.
#[derive(Clone, Default)]
struct Timed(
    Arc<Mutex<Vec<(Instant, Event)>>>,
    Option<fn(&Event) -> bool>,
);

impl Sink for Timed {
    fn push(&mut self, e: Event) -> Pushed {
        if self.1.is_some_and(|refuses| refuses(&e)) {
            return Pushed::Full(e);
        }
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((Instant::now(), e));
        Pushed::Taken
    }
}

impl Timed {
    fn held(&self) -> Vec<(Instant, Event)> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn events(&self) -> Vec<Event> {
        self.held().into_iter().map(|(_, e)| e).collect()
    }
}

/// A feed running on a thread of its own.
struct Running {
    sink: Timed,
    stop: Stop,
    want: Arc<WantCell>,
    watch: Watch,
    abilities: Abilities,
    thread: JoinHandle<Result<(), FeedError>>,
}

fn start(endpoint: String, abilities: Option<Abilities>, want: Want) -> Running {
    start_into(endpoint, abilities, want, Timed::default())
}

fn start_into(endpoint: String, abilities: Option<Abilities>, want: Want, sink: Timed) -> Running {
    let feed = Yellowstone::connect(Settings {
        endpoint,
        token: Some("made-up".to_string()),
        abilities,
        timing: timing(),
        zstd: false,
    })
    .expect("a feed");
    let stop = Stop::new();
    let want = Arc::new(WantCell::new(want));
    let watch = feed.watch();
    let abilities = feed.abilities();
    let thread = {
        let (want, sink, stop) = (want.clone(), sink.clone(), stop.clone());
        std::thread::spawn(move || Box::new(feed).run(want, Box::new(sink), stop))
    };
    Running {
        sink,
        stop,
        want,
        watch,
        abilities,
        thread,
    }
}

impl Running {
    /// Waits until the events pushed so far say `done`.
    fn until(&self, what: &str, done: impl Fn(&[Event]) -> bool) {
        let began = Instant::now();
        while !done(&self.sink.events()) {
            assert!(
                began.elapsed() < Duration::from_secs(20),
                "{what}: never; pushed {:?}",
                self.sink.events()
            );
            std::thread::sleep(ms(5));
        }
    }

    fn report(&self) -> Report {
        self.watch.report()
    }

    /// Stops it: what it returned, and what it pushed with their times.
    fn stop(self) -> (Result<(), FeedError>, Vec<(Instant, Event)>) {
        self.stop.stop();
        let out = self.thread.join().expect("the feed's thread");
        (out, self.sink.held())
    }
}

fn want(keys: &[u8]) -> Want {
    Want {
        owners: vec![OwnerFilter {
            owner: key(2),
            prefix: vec![1],
            len: None,
            at: None,
        }],
        keys: keys.iter().map(|k| key(*k)).collect(),
        programs: vec![key(6)],
    }
}

fn slots(events: &[Event]) -> Vec<u64> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Slot(s) => Some(s.slot),
            _ => None,
        })
        .collect()
}

fn gaps(events: &[Event]) -> Vec<Gap> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Gap(g) => Some(*g),
            _ => None,
        })
        .collect()
}

fn subscription(bytes: &Bytes) -> SubscribeRequest {
    SubscribeRequest::decode(bytes.as_ref()).expect("a request")
}

/// The addresses as text, in the order of the addresses.
fn sorted(keys: &[Address]) -> Vec<Address> {
    let mut keys = keys.to_vec();
    keys.sort_unstable();
    keys
}

/// The accounts a subscription asks for by key: its filter named with
/// the subscription's number.
fn keys_of(r: &SubscribeRequest) -> Vec<String> {
    r.accounts
        .iter()
        .find(|(name, _)| keys_number(name.as_bytes()).is_some())
        .map(|(_, f)| f.account.clone())
        .unwrap_or_default()
}

/// The number a subscription's filter by key is named with.
fn number_of(r: &SubscribeRequest) -> Option<u64> {
    r.accounts
        .keys()
        .find_map(|name| keys_number(name.as_bytes()))
}

fn transaction(slot: u64) -> Vec<u8> {
    update(UpdateOneof::Transaction(SubscribeUpdateTransaction {
        transaction: Some(SubscribeUpdateTransactionInfo {
            signature: vec![5; 64],
            transaction: Some(Transaction {
                signatures: vec![vec![5; 64]],
                message: Some(Message {
                    header: Some(MessageHeader {
                        num_required_signatures: 1,
                        ..Default::default()
                    }),
                    account_keys: vec![key(9).to_bytes().to_vec(), key(6).to_bytes().to_vec()],
                    ..Default::default()
                }),
            }),
            meta: Some(TransactionStatusMeta::default()),
            index: 3,
            ..Default::default()
        }),
        slot,
        ..Default::default()
    }))
}

/// **A session read**, as the endpoint's version says it can: three
/// keys on a limit of two leave one out, listed; a server's
/// ping is answered by a client's with an id; an account over the
/// message limit is skipped, the session goes on, and the key is asked
/// again without it.
#[test]
fn a_session_reads_what_the_version_says_and_lists_what_it_leaves_out() {
    let version = "{\"version\":{\"proto\":\"made-up\"},\
                   \"extra\":{\"abilities\":{\"max_keys\":2,\"max_owner_filters\":4,\
                   \"max_message_bytes\":4096}}}";
    let block = update(UpdateOneof::BlockMeta(SubscribeUpdateBlockMeta {
        slot: 100,
        blockhash: key(8).to_string(),
        block_height: Some(BlockHeight { block_height: 90 }),
        ..Default::default()
    }));
    let served = recording(
        &dir("reads"),
        Some(version),
        vec![Session {
            frames: at(vec![
                slot(100, 99),
                account(3, 100, 10),
                transaction(100),
                block,
                ping(),
                account(4, 100, 5_000),
                slot(101, 100),
            ]),
            end: End::Open,
        }],
    );
    let rt = runtime();
    let double = rt
        .block_on(GrpcDouble::start(&served, Pace::Fast))
        .expect("serving");
    let feed = start(double.endpoint(), None, want(&[3, 4, 5]));
    assert_eq!(
        feed.abilities,
        Abilities {
            max_keys: 2,
            max_owner_filters: 4,
            max_message_bytes: 4096,
            ..protocol()
        }
    );
    feed.until("slot 101", |e| slots(e).contains(&101));
    // Asked again, without the account too large for a message.
    let began = Instant::now();
    while double.sent(0).len() < 3 && began.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(ms(5));
    }
    let report = feed.report();
    let (out, held) = feed.stop();
    assert_eq!(out, Ok(()));
    let events: Vec<Event> = held.into_iter().map(|(_, e)| e).collect();
    assert_eq!(
        events[0],
        Event::Opened(SessionOpened {
            session: 1,
            replays_from: None
        })
    );
    assert_eq!(
        events[1],
        Event::Slot(SlotSeen {
            slot: 100,
            parent: Some(99),
            status: SlotStatus::Processed
        })
    );
    let Event::Account(w) = &events[2] else {
        panic!("an account: {:?}", events[2])
    };
    assert_eq!(
        (w.key, w.slot, w.lamports, w.data.len()),
        (key(3), 100, 5, 10)
    );
    assert_eq!(w.order, WriteOrder::new(1, 9).expect("an order"));
    assert_eq!(w.cause, Some([4; 8]));
    let Event::Transaction(tx) = &events[3] else {
        panic!("a transaction: {:?}", events[3])
    };
    assert_eq!(
        (tx.slot, tx.index, tx.ok, tx.writable.clone()),
        (100, 3, true, vec![true, true])
    );
    assert!(
        matches!(&events[4], Event::Block(b) if b.height == 90 && b.blockhash == key(8).to_bytes())
    );
    assert_eq!(
        slots(&events[5..]),
        [101],
        "the account too large is skipped"
    );
    assert_eq!(events.last(), Some(&Event::Closed(Why::Stopped)));

    // The subscription, fitted: the clock-less keys in the router's
    // order, the first two; the third left out and listed.
    let sent = double.sent(0);
    let first = subscription(&sent[0]);
    assert_eq!(keys_of(&first), [key(3).to_string(), key(4).to_string()]);
    assert_eq!(first.accounts["owner0"].owner, [key(2).to_string()]);
    assert_eq!(
        first.transactions["programs"].account_include,
        [key(6).to_string()]
    );
    assert!(first.blocks_meta.contains_key("meta"));
    assert_eq!(number_of(&first), Some(1), "named with the want's number");
    assert_eq!(
        subscription(&sent[1]),
        SubscribeRequest {
            ping: Some(SubscribeRequestPing { id: 1 }),
            ..Default::default()
        },
        "the server's ping answered with an id"
    );
    let again = subscription(&sent[2]);
    assert_eq!(sent.len(), 3, "a subscription costs no other command");
    assert_eq!(keys_of(&again), [key(3).to_string(), key(5).to_string()]);
    assert_eq!(report.too_large, [key(4)]);
    assert_eq!(report.left_out, Vec::<Address>::new(), "room once it went");
    assert_eq!(report.sessions, 1);
}

/// **Keys over the limit through a session**: 1,500 keys on the baseline's 1,000.
#[test]
fn keys_over_the_limit_are_left_out_listed_and_warned_of() {
    let served = recording(
        &dir("keys"),
        Some("{\"version\":\"made-up\"}"),
        vec![Session {
            frames: at(vec![slot(100, 99)]),
            end: End::Open,
        }],
    );
    let rt = runtime();
    let double = rt
        .block_on(GrpcDouble::start(&served, Pace::Fast))
        .expect("serving");
    let keys: Vec<Address> = (0..1_500u32)
        .map(|i| {
            let mut b = [3; 32];
            b[..4].copy_from_slice(&i.to_le_bytes());
            Address::new_from_array(b)
        })
        .collect();
    let feed = start(
        double.endpoint(),
        None,
        Want {
            keys: keys.clone(),
            ..Want::default()
        },
    );
    feed.until("slot 100", |e| slots(e).contains(&100));
    let report = feed.report();
    let took = feed.want.took();
    let _ = feed.stop();
    let first = subscription(&double.sent(0)[0]);
    assert_eq!(keys_of(&first).len(), 1_000);
    // The router is told the keys the provider was asked for, and no
    // other: those left out are followed by nobody.
    assert_eq!(took.version, 1);
    assert_eq!(took.keys, sorted(&keys[..1_000]));
    let mut asked_for = keys_of(&first);
    asked_for.sort_unstable();
    let mut said: Vec<String> = took.keys.iter().map(Address::to_string).collect();
    said.sort_unstable();
    assert_eq!(said, asked_for);
    assert_eq!(report.keys, 1_000);
    assert_eq!(report.left_out, keys[1_000..]);
    assert_eq!(report.warnings(), ["keys_left_out"]);
}

/// **A session silent ends**, though the server pings on: no slot for
/// the time the rule says, and it is over; the next session's first slot
/// says the hole from the head.
#[test]
fn a_silent_session_ends_though_pings_come_and_its_hole_is_said() {
    let mut frames = vec![(0, slot(100, 99)), (10_000, slot(101, 100))];
    frames.extend((1..=8).map(|i| (10_000 + i * 100_000, ping())));
    let served = recording(
        &dir("silent"),
        None,
        vec![
            Session {
                frames,
                end: End::Open,
            },
            Session {
                frames: at(vec![slot(105, 104)]),
                end: End::Open,
            },
        ],
    );
    let rt = runtime();
    let pace = Pace::Recorded {
        speed: NonZeroU32::new(1).expect("one"),
    };
    let double = rt
        .block_on(GrpcDouble::start(&served, pace))
        .expect("serving");
    let feed = start(double.endpoint(), Some(protocol()), want(&[3]));
    feed.until("slot 105", |e| slots(e).contains(&105));
    let (_, held) = feed.stop();
    let when = |f: &dyn Fn(&Event) -> bool| {
        held.iter()
            .find(|(_, e)| f(e))
            .map(|(t, _)| *t)
            .expect("pushed")
    };
    let last_slot = when(&|e| matches!(e, Event::Slot(s) if s.slot == 101));
    let silent = when(&|e| *e == Event::Closed(Why::Silent));
    let quiet = silent.duration_since(last_slot);
    assert!(
        quiet >= ms(300) && quiet < ms(600),
        "ended {quiet:?} after its last slot"
    );
    // The server pinged on, and was answered, while no slot came.
    let answered = double.sent(0).len() - 1;
    assert!(answered >= 2, "{answered} pings answered");
    let events: Vec<Event> = held.into_iter().map(|(_, e)| e).collect();
    assert_eq!(
        gaps(&events),
        [Gap {
            last: 101,
            resume: 105,
            cause: GapCause::Detached
        }]
    );
    let opened = events
        .iter()
        .position(|e| matches!(e, Event::Opened(o) if o.session == 2))
        .expect("a second session");
    assert!(
        matches!(events[opened + 1], Event::Gap(_)),
        "said at its first slot"
    );
}

/// **A detach is said when it happens**, not at the next session: the
/// provider ends the stream with an error, and `Closed` comes then.
#[test]
fn a_detach_is_said_when_it_happens() {
    let served = recording(
        &dir("detach"),
        None,
        vec![
            Session {
                frames: at(vec![slot(100, 99), slot(101, 100), slot(102, 101)]),
                end: End::Provider(14, 200_000),
            },
            Session {
                frames: at(vec![account(3, 110, 4), slot(110, 109)]),
                end: End::Open,
            },
        ],
    );
    let rt = runtime();
    let pace = Pace::Recorded {
        speed: NonZeroU32::new(1).expect("one"),
    };
    let double = rt
        .block_on(GrpcDouble::start(&served, pace))
        .expect("serving");
    let feed = start(double.endpoint(), Some(protocol()), want(&[3]));
    feed.until("slot 110", |e| slots(e).contains(&110));
    let (_, held) = feed.stop();
    let when = |f: &dyn Fn(&Event) -> bool| {
        held.iter()
            .find(|(_, e)| f(e))
            .map(|(t, _)| *t)
            .expect("pushed")
    };
    // The stream ends 200 ms after its frames: said then, and the next
    // session comes a backoff later.
    let last_slot = when(&|e| matches!(e, Event::Slot(s) if s.slot == 102));
    let broken = when(&|e| *e == Event::Closed(Why::Broken));
    let next = when(&|e| matches!(e, Event::Opened(o) if o.session == 2));
    let after = broken.duration_since(last_slot);
    assert!(
        after >= ms(100) && after < ms(400),
        "said {after:?} after the last slot"
    );
    assert!(next >= broken + ms(40), "said before the next session");
    let events: Vec<Event> = held.iter().map(|(_, e)| e.clone()).collect();
    let second = events
        .iter()
        .position(|e| matches!(e, Event::Opened(o) if o.session == 2));
    let second = second.expect("a second session");
    // The hole, at the first event of the next session: an account.
    assert_eq!(
        events[second + 1],
        Event::Gap(Gap {
            last: 102,
            resume: 110,
            cause: GapCause::Detached
        })
    );
    assert!(matches!(&events[second + 2], Event::Account(w) if w.slot == 110));
}

/// **A missing parent is a gap, a skipped slot none**: 105 withheld, 108
/// skipped by its leader. The hole is the one a played provider makes by
/// withholding 105.
#[test]
fn a_missing_parent_is_a_gap_and_a_skipped_slot_none() {
    let mut frames: Vec<Vec<u8>> = (100..=104).map(|n| slot(n, n - 1)).collect();
    frames.extend([
        slot(106, 105),
        slot(107, 106),
        slot(109, 107),
        slot(110, 109),
    ]);
    let served = recording(
        &dir("parents"),
        None,
        vec![Session {
            frames: at(frames),
            end: End::Open,
        }],
    );
    let rt = runtime();
    let double = rt
        .block_on(GrpcDouble::start(&served, Pace::Fast))
        .expect("serving");
    let feed = start(double.endpoint(), Some(protocol()), want(&[3]));
    feed.until("slot 110", |e| slots(e).contains(&110));
    let (_, held) = feed.stop();
    let events: Vec<Event> = held.into_iter().map(|(_, e)| e).collect();
    let withheld = Fault::Withhold {
        first: 105,
        last: 105,
        notice: false,
    };
    assert_eq!(gaps(&events), [withheld.gap().expect("a gap")]);
    assert_eq!(
        slots(&events),
        [100, 101, 102, 103, 104, 106, 107, 109, 110]
    );
}

/// The number of keys each subscription the double was sent asked for.
fn asked(double: &GrpcDouble) -> Vec<usize> {
    (0..double.subscriptions())
        .map(|n| keys_of(&subscription(&double.sent(n)[0])).len())
        .collect()
}

/// Waits until the feed's report says `done`, the feed running all along.
fn until_report(feed: &Running, what: &str, done: impl Fn(&Report) -> bool) {
    let began = Instant::now();
    while !done(&feed.report()) {
        assert!(!feed.thread.is_finished(), "{what}: the feed stopped");
        assert!(
            began.elapsed() < Duration::from_secs(10),
            "{what}: never; {:?}",
            feed.report()
        );
        std::thread::sleep(ms(5));
    }
}

/// **A refused subscription is halved once, then asked again as it is**:
/// refused, it is halved; the halved one refused too, the feed is red
/// `feed_refused` with the provider's words and asks it again after each
/// wait, never narrower; a session that holds clears the red. The feed
/// never stops on a refusal.
#[test]
fn a_refused_subscription_is_halved_once_then_asked_again_until_a_session_holds() {
    let refused = || Session {
        frames: Vec::new(),
        end: End::Provider(3, 200_000),
    };
    let held = Session {
        frames: (0..8)
            .map(|i| (i * 50_000, slot(100 + i, 99 + i)))
            .collect(),
        end: End::Open,
    };
    let served = recording(
        &dir("refused"),
        None,
        vec![refused(), refused(), refused(), held],
    );
    let rt = runtime();
    let double = rt
        .block_on(GrpcDouble::start(&served, paced()))
        .expect("serving");
    let feed = start(
        double.endpoint(),
        Some(protocol()),
        want(&[1, 3, 4, 5, 7, 8, 9, 10]),
    );
    until_report(&feed, "red", |r| r.refused);
    let red = feed.report();
    assert_eq!(
        red.warnings(),
        ["keys_left_out", "subscription_narrowed", "feed_refused"]
    );
    assert_eq!(red.refused_why.as_deref(), Some("made-up"));
    feed.until("slot 107", |e| slots(e).contains(&107));
    until_report(&feed, "green once a session held", |r| !r.refused);
    let report = feed.report();
    let (out, held) = feed.stop();
    assert!(out.is_ok(), "{out:?}");
    assert_eq!(asked(&double), [8, 4, 4, 4], "halved once, then as it is");
    let first = keys_of(&subscription(&double.sent(0)[0]));
    let second = keys_of(&subscription(&double.sent(1)[0]));
    assert_eq!(second, first[..4], "halved, by rank");
    let left: Vec<String> = report.left_out.iter().map(Address::to_string).collect();
    assert_eq!(left, first[4..]);
    assert_eq!(
        report.warnings(),
        ["keys_left_out", "subscription_narrowed"]
    );
    assert_eq!(report.refused_why, None);
    let closed: Vec<Event> = held
        .into_iter()
        .map(|(_, e)| e)
        .filter(|e| matches!(e, Event::Closed(w) if *w != Why::Stopped))
        .collect();
    assert_eq!(closed, vec![Event::Closed(Why::Refused); 3]);
}

/// **A reader closed as too slow is asked again as it was**: a provider
/// that closes the stream with `RESOURCE_EXHAUSTED` because its reader
/// drained too slowly ("client too slow: N updates dropped from send
/// queue") refused nothing that was asked. Two such closes within the wait
/// that keeps a session were a narrowing and then the end of the feed;
/// they are now two sessions ended, the same subscription asked again.
#[test]
fn a_reader_closed_as_too_slow_is_asked_again_as_it_was() {
    let slow = |words: &'static str| Session {
        frames: at(vec![slot(90, 89)]),
        end: End::Said(8, 100_000, words),
    };
    let last = Session {
        frames: at(vec![slot(200, 199)]),
        end: End::Open,
    };
    let served = recording(
        &dir("slow-reader"),
        None,
        vec![
            slow("client too slow: 8627 updates dropped from send queue"),
            slow("client too slow: send queue over this plan's byte budget"),
            last,
        ],
    );
    let rt = runtime();
    let double = rt
        .block_on(GrpcDouble::start(&served, paced()))
        .expect("serving");
    let feed = start(
        double.endpoint(),
        Some(protocol()),
        want(&[1, 3, 4, 5, 7, 8, 9, 10]),
    );
    feed.until("slot 200", |e| slots(e).contains(&200));
    let report = feed.report();
    let (out, held) = feed.stop();
    assert!(out.is_ok(), "{out:?}");
    assert_eq!(asked(&double), [8, 8, 8], "never narrowed");
    assert!(!report.narrowed && !report.refused, "{report:?}");
    assert!(report.warnings().is_empty(), "{:?}", report.warnings());
    let closed: Vec<Event> = held
        .into_iter()
        .map(|(_, e)| e)
        .filter(|e| matches!(e, Event::Closed(w) if *w != Why::Stopped))
        .collect();
    assert_eq!(closed, vec![Event::Closed(Why::Ended); 2]);
}

/// A provider that closes a stream whose client answers no ping: slots
/// every 50 ms, so the stream is never quiet; a ping every 200 ms; a
/// stream that answered none 600 ms after one is closed.
#[derive(Clone)]
struct Strict {
    answered: Arc<AtomicU64>,
    closed: Arc<AtomicBool>,
}

impl NamedService for Strict {
    const NAME: &'static str = "geyser.Geyser";
}

struct Stream(Strict);

impl StreamingService<Bytes> for Stream {
    type Response = Bytes;
    type ResponseStream = ReceiverStream<Result<Bytes, Status>>;
    type Future = BoxFuture<tonic::Response<Self::ResponseStream>, Status>;

    fn call(&mut self, request: tonic::Request<Streaming<Bytes>>) -> Self::Future {
        let strict = self.0.clone();
        let mut asked = request.into_inner();
        let heard = Arc::new(AtomicBool::new(true));
        {
            let (heard, answered) = (heard.clone(), strict.answered.clone());
            tokio::spawn(async move {
                while let Ok(Some(m)) = asked.message().await {
                    if SubscribeRequest::decode(m.as_ref()).is_ok_and(|r| r.ping.is_some()) {
                        answered.fetch_add(1, Ordering::Relaxed);
                        heard.store(true, Ordering::Relaxed);
                    }
                }
            });
        }
        let (tx, rx) = tokio::sync::mpsc::channel(64);
        tokio::spawn(async move {
            let mut n = 1_000;
            let mut pinged: Option<Instant> = None;
            loop {
                tokio::time::sleep(ms(50)).await;
                n += 1;
                if tx.send(Ok(Bytes::from(slot(n, n - 1)))).await.is_err() {
                    return;
                }
                if let Some(at) = pinged {
                    if !heard.load(Ordering::Relaxed) && at.elapsed() >= ms(600) {
                        strict.closed.store(true, Ordering::Relaxed);
                        let _ = tx.send(Err(Status::unavailable("no ping heard"))).await;
                        return;
                    }
                }
                if n % 4 == 0 {
                    heard.store(false, Ordering::Relaxed);
                    pinged = Some(Instant::now());
                    if tx.send(Ok(Bytes::from(ping()))).await.is_err() {
                        return;
                    }
                }
            }
        });
        Box::pin(async move { Ok(tonic::Response::new(ReceiverStream::new(rx))) })
    }
}

impl<B> Service<http::Request<B>> for Strict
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
        let strict = self.clone();
        let path = req.uri().path().to_string();
        Box::pin(async move {
            let mut grpc = tonic::server::Grpc::new(Raw);
            Ok(if path == SUBSCRIBE {
                grpc.streaming(Stream(strict), req).await
            } else {
                http::Response::new(tonic::body::Body::empty())
            })
        })
    }
}

/// a server's ping never answered loses the session to a
/// provider that closes a stream whose client is not heard. Answered,
/// the session is kept for many of its windows.
#[test]
fn a_provider_that_wants_its_pings_answered_keeps_the_session() {
    let rt = runtime();
    let strict = Strict {
        answered: Arc::default(),
        closed: Arc::default(),
    };
    let listener = rt
        .block_on(TcpListener::bind("127.0.0.1:0"))
        .expect("a port");
    let addr = listener.local_addr().expect("its address");
    {
        let strict = strict.clone();
        rt.spawn(async move {
            Server::builder()
                .add_service(strict)
                .serve_with_incoming(TcpIncoming::from(listener))
                .await
        });
    }
    let feed = start(format!("http://{addr}"), Some(protocol()), want(&[3]));
    std::thread::sleep(Duration::from_millis(2_500));
    let (_, held) = feed.stop();
    let events: Vec<Event> = held.into_iter().map(|(_, e)| e).collect();
    let opened = events
        .iter()
        .filter(|e| matches!(e, Event::Opened(_)))
        .count();
    let closed: Vec<&Event> = events
        .iter()
        .filter(|e| matches!(e, Event::Closed(w) if *w != Why::Stopped))
        .collect();
    assert!(
        !strict.closed.load(Ordering::Relaxed),
        "the provider closed it"
    );
    assert_eq!((opened, closed.len()), (1, 0), "{closed:?}");
    assert!(strict.answered.load(Ordering::Relaxed) >= 8);
    assert!(slots(&events).len() >= 40);
}

/// The keys of each subscription a provider read, and how many it had
/// applied when it read it.
type Subscriptions = Vec<(Vec<String>, u64)>;

/// A provider that reads each subscription it is sent and applies it
/// `late` after: from then on the account it writes every 50 ms, with a
/// slot, carries the name of that subscription's filter by key, and
/// until then the name of the one before. It answers no ping and sends
/// none.
#[derive(Clone)]
struct Answering {
    late: Duration,
    read: Arc<Mutex<Subscriptions>>,
    applied: Arc<AtomicU64>,
    /// The name its updates carry now, and what the client sent that was
    /// no subscription.
    name: Arc<Mutex<Option<String>>>,
    others: Arc<AtomicU64>,
}

impl NamedService for Answering {
    const NAME: &'static str = "geyser.Geyser";
}

struct Answers(Answering);

impl StreamingService<Bytes> for Answers {
    type Response = Bytes;
    type ResponseStream = ReceiverStream<Result<Bytes, Status>>;
    type Future = BoxFuture<tonic::Response<Self::ResponseStream>, Status>;

    fn call(&mut self, request: tonic::Request<Streaming<Bytes>>) -> Self::Future {
        let me = self.0.clone();
        let mut asked = request.into_inner();
        let (tx, rx) = tokio::sync::mpsc::channel(64);
        {
            let me = me.clone();
            tokio::spawn(async move {
                while let Ok(Some(m)) = asked.message().await {
                    let Ok(r) = SubscribeRequest::decode(m.as_ref()) else {
                        continue;
                    };
                    let name = r
                        .accounts
                        .keys()
                        .find(|name| keys_number(name.as_bytes()).is_some())
                        .cloned();
                    let Some(name) = name else {
                        me.others.fetch_add(1, Ordering::SeqCst);
                        continue;
                    };
                    let applied = me.applied.load(Ordering::SeqCst);
                    me.read.lock().unwrap().push((keys_of(&r), applied));
                    tokio::time::sleep(me.late).await;
                    me.applied.fetch_add(1, Ordering::SeqCst);
                    *me.name.lock().unwrap() = Some(name);
                }
            });
        }
        tokio::spawn(async move {
            let mut n = 1_000;
            loop {
                tokio::time::sleep(ms(50)).await;
                n += 1;
                let name = me.name.lock().unwrap().clone();
                if let Some(name) = name {
                    let written = SubscribeUpdate {
                        filters: vec!["made-up".to_string(), name],
                        update_oneof: Some(UpdateOneof::Account(SubscribeUpdateAccount {
                            account: Some(SubscribeUpdateAccountInfo {
                                pubkey: key(6).to_bytes().to_vec(),
                                lamports: 5,
                                owner: key(2).to_bytes().to_vec(),
                                data: vec![7; 8],
                                ..Default::default()
                            }),
                            slot: n,
                            ..Default::default()
                        })),
                        ..Default::default()
                    };
                    if tx
                        .send(Ok(Bytes::from(written.encode_to_vec())))
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
                if tx.send(Ok(Bytes::from(slot(n, n - 1)))).await.is_err() {
                    return;
                }
            }
        });
        Box::pin(async move { Ok(tonic::Response::new(ReceiverStream::new(rx))) })
    }
}

impl<B> Service<http::Request<B>> for Answering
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
        let me = self.clone();
        let path = req.uri().path().to_string();
        Box::pin(async move {
            let mut grpc = tonic::server::Grpc::new(Raw);
            Ok(if path == SUBSCRIBE {
                grpc.streaming(Answers(me), req).await
            } else {
                http::Response::new(tonic::body::Body::empty())
            })
        })
    }
}

/// **The feed says what it took, and when its provider applied it, at
/// the cost of no command**: the keys of each subscription it sends,
/// after its ranking and the provider's limit, are in the want's cell
/// as it sends them, not answered; they are answered by the first
/// account update that carries the name of that subscription's filter
/// by key, which a provider writes only once it applied it. A changed
/// want is said again the same way, with its own number: the updates
/// the provider goes on making by the subscription before answer
/// nothing of it. The feed sends its subscriptions and nothing else.
#[test]
fn the_feed_says_what_it_took_and_that_its_provider_answered_after_it() {
    let rt = runtime();
    let server = Answering {
        late: ms(400),
        read: Arc::default(),
        applied: Arc::default(),
        name: Arc::default(),
        others: Arc::default(),
    };
    let listener = rt
        .block_on(TcpListener::bind("127.0.0.1:0"))
        .expect("a port");
    let addr = listener.local_addr().expect("its address");
    {
        let server = server.clone();
        rt.spawn(async move {
            Server::builder()
                .add_service(server)
                .serve_with_incoming(TcpIncoming::from(listener))
                .await
        });
    }
    let two = Abilities {
        max_keys: 2,
        ..protocol()
    };
    // Three keys asked, the last a program's: ranked first, and one of
    // the two others is left out.
    let feed = start(format!("http://{addr}"), Some(two), want(&[4, 3, 6]));
    let said = |version: u64, heard: Heard| {
        let began = Instant::now();
        loop {
            let took = feed.want.took();
            if took.version == version && took.heard == heard {
                return took;
            }
            assert!(
                began.elapsed() < Duration::from_secs(10),
                "never said {version} {heard:?}: {took:?}"
            );
            std::thread::sleep(ms(2));
        }
    };
    let first = said(1, Heard::Sent);
    assert_eq!(first.keys, sorted(&[key(6), key(4)]));
    assert_eq!(server.applied.load(Ordering::SeqCst), 0, "said before");
    let answered = said(1, Heard::Answered);
    assert_eq!(answered.keys, first.keys);
    assert_eq!(server.applied.load(Ordering::SeqCst), 1);

    feed.want.set(want(&[3, 4, 6]));
    let second = said(2, Heard::Sent);
    assert_eq!(second.keys, sorted(&[key(6), key(3)]));
    // The provider goes on writing by the first subscription for 400 ms:
    // six updates or more that name its filter, and answer nothing.
    std::thread::sleep(ms(300));
    assert_eq!(server.applied.load(Ordering::SeqCst), 1, "not applied yet");
    assert_eq!(
        feed.want.took().heard,
        Heard::Sent,
        "an older filter's word"
    );
    said(2, Heard::Answered);
    assert_eq!(server.applied.load(Ordering::SeqCst), 2);
    let _ = feed.stop();
    assert_eq!(
        server.others.load(Ordering::SeqCst),
        0,
        "the feed sent a command that is no subscription"
    );
    // The provider read each subscription before it wrote by it, with
    // the keys the feed said.
    let read = server.read.lock().unwrap().clone();
    let text = |keys: &[Address]| -> Vec<String> { keys.iter().map(Address::to_string).collect() };
    assert_eq!(
        read,
        [(text(&[key(6), key(4)]), 0), (text(&[key(6), key(3)]), 1)]
    );
}

/// **A changed want is asked again on the same stream**, once the rule's
/// wait has passed since its first change.
#[test]
fn a_changed_want_is_asked_again_on_the_same_stream() {
    let frames: Vec<(u64, Vec<u8>)> = (0..40)
        .map(|i| (i * 50_000, slot(100 + i, 99 + i)))
        .collect();
    let served = recording(
        &dir("want"),
        None,
        vec![Session {
            frames,
            end: End::Open,
        }],
    );
    let rt = runtime();
    let pace = Pace::Recorded {
        speed: NonZeroU32::new(1).expect("one"),
    };
    let double = rt
        .block_on(GrpcDouble::start(&served, pace))
        .expect("serving");
    let feed = start(double.endpoint(), Some(protocol()), want(&[3]));
    feed.until("slot 102", |e| slots(e).contains(&102));
    feed.want.set(want(&[3, 4]));
    let changed = Instant::now();
    std::thread::sleep(ms(100));
    feed.want.set(want(&[3, 4, 5]));
    std::thread::sleep(ms(50));
    assert_eq!(double.sent(0).len(), 1, "not yet: {:?}", changed.elapsed());
    feed.until("slot 115", |e| slots(e).contains(&115));
    let (_, held) = feed.stop();
    let sent = double.sent(0);
    assert_eq!(sent.len(), 2, "one request again, of the last want");
    assert_eq!(
        keys_of(&subscription(&sent[1])),
        [key(3).to_string(), key(4).to_string(), key(5).to_string()]
    );
    assert_eq!(double.subscriptions(), 1, "on the same stream");
    let opened = held
        .iter()
        .filter(|(_, e)| matches!(e, Event::Opened(_)))
        .count();
    assert_eq!(opened, 1);
}

fn paced() -> Pace {
    Pace::Recorded {
        speed: NonZeroU32::new(1).expect("one"),
    }
}

/// **A hole is said past the statuses that lag**: a session sees 100
/// and 101 processed and breaks; the next begins with the confirmations of 101 and 102 and the meta of 102's
/// block, then an account at 103. 102 was processed while no session was
/// open, and the hole from 101 is said at 103.
#[test]
fn a_hole_is_said_past_the_statuses_that_lag() {
    let served = recording(
        &dir("lagging"),
        None,
        vec![
            Session {
                frames: at(vec![slot(100, 99), slot(101, 100)]),
                end: End::Provider(14, 100_000),
            },
            Session {
                frames: at(vec![
                    status(101, 100, SlotStatus::Confirmed),
                    status(102, 101, SlotStatus::Confirmed),
                    update(UpdateOneof::BlockMeta(SubscribeUpdateBlockMeta {
                        slot: 102,
                        blockhash: key(8).to_string(),
                        block_height: Some(BlockHeight { block_height: 92 }),
                        ..Default::default()
                    })),
                    account(3, 103, 4),
                    slot(103, 102),
                ]),
                end: End::Open,
            },
        ],
    );
    let rt = runtime();
    let double = rt
        .block_on(GrpcDouble::start(&served, paced()))
        .expect("serving");
    let feed = start(double.endpoint(), Some(protocol()), want(&[3]));
    feed.until("slot 103", |e| slots(e).contains(&103));
    let (_, held) = feed.stop();
    let events: Vec<Event> = held.into_iter().map(|(_, e)| e).collect();
    assert_eq!(
        gaps(&events),
        [Gap {
            last: 101,
            resume: 103,
            cause: GapCause::Detached
        }]
    );
}

/// **A gap the router never took is lost with the session**: 102 never
/// comes and 103 names it; the router
/// takes nothing of that gap, the session is cut, and the hole the next
/// session says starts at 101, not at the head the lane had moved to.
#[test]
fn a_gap_the_router_never_took_is_in_the_hole_of_the_cut() {
    let served = recording(
        &dir("cut"),
        None,
        vec![
            Session {
                frames: at(vec![slot(100, 99), slot(101, 100), slot(103, 102)]),
                end: End::Open,
            },
            Session {
                frames: at(vec![slot(120, 119)]),
                end: End::Open,
            },
        ],
    );
    let rt = runtime();
    let double = rt
        .block_on(GrpcDouble::start(&served, Pace::Fast))
        .expect("serving");
    let refuses: fn(&Event) -> bool =
        |e| matches!(e, Event::Gap(g) if g.cause == GapCause::ParentMissing);
    let sink = Timed(Arc::default(), Some(refuses));
    let feed = start_into(double.endpoint(), Some(protocol()), want(&[3]), sink);
    feed.until("slot 120", |e| slots(e).contains(&120));
    let (_, held) = feed.stop();
    let events: Vec<Event> = held.into_iter().map(|(_, e)| e).collect();
    let cut = events
        .iter()
        .position(|e| *e == Event::Closed(Why::Cut))
        .expect("the session cut");
    assert_eq!(slots(&events[..cut]), [100, 101]);
    assert_eq!(
        gaps(&events),
        [Gap {
            last: 101,
            resume: 120,
            cause: GapCause::Overflow
        }]
    );
}

/// **An account a session began with, never taken, begins no hole** (red:
/// from 39, everything held read again): the hole of the cut starts at the
/// head. One written once the session had begun may be all that is told of
/// that write: the hole starts below it.
#[test]
fn an_account_a_session_began_with_begins_no_hole_of_a_cut() {
    for (written, last) in [(40, 101), (101, 100)] {
        let state = update(UpdateOneof::Account(SubscribeUpdateAccount {
            account: Some(SubscribeUpdateAccountInfo {
                pubkey: key(1).to_bytes().to_vec(),
                owner: key(2).to_bytes().to_vec(),
                ..Default::default()
            }),
            slot: written,
            is_startup: true,
            ..Default::default()
        }));
        let served = recording(
            &dir(&format!("cut-startup-{written}")),
            None,
            vec![
                Session {
                    frames: at(vec![slot(100, 99), slot(101, 100), state]),
                    end: End::Open,
                },
                Session {
                    frames: at(vec![slot(120, 119)]),
                    end: End::Open,
                },
            ],
        );
        let rt = runtime();
        let double = rt
            .block_on(GrpcDouble::start(&served, Pace::Fast))
            .expect("serving");
        let refuses: fn(&Event) -> bool = |e| matches!(e, Event::Account(_));
        let sink = Timed(Arc::default(), Some(refuses));
        let feed = start_into(double.endpoint(), Some(protocol()), want(&[3]), sink);
        feed.until("slot 120", |e| slots(e).contains(&120));
        let (_, held) = feed.stop();
        let events: Vec<Event> = held.into_iter().map(|(_, e)| e).collect();
        assert_eq!(
            gaps(&events),
            [Gap {
                last,
                resume: 120,
                cause: GapCause::Overflow
            }],
            "written at {written}"
        );
    }
}

/// **A refusal after a session that held halves again**: a session that
/// held 10 s (here the tests' time) after the first refusal makes the next
/// refusal one to halve again; the halved request refused again is asked
/// again as it is, not narrower, and the feed goes on.
#[test]
fn a_refusal_after_a_session_that_held_halves_again() {
    let refused = || Session {
        frames: Vec::new(),
        end: End::Provider(3, 100_000),
    };
    let held = Session {
        frames: (0..8)
            .map(|i| (i * 50_000, slot(100 + i, 99 + i)))
            .collect(),
        end: End::Provider(3, 450_000),
    };
    let last = Session {
        frames: at(vec![slot(200, 199)]),
        end: End::Open,
    };
    let served = recording(
        &dir("refused-again"),
        None,
        vec![refused(), held, refused(), refused(), last],
    );
    let rt = runtime();
    let double = rt
        .block_on(GrpcDouble::start(&served, paced()))
        .expect("serving");
    let feed = start(
        double.endpoint(),
        Some(protocol()),
        want(&[1, 3, 4, 5, 7, 8, 9, 10]),
    );
    feed.until("slot 200", |e| slots(e).contains(&200));
    let (out, _) = feed.stop();
    assert!(out.is_ok(), "{out:?}");
    assert_eq!(asked(&double), [8, 4, 2, 2, 2]);
}

/// **The wait is the first again after a session that gave slots long
/// enough**: two sessions end at once (waits of 50 and 100 ms), a third
/// gives slots for 350 ms, and the wait after it is 50 ms, not 200.
#[test]
fn the_wait_is_the_first_again_after_a_session_that_held() {
    let short = || Session {
        frames: at(vec![slot(90, 89)]),
        end: End::Provider(14, 0),
    };
    let held = Session {
        frames: (0..8)
            .map(|i| (i * 50_000, slot(100 + i, 99 + i)))
            .collect(),
        end: End::Provider(14, 380_000),
    };
    let last = Session {
        frames: at(vec![slot(200, 199)]),
        end: End::Open,
    };
    let served = recording(&dir("kept"), None, vec![short(), short(), held, last]);
    let rt = runtime();
    let double = rt
        .block_on(GrpcDouble::start(&served, paced()))
        .expect("serving");
    let feed = start(double.endpoint(), Some(protocol()), want(&[3]));
    feed.until("slot 200", |e| slots(e).contains(&200));
    let (_, held) = feed.stop();
    let closed: Vec<Instant> = held
        .iter()
        .filter(|(_, e)| *e == Event::Closed(Why::Broken))
        .map(|(t, _)| *t)
        .collect();
    let opened: Vec<Instant> = held
        .iter()
        .filter(|(_, e)| matches!(e, Event::Opened(_)))
        .map(|(t, _)| *t)
        .collect();
    assert_eq!((closed.len(), opened.len()), (3, 4));
    let waits: Vec<Duration> = (0..3).map(|i| opened[i + 1] - closed[i]).collect();
    assert!(waits[1] >= ms(100), "the second wait doubled: {waits:?}");
    assert!(waits[2] < ms(150), "the first again: {waits:?}");
}

/// **A version's answer is at most 1 MiB**: a longer one is no version,
/// and the endpoint has the baseline.
#[test]
fn a_version_over_a_mebibyte_is_no_version() {
    let long = format!(
        "{{\"version\":\"made-up\",\"pad\":\"{}\"}}",
        "x".repeat(2 << 20)
    );
    let served = recording(
        &dir("long-version"),
        Some(&long),
        vec![Session {
            frames: at(vec![slot(100, 99)]),
            end: End::Open,
        }],
    );
    let rt = runtime();
    let double = rt
        .block_on(GrpcDouble::start(&served, Pace::Fast))
        .expect("serving");
    let feed = Yellowstone::connect(Settings::new(double.endpoint())).expect("a feed");
    assert_eq!(feed.abilities(), Abilities::baseline());
    let short = recording(
        &dir("short-version"),
        Some("{\"version\":\"made-up\"}"),
        Vec::new(),
    );
    let double = rt
        .block_on(GrpcDouble::start(&short, Pace::Fast))
        .expect("serving");
    let feed = Yellowstone::connect(Settings::new(double.endpoint())).expect("a feed");
    assert_eq!(feed.abilities(), protocol());
}
