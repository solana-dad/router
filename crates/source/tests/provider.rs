//! What a provider says and gives: the types read as their pages say, and
//! a feed and a reader written outside the crate, used through its traits.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use dad_source::{
    Abilities, AccountWrite, Blockhash, Event, Feed, FeedError, Gap, GapCause, Lane, OwnerFilter,
    PoolNote, Pushed, Read, ReadError, Reader, Reading, ScanFilter, SessionOpened, Sink, SlotSeen,
    SlotStatus, Stop, Want, WantCell, Why, WriteOrder,
};
use dad_venue::info::VenueId;
use dad_venue::{Account, Address};

fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

#[test]
fn a_write_order_is_a_session_and_a_place_in_it() {
    let a = WriteOrder::new(3, 10).expect("an order");
    let b = WriteOrder::new(3, 11).expect("an order");
    let other = WriteOrder::new(4, 1).expect("an order");
    assert_eq!((a.session(), a.sequence(), a.0), (3, 10, 3 << 48 | 10));
    assert_eq!(a.within_session(b), Some(Ordering::Less));
    assert_eq!(b.within_session(a), Some(Ordering::Greater));
    assert_eq!(
        a.within_session(other),
        None,
        "two sessions are not ordered"
    );
    assert_eq!(
        WriteOrder::UNKNOWN.within_session(WriteOrder::UNKNOWN),
        None
    );
    assert!(!WriteOrder::UNKNOWN.is_known() && a.is_known());
    assert_eq!(WriteOrder::new(0, 1), None, "session 0 is no session");
    assert_eq!(WriteOrder::new(1, 1 << 48), None);
    let last = WriteOrder::new(u16::MAX, (1 << 48) - 1).expect("the last");
    assert_eq!((last.session(), last.sequence()), (u16::MAX, (1 << 48) - 1));
    assert_eq!(last.0, u64::MAX);
}

#[test]
fn filters_take_what_they_name_and_nothing_else() {
    let owner = OwnerFilter {
        owner: key(1),
        prefix: vec![7, 7],
        len: Some(4),
        at: None,
    };
    assert!(owner.takes(&key(1), &[7, 7, 0, 0]));
    assert!(!owner.takes(&key(2), &[7, 7, 0, 0]), "another owner");
    assert!(!owner.takes(&key(1), &[7, 6, 0, 0]), "another prefix");
    assert!(!owner.takes(&key(1), &[7, 7, 0]), "another length");
    assert!(!owner.takes(&key(1), &[7]), "shorter than the prefix");
    let any = OwnerFilter {
        owner: key(1),
        prefix: vec![],
        len: None,
        at: None,
    };
    assert!(any.takes(&key(1), &[]));

    let want = Want {
        owners: vec![owner],
        keys: vec![key(9)],
        programs: vec![key(5)],
    };
    assert!(
        want.takes(&key(9), &key(3), &[]),
        "by address, whatever its owner"
    );
    assert!(want.takes(&key(8), &key(1), &[7, 7, 1, 1]));
    assert!(!want.takes(&key(8), &key(3), &[7, 7, 1, 1]));
    assert!(want.takes_transaction(&[key(4), key(5)]));
    assert!(!want.takes_transaction(&[key(4)]));

    let scan = ScanFilter {
        program: key(1),
        data_len: Some(8),
        at: vec![(0, vec![1, 2]), (6, vec![9, 9])],
    };
    assert!(scan.takes(&key(1), &[1, 2, 0, 0, 0, 0, 9, 9]));
    assert!(!scan.takes(&key(1), &[1, 2, 0, 0, 0, 0, 9, 8]));
    assert!(!scan.takes(&key(2), &[1, 2, 0, 0, 0, 0, 9, 9]));
    assert!(!scan.takes(&key(1), &[1, 2, 0, 0, 0, 0, 9, 9, 0]));
    let past = ScanFilter {
        program: key(1),
        data_len: None,
        at: vec![(7, vec![9, 9])],
    };
    assert!(
        !past.takes(&key(1), &[0; 8]),
        "bytes past the end are not there"
    );
    assert!(past.takes(&key(1), &[0, 0, 0, 0, 0, 0, 0, 9, 9]));
}

