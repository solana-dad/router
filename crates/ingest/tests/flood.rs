//! **Reads answered faster than the writer applies them hold neither the
//! feed nor the stop.** A repair after a snapshot's load reads again every
//! account the store holds; a node on the same machine, or a provider that
//! allows thousands of calls a second, answers faster than the writer puts
//! the accounts it read. What the inbox holds is applied at a boundary:
//! were a boundary to apply it until it is empty, while answers keep
//! coming, the loop would never come back to the feed's next event, nor to
//! its stop.

mod common;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{key, store, wait_until, write, StopOnDrop, OWNER};
use dad_ingest::{
    inbox, queue, run, AccountWrite, Ask, Event, Evicted, Follower, Freed, Pushed, Put, Read, Role,
    Sink, SlotSeen, SlotStatus, Stop, Store, TxSeen, Writer, QUEUE_BYTES,
};
use dad_store::{Account, Address, Got};

/// **Where the kernel keeps this thread's times**: its folder under
/// `/proc`, which another thread reads ([`asleep_of`]). Linux's alone
/// says; elsewhere, or where it cannot be read, nothing is read.
#[cfg(target_os = "linux")]
fn this_thread() -> Option<std::path::PathBuf> {
    let me = std::fs::read_link("/proc/thread-self").ok()?;
    Some(std::path::Path::new("/proc").join(me))
}

/// Elsewhere the kernel's times are not read.
#[cfg(not(target_os = "linux"))]
fn this_thread() -> Option<std::path::PathBuf> {
    None
}

/// **The time the thread of `folder` was not asleep** (`schedstat`: on
/// a core, and kept off one while it could run), and when it was read.
/// Of a time, the rest is the thread's sleep of its own: waiting for a
/// lock, a bell, a disk or a timer; a thread a busy machine keeps off its
/// cores is counted kept off, not asleep. `None` where the kernel keeps
/// no such times: the file missing, or all its times zero.
fn awake_of(folder: &std::path::Path) -> Option<(Duration, Instant)> {
    let stat = std::fs::read_to_string(folder.join("schedstat")).ok()?;
    let at = Instant::now();
    let times: Vec<u64> = stat
        .split_whitespace()
        .map(|n| n.parse().ok())
        .collect::<Option<_>>()?;
    let (on, off) = (*times.first()?, *times.get(1)?);
    if times.iter().all(|&t| t == 0) {
        return None;
    }
    Some((Duration::from_nanos(on + off), at))
}

/// How long the thread of `folder` slept of its own since `before` (of
/// [`awake_of`]), and of what time; `None` where its times are not kept.
fn asleep_of(
    folder: &std::path::Path,
    before: (Duration, Instant),
) -> Option<(Duration, Duration)> {
    let (awake, at) = awake_of(folder)?;
    let time = at.duration_since(before.1);
    Some((time.saturating_sub(awake.saturating_sub(before.0)), time))
}

/// A follower that counts the reads it was told of.
struct Counting(Arc<AtomicU64>);

