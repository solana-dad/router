//! The player: the same events every time, in the recording's order; a
//! reader at the play's position; each fault's hole, exactly; and the
//! recording's own hole, a seed read before the feed.

use std::collections::BTreeSet;
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use dad_source::{
    Abilities, AccountWrite, BlockSeen, Event, Feed, Gap, GapCause, Lane, OwnerFilter, Pushed,
    Read, ReadError, Reader, ScanFilter, SessionOpened, Sink, SlotSeen, SlotStatus, Stop, TxSeen,
    Want, WantCell, Why, WriteOrder,
};
use dad_source_replay::{Fault, Header, Record, Recording, Replay, Script, Tape, Writer};
use dad_venue::{Account, Address};

fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

const OWNER: u8 = 200;
const PROGRAM: u8 = 201;

fn dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("play")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a folder");
    dir
}

fn write(slot: u64, k: u8, sequence: u64) -> AccountWrite {
    AccountWrite {
        key: key(k),
        owner: key(OWNER),
        lamports: 1_000 + u64::from(k),
        data: Arc::from(vec![k, (slot % 256) as u8]),
        slot,
        order: WriteOrder::new(1, sequence).expect("an order"),
        cause: None,
    }
}

/// One session over the slots `from..=to`: in each, three writes (keys
/// 3, 1, 2: not in the keys' order), a transaction that writes key 1, the
/// slot and its block.
fn stream(from: u64, to: u64) -> Vec<Event> {
    let mut events = vec![Event::Opened(SessionOpened {
        session: 1,
        replays_from: None,
    })];
    let mut sequence = 0;
    for slot in from..=to {
        for k in [3, 1, 2] {
            sequence += 1;
            events.push(Event::Account(write(slot, k, sequence)));
        }
        events.push(Event::Transaction(TxSeen {
            signature: [slot as u8; 64],
            slot,
            index: 0,
            ok: true,
            keys: vec![key(9), key(1), key(PROGRAM)],
            writable: vec![true, true, false],
            signers: None,
            instructions: vec![],
            balances: vec![],
        }));
        events.push(Event::Slot(SlotSeen {
            slot,
            parent: Some(slot - 1),
            status: SlotStatus::Processed,
        }));
        events.push(Event::Block(BlockSeen {
            slot,
            height: slot - 10,
            blockhash: [slot as u8; 32],
            unix_timestamp: None,
        }));
    }
    events
}

fn recording(dir: &Path, events: &[Event], seed: &[Read], abilities: Abilities) -> Recording {
    let mut w = Writer::create(dir, &Header { abilities }).expect("a writer");
    for (i, read) in seed.iter().enumerate() {
        w.put(&Record::Seed {
            at_us: i as u64,
            read: read.clone(),
        })
        .expect("written");
    }
    for (i, event) in events.iter().enumerate() {
        w.put(&Record::Event {
            at_us: 100 + i as u64,
            event: event.clone(),
        })
        .expect("written");
    }
    Recording::open(&w.finish().expect("finished")).expect("it opens")
}

fn everything() -> Arc<WantCell> {
    Arc::new(WantCell::new(Want {
        owners: vec![OwnerFilter {
            owner: key(OWNER),
            prefix: vec![],
            len: None,
            at: None,
        }],
        keys: vec![],
        programs: vec![key(PROGRAM)],
    }))
}

fn play(replay: Replay, want: Arc<WantCell>) -> Vec<Event> {
    let (feed, _reader) = replay.start();
    let tape = Tape::new();
    Box::new(feed)
        .run(want, Box::new(tape.clone()), Stop::new())
        .expect("it ran");
    tape.events()
}

/// Polls `f` until it is ready, on this thread.
fn block_on<T>(f: impl Future<Output = T>) -> T {
    let mut cx = Context::from_waker(Waker::noop());
    let mut f = Box::pin(f);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::yield_now();
    }
}

#[test]
fn played_twice_the_same_events_in_the_recordings_order() {
    let dir = dir("twice");
    let events = stream(100, 110);
    let r = recording(&dir, &events, &[], Abilities::baseline());
    let first = play(Replay::new(r.clone()), everything());
    let second = play(Replay::new(r), everything());
    assert_eq!(first, second, "the same events each time");
    // As recorded, every frame in its place, and the stream's end said.
    let mut recorded = events;
    recorded.push(Event::Closed(Why::Ended));
    assert_eq!(first, recorded);
}

