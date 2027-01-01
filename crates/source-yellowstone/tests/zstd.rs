//! **A subscription asked for compressed**: what it brings is what it
//! brings uncompressed, its limit on what each message opens into; and the
//! endpoint is asked for it on the subscription alone, and only where the
//! setting says so.

use std::io::Cursor;
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dad_source::{Event, Feed, OwnerFilter, Pushed, Sink, Stop, Want, WantCell};
use dad_source_yellowstone::proto::Out;
use dad_source_yellowstone::update::account_key;
use dad_source_yellowstone::{Frames, Piece, Settings, Yellowstone};
use dad_venue::Address;

fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

fn update(f: impl FnOnce(&mut Out)) -> Vec<u8> {
    let mut out = Out::new();
    out.bytes(1, b"a filter");
    f(&mut out);
    out.buf
}

fn account(of: u8, data: &[u8]) -> Vec<u8> {
    update(|u| {
        u.message(2, |a| {
            a.message(1, |i| {
                i.bytes(1, key(of).as_ref());
                i.varint(2, 5_000);
                i.bytes(3, key(2).as_ref());
                i.varint(5, 7);
                i.bytes(6, data);
                i.varint(7, 42);
            });
            a.varint(2, 300);
        })
    })
}

fn slot(n: u64) -> Vec<u8> {
    update(|u| u.message(3, |s| s.varint(1, n)))
}

/// Bytes that do not compress.
fn noise(len: usize) -> Vec<u8> {
    let mut x = 0x9e37_79b9_7f4a_7c15_u64;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x.to_le_bytes()[0]
        })
        .collect()
}

fn framed(compressed: bool, message: &[u8]) -> Vec<u8> {
    let mut out = vec![u8::from(compressed)];
    out.extend((message.len() as u32).to_be_bytes());
    out.extend(message);
    out
}

/// Compressed in one go, its length said.
fn packed(message: &[u8]) -> Vec<u8> {
    framed(true, &zstd::bulk::compress(message, 3).expect("compressed"))
}

/// Compressed as a stream, its length not said.
fn streamed(message: &[u8]) -> Vec<u8> {
    framed(true, &zstd::encode_all(message, 3).expect("compressed"))
}

#[derive(Debug, PartialEq, Eq)]
enum Owned {
    Whole(Vec<u8>),
    Over(Vec<u8>),
    Compressed,
}

fn pieces(frames: &mut Frames, chunks: &[&[u8]]) -> Vec<Owned> {
    let mut out = Vec::new();
    for chunk in chunks {
        frames.split(chunk, &mut |p| {
            out.push(match p {
                Piece::Whole(b) => Owned::Whole(b.to_vec()),
                Piece::Over(b) => Owned::Over(b.to_vec()),
                Piece::Compressed => Owned::Compressed,
            })
        });
    }
    out
}

/// **The same messages, compressed or not, however the bytes are cut**:
/// one under the limit whole, one over it by its first bytes, whether it
/// says its length or not.
#[test]
fn a_compressed_stream_gives_the_messages_of_a_plain_one() {
    let most = 4_096;
    let small = slot(9);
    let big = account(1, &[7; 3_000]);
    let over = account(3, &[0; 90_000]);
    let mut bytes = framed(false, &small);
    let mut wanted = vec![Owned::Whole(small)];
    for pack in [packed, streamed] {
        bytes.extend(pack(&big));
        bytes.extend(pack(&over));
        bytes.extend(pack(&[]));
        wanted.push(Owned::Whole(big.clone()));
        wanted.push(Owned::Over(over[..4_096].to_vec()));
        wanted.push(Owned::Whole(Vec::new()));
    }
    let zstd = || Frames::zstd(most).expect("a decompressor");
    assert_eq!(pieces(&mut zstd(), &[&bytes]), wanted);
    for cut in 0..=bytes.len() {
        let (a, b) = bytes.split_at(cut);
        assert_eq!(pieces(&mut zstd(), &[a, b]), wanted, "cut at {cut}");
    }
    let each: Vec<&[u8]> = bytes.chunks(1).collect();
    assert_eq!(pieces(&mut zstd(), &each), wanted);
}

