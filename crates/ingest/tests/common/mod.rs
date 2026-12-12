//! What the proofs of the loop share: made-up accounts, a store, a sink
//! that keeps the queue open, and a background that reads the loop's jobs
//! from a reader.

#![allow(dead_code)]

use std::future::Future;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};

use dad_budget::Ledger;
use dad_ingest::{AccountWrite, Asked, Pushed, QueueSink, Repair, Repairs, Sink, Stop, WriteOrder};
use dad_source::{ReadError, Reader};
use dad_store::{Address, Store, PARTS};

/// The program that owns every made-up account, and names their writes.
pub const OWNER: Address = Address::new_from_array([0xEE; 32]);

pub fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

pub fn store() -> Arc<Store> {
    let (ledger, _) = Ledger::new(None, &PARTS).unwrap();
    Arc::new(Store::new(Arc::new(ledger), &[OWNER], 16))
}

/// The account `k` as written at `slot`, its bytes `[k, tag, slot]`.
pub fn write(k: u8, slot: u64, tag: u8) -> AccountWrite {
    AccountWrite {
        key: key(k),
        owner: OWNER,
        lamports: 1_000,
        data: vec![k, tag, slot as u8].into(),
        slot,
        order: WriteOrder::UNKNOWN,
        cause: None,
    }
}

/// **Says stop when dropped**: a proof that fails still ends the threads
/// it started.
pub struct StopOnDrop(pub Stop);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// Waits for `ok`, `secs` seconds at most; whether it came.
pub fn wait_until(secs: u64, mut ok: impl FnMut() -> bool) -> bool {
    let until = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < until {
        if ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    ok()
}

struct Unpark(std::thread::Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// Runs a reader's answer to its end on this thread.
pub fn block_on<T>(f: impl Future<Output = T>) -> T {
    let mut f = pin!(f);
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::park_timeout(Duration::from_millis(10));
    }
}

/// **A sink that keeps the queue open** after the feed returned: the loop
/// goes on until told to stop, so that its repairs end.
pub struct Keep(pub Arc<Mutex<QueueSink>>);

impl Sink for Keep {
    fn push(&mut self, e: dad_ingest::Event) -> Pushed {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(e)
    }
}

/// What a background asked, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asking {
    Accounts(Repair, Vec<Address>),
    Block(u64),
}

/// **How the background answers**: held (taking no job), reads answered
/// at a slot below the truth (a node behind), blocks of a slot failed.
#[derive(Debug, Default)]
pub struct Faults {
    pub held: AtomicBool,
    /// Reads of a hole answered at this slot, where not 0.
    pub behind: AtomicU64,
    /// The block of this slot fails, where not 0.
    pub lost_block: AtomicU64,
}

/// **The background**: takes the loop's jobs and reads them from `reader`
/// until `stop`, noting what it asked.
pub fn background(
    repairs: Repairs,
    reader: impl Reader + 'static,
    stop: Stop,
    faults: Arc<Faults>,
    asked: Arc<Mutex<Vec<Asking>>>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let note = |a: Asking| asked.lock().unwrap_or_else(PoisonError::into_inner).push(a);
        while !stop.is_stopped() {
            if faults.held.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }
            let Some(job) = repairs.next(&stop, Duration::from_millis(20)) else {
                continue;
            };
            match job.asked() {
                Asked::Accounts(keys) => {
                    let keys = keys.to_vec();
                    note(Asking::Accounts(job.repair(), keys.clone()));
                    match block_on(reader.accounts(&keys, job.lane())) {
                        Ok(mut reads) => {
                            let behind = faults.behind.load(Ordering::Acquire);
                            if behind != 0 && job.repair() == Repair::Hole {
                                for read in &mut reads {
                                    read.slot = behind;
                                }
                            }
                            job.read(reads);
                        }
                        Err(e) => job.failed(e),
                    }
                }
                Asked::Block(slot) => {
                    note(Asking::Block(slot));
                    if faults.lost_block.load(Ordering::Acquire) == slot {
                        job.failed(ReadError::Transient("the node lost the block".to_string()));
                        continue;
                    }
                    match block_on(reader.block_writes(slot)) {
                        Ok(keys) => job.block(keys),
                        Err(e) => job.failed(e),
                    }
                }
            }
        }
    })
}

/// The accounts the background asked for `repair`, each once, in order.
pub fn accounts_asked(asked: &Mutex<Vec<Asking>>, repair: Repair) -> Vec<Address> {
    let mut keys: Vec<Address> = asked
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter_map(|a| match a {
            Asking::Accounts(r, keys) if *r == repair => Some(keys.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    keys.sort();
    keys.dedup();
    keys
}

/// The blocks the background asked, each once, in order.
pub fn blocks_asked(asked: &Mutex<Vec<Asking>>) -> Vec<u64> {
    let mut slots: Vec<u64> = asked
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter_map(|a| match a {
            Asking::Block(slot) => Some(*slot),
            _ => None,
        })
        .collect();
    slots.sort();
    slots.dedup();
    slots
}