impl Follower for Counting {
    fn role(&self, w: &AccountWrite) -> Option<Role> {
        (w.owner == OWNER).then_some(Role::Pool)
    }
    fn written(&mut self, _w: &mut Writer<'_>, _put: &Put, _write: &AccountWrite) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
    fn transaction(&mut self, _w: &mut Writer<'_>, _tx: &TxSeen) {}
    fn boundary(&mut self, _w: &mut Writer<'_>) {}
    fn forget(&mut self, _store: &Store, _victim: Evicted) -> Freed {
        Freed::NOTHING
    }
}

/// The `n`-th account the flood reads.
fn flooded(n: u64) -> Address {
    let mut a = [0x77u8; 32];
    a[..8].copy_from_slice(&n.to_le_bytes());
    Address::new_from_array(a)
}

fn push(sink: &mut impl Sink, mut e: Event) {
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

/// **A flood of reads holds neither the feed nor the stop**: answers of
/// ten accounts each are posted for as long as the test runs, always some
/// thousands ahead of what the writer has put; the feed's write is applied
/// within a second all the same, and the loop ends within a second of its
/// stop while the flood goes on (red: a boundary that applies the inbox
/// until it is empty never comes back to either).
#[test]
fn reads_answered_faster_than_applied_hold_neither_the_feed_nor_the_stop() {
    let store = store();
    let told = Arc::new(AtomicU64::new(0));
    let (queue, mut sink) = queue(QUEUE_BYTES);
    let (inbox, poster) = inbox();
    let stop = Stop::new();
    let _guard = StopOnDrop(stop.clone());
    let flooding = Arc::new(AtomicBool::new(true));
    let posted = Arc::new(AtomicU64::new(0));
    let flood = {
        let (flooding, posted, told) = (flooding.clone(), posted.clone(), told.clone());
        std::thread::spawn(move || {
            let mut n = 0u64;
            while flooding.load(Ordering::Acquire) {
                // Ahead of the writer by 20,000 reads at most: the inbox
                // never empties, and holds a few MiB.
                if posted.load(Ordering::Relaxed) > told.load(Ordering::Relaxed) + 20_000 {
                    std::thread::yield_now();
                    continue;
                }
                let reads = (0..10)
                    .map(|i| Read {
                        key: flooded((n * 10 + i) % 100_000),
                        slot: 5,
                        account: Some(Account {
                            owner: OWNER,
                            lamports: 1_000,
                            data: vec![1; 8].into(),
                        }),
                    })
                    .collect();
                poster.post(Ask::Read(reads));
                posted.fetch_add(10, Ordering::Relaxed);
                n += 1;
            }
        })
    };
    // The flood is under way before the loop starts.
    assert!(wait_until(5, || posted.load(Ordering::Relaxed) >= 20_000));
    let looping = {
        let (store, told, stop) = (store.clone(), told.clone(), stop.clone());
        std::thread::spawn(move || run(queue, inbox, store.writer().unwrap(), Counting(told), stop))
    };
    assert!(
        wait_until(5, || told.load(Ordering::Relaxed) > 40_000),
        "the loop applies the flood"
    );

    let pushed = Instant::now();
    push(
        &mut sink,
        Event::Slot(SlotSeen {
            slot: 20,
            parent: None,
            status: SlotStatus::Processed,
        }),
    );
    push(&mut sink, Event::Account(write(7, 20, 1)));
    let applied = wait_until(5, || matches!(store.get(&key(7)), Got::Present(..)));
    let took = pushed.elapsed();

    stop.stop();
    let stopping = Instant::now();
    let ended = wait_until(5, || looping.is_finished());
    let stop_took = stopping.elapsed();
    flooding.store(false, Ordering::Release);
    flood.join().unwrap();
    drop(sink);
    assert!(
        applied,
        "the feed's write was never applied while the reads came"
    );
    assert!(
        took < Duration::from_secs(1),
        "the feed's write waited {took:?} behind the reads"
    );
    assert!(ended, "the loop did not end while the reads came");
    assert!(
        stop_took < Duration::from_secs(1),
        "the stop waited {stop_took:?} behind the reads"
    );
    let _ = looping.join();
    assert!(told.load(Ordering::Relaxed) > 40_000);
}

/// The `n`-th account the feed writes.
fn fed(n: u32) -> Address {
    let mut a = [0x55u8; 32];
    a[..4].copy_from_slice(&n.to_le_bytes());
    Address::new_from_array(a)
}

/// **The feed keeps its pace while reads flood**: 20,000 writes of the
/// feed, pushed at 10,000 a second, while the inbox is kept some thousands
/// of reads ahead of the writer: the last is applied within a second of
/// its push (red: each boundary, after each of the feed's writes, applies
/// 4,096 of the reads, and the feed falls ever further behind).
#[test]
fn the_feed_keeps_its_pace_while_reads_flood() {
    let store = store();
    let told = Arc::new(AtomicU64::new(0));
    let (queue, mut sink) = queue(QUEUE_BYTES);
    let (inbox, poster) = inbox();
    let stop = Stop::new();
    let _guard = StopOnDrop(stop.clone());
    let flooding = Arc::new(AtomicBool::new(true));
    let posted = Arc::new(AtomicU64::new(0));
    let flood = {
        let (flooding, posted, told) = (flooding.clone(), posted.clone(), told.clone());
        std::thread::spawn(move || {
            let mut n = 0u64;
            while flooding.load(Ordering::Acquire) {
                if posted.load(Ordering::Relaxed) > told.load(Ordering::Relaxed) + 20_000 {
                    std::thread::yield_now();
                    continue;
                }
                let reads = (0..10)
                    .map(|i| Read {
                        key: flooded((n * 10 + i) % 100_000),
                        slot: 5,
                        account: Some(Account {
                            owner: OWNER,
                            lamports: 1_000,
                            data: vec![1; 8].into(),
                        }),
                    })
                    .collect();
                poster.post(Ask::Read(reads));
                posted.fetch_add(10, Ordering::Relaxed);
                n += 1;
            }
        })
    };
    assert!(wait_until(5, || posted.load(Ordering::Relaxed) >= 20_000));
    let looping = {
        let (store, told, stop) = (store.clone(), told.clone(), stop.clone());
        std::thread::spawn(move || run(queue, inbox, store.writer().unwrap(), Counting(told), stop))
    };
    let began = Instant::now();
    for n in 0..20_000u32 {
        // Ten thousand a second.
        let due = Duration::from_micros(u64::from(n) * 100);
        while began.elapsed() < due {
            std::thread::yield_now();
        }
        let slot = 20 + u64::from(n / 100);
        if n % 100 == 0 {
            push(
                &mut sink,
                Event::Slot(SlotSeen {
                    slot,
                    parent: None,
                    status: SlotStatus::Processed,
                }),
            );
        }
        let mut w = write(7, slot, 1);
        w.key = fed(n);
        push(&mut sink, Event::Account(w));
    }
    let pushed = Instant::now();
    let last = fed(19_999);
    let applied = wait_until(10, || matches!(store.get(&last), Got::Present(..)));
    let behind = pushed.elapsed();
    stop.stop();
    flooding.store(false, Ordering::Release);
    flood.join().unwrap();
    let _ = looping.join();
    drop(sink);
    assert!(applied, "the feed's last write was never applied");
    assert!(
        behind < Duration::from_secs(1),
        "the feed's last write was applied {behind:?} after its push"
    );
    assert!((0..20_000).all(|n| matches!(store.get(&fed(n)), Got::Present(..))));
}

/// A follower that takes 20 µs over each write: a writer slower than any
/// feed.
struct Slow;

impl Follower for Slow {
    fn role(&self, w: &AccountWrite) -> Option<Role> {
        (w.owner == OWNER).then_some(Role::Pool)
    }
    fn written(&mut self, _w: &mut Writer<'_>, _put: &Put, _write: &AccountWrite) {
        let until = Instant::now() + Duration::from_micros(20);
        while Instant::now() < until {
            std::hint::spin_loop();
        }
    }
    fn transaction(&mut self, _w: &mut Writer<'_>, _tx: &TxSeen) {}
    fn boundary(&mut self, _w: &mut Writer<'_>) {}
    fn forget(&mut self, _store: &Store, _victim: Evicted) -> Freed {
        Freed::NOTHING
    }
}

/// **A feed that never lets up still lets the inbox in**: the queue is
/// kept from emptying by a feed faster than the writer, and a read posted
/// meanwhile is applied within two seconds all the same (red: the inbox
/// waits for an empty queue, which never comes).
#[test]
fn a_feed_that_never_lets_up_still_lets_the_inbox_in() {
    let store = store();
    let (queue, mut sink) = queue(QUEUE_BYTES);
    let (inbox, poster) = inbox();
    let stop = Stop::new();
    let _guard = StopOnDrop(stop.clone());
    let looping = {
        let (store, stop) = (store.clone(), stop.clone());
        std::thread::spawn(move || run(queue, inbox, store.writer().unwrap(), Slow, stop))
    };
    let feeding = Arc::new(AtomicBool::new(true));
    let feed = {
        let feeding = feeding.clone();
        std::thread::spawn(move || {
            let mut n = 0u32;
            while feeding.load(Ordering::Acquire) {
                let mut w = write(7, 20, 1);
                w.key = fed(n % 50_000);
                // Full: the feed waits, and the queue stays full.
                if let Pushed::Full(_) = sink.push(Event::Account(w)) {
                    std::thread::sleep(Duration::from_micros(200));
                    continue;
                }
                n += 1;
            }
            drop(sink);
        })
    };
    std::thread::sleep(Duration::from_millis(200));
    let read = flooded(1);
    poster.post(Ask::Read(vec![Read {
        key: read,
        slot: 5,
        account: Some(Account {
            owner: OWNER,
            lamports: 1_000,
            data: vec![1; 8].into(),
        }),
    }]));
    let applied = wait_until(3, || matches!(store.get(&read), Got::Present(..)));
    feeding.store(false, Ordering::Release);
    feed.join().unwrap();
    stop.stop();
    let _ = looping.join();
    assert!(applied, "the read waited for a queue that never emptied");
}

/// A follower told of nothing.
struct Nobody;

impl Follower for Nobody {
    fn role(&self, w: &AccountWrite) -> Option<Role> {
        (w.owner == OWNER).then_some(Role::Pool)
    }
    fn written(&mut self, _w: &mut Writer<'_>, _put: &Put, _write: &AccountWrite) {}
    fn transaction(&mut self, _w: &mut Writer<'_>, _tx: &TxSeen) {}
    fn boundary(&mut self, _w: &mut Writer<'_>) {}
    fn forget(&mut self, _store: &Store, _victim: Evicted) -> Freed {
        Freed::NOTHING
    }
}

/// 200,000 reads, posted in asks of ten.
fn posted_reads(poster: &dad_ingest::Poster) -> u64 {
    let n = 200_000u64;
    for c in 0..(n / 10) {
        poster.post(Ask::Read(
            (0..10)
                .map(|i| Read {
                    key: flooded(c * 10 + i),
                    slot: 5,
                    account: Some(Account {
                        owner: OWNER,
                        lamports: 1,
                        data: vec![1; 8].into(),
                    }),
                })
                .collect(),
        ));
    }
    n
}

/// **A close or a stop applies the reads already received**: 200,000
/// reads posted, then every feed's side closed, or the loop told to stop:
/// each is in the store when the loop returns (red: the loop returns after
/// one slice of the inbox, a few hundred of them applied, the rest
/// dropped).
#[test]
fn reads_received_before_a_close_or_a_stop_are_applied() {
    for stopping in [false, true] {
        let store = store();
        let (queue, sink) = queue(QUEUE_BYTES);
        let (inbox, poster) = inbox();
        let n = posted_reads(&poster);
        let stop = Stop::new();
        if stopping {
            stop.stop();
        }
        drop(sink);
        let stopped = run(queue, inbox, store.writer().unwrap(), Nobody, stop);
        let held = (0..n)
            .filter(|i| matches!(store.get(&flooded(*i)), Got::Present(..)))
            .count() as u64;
        assert_eq!(stopped.told, stopping);
        assert_eq!(
            held,
            n,
            "{} of {n} reads received before the {} applied ({} asks)",
            held,
            if stopping { "stop" } else { "close" },
            stopped.asks
        );
        assert_eq!(stopped.asks, n / 10);
    }
}

/// A follower that counts the writes it was told of, and notes when each
/// of the feed's ([`fed`]) was applied, and how many writes it had been
/// told of then.
struct Timing {
    told: Arc<AtomicU64>,
    applied: Arc<std::sync::Mutex<Vec<(Address, Instant, u64)>>>,
}

impl Follower for Timing {
    fn role(&self, w: &AccountWrite) -> Option<Role> {
        (w.owner == OWNER).then_some(Role::Pool)
    }
    fn written(&mut self, _w: &mut Writer<'_>, _put: &Put, write: &AccountWrite) {
        let told = self.told.fetch_add(1, Ordering::Relaxed) + 1;
        if write.key.as_array()[4..] == [0x55u8; 28] {
            self.applied
                .lock()
                .unwrap()
                .push((write.key, Instant::now(), told));
        }
    }
    fn transaction(&mut self, _w: &mut Writer<'_>, _tx: &TxSeen) {}
    fn boundary(&mut self, _w: &mut Writer<'_>) {}
    fn forget(&mut self, _store: &Store, _victim: Evicted) -> Freed {
        Freed::NOTHING
    }
}

/// **Each of the feed's writes lands within a few slices of a flood**: a
/// write of the feed every millisecond for two seconds, while the inbox is
/// kept some thousands of reads ahead of the writer: 99 of each 100 are
/// applied with no more of the flood applied before them, since their
/// push, than the writer applies in 50 ms at its pace through the run, an
/// eighth of a slot (red: a slice of the inbox of 200 ms, each write
/// waiting behind it).
///
/// The wait is counted in the flood's writes, not timed: a writer kept
/// off its cores by a busy machine applies nothing meanwhile, and its
/// pace through the run slows alike, where a write's time from its push
/// grows by all it was kept off (50 ms and more under a load of 20). A
/// writer that waits of its own slows its pace alike too: on Linux, its
/// sleep of its own while the feed's writes come, which the kernel tells
/// apart from a wait for a core, is a tenth of that time at most (a few
/// tens of milliseconds of two seconds alone; red: the writer asleep
/// 100 ms every 200 ms).
#[test]
fn each_of_the_feeds_writes_lands_within_a_few_slices_of_a_flood() {
    let store = store();
    let told = Arc::new(AtomicU64::new(0));
    let applied = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (queue, mut sink) = queue(QUEUE_BYTES);
    let (inbox, poster) = inbox();
    let stop = Stop::new();
    let _guard = StopOnDrop(stop.clone());
    let flooding = Arc::new(AtomicBool::new(true));
    let posted = Arc::new(AtomicU64::new(0));
    let flood = {
        let (flooding, posted, told) = (flooding.clone(), posted.clone(), told.clone());
        std::thread::spawn(move || {
            let mut n = 0u64;
            while flooding.load(Ordering::Acquire) {
                if posted.load(Ordering::Relaxed) > told.load(Ordering::Relaxed) + 20_000 {
                    std::thread::yield_now();
                    continue;
                }
                let reads = (0..10)
                    .map(|i| Read {
                        key: flooded((n * 10 + i) % 100_000),
                        slot: 5,
                        account: Some(Account {
                            owner: OWNER,
                            lamports: 1_000,
                            data: vec![1; 8].into(),
                        }),
                    })
                    .collect();
                poster.post(Ask::Read(reads));
                posted.fetch_add(10, Ordering::Relaxed);
                n += 1;
            }
        })
    };
    assert!(wait_until(5, || posted.load(Ordering::Relaxed) >= 20_000));
    let looping = {
        let (store, stop) = (store.clone(), stop.clone());
        let follower = Timing {
            told: told.clone(),
            applied: applied.clone(),
        };
        let (to, folder) = std::sync::mpsc::channel();
        let looping = std::thread::spawn(move || {
            to.send(this_thread()).expect("the test waits for it");
            run(queue, inbox, store.writer().unwrap(), follower, stop)
        });
        (looping, folder.recv().expect("the writer's folder"))
    };
    let (looping, writer) = looping;
    assert!(wait_until(5, || told.load(Ordering::Relaxed) > 40_000));
    let n = 2_000u32;
    let mut pushed = Vec::with_capacity(n as usize);
    let awake_before = writer.as_deref().and_then(awake_of);
    let (began, told_before) = (Instant::now(), told.load(Ordering::Relaxed));
    for i in 0..n {
        let due = Duration::from_millis(u64::from(i));
        while began.elapsed() < due {
            std::thread::yield_now();
        }
        let slot = 20 + u64::from(i / 100);
        if i % 100 == 0 {
            push(
                &mut sink,
                Event::Slot(SlotSeen {
                    slot,
                    parent: None,
                    status: SlotStatus::Processed,
                }),
            );
        }
        let mut w = write(7, slot, 1);
        w.key = fed(i);
        pushed.push((w.key, Instant::now(), told.load(Ordering::Relaxed)));
        push(&mut sink, Event::Account(w));
    }
    let (took, told_in) = (began.elapsed(), told.load(Ordering::Relaxed) - told_before);
    let asleep = writer
        .as_deref()
        .zip(awake_before)
        .and_then(|(folder, before)| asleep_of(folder, before));
    let all = wait_until(10, || applied.lock().unwrap().len() >= n as usize);
    stop.stop();
    flooding.store(false, Ordering::Release);
    flood.join().unwrap();
    let _ = looping.join();
    drop(sink);
    assert!(all, "the feed's writes were not all applied");
    let at: std::collections::HashMap<Address, (Instant, u64)> = applied
        .lock()
        .unwrap()
        .iter()
        .map(|(k, i, n)| (*k, (*i, *n)))
        .collect();
    let mut late: Vec<Duration> = pushed
        .iter()
        .map(|(k, p, _)| at[k].0.saturating_duration_since(*p))
        .collect();
    let mut behind: Vec<u64> = pushed
        .iter()
        .map(|(k, _, n)| at[k].1.saturating_sub(*n))
        .collect();
    late.sort();
    behind.sort();
    // The writes the writer applied in 50 ms, at its pace through the run.
    let fifty = told_in * 50 / u64::try_from(took.as_millis()).unwrap_or(u64::MAX).max(1);
    let p99 = behind[behind.len() * 99 / 100];
    eprintln!(
        "the feed's writes behind a flood: p50 {:?}, p99 {:?}, most {:?}; \
         writes applied before them p50 {}, p99 {p99}, most {}, of {fifty} in 50 ms; \
         the writer asleep {asleep:?} of the time",
        late[late.len() / 2],
        late[late.len() * 99 / 100],
        late[late.len() - 1],
        behind[behind.len() / 2],
        behind[behind.len() - 1]
    );
    assert!(
        p99 <= fifty,
        "99 of each 100 of the feed's writes waited behind {p99} writes, of {fifty} in 50 ms"
    );
    // On Linux: a writer that waits of its own (a lock, a disk) applies
    // nothing meanwhile and slows its pace alike, which the count above
    // cannot see; it sleeps a tenth of the time at most. Where the kernel
    // keeps no such times, this is not held.
    if let Some((asleep, time)) = asleep {
        assert!(
            asleep <= time / 10,
            "the writer asleep {asleep:?} of {time:?} while the feed's writes came"
        );
    }
}
