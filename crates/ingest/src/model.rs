//! **A follower that writes down what it is told**, in order: the model of
//! what any follower sees of the loop, and the double a test of the loop
//! reads.

use std::sync::{Arc, Mutex, PoisonError};

use dad_source::{AccountWrite, TxSeen};
use dad_store::{Address, Evicted, Freed, Put, Role, Store, Writer};

use crate::api::Follower;

/// One thing a follower was told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Told {
    /// An account was put: its key, its slot, and what the put did.
    Written {
        key: Address,
        slot: u64,
        put: Put,
    },
    /// A transaction: its slot and the first bytes of its signature.
    Transaction {
        slot: u64,
        cause: [u8; 8],
    },
    Boundary,
    Forgot(Evicted),
}

/// **What a [`Recorder`] was told**, readable while it runs on the
/// writer's thread.
#[derive(Debug, Clone, Default)]
pub struct Record(Arc<Mutex<Vec<Told>>>);

impl Record {
    /// Everything told so far, in order.
    pub fn told(&self) -> Vec<Told> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn push(&self, told: Told) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(told);
    }
}

/// **A follower that writes down what it is told** ([`Record`]). An
/// account is claimed by the role its owner was given ([`Recorder::claims`]),
/// and by none else; it frees nothing of its own.
#[derive(Debug, Clone, Default)]
pub struct Recorder {
    claims: Vec<(Address, Role)>,
    record: Record,
}

impl Recorder {
    pub fn new() -> Recorder {
        Recorder::default()
    }

    /// The accounts `owner` owns are `role` to the modules.
    pub fn claims(mut self, owner: Address, role: Role) -> Recorder {
        self.claims.push((owner, role));
        self
    }

    /// What it was told, to read while it runs.
    pub fn record(&self) -> Record {
        self.record.clone()
    }
}

impl Follower for Recorder {
    fn role(&self, write: &AccountWrite) -> Option<Role> {
        self.claims
            .iter()
            .find(|(owner, _)| *owner == write.owner)
            .map(|(_, role)| *role)
    }

    fn written(&mut self, _w: &mut Writer<'_>, put: &Put, write: &AccountWrite) {
        self.record.push(Told::Written {
            key: write.key,
            slot: write.slot,
            put: *put,
        });
    }

    fn transaction(&mut self, _w: &mut Writer<'_>, tx: &TxSeen) {
        let mut cause = [0u8; 8];
        cause.copy_from_slice(&tx.signature[..8]);
        self.record.push(Told::Transaction {
            slot: tx.slot,
            cause,
        });
    }

    fn boundary(&mut self, _w: &mut Writer<'_>) {
        self.record.push(Told::Boundary);
    }

