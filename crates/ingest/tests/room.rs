//! **The loop makes room before each account it puts**: what the store
//! holds is under its bound whenever the follower is told of a write.

mod common;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use common::OWNER;
use dad_budget::{Bound, Ledger, Limit, PartSpec, Tier, GIB};
use dad_ingest::model::Recorder;
use dad_ingest::{
    inbox, queue, run, AccountWrite, Event, Evicted, Follower, Freed, Pushed, Put, Role, Sink,
    SlotSeen, SlotStatus, Stop, Store, TxSeen, WriteOrder, Writer, QUEUE_BYTES,
};
use dad_store::{Address, BALANCES, PARTS};

/// A follower that counts the writes it was told of while the store held
/// more than its bound, and what was forgotten.
struct Weighing {
    inner: Recorder,
    store: Arc<Store>,
    bound: u64,
    over: Arc<AtomicU64>,
    told: Arc<AtomicU64>,
    forgot: Arc<AtomicU64>,
}

impl Follower for Weighing {
    fn role(&self, w: &AccountWrite) -> Option<Role> {
        self.inner.role(w)
    }
    fn written(&mut self, w: &mut Writer<'_>, put: &Put, write: &AccountWrite) {
        if self.store.held() > self.bound {
            self.over.fetch_add(1, Ordering::Relaxed);
        }
        self.told.fetch_add(1, Ordering::Relaxed);
        self.inner.written(w, put, write);
    }
    fn transaction(&mut self, w: &mut Writer<'_>, tx: &TxSeen) {
        self.inner.transaction(w, tx);
    }
    fn boundary(&mut self, w: &mut Writer<'_>) {
        self.inner.boundary(w);
    }
    fn forget(&mut self, store: &Store, victim: Evicted) -> Freed {
        self.forgot.fetch_add(1, Ordering::Relaxed);
        self.inner.forget(store, victim)
    }
}

/// **Three hundred accounts of 16 KiB through a store of one MiB**, each
/// in a slot of its own: when the follower is told of each, the store is
/// under its bound, and the oldest went to make room (red: the loop puts
/// first and makes room after, as a sweep after the event does).
#[test]
fn the_loop_makes_room_before_each_account_it_puts() {
    let limit = Limit::from_bytes(GIB).unwrap();
    let waiting = BALANCES.bound;
    let Bound::Bytes(waiting) = waiting else {
        panic!("the ring's bound is in bytes");
    };
    let filler = PartSpec {
        name: "test.filler",
        tier: Tier::Fixed,
        bound: Bound::Bytes(limit.budget() - (1 << 20) - waiting),
    };
    let parts = [PARTS[0], PARTS[1], BALANCES, filler];
    let ledger = Arc::new(Ledger::new(Some(limit), &parts).unwrap().0);
    let store = Arc::new(Store::new(ledger.clone(), &[OWNER], 16));
    let bound = ledger.bound(ledger.part("store.rows").unwrap());
    let (over, told, forgot) = (Arc::default(), Arc::default(), Arc::default());
    let follower = Weighing {
        inner: Recorder::new().claims(OWNER, Role::Pool),
        store: store.clone(),
        bound,
        over: Arc::clone(&over),
        told: Arc::clone(&told),
        forgot: Arc::clone(&forgot),
    };
    let (queue, mut sink) = queue(QUEUE_BYTES);
    let (inbox, _poster) = inbox();
    let stop = Stop::new();
    let looping = {
        let store = store.clone();
        std::thread::spawn(move || run(queue, inbox, store.writer().unwrap(), follower, stop))
    };
    for n in 0..300u32 {
        let at = 1_000_000 + u64::from(n);
        let mut k = [1u8; 32];
        k[..4].copy_from_slice(&n.to_le_bytes());
        for e in [
            Event::Slot(SlotSeen {
                slot: at,
                parent: None,
                status: SlotStatus::Processed,
            }),
            Event::Account(AccountWrite {
                key: Address::new_from_array(k),
                owner: OWNER,
                lamports: 1_000,
                data: vec![7; 16 << 10].into(),
                slot: at,
                order: WriteOrder::UNKNOWN,
                cause: None,
            }),
        ] {
            let mut e = e;
            loop {
                match sink.push(e) {
                    Pushed::Taken => break,
                    Pushed::Full(back) => {
                        e = back;
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                }
            }
        }
    }
    drop(sink);
    looping.join().unwrap();
    assert_eq!(told.load(Ordering::Relaxed), 300);
    assert_eq!(
        over.load(Ordering::Relaxed),
        0,
        "writes told over the bound"
    );
    assert!(forgot.load(Ordering::Relaxed) > 200);
    assert!(store.held() <= bound);
}