#[test]
fn a_recording_of_a_replay_has_its_content() {
    let dir = dir("re-recorded");
    let events = stream(100, 104);
    let r = recording(&dir, &events, &[], Abilities::baseline());
    let tape = Tape::new();
    let (feed, _) = Replay::new(r.clone()).start();
    Box::new(feed)
        .run(everything(), Box::new(tape.clone()), Stop::new())
        .expect("it ran");
    let mut w = Writer::create(&dir, r.header()).expect("a writer");
    // The end the player says is the stream's, not the recording's.
    let played = tape.events();
    assert_eq!(played.last(), Some(&Event::Closed(Why::Ended)));
    for (i, event) in played[..played.len() - 1].iter().enumerate() {
        w.put(&Record::Event {
            at_us: 5 * i as u64,
            event: event.clone(),
        })
        .expect("written");
    }
    let again = Recording::open(&w.finish().expect("finished")).expect("it opens");
    assert_eq!(
        again.content(),
        r.content(),
        "what was played is what was recorded"
    );
    assert_ne!(again.name(), r.name(), "at other times");
    // And through the tape's own times.
    let mut w = Writer::create(&dir, r.header()).expect("a writer");
    tape.write(&mut w).expect("written");
    let taped = Recording::open(&w.finish().expect("finished")).expect("it opens");
    assert_eq!(taped.stats().events, events.len() as u64 + 1);
}

#[test]
fn what_is_not_wanted_is_not_pushed_and_a_change_is_followed() {
    let dir = dir("want");
    let events = stream(100, 103);
    let r = recording(&dir, &events, &[], Abilities::baseline());
    let want = Arc::new(WantCell::new(Want {
        keys: vec![key(2)],
        ..Want::default()
    }));
    // A sink that widens the want at the first write of slot 102.
    struct Widen(Tape, Arc<WantCell>);
    impl Sink for Widen {
        fn push(&mut self, e: Event) -> Pushed {
            if matches!(&e, Event::Account(w) if w.slot == 102) && self.1.version() == 1 {
                self.1.set(Want {
                    keys: vec![key(1), key(2), key(3)],
                    programs: vec![key(PROGRAM)],
                    ..Want::default()
                });
            }
            self.0.push(e)
        }
    }
    let tape = Tape::new();
    let (feed, _) = Replay::new(r).start();
    Box::new(feed)
        .run(
            want.clone(),
            Box::new(Widen(tape.clone(), want)),
            Stop::new(),
        )
        .expect("it ran");
    let writes: Vec<(u64, u8)> = tape
        .events()
        .iter()
        .filter_map(|e| match e {
            Event::Account(w) => Some((w.slot, w.key.as_array()[0])),
            _ => None,
        })
        .collect();
    assert_eq!(
        writes,
        [(100, 2), (101, 2), (102, 2), (103, 3), (103, 1), (103, 2)]
    );
    let txs = tape
        .events()
        .iter()
        .filter(|e| matches!(e, Event::Transaction(_)))
        .count();
    assert_eq!(txs, 2, "transactions from the change on");
}