/// A message of the limit's length to the byte is whole, and a byte more
/// is over.
#[test]
fn the_limit_is_on_what_a_message_opens_into() {
    for pack in [packed, streamed] {
        for most in [1, 100, 5_000, 200_000] {
            let mut frames = Frames::zstd(most).expect("a decompressor");
            let at = vec![5; most];
            assert_eq!(pieces(&mut frames, &[&pack(&at)]), [Owned::Whole(at)]);
            let past = vec![5; most + 1];
            let start = past[..past.len().min(4_096)].to_vec();
            assert_eq!(pieces(&mut frames, &[&pack(&past)]), [Owned::Over(start)]);
        }
    }
}

/// **A message over the limit as it came too still says its account**: of
/// one that long only the start is kept, as much as opens into something.
#[test]
fn a_message_too_long_even_compressed_says_its_account() {
    let over = account(4, &noise(700_000));
    for pack in [packed, streamed] {
        let bytes = pack(&over);
        assert!(bytes.len() > 600_000);
        let mut frames = Frames::zstd(4_096).expect("a decompressor");
        let chunks: Vec<&[u8]> = bytes.chunks(16_384).collect();
        let got = pieces(&mut frames, &chunks);
        let [Owned::Over(start)] = got.as_slice() else {
            panic!("over the limit, once")
        };
        assert_eq!(account_key(start), Some(key(4)));
        // And the next message is read.
        assert_eq!(
            pieces(&mut frames, &[&pack(&slot(9))]),
            [Owned::Whole(slot(9))]
        );
    }
}

/// One that is not what it says is said, and never read as far as it goes;
/// so is a compressed one where none was asked for.
#[test]
fn a_message_that_does_not_open_is_said() {
    let most = 4_096;
    let good = zstd::bulk::compress(&account(1, &noise(900)), 3).expect("compressed");
    let mut frames = Frames::zstd(most).expect("a decompressor");
    let mut broken = good.clone();
    broken[0] ^= 1;
    // Two messages in one, a whole one before each thing that is none.
    let frame = |n| zstd::bulk::compress(&slot(n), 3).expect("compressed");
    let two = [frame(9), frame(10)].concat();
    let streamed_two = [
        zstd::encode_all(&slot(9)[..], 3).expect("compressed"),
        frame(10),
    ]
    .concat();
    let trailed = [&good[..], &[0]].concat();
    for bad in [
        &good[..good.len() - 1],
        &good[..7],
        &broken,
        &two,
        &streamed_two,
        &trailed,
        &[],
        &[1; 40],
    ] {
        assert_eq!(
            pieces(&mut frames, &[&framed(true, bad)]),
            [Owned::Compressed]
        );
    }
    let bytes = framed(true, &good);
    assert!(matches!(
        pieces(&mut frames, &[&bytes])[..],
        [Owned::Whole(_)]
    ));
    assert_eq!(
        pieces(&mut Frames::new(most), &[&bytes]),
        [Owned::Compressed]
    );
}

/// What an endpoint was asked: a call's path, and the encodings it took.
type Asked = Arc<Mutex<Vec<(String, Option<String>)>>>;