    fn forget(&mut self, _store: &Store, victim: Evicted) -> Freed {
        self.record.push(Told::Forgot(victim));
        Freed::NOTHING
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::time::{Duration, Instant};

    use dad_budget::Ledger;
    use dad_source::{
        Event, Gap, GapCause, Pushed, Read, Sink, SlotSeen, SlotStatus, Stop, WriteOrder,
    };
    use dad_store::{Account, Class, Got, UnitId, PARTS};

    use crate::api::{inbox, queue, run, Ask, Poster, QUEUE_BYTES};

    const OWNER: Address = Address::new_from_array([0xEE; 32]);

    fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    fn store() -> Store {
        let (ledger, _) = Ledger::new(None, &PARTS).unwrap();
        Store::new(Arc::new(ledger), &[OWNER], 4)
    }

    /// The account `n` written at `slot` by the transaction whose
    /// signature's bytes are all `cause`, or by one the provider does not
    /// name.
    fn account(n: u8, slot: u64, cause: Option<u8>) -> Event {
        Event::Account(AccountWrite {
            key: key(n),
            owner: OWNER,
            lamports: 1,
            data: vec![n; 8].into(),
            slot,
            order: WriteOrder::UNKNOWN,
            cause: cause.map(|c| [c; 8]),
        })
    }

    fn transaction(slot: u64, cause: u8) -> Event {
        Event::Transaction(TxSeen {
            signature: [cause; 64],
            slot,
            index: 0,
            ok: true,
            keys: Vec::new(),
            writable: Vec::new(),
            signers: None,
            instructions: Vec::new(),
            balances: Vec::new(),
        })
    }

    /// A gap the slot lane says: a slot whose parent was never seen.
    fn gap(last: u64, resume: u64) -> Event {
        Event::Gap(Gap {
            last,
            resume,
            cause: GapCause::ParentMissing,
        })
    }

    fn slot(slot: u64, status: SlotStatus) -> Event {
        Event::Slot(SlotSeen {
            slot,
            parent: None,
            status,
        })
    }

    /// What was told, in a word each: `W<key>`, `T<cause>`, `B`, `F`.
    fn words(record: &Record) -> Vec<String> {
        record
            .told()
            .iter()
            .map(|told| match told {
                Told::Written { key, .. } => format!("W{}", key.as_ref()[0]),
                Told::Transaction { cause, .. } => format!("T{}", cause[0]),
                Told::Boundary => "B".to_string(),
                Told::Forgot(_) => "F".to_string(),
            })
            .collect()
    }

    /// A recorder that posts a read of the account 99, not on chain, when
    /// it is told of a write of `on`: a read another thread finished while
    /// a transaction is in the queue.
    struct Posting {
        inner: Recorder,
        poster: Poster,
        on: Vec<Address>,
    }

    impl Follower for Posting {
        fn role(&self, write: &AccountWrite) -> Option<Role> {
            self.inner.role(write)
        }

        fn written(&mut self, w: &mut Writer<'_>, put: &Put, write: &AccountWrite) {
            self.inner.written(w, put, write);
            if self.on.contains(&write.key) {
                // Read from a node past the feed's holes: an absence read
                // below one's end is not put.
                self.poster.post(Ask::Read(vec![Read {
                    key: key(99),
                    slot: 100,
                    account: None,
                }]));
            }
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

    /// **The proof of the boundaries**: a feed's events, each told to the
    /// follower in order, and a boundary wherever the next event is of
    /// another transaction or another slot, after each write of no named
    /// transaction, when the queue is empty, and once a slot moved the head
    /// with nothing pending; none inside one transaction: not for the slot
    /// lane's news of any slot, not for a gap the stream says mid-flight,
    /// and not for what another thread posted meanwhile, which is applied
    /// at a boundary once the feed has nothing waiting: here, with the
    /// whole feed queued before the loop runs, after its last event, each
    /// between boundaries of its own.
    #[test]
    fn the_follower_sees_each_boundary_in_order() {
        let store = store();
        let (queue, mut sink) = queue(QUEUE_BYTES);
        let (inbox, poster) = inbox();
        let inner = Recorder::new().claims(OWNER, Role::Pool);
        let record = inner.record();
        let follower = Posting {
            inner,
            poster,
            on: vec![key(8), key(13)],
        };
        for e in [
            // The head moves with nothing pending: a boundary to come.
            slot(10, SlotStatus::Processed),
            // One transaction: two accounts and its own news.
            account(1, 10, Some(0xA)),
            account(2, 10, Some(0xA)),
            transaction(10, 0xA),
            // Another transaction of the slot.
            account(3, 10, Some(0xB)),
            // Two writes whose transaction the provider does not name.
            account(4, 10, None),
            account(5, 10, None),
            // The slot lane's news, while a write is pending: none.
            slot(10, SlotStatus::Confirmed),
            slot(11, SlotStatus::Processed),
            // One cause in two slots is two moments.
            account(6, 11, Some(0xC)),
            account(7, 12, Some(0xC)),
            // News of another slot inside one transaction, and a read
            // posted when its first write is told: neither splits it.
            account(8, 20, Some(0xD)),
            slot(19, SlotStatus::Confirmed),
            account(9, 20, Some(0xD)),
            transaction(20, 0xD),
            // A gap the slot lane says mid-flight, inside one transaction:
            // it splits nothing; with a read posted, the read waits for the
            // transaction's boundary too.
            account(11, 30, Some(0xE)),
            gap(28, 30),
            account(12, 30, Some(0xE)),
            transaction(30, 0xE),
            account(13, 40, Some(0xF)),
            gap(38, 40),
            account(14, 40, Some(0xF)),
            transaction(40, 0xF),
        ] {
            assert_eq!(sink.push(e), Pushed::Taken);
        }
        drop(sink);
        let stopped = run(queue, inbox, store.writer().unwrap(), follower, Stop::new());
        assert_eq!(
            words(&record),
            [
                "B", "W1", "W2", "T10", "B", "W3", "B", "W4", "B", "W5", "B", "W6", "B", "W7", "B",
                "W8", "W9", "T13", "B", "W11", "W12", "T14", "B", "W13", "W14", "T15", "B", "W99",
                "B", "W99", "B"
            ]
        );
        assert_eq!(
            (
                stopped.told,
                stopped.events,
                stopped.asks,
                stopped.boundaries
            ),
            (false, 23, 2, 12)
        );
        assert_eq!(store.head(), 19);
        assert_eq!(store.coverage().covered_since, 40);
        assert!(matches!(store.get(&key(7)), Got::Present(_, 12, _)));
    }

    /// **A writer late publishes several transactions at once**: with more
    /// than a 256th of its bound in the queue, the boundaries between the
    /// named transactions of a slot are passed over; a slot's last
    /// transaction has its boundary, a transaction the provider does not
    /// name has its own, and with less in the queue each has.
    #[test]
    fn a_writer_late_passes_over_boundaries_within_a_slot() {
        let store = store();
        // A 256th of it is 256 bytes: one event of these waiting is under
        // it, two are over.
        let (queue, mut sink) = queue(64 << 10);
        let (inbox, _poster) = inbox();
        let recorder = Recorder::new().claims(OWNER, Role::Pool);
        let record = recorder.record();
        let named = (0..100u8).map(|c| account(1, 10, Some(c)));
        let unnamed = [account(2, 11, None), account(3, 11, None)];
        let last = (0..4u8).map(|c| account(4, 12, Some(c)));
        for e in named.chain(unnamed).chain(last) {
            assert_eq!(sink.push(e), Pushed::Taken);
        }
        drop(sink);
        run(queue, inbox, store.writer().unwrap(), recorder, Stop::new());
        let mut runs: Vec<(String, u32)> = Vec::new();
        for word in words(&record) {
            match runs.last_mut() {
                Some((last, n)) if *last == word => *n += 1,
                _ => runs.push((word, 1)),
            }
        }
        let runs: Vec<(&str, u32)> = runs.iter().map(|(w, n)| (w.as_str(), *n)).collect();
        assert_eq!(
            runs,
            [
                ("W1", 100),
                ("B", 1),
                ("W2", 1),
                ("B", 1),
                ("W3", 1),
                ("B", 1),
                ("W4", 2),
                ("B", 1),
                ("W4", 1),
                ("B", 1),
                ("W4", 1),
                ("B", 1),
            ]
        );
        assert!(matches!(store.get(&key(4)), Got::Present(_, 12, _)));
    }

    /// A gap with nothing pending is a moment of its own, told though
    /// nothing follows; with a write pending, the write's own boundary
    /// comes after it, and carries the coverage it moved.
    #[test]
    fn a_gap_is_followed_by_a_boundary_though_nothing_follows_it() {
        let store = store();
        let (queue, mut sink) = queue(QUEUE_BYTES);
        let (inbox, _poster) = inbox();
        let recorder = Recorder::new().claims(OWNER, Role::Pool);
        let record = recorder.record();
        for e in [
            gap(0, 5),
            account(1, 10, Some(0xA)),
            Event::Gap(Gap {
                last: 10,
                resume: 20,
                cause: GapCause::Detached,
            }),
        ] {
            assert_eq!(sink.push(e), Pushed::Taken);
        }
        drop(sink);
        run(queue, inbox, store.writer().unwrap(), recorder, Stop::new());
        assert_eq!(store.coverage().covered_since, 20);
        assert_eq!(words(&record), ["B", "W1", "B"]);
    }

    /// Waits for `record` to hold `n` things, five seconds at most.
    fn wait_for(record: &Record, n: usize) {
        let until = Instant::now() + Duration::from_secs(5);
        while record.told().len() < n && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// What other threads post is applied while the feed says nothing,
    /// each between boundaries of its own; work posted runs with the
    /// writer.
    #[test]
    fn what_is_posted_is_applied_while_the_feed_is_silent() {
        let store = store();
        let (queue, sink) = queue(QUEUE_BYTES);
        let (inbox, poster) = inbox();
        let stop = Stop::new();
        let recorder = Recorder::new();
        let record = recorder.record();
        let read = |slot, held: bool| Read {
            key: key(9),
            slot,
            account: held.then(|| Account {
                data: vec![9; 4].into(),
                owner: OWNER,
                lamports: 1,
            }),
        };
        let stopped = std::thread::scope(|s| {
            let writer = store.writer().unwrap();
            let looping = {
                let stop = stop.clone();
                s.spawn(move || run(queue, inbox, writer, recorder, stop))
            };
            // No venue claims it, and nothing wanted it yet.
            poster.post(Ask::Read(vec![read(5, true)]));
            wait_for(&record, 2);
            poster.post(Ask::Opened(Box::new(
                |w: &mut Writer<'_>, _: &mut dyn Follower| {
                    w.want(key(9), UnitId(1), Class::Own);
                },
            )));
            wait_for(&record, 3);
            poster.post(Ask::Read(vec![read(5, true)]));
            wait_for(&record, 5);
            poster.post(Ask::Read(vec![read(6, false)]));
            wait_for(&record, 7);
            stop.stop();
            looping.join().unwrap()
        });
        drop(sink);
        let told = record.told();
        assert_eq!(words(&record), ["W9", "B", "B", "W9", "B", "W9", "B"]);
        let puts: Vec<Put> = told
            .iter()
            .filter_map(|t| match t {
                Told::Written { put, .. } => Some(*put),
                _ => None,
            })
            .collect();
        assert_eq!(puts[0], Put::Unwanted);
        assert!(matches!(puts[1], Put::New(_)));
        assert!(matches!(puts[2], Put::Replaced(_)));
        assert_eq!(store.get(&key(9)), Got::Absent(6));
        assert_eq!(
            (
                stopped.told,
                stopped.events,
                stopped.asks,
                stopped.boundaries
            ),
            (true, 0, 4, 4)
        );
    }

    #[test]
    fn a_full_queue_makes_the_feed_wait_and_a_closed_one_ends_the_loop() {
        let (queue, mut sink) = queue(300);
        // 8 bytes of data and 128: 136 each.
        assert_eq!(sink.push(account(1, 1, None)), Pushed::Taken);
        assert_eq!(sink.push(account(2, 1, None)), Pushed::Taken);
        let third = account(3, 1, None);
        assert_eq!(sink.push(third.clone()), Pushed::Full(third));
        drop(sink);
        let store = store();
        let (inbox, _) = inbox();
        let recorder = Recorder::new().claims(OWNER, Role::Pool);
        let record = recorder.record();
        let stopped = run(queue, inbox, store.writer().unwrap(), recorder, Stop::new());
        assert_eq!(words(&record), ["W1", "B", "W2", "B"]);
        assert!(!stopped.told);
        // An event alone over the bound is taken into an empty queue.
        let (_queue, mut sink) = crate::api::queue(10);
        assert_eq!(sink.push(account(1, 1, None)), Pushed::Taken);
    }
}