#[test]
fn the_reader_answers_what_the_provider_held_at_the_plays_position() {
    let dir = dir("reader");
    let seed = [
        Read {
            key: key(1),
            slot: 101,
            account: Some(Account {
                data: Arc::from(vec![0u8]),
                owner: key(OWNER),
                lamports: 1,
            }),
        },
        Read {
            key: key(7),
            slot: 101,
            account: None,
        },
    ];
    let abilities = Abilities {
        blocks: true,
        program_scan: true,
        ..Abilities::baseline()
    };
    let r = recording(&dir, &stream(100, 103), &seed, abilities);
    let (feed, reader) = Replay::new(r).priority_fees(vec![5, 9]).start();
    // Before the feed: the seed, at its read's slot; no block yet.
    let read = block_on(reader.accounts(&[key(1), key(7)], Lane::Immediate)).expect("read");
    assert_eq!(read[0].slot, 101);
    assert_eq!(read[0].account.as_ref().map(|a| a.lamports), Some(1));
    assert_eq!(read[1], seed[1].clone(), "absent, as read");
    assert!(matches!(
        block_on(reader.blockhash()),
        Err(ReadError::Transient(_))
    ));
    let unknown = block_on(reader.accounts(&[key(1), key(55)], Lane::Background));
    assert!(matches!(unknown, Err(ReadError::Failed(_))), "{unknown:?}");
    assert_eq!(reader.unknown(), 1, "counted");
    // After the feed: its writes, at the head; the seed's older read gone.
    Box::new(feed)
        .run(everything(), Box::new(Tape::new()), Stop::new())
        .expect("it ran");
    let read = block_on(reader.accounts(&[key(1), key(7)], Lane::Immediate)).expect("read");
    assert_eq!(read[0].slot, 103);
    assert_eq!(read[0].account.as_ref().map(|a| a.lamports), Some(1_001));
    assert_eq!(
        read[0].account.as_ref().map(|a| a.data.to_vec()),
        Some(vec![1, 103])
    );
    assert_eq!((read[1].slot, read[1].account.is_none()), (103, true));
    let hash = block_on(reader.blockhash()).expect("a blockhash");
    assert_eq!((hash.hash, hash.slot), ([103; 32], 103));
    assert_eq!(hash.last_valid_block_height, 93 + 150);
    assert_eq!(
        block_on(reader.block_writes(102)),
        Ok(Some(vec![key(9), key(1)]))
    );
    assert!(
        matches!(block_on(reader.block_writes(99)), Err(ReadError::Failed(_))),
        "before the recording"
    );
    assert!(matches!(
        block_on(reader.block_writes(104)),
        Err(ReadError::Transient(_))
    ));
    let scan = ScanFilter {
        program: key(OWNER),
        data_len: Some(2),
        at: vec![(0, vec![2])],
    };
    assert_eq!(block_on(reader.scan(&scan)), Ok(vec![key(2)]));
    assert_eq!(block_on(reader.priority_fees(&[key(1)])), Ok(vec![5, 9]));
    assert_eq!(block_on(reader.pools_of(&key(1))), Ok(None));
    // A provider without the abilities does not offer the calls.
    let r = recording(&dir, &stream(100, 101), &[], Abilities::baseline());
    let (_, reader) = Replay::new(r).start();
    assert_eq!(block_on(reader.scan(&scan)), Err(ReadError::NotOffered));
    assert_eq!(block_on(reader.block_writes(1)), Err(ReadError::NotOffered));
}

#[test]
fn a_seed_read_before_the_feed_is_a_hole() {
    let dir = dir("seed");
    let read = |slot| Read {
        key: key(1),
        slot,
        account: None,
    };
    let events = stream(100, 102);
    let before = recording(&dir, &events, &[read(105), read(90)], Abilities::baseline());
    let hole = Gap {
        last: 90,
        resume: 100,
        cause: GapCause::Started,
    };
    assert_eq!(before.holes(), [hole]);
    assert_eq!(Replay::new(before).truth(), [hole]);
    // Read after the feed's first slot: no hole; at it, none either.
    for slot in [100, 101] {
        let after = recording(&dir, &events, &[read(slot)], Abilities::baseline());
        assert!(after.holes().is_empty(), "read at {slot}");
        assert!(Replay::new(after).truth().is_empty());
    }
}

/// The writes of `events`, as `(slot, key)`.
fn writes(events: &[Event]) -> BTreeSet<(u64, u8)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Account(w) => Some((w.slot, w.key.as_array()[0])),
            _ => None,
        })
        .collect()
}

/// The writes of the slots `slots`, of [`stream`].
fn of_slots(slots: impl IntoIterator<Item = u64>) -> BTreeSet<(u64, u8)> {
    slots
        .into_iter()
        .flat_map(|s| [(s, 1), (s, 2), (s, 3)])
        .collect()
}

