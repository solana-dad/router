//! A cell under sixteen readers and one writer: every read is whole, no
//! read goes back in time, and a reader that keeps a value lent to it
//! holds back neither the writer nor the other readers.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dad_cells::Cell;

const READERS: usize = 16;
const REPLACES: u64 = 1_000_000;
/// Replaces the writer makes while one reader keeps a value lent to it.
const WHILE_HELD: u64 = 1_000;
/// How long the held reader waits for them before it says the writer
/// waited on it.
const PATIENCE: Duration = Duration::from_secs(5);

/// Every value made, and every value freed.
static MADE: AtomicU64 = AtomicU64::new(0);
static FREED: AtomicU64 = AtomicU64::new(0);

/// A value that can be seen torn: its words all follow from `n`.
struct Value {
    n: u64,
    words: [u64; 7],
}

impl Value {
    fn new(n: u64) -> Arc<Value> {
        MADE.fetch_add(1, Ordering::Relaxed);
        let mut words = [0; 7];
        for (i, w) in words.iter_mut().enumerate() {
            *w = word(n, i);
        }
        Arc::new(Value { n, words })
    }

    fn whole(&self) -> bool {
        self.words
            .iter()
            .enumerate()
            .all(|(i, w)| *w == word(self.n, i))
    }
}

impl Drop for Value {
    fn drop(&mut self) {
        FREED.fetch_add(1, Ordering::Relaxed);
    }
}

fn word(n: u64, i: usize) -> u64 {
    n.wrapping_mul(0x9e37_79b9_7f4a_7c15)
        .rotate_left(i as u32 * 9)
        ^ i as u64
}

/// What a reader saw.
#[derive(Default)]
struct Seen {
    reads: u64,
    torn: u64,
    backwards: u64,
    last: u64,
}

impl Seen {
    fn saw(&mut self, value: Option<&Value>) {
        let Some(value) = value else { return };
        self.reads += 1;
        if !value.whole() {
            self.torn += 1;
        }
        if value.n < self.last {
            self.backwards += 1;
        }
        self.last = self.last.max(value.n);
    }
}

#[test]
fn sixteen_readers_and_one_writer_see_every_value_whole_and_wait_for_nobody() {
    let cell = Cell::new(Some(Value::new(0)));
    let replaced = AtomicU64::new(0);
    let done = AtomicBool::new(false);
    let held = AtomicBool::new(false);
    // Reads of the other readers, counted in blocks of 64.
    let others = AtomicU64::new(0);

    let (seen, hold) = std::thread::scope(|s| {
        let readers: Vec<_> = (0..READERS)
            .map(|r| {
                let (cell, replaced, done, held, others) =
                    (&cell, &replaced, &done, &held, &others);
                s.spawn(move || {
                    let mut seen = Seen::default();
                    let mut hold = None;
                    if r == 0 {
                        // One look kept long: the writer and the other
                        // readers go on meanwhile, or this says they did not.
                        hold = Some(cell.with(|value| {
                            seen.saw(value);
                            held.store(true, Ordering::Release);
                            let (from, reads) = (
                                replaced.load(Ordering::Acquire),
                                others.load(Ordering::Acquire),
                            );
                            let start = Instant::now();
                            while replaced.load(Ordering::Acquire) < from + WHILE_HELD
                                && start.elapsed() < PATIENCE
                            {
                                std::thread::yield_now();
                            }
                            let writer = replaced.load(Ordering::Acquire) - from;
                            let read = others.load(Ordering::Acquire) - reads;
                            // The value lent is the one it was, to the end.
                            seen.saw(value);
                            (writer, read)
                        }));
                    }
                    let mut turn = 0u64;
                    while !done.load(Ordering::Acquire) {
                        if turn.is_multiple_of(2) {
                            let value = cell.load();
                            seen.saw(value.as_deref());
                        } else {
                            cell.with(|value| seen.saw(value));
                        }
                        turn += 1;
                        if turn.is_multiple_of(64) {
                            if r != 0 {
                                others.fetch_add(1, Ordering::Release);
                            }
                            std::thread::yield_now();
                        }
                    }
                    seen.saw(cell.load().as_deref());
                    (seen, hold)
                })
            })
            .collect();

        while !held.load(Ordering::Acquire) {
            std::thread::yield_now();
        }
        for n in 1..=REPLACES {
            let old = cell.replace(Some(Value::new(n)));
            assert_eq!(
                old.map(|v| v.n),
                Some(n - 1),
                "replace gives back what it replaces"
            );
            replaced.store(n, Ordering::Release);
        }
        done.store(true, Ordering::Release);

        let mut all = Vec::new();
        let mut hold = None;
        for reader in readers {
            let (seen, held) = reader.join().expect("a reader ran");
            hold = hold.or(held);
            all.push(seen);
        }
        (all, hold.expect("reader 0 kept a value"))
    });

    let (writer, read) = hold;
    assert!(
        writer >= WHILE_HELD,
        "the writer waited on a reader that kept a value: {writer} replaces in {PATIENCE:?}"
    );
    assert!(
        read > 0,
        "the other readers waited on a reader that kept a value"
    );
    for (r, seen) in seen.iter().enumerate() {
        assert_eq!(seen.torn, 0, "reader {r} read {} values torn", seen.torn);
        assert_eq!(
            seen.backwards, 0,
            "reader {r} read {} values older than one it had read",
            seen.backwards
        );
        assert_eq!(seen.last, REPLACES, "reader {r} did not see the last value");
        assert!(seen.reads > 2, "reader {r} read {}", seen.reads);
    }
    drop(cell);
    assert_eq!(MADE.load(Ordering::Relaxed), REPLACES + 1);
    assert_eq!(
        FREED.load(Ordering::Relaxed),
        REPLACES + 1,
        "every value made is freed once"
    );
}