/// An endpoint that compresses what it answers wherever it is let to, a
/// call's answer too.
fn endpoint(asked: Asked) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let url = format!("http://{}", listener.local_addr().expect("its address"));
    listener.set_nonblocking(true).expect("non-blocking");
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        rt.block_on(async move {
            let listener = tokio::net::TcpListener::from_std(listener).expect("a listener");
            while let Ok((socket, _)) = listener.accept().await {
                let asked = asked.clone();
                tokio::spawn(async move {
                    let mut connection = h2::server::Builder::new()
                        .handshake::<_, Cursor<Vec<u8>>>(socket)
                        .await
                        .expect("HTTP/2");
                    let mut held = Vec::new();
                    while let Some(Ok((request, mut respond))) = connection.accept().await {
                        let path = request.uri().path().to_string();
                        let takes = request
                            .headers()
                            .get("grpc-accept-encoding")
                            .map(|v| v.to_str().expect("text").to_string());
                        let zstd = takes.as_ref().is_some_and(|t| t.contains("zstd"));
                        asked.lock().expect("held").push((path.clone(), takes));
                        let pack = |m: &[u8]| if zstd { packed(m) } else { framed(false, m) };
                        let version = path.ends_with("/GetVersion");
                        let body = if version {
                            let mut out = Out::new();
                            out.bytes(
                                1,
                                br#"{"version":"x","extra":{"abilities":{"max_message_bytes":4096}}}"#,
                            );
                            pack(&out.buf)
                        } else {
                            let mut body = framed(false, &slot(300));
                            body.extend(pack(&account(1, &[7; 3_000])));
                            body.extend(pack(&account(3, &[0; 90_000])));
                            body.extend(pack(&slot(301)));
                            body
                        };
                        let answer = http::Response::builder()
                            .status(200)
                            .header("content-type", "application/grpc")
                            .header("grpc-encoding", if zstd { "zstd" } else { "identity" })
                            .body(())
                            .expect("an answer");
                        let mut stream = respond.send_response(answer, false).expect("answered");
                        stream
                            .send_data(Cursor::new(body), version)
                            .expect("its body");
                        held.push((stream, request.into_body()));
                    }
                });
            }
        });
    });
    url
}

#[derive(Clone, Default)]
struct Held(Arc<Mutex<Vec<Event>>>);

impl Sink for Held {
    fn push(&mut self, e: Event) -> Pushed {
        self.0.lock().expect("held").push(e);
        Pushed::Taken
    }
}

/// **The setting, over a connection**: the events are the same with it and
/// without, the account over the limit is named, no session ends; and only
/// the subscription is asked for compressed, only with the setting.
#[test]
fn the_subscription_alone_is_asked_for_compressed() {
    let mut seen = Vec::new();
    for zstd in [false, true] {
        let asked = Asked::default();
        let feed = Yellowstone::connect(Settings {
            zstd,
            ..Settings::new(endpoint(asked.clone()))
        })
        .expect("a feed");
        assert_eq!(feed.abilities().max_message_bytes, 4_096);
        let (watch, stop, held) = (feed.watch(), Stop::new(), Held::default());
        let want = Arc::new(WantCell::new(Want {
            owners: vec![OwnerFilter {
                owner: key(2),
                prefix: Vec::new(),
                len: None,
                at: None,
            }],
            keys: Vec::new(),
            programs: Vec::new(),
        }));
        let thread = {
            let (held, stop) = (held.clone(), stop.clone());
            std::thread::spawn(move || Box::new(feed).run(want, Box::new(held), stop))
        };
        let slots = |held: &Held| {
            let held = held.0.lock().expect("held");
            held.iter().filter(|e| matches!(e, Event::Slot(_))).count()
        };
        let until = Instant::now() + Duration::from_secs(20);
        while slots(&held) < 2 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        stop.stop();
        thread.join().expect("the feed").expect("it ran");
        let report = watch.report();
        assert_eq!(
            (report.sessions, report.unreadable, report.too_large),
            (1, 0, vec![key(3)])
        );
        let takes = zstd.then(|| "zstd,identity".to_string());
        assert_eq!(
            *asked.lock().expect("held"),
            [
                ("/geyser.Geyser/GetVersion".to_string(), None),
                ("/geyser.Geyser/Subscribe".to_string(), takes)
            ]
        );
        let events = std::mem::take(&mut *held.0.lock().expect("held"));
        seen.push(format!("{events:?}"));
    }
    assert!(seen[0].contains("Account"), "{}", seen[0]);
    assert_eq!(seen[0], seen[1]);
}