#[test]
fn a_cut_makes_exactly_its_gap() {
    let dir = dir("cut");
    let events = stream(100, 120);
    let r = recording(&dir, &events, &[], Abilities::baseline());
    let script = Script::new().with(Fault::Cut {
        after: 105,
        resume: 110,
    });
    let replay = Replay::new(r).script(script.clone());
    let gap = Gap {
        last: 105,
        resume: 110,
        cause: GapCause::Detached,
    };
    assert_eq!(script.gaps(), [gap]);
    assert_eq!(replay.truth(), [gap], "made as declared");
    let played = play(replay, everything());
    let lost: BTreeSet<_> = writes(&events)
        .difference(&writes(&played))
        .copied()
        .collect();
    assert_eq!(
        lost,
        of_slots(106..=109),
        "the slots inside its gap, all, and no other"
    );
    // The session breaks after slot 105's last event and a new one opens
    // at slot 110's first, whose writes are of the new session.
    let at = |e: &Event| played.iter().position(|p| p == e).expect("played");
    let closed = at(&Event::Closed(Why::Broken));
    assert!(matches!(&played[closed - 1], Event::Block(b) if b.slot == 105));
    assert_eq!(
        played[closed + 1],
        Event::Opened(SessionOpened {
            session: 2,
            replays_from: None
        })
    );
    assert!(matches!(&played[closed + 2], Event::Account(w)
        if w.slot == 110 && w.order.session() == 2 && w.order.sequence() == 31));
}

#[test]
fn a_withheld_slot_makes_exactly_its_gap_and_a_notice_where_asked() {
    let dir = dir("withheld");
    let events = stream(100, 110);
    let r = recording(&dir, &events, &[], Abilities::baseline());
    for notice in [false, true] {
        let script = Script::new().with(Fault::Withhold {
            first: 103,
            last: 104,
            notice,
        });
        let replay = Replay::new(r.clone()).script(script);
        let gap = Gap {
            last: 102,
            resume: 105,
            cause: if notice {
                GapCause::Announced
            } else {
                GapCause::ParentMissing
            },
        };
        assert_eq!(replay.truth(), [gap]);
        let played = play(replay, everything());
        let lost: BTreeSet<_> = writes(&events)
            .difference(&writes(&played))
            .copied()
            .collect();
        assert_eq!(lost, of_slots(103..=104));
        let notices: Vec<_> = played
            .iter()
            .enumerate()
            .filter(|(_, e)| matches!(e, Event::Gap(_)))
            .collect();
        if notice {
            assert_eq!(notices.len(), 1);
            let (i, e) = notices[0];
            assert_eq!(e, &Event::Gap(gap));
            assert!(matches!(&played[i + 1], Event::Account(w) if w.slot == 105));
        } else {
            assert!(notices.is_empty());
        }
        assert!(
            !played
                .iter()
                .any(|e| matches!(e, Event::Slot(s) if (103..=104).contains(&s.slot))),
            "their slots are not seen either"
        );
    }
}

#[test]
fn a_restart_during_the_warm_up_refuses_reads_and_makes_its_gap() {
    let dir = dir("restart");
    let events = stream(100, 110);
    let seed = [Read {
        key: key(1),
        slot: 100,
        account: None,
    }];
    let r = recording(&dir, &events, &seed, Abilities::baseline());
    let script = Script::new().with(Fault::Restart {
        after: 100,
        resume: 103,
        refused: 2,
    });
    let replay = Replay::new(r).script(script);
    assert_eq!(
        replay.truth(),
        [Gap {
            last: 100,
            resume: 103,
            cause: GapCause::Detached,
        }]
    );
    let (feed, reader) = replay.start();
    // A sink that hands each event over and waits until it is taken.
    struct Hand(mpsc::SyncSender<Event>);
    impl Sink for Hand {
        fn push(&mut self, e: Event) -> Pushed {
            self.0.send(e).expect("taken");
            Pushed::Taken
        }
    }
    let (tx, rx) = mpsc::sync_channel(0);
    let running = std::thread::spawn(move || {
        Box::new(feed)
            .run(everything(), Box::new(Hand(tx)), Stop::new())
            .expect("it ran")
    });
    let mut played = Vec::new();
    loop {
        let e = rx.recv().expect("an event");
        let ended = e == Event::Closed(Why::Ended);
        played.push(e);
        if ended {
            break;
        }
    }
    // Down: the reads of the warm-up are refused, two of them, and the
    // stream comes back only after.
    for refused in 0..2 {
        let read = block_on(reader.accounts(&[key(1)], Lane::Background));
        assert!(matches!(read, Err(ReadError::Transient(_))), "{read:?}");
        if refused == 0 {
            std::thread::sleep(Duration::from_millis(20));
            assert!(rx.try_recv().is_err(), "the stream is still down");
        }
    }
    let read = block_on(reader.accounts(&[key(1)], Lane::Background)).expect("up again");
    // The chain went on while the provider was down: the read is at the
    // last slot played before the stream came back.
    assert_eq!(read[0].slot, 102, "{read:?}");
    played.extend(rx.iter());
    running.join().expect("joined");
    assert!(matches!(&played[played.len() - 2], Event::Block(b) if b.slot == 110));
    let opened = played
        .iter()
        .filter(|e| matches!(e, Event::Opened(_)))
        .count();
    assert_eq!(opened, 2);
    let lost: BTreeSet<_> = writes(&events)
        .difference(&writes(&played))
        .copied()
        .collect();
    assert_eq!(lost, of_slots(101..=102));
}