#[test]
fn a_want_cell_numbers_each_change_and_a_gap_names_its_slots() {
    let cell = WantCell::new(Want::default());
    let (first, want) = cell.get();
    assert_eq!((first, cell.version()), (1, 1));
    assert!(want.keys.is_empty());
    let second = cell.set(Want {
        keys: vec![key(1)],
        ..Want::default()
    });
    assert_eq!(second, 2);
    assert_eq!(cell.get().1.keys, [key(1)]);
    assert_eq!(cell.version(), 2);

    let gap = Gap {
        last: 100,
        resume: 104,
        cause: GapCause::Detached,
    };
    assert_eq!(gap.slots(), 101..=104);
    assert!(Gap {
        last: 7,
        resume: 7,
        cause: GapCause::Started
    }
    .slots()
    .is_empty());
    assert_eq!(
        GapCause::ALL.map(GapCause::word),
        [
            "started",
            "detached",
            "announced",
            "parent_missing",
            "overflow"
        ]
    );
    assert_eq!(
        SlotStatus::ALL.map(SlotStatus::word),
        ["processed", "confirmed", "finalized", "dead"]
    );
    assert_eq!(
        Why::ALL.map(Why::word),
        ["stopped", "silent", "ended", "broken", "refused", "cut"]
    );
    assert_eq!(Lane::ALL.map(Lane::word), ["immediate", "background"]);
    assert_eq!(ReadError::Limited { wait_ms: 5 }.word(), "limited");
}

#[test]
fn a_note_keeps_256_reads_and_says_it_cut_the_rest() {
    let reads = (0..=255u8).map(key);
    let note = PoolNote::new(key(1), VenueId(3), [key(2), key(3)], reads.clone(), 9);
    assert_eq!((note.reads.len(), note.cut), (256, false));
    let note = PoolNote::new(
        key(1),
        VenueId(3),
        [key(2), key(3)],
        reads.chain([key(0)]),
        9,
    );
    assert_eq!((note.reads.len(), note.cut, note.seen_slot), (256, true, 9));
}

#[test]
fn the_baseline_is_every_extra_off() {
    let base = Abilities::default();
    assert_eq!(base, Abilities::baseline());
    assert!(
        !(base.transactions
            || base.block_meta
            || base.slot_parents
            || base.dead_slots
            || base.write_order)
    );
    assert!(
        !(base.cause || base.gap_notice || base.blocks || base.program_scan || base.market_lookup)
    );
    assert!(!(base.retry_after_ms || base.trade_feed || base.block_stats));
    assert_eq!(
        (base.from_slot, base.max_keys, base.max_owner_filters),
        (None, 1000, 1)
    );
    assert_eq!(base.max_message_bytes, 64 << 20);
    assert!(base.retry_codes.is_empty());
}

#[test]
fn a_stop_wakes_whoever_sleeps_on_it() {
    let stop = Stop::new();
    assert!(
        !stop.sleep(Duration::from_millis(5)),
        "not stopped: it slept"
    );
    let other = stop.clone();
    let started = Instant::now();
    let sleeper = std::thread::spawn(move || other.sleep(Duration::from_secs(30)));
    std::thread::sleep(Duration::from_millis(20));
    stop.stop();
    assert!(sleeper.join().expect("it slept"), "woken by the stop");
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(stop.is_stopped() && stop.sleep(Duration::from_secs(30)));
    // A time too long for the clock sleeps until the stop, and no panic.
    assert!(stop.sleep(Duration::MAX));
    let stop = Stop::new();
    let other = stop.clone();
    let sleeper = std::thread::spawn(move || other.sleep(Duration::MAX));
    std::thread::sleep(Duration::from_millis(20));
    stop.stop();
    assert!(sleeper.join().expect("it slept"), "woken by the stop");
}

/// A feed of a script: it pushes its events, waits where the sink is
/// full, and ends when told to stop.
struct Script(Vec<Event>);

impl Feed for Script {
    fn abilities(&self) -> Abilities {
        Abilities {
            write_order: true,
            ..Abilities::baseline()
        }
    }

    fn run(
        self: Box<Self>,
        want: Arc<WantCell>,
        mut sink: Box<dyn Sink>,
        stop: Stop,
    ) -> Result<(), FeedError> {
        let (_, want) = want.get();
        for mut event in self.0.into_iter().chain([Event::Closed(Why::Stopped)]) {
            if let Event::Account(w) = &event {
                if !want.takes(&w.key, &w.owner, &w.data) {
                    continue;
                }
            }
            loop {
                match sink.push(event) {
                    Pushed::Taken => break,
                    Pushed::Full(again) if !stop.sleep(Duration::from_millis(1)) => event = again,
                    Pushed::Full(_) => return Ok(()),
                }
            }
        }
        Ok(())
    }
}

/// A sink that is full every other push.
struct Every2 {
    events: Arc<Mutex<Vec<Event>>>,
    turn: u32,
}

impl Sink for Every2 {
    fn push(&mut self, e: Event) -> Pushed {
        self.turn += 1;
        if self.turn % 2 == 1 {
            return Pushed::Full(e);
        }
        self.events.lock().expect("events").push(e);
        Pushed::Taken
    }
}

