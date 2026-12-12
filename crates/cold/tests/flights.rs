//! **The absences and the flights of the cold path**, held on made-up
//! keys:
//!
//! - an absence asked a moment ago outlives ten thousand idle ones,
//!   and a write of the account lets it go;
//! - one flight a mint: a second request waits for the first, a dropped
//!   lead gives its flights back and wakes who waits; at the bound, the
//!   oldest whole lead is forgotten for the next.

#![forbid(unsafe_code)]

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};

use dad_budget::{Bound, Ledger, PartSpec};
use dad_cold::absent::{Absences, ABSENT_BYTES, PART as ABSENT};
use dad_cold::flight::{Flights, Taken, FLIGHT_BYTES, PART as FLIGHTS};
use dad_venue::Address;

fn key(n: u64) -> Address {
    let mut bytes = [0u8; 32];
    bytes[..8].copy_from_slice(&n.to_le_bytes());
    bytes[31] = 0xA5;
    Address::new_from_array(bytes)
}

/// **An absence asked a moment ago survives ten thousand idle
/// ones.** In room for a hundred, the absence of one key is asked again
/// every fifty new ones: it is still held after ten thousand, and every
/// other is the latest put. A write of the account lets its absence go.
///
/// Red (the first in goes first, an ask moves nothing): it is let go
/// after a hundred.
#[test]
fn an_absence_asked_a_moment_ago_outlives_ten_thousand_idle() {
    let spec = PartSpec {
        bound: Bound::Share {
            bps: 50,
            max: Some(100 * ABSENT_BYTES),
        },
        ..ABSENT
    };
    let (ledger, ids) = Ledger::new(None, &[spec]).unwrap();
    let ledger = Arc::new(ledger);
    let absent = Absences::new(ledger.clone(), ids[0]);
    let asked = key(u64::MAX);
    absent.put(asked, 7);
    for n in 0..10_000 {
        absent.put(key(n), 8 + n);
        if n % 50 == 0 {
            assert_eq!(absent.get(&asked), Some(7), "asked again at {n}");
        }
    }
    assert_eq!(absent.get(&asked), Some(7));
    let stats = absent.stats();
    assert_eq!((stats.held, stats.bytes), (100, 100 * ABSENT_BYTES));
    assert_eq!(stats.evicted, 10_001 - 100);
    assert_eq!(absent.get(&key(9_999)), Some(8 + 9_999));
    assert_eq!(absent.get(&key(9_900)), None, "idle, let go");
    let part = *ledger.report().part("cold.absent").unwrap();
    assert_eq!((part.entries, part.evicted), (100, 10_001 - 100));

    // A write of the account: its absence is no more.
    absent.written(&asked);
    assert_eq!(absent.get(&asked), None);
    assert_eq!(absent.stats().written, 1);
    // Read absent at an older slot: the later one is kept.
    absent.put(key(9_999), 3);
    assert_eq!(absent.get(&key(9_999)), Some(8 + 9_999));
}

/// A waker that counts its wakes.
struct Counted(AtomicUsize);

