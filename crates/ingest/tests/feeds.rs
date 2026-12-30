//! **The loop and its feeds**: what is posted is applied at once while the
//! feed is silent; a queue full two seconds cuts, with a hole; two feeds
//! are never merged; the loop runs on a thread of its own; a lost write
//! and a dead slot the journal no longer holds are read again, none
//! dropped.

mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use common::{key, store, wait_until, write, Keep, StopOnDrop, OWNER};
use dad_ingest::model::Recorder;
use dad_ingest::WriteOrder;
use dad_ingest::{
    inbox, queue, run, spawn, standby, AccountWrite, Ask, Asked, Event, Evicted, Follower, Freed,
    GapCause, Job, NotStarted, Pushed, Put, Repair, Repairs, Role, Sink, SlotSeen, SlotStatus,
    Stop, Store, TxSeen, Writer, QUEUE_BYTES, THREAD,
};
use dad_source::{Abilities, IxSeen, OwnerFilter, Read, ReadError, SessionOpened, Want, Why};
use dad_store::{Account, Address, Got};

fn slot(slot: u64) -> Event {
    Event::Slot(SlotSeen {
        slot,
        parent: None,
        status: SlotStatus::Processed,
    })
}

fn account(k: u8, slot: u64, tag: u8) -> Event {
    Event::Account(write(k, slot, tag))
}