#[test]
fn a_feed_written_elsewhere_runs_through_the_trait() {
    let write = |k: u8, slot| AccountWrite {
        key: key(k),
        owner: key(1),
        lamports: 1,
        data: Arc::from(vec![7u8, 7]),
        slot,
        order: WriteOrder::new(1, slot).expect("an order"),
        cause: None,
    };
    let script = vec![
        Event::Opened(SessionOpened {
            session: 1,
            replays_from: None,
        }),
        Event::Account(write(2, 10)),
        Event::Account(write(3, 10)),
        Event::Slot(SlotSeen {
            slot: 10,
            parent: Some(9),
            status: SlotStatus::Processed,
        }),
    ];
    let feed: Box<dyn Feed> = Box::new(Script(script));
    assert!(feed.abilities().write_order);
    let want = Arc::new(WantCell::new(Want {
        keys: vec![key(2)],
        ..Want::default()
    }));
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Box::new(Every2 {
        events: events.clone(),
        turn: 0,
    });
    feed.run(want, sink, Stop::new()).expect("it ran");
    let events = events.lock().expect("events");
    assert_eq!(events.len(), 4, "{events:?}");
    assert!(
        matches!(&events[1], Event::Account(w) if w.key == key(2)),
        "only what is wanted"
    );
    assert_eq!(events[3], Event::Closed(Why::Stopped));
}

/// A reader of a map, where one key is limited.
struct Map(HashMap<Address, Account>);

impl Reader for Map {
    fn abilities(&self) -> Abilities {
        Abilities::baseline()
    }

    fn accounts<'a>(&'a self, keys: &'a [Address], _: Lane) -> Reading<'a, Vec<Read>> {
        Box::pin(async move {
            if keys.contains(&key(0)) {
                return Err(ReadError::Limited { wait_ms: 250 });
            }
            Ok(keys
                .iter()
                .map(|k| Read {
                    key: *k,
                    slot: 5,
                    account: self.0.get(k).cloned(),
                })
                .collect())
        })
    }

    fn block_writes<'a>(&'a self, slot: u64) -> Reading<'a, Option<Vec<Address>>> {
        Box::pin(async move { Ok(slot.is_multiple_of(2).then(Vec::new)) })
    }

    fn scan<'a>(&'a self, f: &'a ScanFilter) -> Reading<'a, Vec<Address>> {
        Box::pin(async move {
            Ok(self
                .0
                .iter()
                .filter(|(_, a)| f.takes(&a.owner, &a.data))
                .map(|(k, _)| *k)
                .collect())
        })
    }

    fn pools_of<'a>(&'a self, _: &'a Address) -> Reading<'a, Option<Vec<PoolNote>>> {
        Box::pin(async { Ok(None) })
    }

    fn blockhash<'a>(&'a self) -> Reading<'a, Blockhash> {
        Box::pin(async {
            Ok(Blockhash {
                hash: [1; 32],
                last_valid_block_height: 300,
                slot: 5,
            })
        })
    }

    fn priority_fees<'a>(&'a self, accounts: &'a [Address]) -> Reading<'a, Vec<u64>> {
        Box::pin(async move { Ok(vec![0; accounts.len()]) })
    }
}

/// Polls `f` until it is ready, on this thread.
fn block_on<T>(f: impl Future<Output = T>) -> T {
    let mut cx = Context::from_waker(Waker::noop());
    let mut f = Box::pin(f);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
    }
}

#[test]
fn a_reader_written_elsewhere_answers_through_the_trait() {
    let account = Account {
        data: Arc::from(vec![1u8, 2, 3]),
        owner: key(1),
        lamports: 9,
    };
    let reader: Arc<dyn Reader> = Arc::new(Map(HashMap::from([(key(4), account.clone())])));
    let keys = [key(4), key(6)];
    let read = block_on(reader.accounts(&keys, Lane::Immediate)).expect("read");
    assert_eq!(
        read,
        [
            Read {
                key: key(4),
                slot: 5,
                account: Some(account)
            },
            Read {
                key: key(6),
                slot: 5,
                account: None
            }
        ]
    );
    assert_eq!(
        block_on(reader.accounts(&[key(0)], Lane::Background)),
        Err(ReadError::Limited { wait_ms: 250 })
    );
    assert_eq!(block_on(reader.block_writes(7)), Ok(None), "a skipped slot");
    let scan = ScanFilter {
        program: key(1),
        data_len: Some(3),
        at: vec![(1, vec![2])],
    };
    assert_eq!(block_on(reader.scan(&scan)), Ok(vec![key(4)]));
    assert_eq!(block_on(reader.pools_of(&key(2))), Ok(None), "not offered");
    assert_eq!(
        block_on(reader.blockhash()).map(|b| b.last_valid_block_height),
        Ok(300)
    );
    assert_eq!(block_on(reader.priority_fees(&keys)), Ok(vec![0, 0]));
    // Sent to another thread, as the router does.
    let other = reader.clone();
    let fees = std::thread::spawn(move || block_on(other.priority_fees(&[key(1)])))
        .join()
        .expect("ran");
    assert_eq!(fees, Ok(vec![0]));
}