#[test]
fn slow_and_limited_answers_on_the_calls_they_name() {
    let dir = dir("reader-faults");
    let seed = [Read {
        key: key(1),
        slot: 7,
        account: None,
    }];
    let r = recording(&dir, &stream(100, 101), &seed, Abilities::baseline());
    let script = Script::new()
        .with(Fault::Limited {
            from: 1,
            calls: 2,
            wait_ms: 1_500,
        })
        .with(Fault::Slow {
            from: 3,
            calls: 1,
            delay: Duration::from_millis(80),
        });
    let (_, reader) = Replay::new(r).script(script).start();
    let ask = || block_on(reader.accounts(&[key(1)], Lane::Immediate));
    assert!(ask().is_ok(), "call 0");
    assert_eq!(ask(), Err(ReadError::Limited { wait_ms: 1_500 }), "call 1");
    assert_eq!(
        block_on(reader.blockhash()),
        Err(ReadError::Limited { wait_ms: 1_500 }),
        "call 2, any method"
    );
    let started = Instant::now();
    assert!(ask().is_ok(), "call 3");
    assert!(started.elapsed() >= Duration::from_millis(80), "slow");
    let started = Instant::now();
    assert!(ask().is_ok(), "call 4");
    assert!(started.elapsed() < Duration::from_millis(80), "not slow");
    assert_eq!(reader.calls(), 5);
}

#[test]
#[should_panic(expected = "two faults of the stream over one slot")]
fn two_faults_over_one_slot_are_refused() {
    let _ = Script::new()
        .with(Fault::Cut {
            after: 100,
            resume: 105,
        })
        .with(Fault::Withhold {
            first: 105,
            last: 106,
            notice: false,
        });
}

#[test]
fn a_recorded_pace_takes_its_time_and_a_stop_ends_it() {
    let dir = dir("pace");
    let mut w = Writer::create(&dir, &Header::default()).expect("a writer");
    for (at_us, slot) in [(0, 1), (200_000, 2), (60_000_000, 3)] {
        w.put(&Record::Event {
            at_us,
            event: Event::Slot(SlotSeen {
                slot,
                parent: None,
                status: SlotStatus::Processed,
            }),
        })
        .expect("written");
    }
    let r = Recording::open(&w.finish().expect("finished")).expect("it opens");
    let pace = dad_source_replay::Pace::Recorded {
        speed: std::num::NonZeroU32::new(2).expect("two"),
    };
    let (feed, _) = Replay::new(r).pace(pace).start();
    let tape = Tape::new();
    let stop = Stop::new();
    let started = Instant::now();
    let other = stop.clone();
    let running = {
        let tape = tape.clone();
        std::thread::spawn(move || {
            Box::new(feed)
                .run(everything(), Box::new(tape), other)
                .expect("it ran")
        })
    };
    while tape.events().len() < 3 {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        started.elapsed() >= Duration::from_millis(100),
        "half of 200 ms"
    );
    stop.stop();
    running.join().expect("joined");
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "the stop cut the 30 s wait"
    );
    assert_eq!(tape.events().last(), Some(&Event::Closed(Why::Stopped)));
}