impl Wake for Counted {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

fn poll(f: &mut (impl Future<Output = ()> + Unpin), waker: &Waker) -> Poll<()> {
    Pin::new(f).poll(&mut Context::from_waker(waker))
}

fn flights() -> Arc<Flights> {
    let spec = PartSpec { ..FLIGHTS };
    let (ledger, ids) = Ledger::new(None, &[spec]).unwrap();
    Flights::new(Arc::new(ledger), ids[0])
}

/// **One flight a mint.** A request leads the flights of its two mints;
/// a second for either waits, and lands, woken, when the first is dropped
/// (whether its fetch ended or its request went away); it then leads.
///
/// Red (a second request leads too): two fetches of one mint.
#[test]
fn one_flight_a_mint_and_a_dropped_lead_gives_it_back() {
    let flights = flights();
    let Taken::Lead(first) = flights.take(&[key(2), key(1)]) else {
        panic!("the first leads");
    };
    assert_eq!(first.mints(), [key(1), key(2)]);
    let Taken::Wait(mut landing) = flights.take(&[key(2), key(3)]) else {
        panic!("a second request for a mint in flight waits");
    };
    assert!(!flights.in_flight(&key(3)), "nothing taken by who waits");
    let counted = Arc::new(Counted(AtomicUsize::new(0)));
    let waker = Waker::from(counted.clone());
    assert_eq!(poll(&mut landing, &waker), Poll::Pending);
    drop(first);
    assert_eq!(counted.0.load(Ordering::Relaxed), 1, "woken");
    assert_eq!(poll(&mut landing, &waker), Poll::Ready(()));
    assert!(matches!(flights.take(&[key(2), key(3)]), Taken::Lead(_)));
    let stats = flights.stats();
    assert_eq!((stats.held, stats.led, stats.waited), (0, 2, 1));
}

/// Red (a full table never forgets): the next mint cannot lead. Check
/// that eviction wakes waiters and that an evicted lead cannot later
/// free a newly acquired mint or credit its memory.
#[test]
fn full_flights_forget_the_oldest_whole_lead_and_admit() {
    let spec = PartSpec {
        bound: Bound::Bytes(3 * FLIGHT_BYTES),
        ..FLIGHTS
    };
    let (ledger, ids) = Ledger::new(None, &[spec]).unwrap();
    let ledger = Arc::new(ledger);
    let flights = Flights::new(ledger.clone(), ids[0]);
    // Admission order, not key order; a two-mint lead must go as one.
    let Taken::Lead(old) = flights.take(&[key(8), key(9)]) else {
        panic!("old leads")
    };
    let Taken::Lead(newer) = flights.take(&[key(2)]) else {
        panic!("newer leads")
    };
    let Taken::Wait(mut waiter) = flights.take(&[key(9)]) else {
        panic!("old still tracked")
    };
    let mut evicted = old.evicted();
    let lead_wakes = Arc::new(Counted(AtomicUsize::new(0)));
    let lead_waker = Waker::from(lead_wakes.clone());
    assert!(poll(&mut evicted, &lead_waker).is_pending());
    let counted = Arc::new(Counted(AtomicUsize::new(0)));
    let waker = Waker::from(counted.clone());
    assert!(poll(&mut waiter, &waker).is_pending());
    let Taken::Lead(new) = flights.take(&[key(3)]) else {
        panic!("new leads at capacity")
    };
    assert_eq!(lead_wakes.0.load(Ordering::Relaxed), 1);
    assert_eq!(poll(&mut evicted, &lead_waker), Poll::Ready(()));
    assert_eq!(poll(&mut waiter, &waker), Poll::Ready(()));
    assert_eq!(counted.0.load(Ordering::Relaxed), 1);
    assert!(!flights.in_flight(&key(8)));
    assert!(!flights.in_flight(&key(9)));
    assert!(flights.in_flight(&key(2)));
    let Taken::Lead(replacement) = flights.take(&[key(9)]) else {
        panic!("re-acquired")
    };
    drop(old);
    assert!(flights.in_flight(&key(9)));
    let report = ledger.report();
    let part = report.part(FLIGHTS.name).unwrap();
    assert_eq!(
        (part.entries, part.bytes, part.evicted, part.refused),
        (3, 3 * FLIGHT_BYTES, 2, 0)
    );

    assert!(matches!(
        flights.take(&[key(4), key(5), key(6), key(7)]),
        Taken::Full
    ));
    assert_eq!(flights.stats().full, 1);
    let report = ledger.report();
    let part = report.part(FLIGHTS.name).unwrap();
    assert_eq!((part.entries, part.evicted, part.refused), (3, 2, 1));
    drop((newer, new, replacement));
    let report = ledger.report();
    let part = report.part(FLIGHTS.name).unwrap();
    assert_eq!((part.entries, part.bytes), (0, 0));
}