/// Pushes `e`, waiting while the sink is full.
fn push(sink: &mut dyn Sink, mut e: Event) {
    loop {
        match sink.push(e) {
            Pushed::Taken => return,
            Pushed::Full(back) => {
                e = back;
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
}

fn held(store: &Store, k: u8) -> Option<(u8, u64)> {
    match store.get(&key(k)) {
        Got::Present(a, slot, _) => Some((a.data[1], slot)),
        _ => None,
    }
}

/// Where the kernel says how the calling thread is scheduled; `None`
/// where it does not.
fn schedule() -> Option<PathBuf> {
    let own = std::fs::read_link("/proc/thread-self").ok()?;
    Some(Path::new("/proc").join(own).join("schedstat"))
}

/// **How long the thread of `schedule` has waited for a processor**, ready
/// to run, since it started; zero where the kernel does not say.
fn queued(schedule: Option<&Path>) -> Duration {
    let said = schedule.and_then(|path| std::fs::read_to_string(path).ok());
    let nanos = said.and_then(|s| s.split_whitespace().nth(1)?.parse().ok());
    Duration::from_nanos(nanos.unwrap_or(0))
}

/// **An inbox item is applied within 250 µs while the feed is silent**:
/// the post wakes the loop, it does not wait for the feed's next word
/// (red: the loop not woken by a post, it waits for the feed or its own
/// time to look again). The median of 200 posts, one a millisecond.
///
/// What is timed is the loop's: the time its thread was awake and every
/// processor was another's is the machine's, and is taken off, as the
/// kernel counts it. A loop asleep waits for no processor.
#[test]
fn what_is_posted_is_applied_within_250_us_while_the_feed_is_silent() {
    let store = store();
    let (queue, sink) = queue(QUEUE_BYTES);
    let (inbox, poster) = inbox();
    let stop = Stop::new();
    let (applied, heard) = mpsc::channel::<(Instant, Duration)>();
    let (started, its) = mpsc::channel::<Option<PathBuf>>();
    let mut waits = std::thread::scope(|s| {
        let _guard = StopOnDrop(stop.clone());
        let looping = {
            let (store, stop) = (store.clone(), stop.clone());
            s.spawn(move || {
                started.send(schedule()).unwrap();
                run(queue, inbox, store.writer().unwrap(), Recorder::new(), stop)
            })
        };
        let its = its.recv().unwrap();
        let mut waits = Vec::new();
        for _ in 0..200 {
            std::thread::sleep(Duration::from_millis(1));
            let (applied, path) = (applied.clone(), its.clone());
            let before = queued(its.as_deref());
            let posted = Instant::now();
            poster.post(Ask::Opened(Box::new(
                move |_: &mut Writer<'_>, _: &mut dyn Follower| {
                    let at = Instant::now();
                    let _ = applied.send((at, queued(path.as_deref())));
                },
            )));
            let (at, after) = heard.recv_timeout(Duration::from_secs(5)).unwrap();
            waits.push(
                at.duration_since(posted)
                    .saturating_sub(after.saturating_sub(before)),
            );
        }
        stop.stop();
        looping.join().unwrap();
        waits
    });
    drop(sink);
    waits.sort();
    let median = waits[waits.len() / 2];
    assert!(median < Duration::from_micros(250), "median {median:?}");
}

/// A follower whose first write blocks the loop `hold` long.
struct Slow {
    inner: Recorder,
    hold: Duration,
    held: bool,
}

impl Follower for Slow {
    fn role(&self, w: &AccountWrite) -> Option<Role> {
        self.inner.role(w)
    }
    fn written(&mut self, w: &mut Writer<'_>, put: &Put, write: &AccountWrite) {
        if !self.held {
            self.held = true;
            std::thread::sleep(self.hold);
        }
        self.inner.written(w, put, write);
    }
    fn transaction(&mut self, w: &mut Writer<'_>, tx: &TxSeen) {
        self.inner.transaction(w, tx);
    }
    fn boundary(&mut self, w: &mut Writer<'_>) {
        self.inner.boundary(w);
    }
    fn forget(&mut self, store: &Store, victim: Evicted) -> Freed {
        self.inner.forget(store, victim)
    }
}

/// **A queue full for two seconds cuts with a hole**: the loop stuck on
/// one write for three seconds, the feed is not stuck with it past two;
/// what it pushed meanwhile is dropped, the hole noted (overflow), the
/// coverage moved past it and its repair planned (red: a queue that never
/// cuts: the feed waits for the loop, and no hole is noted).
#[test]
fn a_queue_full_for_two_seconds_cuts_with_a_hole() {
    let store = store();
    let (queue, mut sink) = queue(64 << 10);
    let (inbox, _poster) = inbox();
    let repairs = inbox.repairs();
    let stop = Stop::new();
    let follower = Slow {
        inner: Recorder::new().claims(OWNER, Role::Pool),
        hold: Duration::from_secs(3),
        held: false,
    };
    let fed = std::thread::scope(|s| {
        let _guard = StopOnDrop(stop.clone());
        let looping = {
            let (store, stop) = (store.clone(), stop.clone());
            s.spawn(move || run(queue, inbox, store.writer().unwrap(), follower, stop))
        };
        let began = Instant::now();
        let mut fed = Duration::ZERO;
        for n in 10..3_000u64 {
            let mut big = write(1, n, 1);
            big.data = vec![1; 1_024].into();
            push(&mut sink, Event::Account(big));
            push(&mut sink, slot(n));
            if n == 2_000 {
                fed = began.elapsed();
            }
            if n > 2_000 {
                // The loop takes again: the feed goes on, slower.
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        assert!(wait_until(10, || held(&store, 1).is_some_and(|(_, at)| at == 2_999)));
        stop.stop();
        looping.join().unwrap();
        fed
    });
    let r = repairs.report();
    assert_eq!(r.gaps_of(GapCause::Overflow), 1, "{r:?}");
    let c = store.coverage();
    assert!(c.covered_since > 10 && c.covered_since < 3_000, "{c:?}");
    assert!(
        fed < Duration::from_millis(2_900),
        "the feed waited for the loop: {fed:?}"
    );
}

/// **Two feeds, never merged**: the standby's writes never reach the
/// store while the feed of record gives slots; both silent, nothing
/// switches; once it is silent and the standby is not, the standby
/// becomes the feed of record, asked for what the router wants while the
/// old one is asked for nothing, with a hole from the head to its first
/// write; the old one's writes are dropped from then on (red: the two
/// queues read alike; a switch to a silent standby).
#[test]
fn two_feeds_are_never_merged_and_the_standby_takes_over_with_a_hole() {
    let store = store();
    let want = Want {
        owners: vec![OwnerFilter {
            owner: OWNER,
            prefix: Vec::new(),
            len: None,
            at: None,
        }],
        keys: Vec::new(),
        programs: Vec::new(),
    };
    let (queue, pair) = standby(QUEUE_BYTES, want.clone());
    let queue = queue.silent(Duration::from_millis(200));
    let (inbox, _poster) = inbox();
    let repairs = inbox.repairs();
    let stop = Stop::new();
    let [mut a, mut b] = pair.sinks;
    let switch = pair.switch.clone();
    let n = std::thread::scope(|s| {
        let _guard = StopOnDrop(stop.clone());
        let looping = {
            let (store, stop) = (store.clone(), stop.clone());
            s.spawn(move || {
                let follower = Recorder::new().claims(OWNER, Role::Pool);
                run(queue, inbox, store.writer().unwrap(), follower, stop)
            })
        };
        push(&mut a, account(1, 10, 0xA));
        push(&mut a, slot(10));
        // The standby streams what it should not: dropped.
        push(&mut b, account(1, 11, 0xB));
        push(&mut b, slot(11));
        assert!(wait_until(5, || repairs.report().dropped_standby >= 1));
        assert_eq!(held(&store, 1), Some((0xA, 10)));
        // Both silent: no switch, however long.
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!((repairs.report().switches, switch.record()), (0, 0));
        // The feed of record goes silent; the standby gives slots.
        let mut n = 12;
        assert!(wait_until(5, || {
            push(&mut b, slot(n));
            n += 1;
            std::thread::sleep(Duration::from_millis(10));
            repairs.report().switches == 1
        }));
        assert_eq!(switch.record(), 1);
        assert_eq!(*pair.wants[1].get().1, want);
        assert_eq!(*pair.wants[0].get().1, Want::default());
        // The old feed's writes are dropped; the new one's applied.
        push(&mut a, account(1, n + 1, 0xC));
        push(&mut b, account(1, n + 2, 0xD));
        assert!(wait_until(5, || held(&store, 1).is_some_and(|(tag, _)| tag == 0xD)));
        stop.stop();
        looping.join().unwrap();
        n
    });
    let r = repairs.report();
    assert_eq!(r.gaps_of(GapCause::Detached), 1, "{r:?}");
    assert_eq!(store.coverage().covered_since, n + 2);
    assert!(r.dropped_standby >= 1);
    assert_eq!(held(&store, 1).map(|(tag, _)| tag), Some(0xD));
}

/// A follower that writes down the thread it is told on.
#[derive(Clone, Default)]
struct Where(Arc<Mutex<Vec<String>>>);

impl Follower for Where {
    fn role(&self, _w: &AccountWrite) -> Option<Role> {
        Some(Role::Pool)
    }
    fn written(&mut self, _w: &mut Writer<'_>, _put: &Put, _write: &AccountWrite) {
        let name = std::thread::current().name().unwrap_or("").to_string();
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(name);
    }
    fn transaction(&mut self, _w: &mut Writer<'_>, _tx: &TxSeen) {}
    fn boundary(&mut self, _w: &mut Writer<'_>) {}
    fn forget(&mut self, _store: &Store, _victim: Evicted) -> Freed {
        Freed::NOTHING
    }
}

/// **The writer's thread is never a worker's, and is handed
/// out once.** The loop runs on a thread of its own, named; a second loop
/// on the same store does not start (red: the loop run on the thread that
/// asked for it).
#[test]
fn the_loop_runs_on_a_thread_of_its_own_and_once_a_store() {
    let store = store();
    let (queue, mut sink) = queue(QUEUE_BYTES);
    let (inbox, _poster) = inbox();
    let stop = Stop::new();
    let seen = Where::default();
    let handle = spawn(store.clone(), queue, inbox, seen.clone(), stop.clone()).unwrap();
    let _guard = StopOnDrop(stop.clone());
    push(&mut sink, account(1, 10, 1));
    assert!(wait_until(5, || !seen.0.lock().unwrap().is_empty()));
    let me = std::thread::current().name().map(str::to_string);
    let names = seen.0.lock().unwrap().clone();
    assert_eq!(names, [THREAD.to_string()]);
    assert_ne!(Some(THREAD.to_string()), me);
    let (other, _sink) = dad_ingest::queue(QUEUE_BYTES);
    let (posted, _poster) = dad_ingest::inbox();
    let again = spawn(store, other, posted, Where::default(), stop.clone());
    assert_eq!(again.err(), Some(NotStarted::Taken));
    stop.stop();
    assert!(handle.join().unwrap().told);
}

/// Takes the next job, five seconds at most.
fn job(repairs: &Repairs) -> Job {
    repairs
        .next(&Stop::new(), Duration::from_secs(5))
        .expect("a job")
}

fn reads(job: &Job, slot: u64, tag: u8) -> Vec<Read> {
    let Asked::Accounts(keys) = job.asked() else {
        panic!("{job:?}")
    };
    keys.iter()
        .map(|k| Read {
            key: *k,
            slot,
            account: Some(Account {
                data: vec![k.as_ref()[0], tag, slot as u8].into(),
                owner: OWNER,
                lamports: 1_000,
            }),
        })
        .collect()
}

/// A write the feed loses: the account 1 put at slot 10, a transaction at
/// slot 20 that passes it writable, and 64 slots on with no write of it.
fn lose_a_write(feed: &mut dyn Sink) {
    push(feed, account(1, 10, 1));
    push(feed, slot(10));
    let mut signature = [7u8; 64];
    signature[0] = 20;
    push(
        feed,
        Event::Transaction(TxSeen {
            signature,
            slot: 20,
            index: 0,
            ok: true,
            keys: vec![key(1), OWNER],
            writable: vec![true, false],
            signers: None,
            instructions: vec![IxSeen {
                program: 1,
                accounts: vec![0],
                data: Vec::new(),
                outer: 0,
                inner: None,
                stack_height: None,
            }],
            balances: Vec::new(),
        }),
    );
    for n in 20..=84 {
        push(feed, slot(n));
    }
}

/// **A lost write is read again until read,
/// none dropped.** A transaction writes the account 1 and its write never
/// comes; 64 slots on it is read alone: the job dropped unanswered comes
/// back, the one that failed too, the one read puts it (red: the first
/// error drops the key).
#[test]
fn a_lost_write_is_read_alone_until_read() {
    let store = store();
    let (queue, sink) = queue(QUEUE_BYTES);
    let sink = Arc::new(Mutex::new(sink));
    let mut feed = Keep(sink);
    let (inbox, _poster) = inbox();
    let repairs = inbox.repairs();
    let stop = Stop::new();
    std::thread::scope(|s| {
        let _guard = StopOnDrop(stop.clone());
        let looping = {
            let (store, stop) = (store.clone(), stop.clone());
            s.spawn(move || {
                let follower = Recorder::new().claims(OWNER, Role::Pool);
                run(queue, inbox, store.writer().unwrap(), follower, stop)
            })
        };
        lose_a_write(&mut feed);
        let first = job(&repairs);
        assert_eq!(
            (first.repair(), first.asked()),
            (Repair::Lost, Asked::Accounts(&[key(1)]))
        );
        drop(first);
        let second = job(&repairs);
        assert_eq!(second.asked(), Asked::Accounts(&[key(1)]));
        second.failed(ReadError::Timeout);
        let third = job(&repairs);
        let read = reads(&third, 90, 0x77);
        third.read(read);
        assert!(wait_until(5, || held(&store, 1) == Some((0x77, 90))));
        stop.stop();
        looping.join().unwrap();
    });
    let r = repairs.report();
    assert_eq!(
        (
            r.lost_expected,
            r.lost_missed,
            r.lost_asked,
            r.lost_read,
            r.returned,
            r.failed
        ),
        (1, 1, 3, 1, 1, 1),
        "{r:?}"
    );
}

/// **An aged mint read past the slot held is done, whatever the node's
/// lag**: a transfer at slot 760 names a mint held since slot 10; the node,
/// two slots behind the feed, answers at 758, and the backlog empties (red:
/// the mint was wanted at the transfer's slot and waited 75 slots, and with
/// one coming every second the backlog never emptied, and the repair, no
/// hole nor dead slot making progress, read as stalled).
#[test]
fn an_aged_mint_read_by_a_node_behind_the_feed_empties_the_backlog() {
    use dad_ingest::lost::MINT_AGE;
    use dad_token::address::TOKEN_2022_PROGRAM;
    let store = store();
    let (queue, sink) = queue(QUEUE_BYTES);
    let sink = Arc::new(Mutex::new(sink));
    let mut feed = Keep(sink);
    let (inbox, _poster) = inbox();
    let repairs = inbox.repairs();
    let stop = Stop::new();
    let at = 10 + MINT_AGE;
    std::thread::scope(|s| {
        let _guard = StopOnDrop(stop.clone());
        let looping = {
            let (store, stop) = (store.clone(), stop.clone());
            s.spawn(move || {
                let follower = Recorder::new().claims(TOKEN_2022_PROGRAM, Role::Pool);
                run(queue, inbox, store.writer().unwrap(), follower, stop)
            })
        };
        push(
            &mut feed,
            Event::Account(AccountWrite {
                key: key(5),
                owner: TOKEN_2022_PROGRAM,
                lamports: 1_461_600,
                data: mint_bytes(1_000_000).into(),
                slot: 10,
                order: WriteOrder::UNKNOWN,
                cause: None,
            }),
        );
        push(&mut feed, slot(10));
        for n in (100..at).step_by(100) {
            push(&mut feed, slot(n));
        }
        push(&mut feed, slot(at - 1));
        push(
            &mut feed,
            token_call(at, 0, true, TOKEN_2022_PROGRAM, call(12, 1), false),
        );
        push(&mut feed, slot(at));
        let asked = job(&repairs);
        assert_eq!(
            (asked.repair(), asked.asked()),
            (Repair::Lost, Asked::Accounts(&[key(5)]))
        );
        asked.read(vec![Read {
            key: key(5),
            slot: at - 2,
            account: Some(Account {
                data: mint_bytes(999_000).into(),
                owner: TOKEN_2022_PROGRAM,
                lamports: 1_461_600,
            }),
        }]);
        assert!(wait_until(5, || supply_held(&store, 5) == Some((999_000, at - 2))));
        push(&mut feed, slot(at + 1));
        assert!(
            wait_until(5, || repairs.report().backlog == 0),
            "{:?}",
            repairs.report()
        );
        stop.stop();
        looping.join().unwrap();
    });
    let r = repairs.report();
    assert_eq!((r.lost_aged_mints, r.lost_read), (1, 1), "{r:?}");
}

/// **A lost write read as the store held it is counted unchanged**: the
/// transaction passed the account writable and left it as it was, which
/// no feed streams; a read of other bytes is not (red: every lost write
/// read is one the feed lost).
#[test]
fn a_lost_write_read_as_held_is_counted_unchanged() {
    for same in [true, false] {
        let store = store();
        let (queue, sink) = queue(QUEUE_BYTES);
        let sink = Arc::new(Mutex::new(sink));
        let mut feed = Keep(sink);
        let (inbox, _poster) = inbox();
        let repairs = inbox.repairs();
        let stop = Stop::new();
        std::thread::scope(|s| {
            let _guard = StopOnDrop(stop.clone());
            let looping = {
                let (store, stop) = (store.clone(), stop.clone());
                s.spawn(move || {
                    let follower = Recorder::new().claims(OWNER, Role::Pool);
                    run(queue, inbox, store.writer().unwrap(), follower, stop)
                })
            };
            lose_a_write(&mut feed);
            let asked = job(&repairs);
            assert_eq!(asked.repair(), Repair::Lost);
            let Got::Present(held, ..) = store.get(&key(1)) else {
                panic!("held")
            };
            let mut read = reads(&asked, 90, 0x77);
            if same {
                read[0].account = Some(held);
            }
            asked.read(read);
            assert!(wait_until(5, || matches!(
                store.get(&key(1)),
                Got::Present(_, 90, _)
            )));
            stop.stop();
            looping.join().unwrap();
        });
        let r = repairs.report();
        assert_eq!(
            (r.lost_read, r.lost_unchanged),
            (1, u64::from(same)),
            "{r:?}"
        );
    }
}

/// **The fork the chain takes is taken as soon as a slot processed shows
/// it**: the account 1 is written at 100, then at 104 on a fork; the slots
/// 102 and 103, built on 100, write it again below 104, refused and held
/// back; 105, built on 103, shows 104 left, and the store holds 102's then
/// 103's write at once, with no read; the account 2, written only at 104, is held unverified (its pools
/// behind the gate) until read (red: 104's write held until a read past
/// 104, whatever the fork processed).
#[test]
fn the_fork_taken_is_taken_as_soon_as_a_slot_processed_shows_it() {
    let store = store();
    let (queue, sink) = queue(QUEUE_BYTES);
    let sink = Arc::new(Mutex::new(sink));
    let mut feed = Keep(sink);
    let (inbox, _poster) = inbox();
    let repairs = inbox.repairs();
    let stop = Stop::new();
    let processed = |slot: u64, parent: u64| {
        Event::Slot(SlotSeen {
            slot,
            parent: Some(parent),
            status: SlotStatus::Processed,
        })
    };
    std::thread::scope(|s| {
        let _guard = StopOnDrop(stop.clone());
        let looping = {
            let (store, stop) = (store.clone(), stop.clone());
            s.spawn(move || {
                let follower = Recorder::new().claims(OWNER, Role::Pool);
                run(queue, inbox, store.writer().unwrap(), follower, stop)
            })
        };
        push(&mut feed, account(1, 100, 0xA0));
        push(&mut feed, processed(100, 99));
        push(&mut feed, account(1, 104, 0xF0));
        push(&mut feed, account(2, 104, 0xF0));
        push(&mut feed, processed(104, 100));
        push(&mut feed, account(1, 102, 0xA2));
        push(&mut feed, processed(102, 100));
        push(&mut feed, account(1, 103, 0xA3));
        push(&mut feed, processed(103, 102));
        assert!(wait_until(5, || matches!(
            store.get(&key(1)),
            Got::Present(_, 104, _)
        )));
        push(&mut feed, processed(105, 103));
        assert!(
            wait_until(5, || matches!(store.get(&key(1)), Got::Present(_, 103, _))),
            "{:?}",
            store.get(&key(1))
        );
        assert!(store.unverified(104), "the fork left, until read");
        assert!(!store.unverified(103), "the fork taken");
        let asked = job(&repairs);
        assert_eq!(
            (asked.repair(), asked.asked()),
            (Repair::Dead, Asked::Accounts(&[key(2)]))
        );
        // 105 confirmed: 104 settled as left; its write come late is never
        // put (red: put, and held until written over).
        push(
            &mut feed,
            Event::Slot(SlotSeen {
                slot: 105,
                parent: Some(103),
                status: SlotStatus::Confirmed,
            }),
        );
        push(&mut feed, account(1, 104, 0xF1));
        push(&mut feed, processed(106, 105));
        assert!(wait_until(5, || store.head() >= 106));
        assert!(matches!(store.get(&key(1)), Got::Present(_, 103, _)));
        stop.stop();
        looping.join().unwrap();
    });
    let r = repairs.report();
    assert_eq!(
        (
            r.forks_at_tip,
            r.forks_alive,
            r.fork_writes_taken,
            r.fork_writes_late
        ),
        (1, 2, 2, 1),
        "{r:?}"
    );
}

/// **A dead slot the journal no longer holds is read as a hole is**: what
/// the store holds at it, found by a walk, unverified until read at a
/// later slot; a read at the dead slot itself is asked again (red: such a
/// slot taken as one that wrote nothing; a read at the dead slot taken).
#[test]
fn a_dead_slot_out_of_the_journal_is_walked_and_read_again() {
    let store = store();
    let (queue, sink) = queue(QUEUE_BYTES);
    let sink = Arc::new(Mutex::new(sink));
    let mut feed = Keep(sink);
    let (inbox, _poster) = inbox();
    let repairs = inbox.repairs();
    let stop = Stop::new();
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        let _guard = StopOnDrop(stop.clone());
        let looping = {
            let (store, stop) = (store.clone(), stop.clone());
            s.spawn(move || {
                let follower = Recorder::new().claims(OWNER, Role::Pool);
                run(queue, inbox, store.writer().unwrap(), follower, stop)
            })
        };
        push(&mut feed, account(9, 100, 1));
        push(&mut feed, account(10, 101, 1));
        for n in 100..=400 {
            push(&mut feed, slot(n));
        }
        push(
            &mut feed,
            Event::Slot(SlotSeen {
                slot: 100,
                parent: None,
                status: SlotStatus::Dead,
            }),
        );
        let walked = job(&repairs);
        assert_eq!(
            (walked.repair(), walked.asked()),
            (Repair::Dead, Asked::Accounts(&[key(9)]))
        );
        assert!(store.unverified(100) && !store.unverified(101));
        // A node still on the dead fork answers at the dead slot itself:
        // no answer, asked again.
        let read = reads(&walked, 100, 0x44);
        walked.read(read);
        let again = job(&repairs);
        assert_eq!(
            (again.repair(), again.asked()),
            (Repair::Dead, Asked::Accounts(&[key(9)]))
        );
        assert!(store.unverified(100));
        let read = reads(&again, 401, 0x55);
        again.read(read);
        assert!(wait_until(5, || store.dead_slots().is_empty()));
        done.store(true, Ordering::Release);
        stop.stop();
        looping.join().unwrap();
    });
    assert!(done.load(Ordering::Acquire));
    assert_eq!(held(&store, 9), Some((0x55, 401)));
    assert!(!store.unverified(100));
    assert_eq!(repairs.report().dead_unjournaled, 1);
}

/// **A hole read again is read freshest first**: what was written within
/// 1,024 slots of its end, then within 16,384, then the rest (red: one
/// walk in the store's order).
#[test]
fn a_hole_read_again_is_read_freshest_first() {
    let store = store();
    let (queue, sink) = queue(QUEUE_BYTES);
    let sink = Arc::new(Mutex::new(sink));
    let mut feed = Keep(sink);
    let (inbox, _poster) = inbox();
    let repairs = inbox.repairs();
    let stop = Stop::new();
    let end = 20_000u64;
    // Ten accounts in each band, the bands' keys mixed in the store.
    let band = |k: u8| match k % 3 {
        0 => end - 500,
        1 => end - 5_000,
        _ => end - 18_000,
    };
    std::thread::scope(|s| {
        let _guard = StopOnDrop(stop.clone());
        let looping = {
            let (store, stop) = (store.clone(), stop.clone());
            s.spawn(move || {
                let follower = Recorder::new().claims(OWNER, Role::Pool);
                run(queue, inbox, store.writer().unwrap(), follower, stop)
            })
        };
        for k in 1..=30u8 {
            push(&mut feed, account(k, band(k), k));
        }
        push(
            &mut feed,
            Event::Gap(dad_ingest::Gap {
                last: end - 1,
                resume: end,
                cause: GapCause::Announced,
            }),
        );
        let first = job(&repairs);
        let Asked::Accounts(keys) = first.asked() else {
            panic!("{first:?}")
        };
        let slots: Vec<u64> = keys.iter().map(|k| band(k.as_ref()[0])).collect();
        assert_eq!(slots.len(), 30);
        let mut sorted = slots.clone();
        sorted.sort_by(|a, b| b.cmp(a));
        assert_eq!(slots, sorted, "freshest first");
        stop.stop();
        looping.join().unwrap();
    });
}

/// A provider and what its feed costs: each write of it takes [`Dear::FEED`]
/// of the writer, each account read again [`Dear::READ`], and it sends nine
/// tenths of what the writer has time for. **Its clock is the work the
/// writer did**, so that a busy machine slows both alike.
///
/// Where [`Dear::SENDS`] of its writes wait, it cuts the client as too slow
/// and is back, slots later, once what it sent was taken.
struct Dear {
    inner: Recorder,
    sink: Keep,
    /// The slot it sends, for the node that reads again.
    at: Arc<AtomicU64>,
    /// How often it cut.
    cuts: Arc<AtomicU64>,
    /// What it owes by its clock, in writes; those sent and not taken.
    owed: f64,
    waiting: u64,
    sent: u64,
    away: bool,
}

impl Dear {
    const FEED: Duration = Duration::from_micros(200);
    const READ: Duration = Duration::from_micros(100);
    const SENDS: u64 = 400;
    const SLOT: u64 = 1_000;

    fn send(&mut self, e: Event) {
        assert!(matches!(self.sink.push(e), Pushed::Taken), "the queue full");
    }

    /// The provider's turn, after `took` of the writer's time.
    fn sends(&mut self, took: Duration) {
        if self.away {
            if self.waiting > 0 {
                return;
            }
            let last = self.at.load(Ordering::Relaxed);
            self.away = false;
            self.owed = 0.0;
            self.at.store(last + 10, Ordering::Relaxed);
            self.send(Event::Gap(dad_ingest::Gap {
                last,
                resume: last + 10,
                cause: GapCause::Detached,
            }));
        }
        self.owed += 0.9 * took.as_secs_f64() / Dear::FEED.as_secs_f64();
        // One waits at least: the writer is never without its feed.
        while self.owed >= 1.0 || self.waiting == 0 {
            self.owed = (self.owed - 1.0).max(0.0);
            self.waiting += 1;
            self.sent += 1;
            if self.sent.is_multiple_of(Dear::SLOT) {
                let next = self.at.fetch_add(1, Ordering::Relaxed) + 1;
                self.send(slot(next));
            }
            let at = self.at.load(Ordering::Relaxed);
            self.send(Event::Account(AccountWrite {
                data: vec![self.sent as u8; 4 << 10].into(),
                ..write(1, at, 0)
            }));
        }
        if self.waiting >= Dear::SENDS {
            self.away = true;
            self.cuts.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl Follower for Dear {
    fn role(&self, w: &AccountWrite) -> Option<Role> {
        self.inner.role(w)
    }
    fn written(&mut self, _w: &mut Writer<'_>, _put: &Put, write: &AccountWrite) {
        // Those held before the provider's first write are not of its time.
        let fed = write.key == key(1);
        if !fed && self.sent == 0 {
            return;
        }
        let took = if fed { Dear::FEED } else { Dear::READ };
        let began = Instant::now();
        while began.elapsed() < took {
            std::hint::spin_loop();
        }
        self.waiting = self.waiting.saturating_sub(u64::from(fed));
        self.sends(took);
    }
    fn transaction(&mut self, _w: &mut Writer<'_>, _tx: &TxSeen) {}
    fn boundary(&mut self, _w: &mut Writer<'_>) {}
    fn forget(&mut self, _store: &Store, _victim: Evicted) -> Freed {
        Freed::NOTHING
    }
}

/// **A repair that reads everything again gives way to a feed that takes
/// nine tenths of the writer**: it is done, on what the feed leaves, and the
/// feed is never cut. Red without it: the repair took its sixth all the
/// same, what the provider sent waited, it cut, and the hole of that cut
/// had everything read again from the start, which made it cut again: three
/// cuts, and the repair not done.
#[test]
fn a_reread_gives_way_to_a_feed_that_is_behind_and_is_done() {
    const HELD: u16 = 5_000;
    let store = store();
    // Room for all the provider lets wait: the cuts are its own.
    let (queue, sink) = queue(2 << 20);
    let mut feed = Keep(Arc::new(Mutex::new(sink)));
    let (inbox, _poster) = inbox();
    let repairs = inbox.repairs();
    let stop = Stop::new();
    let (at, cuts) = (Arc::new(AtomicU64::new(10)), Arc::new(AtomicU64::new(0)));
    push(&mut feed, slot(10));
    std::thread::scope(|s| {
        let _guard = StopOnDrop(stop.clone());
        let looping = {
            let follower = Dear {
                inner: Recorder::new().claims(OWNER, Role::Pool),
                sink: Keep(feed.0.clone()),
                at: at.clone(),
                cuts: cuts.clone(),
                owed: 0.0,
                waiting: 0,
                sent: 0,
                away: false,
            };
            let (store, stop) = (store.clone(), stop.clone());
            s.spawn(move || run(queue, inbox, store.writer().unwrap(), follower, stop))
        };
        for n in 0..HELD {
            push(&mut feed, many(n, 10, 1));
        }
        // The first hole, then the provider's first write: the rest are its
        // own to send.
        at.store(20, Ordering::Relaxed);
        push(
            &mut feed,
            Event::Gap(dad_ingest::Gap {
                last: 10,
                resume: 20,
                cause: GapCause::Detached,
            }),
        );
        push(&mut feed, account(1, 20, 0));
        // The node answers at once, at the feed's slot.
        s.spawn(|| {
            while !stop.is_stopped() {
                let Some(job) = repairs.next(&stop, Duration::from_millis(20)) else {
                    continue;
                };
                let Asked::Accounts(keys) = job.asked() else {
                    panic!("no blocks here: {job:?}")
                };
                let (slot, k) = (at.load(Ordering::Relaxed), write(2, 0, 2));
                let read = |key: &Address| Read {
                    key: *key,
                    slot,
                    account: Some(Account {
                        owner: OWNER,
                        lamports: k.lamports,
                        data: k.data.clone(),
                    }),
                };
                let reads = keys.iter().map(read).collect();
                job.read(reads);
            }
        });
        let done = || repairs.report().repaired_by_reread > 0;
        let cut = || cuts.load(Ordering::Relaxed);
        wait_until(120, || done() || cut() >= 3);
        assert_eq!((cut(), done()), (0, true), "cuts, and whether it is done");
        stop.stop();
        looping.join().unwrap();
    });
}

/// The account numbered `n` of many, its bytes `[n's low byte, tag]`.
fn many(n: u16, slot: u64, tag: u8) -> Event {
    let mut bytes = [0u8; 32];
    bytes[..2].copy_from_slice(&n.to_le_bytes());
    bytes[31] = 0xAB;
    Event::Account(AccountWrite {
        key: Address::new_from_array(bytes),
        ..write(1, slot, tag)
    })
}

/// A transaction at `slot` that passes the account `k` writable to its
/// owner's program.
fn writes(k: u8, slot: u64) -> Event {
    let mut signature = [k; 64];
    signature[..8].copy_from_slice(&slot.to_le_bytes());
    Event::Transaction(TxSeen {
        signature,
        slot,
        index: 0,
        ok: true,
        keys: vec![key(k), OWNER],
        writable: vec![true, false],
        signers: None,
        instructions: vec![IxSeen {
            program: 1,
            accounts: vec![0],
            data: Vec::new(),
            outer: 0,
            inner: None,
            stack_height: None,
        }],
        balances: Vec::new(),
    })
}

/// Answers every job at `slot` until `done`, ten seconds at most: the
/// accounts the repair of a hole asked.
fn answer_until(repairs: &Repairs, slot: u64, done: impl Fn() -> bool) -> Vec<Address> {
    let mut asked = Vec::new();
    let until = Instant::now() + Duration::from_secs(10);
    while !done() && Instant::now() < until {
        let Some(j) = repairs.next(&Stop::new(), Duration::from_millis(50)) else {
            continue;
        };
        match j.asked() {
            Asked::Accounts(keys) => {
                if j.repair() == Repair::Hole {
                    asked.extend_from_slice(keys);
                }
                let read = reads(&j, slot, 0x99);
                j.read(read);
            }
            Asked::Block(_) => j.block(None),
        }
    }
    asked
}

/// **What the node answers at a hole's last slot is read again**: it may
/// have been running that slot still, and the feed lost what it wrote after.
/// So it is of an answer put before the hole was told, of one a request put
/// after it, and of the repair's own; one of the next slot is whole. What
/// the feed gives of that slot once the hole is told is whole too. An
/// account not on chain there is none known absent.
///
/// Red (such an answer taken for whole): the repair done with the accounts
/// 1 and 3 as they were in the middle of the slot.
#[test]
fn what_the_node_answers_at_a_holes_last_slot_is_read_again() {
    for cause in [GapCause::Announced, GapCause::ParentMissing] {
        for before in [true, false] {
            let store = store();
            let (queue, sink) = queue(QUEUE_BYTES);
            let sink = Arc::new(Mutex::new(sink));
            let mut feed = Keep(sink);
            let (inbox, poster) = inbox();
            let repairs = inbox.repairs();
            let stop = Stop::new();
            let covered = if before { 21 } else { 20 };
            std::thread::scope(|s| {
                let _guard = StopOnDrop(stop.clone());
                let looping = {
                    let (store, stop) = (store.clone(), stop.clone());
                    s.spawn(move || {
                        let follower = Recorder::new().claims(OWNER, Role::Pool);
                        run(queue, inbox, store.writer().unwrap(), follower, stop)
                    })
                };
                let read = |k: u8, account: bool| Read {
                    key: key(k),
                    slot: 20,
                    account: account.then(|| Account {
                        data: vec![k, 0x55, 20].into(),
                        owner: OWNER,
                        lamports: 1_000,
                    }),
                };
                push(&mut feed, account(1, 10, 1));
                push(&mut feed, account(3, 10, 1));
                push(&mut feed, slot(10));
                assert!(wait_until(5, || held(&store, 3).is_some()));
                if before {
                    poster.post(Ask::Read(vec![read(1, true)]));
                    assert!(wait_until(5, || held(&store, 1) == Some((0x55, 20))));
                }
                push(
                    &mut feed,
                    Event::Gap(dad_ingest::Gap {
                        last: 10,
                        resume: 20,
                        cause,
                    }),
                );
                push(&mut feed, account(2, 20, 2));
                push(&mut feed, slot(20));
                assert!(wait_until(5, || held(&store, 2) == Some((2, 20))));
                assert_eq!(store.coverage().covered_since, covered);
                assert_eq!(store.unverified(20), before, "the feed's own is whole");
                poster.post(Ask::Read(vec![read(1, true), read(4, false)]));
                push(&mut feed, slot(21));
                let first = job(&repairs);
                let half = reads(&first, 20, 0x55);
                first.read(half);
                answer_until(&repairs, 21, || !store.coverage().repairing());
                stop.stop();
                looping.join().unwrap();
            });
            assert_eq!(store.coverage().reread_done_to, covered);
            for k in [1, 3] {
                assert_eq!(held(&store, k), Some((0x99, 21)), "{cause:?} {before}");
            }
            assert!(matches!(store.get(&key(4)), Got::NotHeld));
        }
    }
}

/// **A lost write's read below a hole's end is read again by the
/// repair**: a lost write's job is out when a hole is noted; the walk
/// passes the freshest band; the job is answered below the hole's end,
/// moving the account into that band. The repair reads it again before it
/// is done (red: the answer put with no word to the repair, which ends
/// with the account below the end).
#[test]
fn a_lost_read_below_a_holes_end_is_read_again_by_the_repair() {
    let store = store();
    let (queue, sink) = queue(QUEUE_BYTES);
    let sink = Arc::new(Mutex::new(sink));
    let mut feed = Keep(sink);
    let (inbox, _poster) = inbox();
    let repairs = inbox.repairs();
    let stop = Stop::new();
    let end = 20_000u64;
    let asked = std::thread::scope(|s| {
        let _guard = StopOnDrop(stop.clone());
        let looping = {
            let (store, stop) = (store.clone(), stop.clone());
            s.spawn(move || {
                let follower = Recorder::new().claims(OWNER, Role::Pool);
                run(queue, inbox, store.writer().unwrap(), follower, stop)
            })
        };
        push(&mut feed, account(1, 100, 1));
        push(&mut feed, slot(199));
        push(&mut feed, writes(1, 200));
        for n in 200..=264 {
            push(&mut feed, slot(n));
        }
        let lost = job(&repairs);
        assert_eq!(
            (lost.repair(), lost.asked()),
            (Repair::Lost, Asked::Accounts(&[key(1)]))
        );
        // Ten accounts in the freshest band, nine hundred in the next.
        push(&mut feed, slot(end));
        for n in 0..10 {
            push(&mut feed, many(n, end - 500, 1));
        }
        for n in 10..910 {
            push(&mut feed, many(n, end - 5_000, 1));
        }
        push(
            &mut feed,
            Event::Gap(dad_ingest::Gap {
                last: end - 1,
                resume: end,
                cause: GapCause::Announced,
            }),
        );
        assert!(wait_until(5, || store.coverage().covered_since == end));
        // The walk gave its jobs (eight out, the lost one among them);
        // the lost write is answered below the end.
        assert!(wait_until(5, || repairs.report().backlog >= 9));
        let read = reads(&lost, end - 400, 0x77);
        lost.read(read);
        assert!(wait_until(5, || held(&store, 1) == Some((0x77, end - 400))));
        let asked = answer_until(&repairs, end + 1, || store.coverage().reread_done_to == end);
        stop.stop();
        looping.join().unwrap();
        asked
    });
    assert_eq!(store.coverage().reread_done_to, end);
    assert!(asked.contains(&key(1)), "read again by the repair");
    assert_eq!(held(&store, 1), Some((0x99, end + 1)));
}

/// **One write far past the head moves no hole there**: a session ends at
/// the head, 100; the next one's first write says slot 1,000,000,000 and
/// is stored at the head; the hole ends at the next slot at the tip, 103,
/// and its repair ends (red: the hole's end taken from the write's own
/// slot, which no read reaches, the store unverified for ever).
#[test]
fn a_write_far_past_the_head_moves_no_hole_there() {
    let store = store();
    let (queue, sink) = queue(QUEUE_BYTES);
    let sink = Arc::new(Mutex::new(sink));
    let mut feed = Keep(sink);
    let (inbox, _poster) = inbox();
    let repairs = inbox.repairs();
    let stop = Stop::new();
    std::thread::scope(|s| {
        let _guard = StopOnDrop(stop.clone());
        let looping = {
            let (store, stop) = (store.clone(), stop.clone());
            s.spawn(move || {
                let follower = Recorder::new().claims(OWNER, Role::Pool);
                run(queue, inbox, store.writer().unwrap(), follower, stop)
            })
        };
        push(&mut feed, account(2, 100, 1));
        push(&mut feed, slot(100));
        push(&mut feed, Event::Closed(Why::Broken));
        push(
            &mut feed,
            Event::Opened(SessionOpened {
                session: 2,
                replays_from: None,
            }),
        );
        push(&mut feed, account(1, 1_000_000_000, 1));
        push(&mut feed, slot(103));
        assert!(wait_until(5, || store.coverage().covered_since >= 103));
        answer_until(&repairs, 104, || store.coverage().reread_done_to >= 103);
        stop.stop();
        looping.join().unwrap();
    });
    let c = store.coverage();
    assert_eq!((c.covered_since, c.reread_done_to), (103, 103));
    assert!(!store.unverified(100));
    assert_eq!(held(&store, 1), Some((0x99, 104)));
}

/// **A hole's blocks are read once its last slot is confirmed, or 64
/// slots behind the head**, not before: the provider still writes them
/// (red: the blocks read at once).
#[test]
fn a_holes_blocks_wait_for_its_last_slot_to_settle() {
    let store = store();
    let (queue, sink) = queue(QUEUE_BYTES);
    let queue = queue.abilities(Abilities {
        blocks: true,
        ..Abilities::baseline()
    });
    let sink = Arc::new(Mutex::new(sink));
    let mut feed = Keep(sink);
    let (inbox, _poster) = inbox();
    let repairs = inbox.repairs();
    let stop = Stop::new();
    let hole = |last: u64, resume: u64| {
        Event::Gap(dad_ingest::Gap {
            last,
            resume,
            cause: GapCause::Announced,
        })
    };
    let none_yet = |repairs: &Repairs| {
        std::thread::sleep(Duration::from_millis(30));
        repairs.try_next().map(|j| format!("{j:?}"))
    };
    std::thread::scope(|s| {
        let _guard = StopOnDrop(stop.clone());
        let looping = {
            let (store, stop) = (store.clone(), stop.clone());
            s.spawn(move || {
                let follower = Recorder::new().claims(OWNER, Role::Pool);
                run(queue, inbox, store.writer().unwrap(), follower, stop)
            })
        };
        push(&mut feed, account(1, 100, 1));
        push(&mut feed, slot(100));
        // Settled by its last slot confirmed.
        push(&mut feed, hole(100, 110));
        assert!(wait_until(5, || store.coverage().covered_since == 110));
        assert_eq!(none_yet(&repairs), None);
        push(
            &mut feed,
            Event::Slot(SlotSeen {
                slot: 110,
                parent: None,
                status: SlotStatus::Confirmed,
            }),
        );
        let first = job(&repairs);
        assert_eq!(first.asked(), Asked::Block(101));
        first.block(None);
        answer_until(&repairs, 111, || store.coverage().reread_done_to == 110);
        // Settled by the head, 64 slots past its last slot.
        push(&mut feed, hole(110, 120));
        assert!(wait_until(5, || store.coverage().covered_since == 120));
        for n in 111..=120 + 63 {
            push(&mut feed, slot(n));
        }
        assert!(wait_until(5, || store.head() == 183));
        assert_eq!(none_yet(&repairs), None);
        push(&mut feed, slot(184));
        assert_eq!(job(&repairs).asked(), Asked::Block(111));
        stop.stop();
        looping.join().unwrap();
    });
}

/// **A hole a feed says, ending at a write far past the head, moves the
/// coverage no further than the store takes that write**: a feed that says
/// its own holes says the hole before the write that ends it, with the
/// write's slot, 1,000,000,000 with the head at 100; the hole ends at the
/// slot the store takes the write at, and is repaired at the next slot
/// (red: the hole's end taken as the feed said it).
#[test]
fn a_hole_a_feed_says_ending_far_past_the_head_moves_no_coverage_there() {
    let store = store();
    let (queue, sink) = queue(QUEUE_BYTES);
    let sink = Arc::new(Mutex::new(sink));
    let mut feed = Keep(sink);
    let (inbox, _poster) = inbox();
    let repairs = inbox.repairs();
    let stop = Stop::new();
    std::thread::scope(|s| {
        let _guard = StopOnDrop(stop.clone());
        let looping = {
            let (store, stop) = (store.clone(), stop.clone());
            s.spawn(move || {
                let follower = Recorder::new().claims(OWNER, Role::Pool);
                run(queue, inbox, store.writer().unwrap(), follower, stop)
            })
        };
        push(&mut feed, account(1, 100, 1));
        push(&mut feed, slot(100));
        push(&mut feed, Event::Closed(Why::Broken));
        push(
            &mut feed,
            Event::Opened(SessionOpened {
                session: 2,
                replays_from: None,
            }),
        );
        push(
            &mut feed,
            Event::Gap(dad_ingest::Gap {
                last: 100,
                resume: 1_000_000_000,
                cause: GapCause::Detached,
            }),
        );
        push(&mut feed, account(3, 1_000_000_000, 1));
        push(&mut feed, account(2, 101, 1));
        push(&mut feed, slot(102));
        assert!(wait_until(5, || held(&store, 2).is_some()));
        answer_until(&repairs, 103, || {
            let c = store.coverage();
            c.covered_since > 100 && c.reread_done_to == c.covered_since
        });
        stop.stop();
        looping.join().unwrap();
    });
    let c = store.coverage();
    assert_eq!((c.covered_since, c.reread_done_to), (101, 101));
    assert!(!store.unverified(100));
}

/// A mint of 82 bytes, as SPL Token lays one out, initialized, with
/// `supply` atoms.
fn mint_bytes(supply: u64) -> Vec<u8> {
    let mut d = vec![0u8; 82];
    d[36..44].copy_from_slice(&supply.to_le_bytes());
    d[44] = 6;
    d[45] = 1;
    d
}

/// The supply the store holds of the mint `k`, and its slot.
fn supply_held(store: &Store, k: u8) -> Option<(u64, u64)> {
    match store.get(&key(k)) {
        Got::Present(a, slot, _) => {
            Some((u64::from_le_bytes(a.data[36..44].try_into().ok()?), slot))
        }
        _ => None,
    }
}

/// A transaction at `slot`, `index` in it, that calls the program
/// `OWNER`, which calls the token program `program` with `data` on the
/// accounts 2 (a token account), 3 (the mint), 4 (an authority) in the
/// order the call takes them.
fn token_call(
    slot: u64,
    index: u32,
    ok: bool,
    program: Address,
    data: Vec<u8>,
    mint_first: bool,
) -> Event {
    let mut signature = [index as u8; 64];
    signature[..8].copy_from_slice(&slot.to_le_bytes());
    let accounts = if mint_first {
        vec![3, 2, 4]
    } else {
        vec![2, 3, 4]
    };
    Event::Transaction(TxSeen {
        signature,
        slot,
        index,
        ok,
        keys: vec![OWNER, program, key(6), key(5), key(7)],
        writable: vec![false, false, true, true, false],
        signers: None,
        instructions: vec![
            IxSeen {
                program: 0,
                accounts: vec![2, 3, 4, 1],
                data: vec![1],
                outer: 0,
                inner: None,
                stack_height: Some(1),
            },
            IxSeen {
                program: 1,
                accounts,
                data,
                outer: 0,
                inner: Some(0),
                stack_height: Some(2),
            },
        ],
        balances: Vec::new(),
    })
}

fn call(tag: u8, amount: u64) -> Vec<u8> {
    let mut d = vec![tag];
    d.extend_from_slice(&amount.to_le_bytes());
    if tag >= 14 {
        d.push(6);
    }
    d
}

/// **A supply the feed's transactions moved is the supply held**: a
/// mint no feed streams, read once, is written at each
/// transaction that burns or mints it, by the amounts of its token
/// calls, top level or inner, under either token program; a second
/// transaction of the slot moves what the first put, a failed one moves
/// nothing, and one of a slot below what is held moves nothing (red: the
/// store kept the supply of the first read, and a pool whose fees its
/// market cap picks was priced on another row of them than the program
/// charged, an AMM's buy and burn burning the coin under it).
#[test]
fn a_supply_the_feeds_transactions_moved_is_the_supply_held() {
    use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
    let store = store();
    let (queue, sink) = queue(QUEUE_BYTES);
    let sink = Arc::new(Mutex::new(sink));
    let mut feed = Keep(sink);
    let (inbox, _poster) = inbox();
    let stop = Stop::new();
    std::thread::scope(|s| {
        let _guard = StopOnDrop(stop.clone());
        let looping = {
            let (store, stop) = (store.clone(), stop.clone());
            s.spawn(move || {
                let follower = Recorder::new().claims(TOKEN_2022_PROGRAM, Role::Pool);
                run(queue, inbox, store.writer().unwrap(), follower, stop)
            })
        };
        push(
            &mut feed,
            Event::Account(AccountWrite {
                key: key(5),
                owner: TOKEN_2022_PROGRAM,
                lamports: 1_461_600,
                data: mint_bytes(1_000_000).into(),
                slot: 10,
                order: WriteOrder::UNKNOWN,
                cause: None,
            }),
        );
        push(&mut feed, slot(10));
        assert!(wait_until(5, || supply_held(&store, 5) == Some((1_000_000, 10))));
        // BurnChecked through the program that owns the mint, then MintTo,
        // in one slot.
        push(
            &mut feed,
            token_call(20, 3, true, TOKEN_2022_PROGRAM, call(15, 300_000), false),
        );
        push(
            &mut feed,
            token_call(20, 7, true, TOKEN_2022_PROGRAM, call(7, 50_000), true),
        );
        push(&mut feed, slot(20));
        assert!(
            wait_until(5, || supply_held(&store, 5) == Some((750_000, 20))),
            "{:?}",
            supply_held(&store, 5)
        );
        // A failed burn, a burn by a program that is no token program, and
        // a burn of a slot below the one held: nothing moves.
        push(
            &mut feed,
            token_call(21, 1, false, TOKEN_2022_PROGRAM, call(8, 1), false),
        );
        push(&mut feed, token_call(21, 2, true, OWNER, call(8, 1), false));
        push(
            &mut feed,
            token_call(19, 9, true, TOKEN_2022_PROGRAM, call(8, 1), false),
        );
        // A Burn under SPL Token's id: the call is read the same way.
        push(
            &mut feed,
            token_call(22, 0, true, TOKEN_PROGRAM, call(8, 100_000), false),
        );
        push(&mut feed, slot(22));
        assert!(
            wait_until(5, || supply_held(&store, 5) == Some((650_000, 22))),
            "{:?}",
            supply_held(&store, 5)
        );
        stop.stop();
        looping.join().unwrap();
    });
}