/// Writes `records` as a recording of `abilities`.
fn of_records(dir: &Path, records: &[Record], abilities: Abilities) -> Recording {
    let mut w = Writer::create(dir, &Header { abilities }).expect("a writer");
    for r in records {
        w.put(r).expect("written");
    }
    Recording::open(&w.finish().expect("finished")).expect("it opens")
}

fn event(event: Event) -> Record {
    Record::Event { at_us: 0, event }
}

fn slot_seen(slot: u64, parent: u64) -> Event {
    Event::Slot(SlotSeen {
        slot,
        parent: Some(parent),
        status: SlotStatus::Processed,
    })
}

fn tx_writing(slot: u64, k: u8) -> Event {
    Event::Transaction(TxSeen {
        signature: [slot as u8; 64],
        slot,
        index: 0,
        ok: true,
        keys: vec![key(k), key(PROGRAM)],
        writable: vec![true, false],
        signers: None,
        instructions: vec![],
        balances: vec![],
    })
}

#[test]
fn the_writes_of_a_block_are_known_only_where_recorded() {
    let dir = dir("block-writes");
    // A seed read at 90, a feed from 100: slot 100 with no transaction
    // recorded, 101 with one, 103 a child of 101, so 102 was skipped.
    let records = [
        Record::Seed {
            at_us: 0,
            read: Read {
                key: key(1),
                slot: 90,
                account: None,
            },
        },
        event(Event::Opened(SessionOpened {
            session: 1,
            replays_from: None,
        })),
        event(Event::Account(write(100, 1, 1))),
        event(slot_seen(100, 99)),
        event(tx_writing(101, 4)),
        event(slot_seen(101, 100)),
        event(tx_writing(103, 5)),
        event(slot_seen(103, 101)),
    ];
    let abilities = Abilities {
        blocks: true,
        ..Abilities::baseline()
    };
    let r = of_records(&dir, &records, abilities);
    let replay = Replay::new(r);
    assert_eq!(
        replay.truth(),
        [Gap {
            last: 90,
            resume: 100,
            cause: GapCause::Started
        }]
    );
    let (feed, reader) = replay.start();
    Box::new(feed)
        .run(everything(), Box::new(Tape::new()), Stop::new())
        .expect("it ran");
    let failed = |slot| match block_on(reader.block_writes(slot)) {
        Err(ReadError::Failed(why)) => why,
        other => panic!("slot {slot}: {other:?}"),
    };
    // Inside the seed's hole, before the recording: no answer, never
    // "skipped".
    assert!(failed(95).contains("before"), "{}", failed(95));
    // Seen, with no transaction of it recorded: no answer, never "none".
    assert!(failed(100).contains("holds no"), "{}", failed(100));
    assert_eq!(block_on(reader.block_writes(101)), Ok(Some(vec![key(4)])));
    assert_eq!(block_on(reader.block_writes(102)), Ok(None), "skipped");
    assert_eq!(block_on(reader.block_writes(103)), Ok(Some(vec![key(5)])));
    assert!(matches!(
        block_on(reader.block_writes(104)),
        Err(ReadError::Transient(_))
    ));
    assert_eq!(reader.unknown(), 2, "each counted");
}

#[test]
fn a_seed_is_answered_once_the_play_reaches_it() {
    let dir = dir("seed-position");
    let seed = |k, slot| Record::Seed {
        at_us: 0,
        read: Read {
            key: key(k),
            slot,
            account: None,
        },
    };
    let mut records = vec![seed(5, 99)];
    records.extend(stream(100, 102).into_iter().map(event));
    records.push(seed(6, 500));
    let r = of_records(&dir, &records, Abilities::baseline());
    let (feed, reader) = Replay::new(r).start();
    let read = |k| block_on(reader.accounts(&[key(k)], Lane::Immediate));
    assert_eq!(read(5).expect("held from the start")[0].slot, 99);
    assert!(
        matches!(read(6), Err(ReadError::Failed(_))),
        "read after the feed, not yet"
    );
    Box::new(feed)
        .run(everything(), Box::new(Tape::new()), Stop::new())
        .expect("it ran");
    assert_eq!(read(6).expect("reached")[0].slot, 500);
}

