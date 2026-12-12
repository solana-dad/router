//! **The flights of the cold path** (`cold.flights`): one tracked fetch at a
//! time per mint.
//!
//! A request that reads for its mints takes their flights, all at once or
//! none ([`Flights::take`]): it leads the fetch, and a second request for
//! one of those mints waits for that flight to land ([`Landing`]) and
//! quotes on what it brought, with no read of its own. A flight lands
//! when its lead is dropped, whether the fetch ended or the request was
//! dropped before: the flight is given back either way, and who waited
//! takes it if it still has something to read. At the bound, the oldest
//! whole lead is evicted and woken, along with its waiters. Only a group
//! too large for the table by itself cannot be admitted ([`Taken::Full`]).

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};

use dad_budget::{Bound, Ledger, PartId, PartSpec, Tier};
use dad_venue::Address;

/// **The most mints tracked in flight at once.**
pub const MOST: usize = 4_096;

/// What a mint in flight is counted at: the flight, shared by the mints
/// of one request, the key and its place in the order of admissions.
pub const FLIGHT_BYTES: u64 = 64 + 32 + 16;

/// **The part the flights are**: fixed, at [`MOST`] of them.
pub const PART: PartSpec = PartSpec {
    name: "cold.flights",
    tier: Tier::Fixed,
    bound: Bound::Bytes(MOST as u64 * FLIGHT_BYTES),
};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One flight: whether it landed, and who waits for it.
struct Flight {
    id: u64,
    mints: Vec<Address>,
    landed: Mutex<Landed>,
}

#[derive(Default)]
struct Landed {
    done: bool,
    waiters: Vec<Waker>,
    lead: Option<Waker>,
}

impl Flight {
    fn land(&self, evicted: bool) {
        let (lead, waiters) = {
            let mut landed = lock(&self.landed);
            landed.done = true;
            (landed.lead.take(), std::mem::take(&mut landed.waiters))
        };
        if let Some(waker) = lead.filter(|_| evicted) {
            waker.wake();
        }
        for waker in waiters {
            waker.wake();
        }
    }
}

/// **What the flights did.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FlightStats {
    /// Mints in flight now, and the most there may be.
    pub held: u64,
    pub bound: u64,
    /// Flights led, waited for, and not taken for want of room.
    pub led: u64,
    pub waited: u64,
    pub full: u64,
}

#[derive(Default)]
struct Held {
    mints: BTreeMap<Address, u64>,
    /// Whole leads in admission order, excluding empty groups.
    leads: BTreeMap<u64, Arc<Flight>>,
    next: u64,
}

/// **The flights.** See the [module](self).
pub struct Flights {
    ledger: Arc<Ledger>,
    part: PartId,
    most: usize,
    held: Mutex<Held>,
    led: AtomicU64,
    waited: AtomicU64,
    full: AtomicU64,
}

/// **What a request that asked for its mints' flights holds.**
pub enum Taken {
    /// It leads: the flights are its own until this is dropped.
    Lead(Lead),
    /// Another request leads the flight of one of its mints: this lands
    /// when that flight does.
    Wait(Landing),
    /// This group exceeds the bound even in an empty table.
    Full,
}

impl Flights {
    /// Flights counted in the part `part` of `ledger` ([`PART`]).
    pub fn new(ledger: Arc<Ledger>, part: PartId) -> Arc<Flights> {
        let most = (ledger.bound(part) / FLIGHT_BYTES).min(MOST as u64) as usize;
        Arc::new(Flights {
            ledger,
            part,
            most,
            held: Mutex::new(Held::default()),
            led: AtomicU64::new(0),
            waited: AtomicU64::new(0),
            full: AtomicU64::new(0),
        })
    }