#[test]
fn a_recording_replaced_after_it_was_opened_plays_what_was_opened() {
    let first = recording(
        &dir("replaced-1"),
        &stream(100, 101),
        &[],
        Abilities::baseline(),
    );
    let other = recording(
        &dir("replaced-2"),
        &stream(200, 201),
        &[],
        Abilities::baseline(),
    );
    fs::rename(other.path(), first.path()).expect("replaced");
    let mut expected = stream(100, 101);
    expected.push(Event::Closed(Why::Ended));
    assert_eq!(play(Replay::new(first.clone()), everything()), expected);
    assert!(Replay::new(first.clone()).truth().is_empty());
    let events = first
        .records()
        .filter(|r| matches!(r, Record::Event { .. }))
        .count();
    assert_eq!(events, stream(100, 101).len());
}

#[test]
fn a_write_of_an_older_slot_after_the_break_widens_the_gap() {
    let dir = dir("late-write");
    let mut events = stream(100, 112);
    let at = events
        .iter()
        .position(|e| matches!(e, Event::Account(w) if w.slot == 106))
        .expect("slot 106");
    let mut late = write(105, 9, 200);
    late.data = Arc::from(vec![9u8, 105]);
    events.insert(at + 1, Event::Account(late));
    let r = recording(&dir, &events, &[], Abilities::baseline());
    let replay = Replay::new(r).script(Script::new().with(Fault::Cut {
        after: 105,
        resume: 110,
    }));
    assert_eq!(
        replay.truth(),
        [Gap {
            last: 104,
            resume: 110,
            cause: GapCause::Detached
        }],
        "from the late write's slot"
    );
    let played = play(replay, everything());
    let lost: BTreeSet<_> = writes(&events)
        .difference(&writes(&played))
        .copied()
        .collect();
    let mut expected = of_slots(106..=109);
    expected.insert((105, 9));
    assert_eq!(lost, expected);
}

#[test]
fn a_withheld_range_the_recording_never_passes_makes_no_gap() {
    let dir = dir("withheld-unreached");
    let events = stream(100, 110);
    let r = recording(&dir, &events, &[], Abilities::baseline());
    let replay = Replay::new(r).script(Script::new().with(Fault::Withhold {
        first: 108,
        last: 112,
        notice: true,
    }));
    assert!(replay.truth().is_empty());
    let played = play(replay, everything());
    assert!(!played.iter().any(|e| matches!(e, Event::Gap(_))));
}

#[test]
fn a_notice_after_a_cut_comes_inside_the_next_session() {
    let dir = dir("notice-in-session");
    // Slot 105 skipped: the cut resumes there, in slots 106 and 107
    // withheld, at 108.
    let mut events = stream(100, 104);
    events.extend(stream(106, 110).into_iter().skip(1));
    let r = recording(&dir, &events, &[], Abilities::baseline());
    let script = Script::new()
        .with(Fault::Cut {
            after: 103,
            resume: 105,
        })
        .with(Fault::Withhold {
            first: 106,
            last: 107,
            notice: true,
        });
    let played = play(Replay::new(r).script(script), everything());
    let closed = played
        .iter()
        .position(|e| *e == Event::Closed(Why::Broken))
        .expect("the cut");
    assert_eq!(
        played[closed + 1],
        Event::Opened(SessionOpened {
            session: 2,
            replays_from: None
        })
    );
    assert_eq!(
        played[closed + 2],
        Event::Gap(Gap {
            last: 105,
            resume: 108,
            cause: GapCause::Announced
        })
    );
    assert!(matches!(&played[closed + 3], Event::Account(w) if w.slot == 108));
}

#[test]
fn a_blockhash_at_the_last_height_does_not_overflow() {
    let dir = dir("height");
    let records = [event(Event::Block(BlockSeen {
        slot: 7,
        height: u64::MAX,
        blockhash: [1; 32],
        unix_timestamp: None,
    }))];
    let r = of_records(&dir, &records, Abilities::baseline());
    let (feed, reader) = Replay::new(r).start();
    Box::new(feed)
        .run(everything(), Box::new(Tape::new()), Stop::new())
        .expect("it ran");
    let hash = block_on(reader.blockhash()).expect("a blockhash");
    assert_eq!(hash.last_valid_block_height, u64::MAX);
}