    /// **Takes the flights of `mints`**, all or none: lead, evicting whole
    /// older groups if needed; or wait if any mint is already tracked.
    pub fn take(self: &Arc<Self>, mints: &[Address]) -> Taken {
        let mut held = lock(&self.held);
        if let Some(id) = mints.iter().find_map(|m| held.mints.get(m)) {
            self.waited.fetch_add(1, Ordering::Relaxed);
            return Taken::Wait(Landing {
                flight: held.leads[id].clone(),
                lead: false,
            });
        }
        let mut mine: Vec<Address> = mints.to_vec();
        mine.sort_unstable();
        mine.dedup();
        if mine.len() > self.most {
            self.full.fetch_add(1, Ordering::Relaxed);
            self.ledger.refused(self.part);
            return Taken::Full;
        }
        let mut evicted = Vec::new();
        while held.mints.len() + mine.len() > self.most {
            let (_, old) = held.leads.pop_first().expect("every mint has a lead");
            for mint in &old.mints {
                held.mints.remove(mint);
            }
            let n = old.mints.len();
            self.ledger
                .evicted(self.part, n as u32, n as u64 * FLIGHT_BYTES);
            evicted.push(old);
        }
        let id = held.next;
        held.next += 1;
        let n = mine.len();
        let flight = Arc::new(Flight {
            id,
            mints: mine,
            landed: Mutex::default(),
        });
        if n != 0 {
            for mint in &flight.mints {
                held.mints.insert(*mint, id);
            }
            held.leads.insert(id, flight.clone());
        }
        self.ledger
            .charge(self.part, n as u32, n as u64 * FLIGHT_BYTES);
        self.led.fetch_add(1, Ordering::Relaxed);
        drop(held);
        for old in evicted {
            old.land(true);
        }
        Taken::Lead(Lead {
            flights: self.clone(),
            flight,
        })
    }

    /// Whether `mint` is in flight.
    pub fn in_flight(&self, mint: &Address) -> bool {
        lock(&self.held).mints.contains_key(mint)
    }

    /// What the flights did.
    pub fn stats(&self) -> FlightStats {
        FlightStats {
            held: lock(&self.held).mints.len() as u64,
            bound: self.most as u64,
            led: self.led.load(Ordering::Relaxed),
            waited: self.waited.load(Ordering::Relaxed),
            full: self.full.load(Ordering::Relaxed),
        }
    }
}

/// **The flights a request leads**: given back, and who waits woken, at
/// eviction or when dropped. A lead already evicted cannot free a new
/// lead's mints or credit their bytes.
pub struct Lead {
    flights: Arc<Flights>,
    flight: Arc<Flight>,
}

impl Lead {
    /// The mints it leads, in order.
    pub fn mints(&self) -> &[Address] {
        &self.flight.mints
    }

    /// Ends if this lead is evicted. Poll while still holding the lead
    /// to stop work that no longer has a flight.
    pub fn evicted(&self) -> Landing {
        Landing {
            flight: self.flight.clone(),
            lead: true,
        }
    }
}

impl Drop for Lead {
    fn drop(&mut self) {
        let mut held = lock(&self.flights.held);
        if held.leads.remove(&self.flight.id).is_none() {
            return;
        }
        for mint in self.mints() {
            held.mints.remove(mint);
        }
        let n = self.mints().len();
        self.flights
            .ledger
            .credit(self.flights.part, n as u32, n as u64 * FLIGHT_BYTES);
        drop(held);
        self.flight.land(false);
    }
}

/// **A flight to land**: wakes waiters on drop or eviction, and the lead
/// only on eviction.
pub struct Landing {
    flight: Arc<Flight>,
    lead: bool,
}

impl Future for Landing {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let mut landed = lock(&self.flight.landed);
        if landed.done {
            return Poll::Ready(());
        }
        if self.lead {
            if !landed
                .lead
                .as_ref()
                .is_some_and(|w| w.will_wake(cx.waker()))
            {
                landed.lead = Some(cx.waker().clone());
            }
        } else if !landed.waiters.iter().any(|w| w.will_wake(cx.waker())) {
            landed.waiters.push(cx.waker().clone());
        }
        Poll::Pending
    }
}
