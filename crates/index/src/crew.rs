//! **The crew**: the threads that run ahead of an ask
//! ([`dad_search::route::Ahead`]), so that a quote of many pools is priced
//! on more than one core.
//!
//! A crew is made once ([`Index::crew`]): a [`Helper`] for each thread the
//! caller makes, none by the index itself. Each waits for an ask of many
//! pools to open a job, runs ahead of it until it ends, and waits again:
//! awake for [`AWAKE`], then parked, so that an index nobody asks burns
//! nothing. The ask that opens a job wakes those that sleep.
//!
//! One ask at a time is run ahead of, and none while more asks run than
//! the crew leaves cores for ([`Index::crew`]'s `most_asks`): a busy index
//! answers on its askers' threads alone, as with no crew.
//!
//! **A helper is a reader** like any ask: it holds its own place among the
//! asks that run ([`crate::grace`]) while it reads numbers of the index,
//! takes loans of its own, and opens no pool asleep. One that panics in a
//! module's arithmetic tells nothing of that price, which the asker then
//! makes, its own panic with it; the helper goes on with new buffers,
//! counted.
//!
//! **What it holds** is the part [`AHEAD`]: the table of prices told, and
//! [`HELPER_KEPT`] a helper, the most its buffers hold between two jobs.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::thread::Thread;
use std::time::{Duration, Instant};

use dad_budget::{Bound, PartSpec, Tier};
use dad_search::route::{Ahead, AheadCounts, Scratch};

use crate::api::Index;

/// The most helpers a crew has.
pub const HELPERS: usize = 4;

/// **How long a helper stays awake with nothing to do** before it parks:
/// the asks of a busy moment find it awake, and it burns no core in a
/// quiet one.
pub const AWAKE: Duration = Duration::from_micros(10);

/// **The most a helper's buffers hold between two jobs**
/// ([`Scratch::held`]): past it they are let go.
pub const HELPER_KEPT: usize = 1 << 20;

/// What the table of prices and the buffers of the most helpers hold.
const AHEAD_BYTES: u64 = (Ahead::held() + HELPERS * HELPER_KEPT) as u64;

/// **The part the crew is**: a fixed bound, the most it holds.
pub const AHEAD: PartSpec = PartSpec {
    name: "index.ahead",
    tier: Tier::Fixed,
    bound: Bound::Bytes(AHEAD_BYTES),
};

/// How many times a helper looks for a job between two looks at the time.
const LOOKS: u32 = 64;

/// **What a crew did** ([`Index::crew_counts`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CrewCounts {
    pub helpers: usize,
    /// The asks run ahead of, the prices told and those taken.
    pub ahead: AheadCounts,
    /// The jobs the helpers ran ahead of, each helper's counted: one
    /// helper runs a job once at most.
    pub runs: u64,
    /// The times a helper parked.
    pub parks: u64,
    /// The helpers' runs a panic ended.
    pub panics: u64,
}

/// One helper's seat: whether it sleeps, and its thread.
#[derive(Default)]
#[repr(align(128))]
struct Seat {
    asleep: AtomicBool,
    thread: OnceLock<Thread>,
}

struct Crew {
    ahead: Ahead,
    seats: Box<[Seat]>,
    most_asks: AtomicU64,
    stopped: AtomicBool,
    runs: AtomicU64,
    parks: AtomicU64,
    panics: AtomicU64,
}

impl Crew {
    /// Wakes every helper asleep.
    fn wake(&self) {
        for seat in &self.seats {
            // Read in one order with the job opened: a helper that is not
            // seen asleep sees the job ([`Helper::sleep`]).
            if seat.asleep.load(Ordering::SeqCst) && seat.asleep.swap(false, Ordering::SeqCst) {
                if let Some(thread) = seat.thread.get() {
                    thread.unpark();
                }
            }
        }
    }

    fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        for seat in &self.seats {
            if let Some(thread) = seat.thread.get() {
                thread.unpark();
            }
        }
    }
}

/// **The index's crew**, stopped where the index is dropped.
#[derive(Default)]
pub(crate) struct Crewed(OnceLock<Arc<Crew>>);

impl Drop for Crewed {
    fn drop(&mut self) {
        if let Some(crew) = self.0.get() {
            crew.stop();
        }
    }
}

impl Index {
    /// **A crew of `helpers`** ([`HELPERS`] at most), the first time it is
    /// asked for, none after: each to be run on a thread of its own
    /// ([`Helper::run`]). An ask is run ahead of while `most_asks` at most
    /// run, itself among them.
    pub fn crew(self: &Arc<Self>, helpers: usize, most_asks: u64) -> Vec<Helper> {
        let helpers = helpers.min(HELPERS);
        if helpers == 0 || self.crew.0.get().is_some() {
            return Vec::new();
        }
        let crew = Arc::new(Crew {
            ahead: Ahead::new(),
            seats: (0..helpers).map(|_| Seat::default()).collect(),
            most_asks: AtomicU64::new(most_asks),
            stopped: AtomicBool::new(false),
            runs: AtomicU64::new(0),
            parks: AtomicU64::new(0),
            panics: AtomicU64::new(0),
        });
        if self.crew.0.set(crew.clone()).is_err() {
            return Vec::new();
        }
        if let Some(c) = &self.counted {
            let bytes = Ahead::held() + helpers * HELPER_KEPT;
            c.ledger.charge(c.ahead, 1, bytes as u64);
        }
        (0..helpers)
            .map(|at| Helper {
                crew: crew.clone(),
                index: Arc::downgrade(self),
                at,
            })
            .collect()
    }

    /// **From now on an ask is run ahead of while `most_asks` run**, itself
    /// among them: none at 0.
    pub fn crew_most_asks(&self, most_asks: u64) {
        if let Some(crew) = self.crew.0.get() {
            crew.most_asks.store(most_asks, Ordering::Relaxed);
        }
    }

    /// **The crew ends**: each helper returns at its next price, or at
    /// once.
    pub fn crew_stop(&self) {
        if let Some(crew) = self.crew.0.get() {
            crew.stop();
        }
    }

    /// What the crew did; nothing where there is none.
    pub fn crew_counts(&self) -> CrewCounts {
        self.crew
            .0
            .get()
            .map_or(CrewCounts::default(), |crew| CrewCounts {
                helpers: crew.seats.len(),
                ahead: crew.ahead.counts(),
                runs: crew.runs.load(Ordering::Relaxed),
                parks: crew.parks.load(Ordering::Relaxed),
                panics: crew.panics.load(Ordering::Relaxed),
            })
    }

    /// Where an ask is run ahead of, now.
    pub(crate) fn runs_ahead(&self) -> Option<&Ahead> {
        let crew = self.crew.0.get()?;
        (self.grace.running() <= crew.most_asks.load(Ordering::Relaxed)).then_some(&crew.ahead)
    }

    /// An ask opened a job.
    pub(crate) fn crew_wakes(&self) {
        if let Some(crew) = self.crew.0.get() {
            crew.wake();
        }
    }
}

/// **One helper of a crew** ([`Index::crew`]).
pub struct Helper {
    crew: Arc<Crew>,
    index: Weak<Index>,
    at: usize,
}

impl Helper {
    /// **Runs ahead of the index's asks** on this thread, until the crew
    /// is stopped or the index dropped.
    pub fn run(self) {
        let seat = &self.crew.seats[self.at];
        let _ = seat.thread.set(std::thread::current());
        let mut s = Scratch::new();
        let mut last = 0;
        while let Some(job) = self.next(last) {
            last = job;
            let Some(index) = self.index.upgrade() else {
                return;
            };
            let ahead = &self.crew.ahead;
            self.crew.runs.fetch_add(1, Ordering::Relaxed);
            let ran = catch_unwind(AssertUnwindSafe(|| ahead.help(&*index, job, &mut s)));
            if ran.is_err() {
                self.crew.panics.fetch_add(1, Ordering::Relaxed);
            }
            if ran.is_err() || s.held() > HELPER_KEPT {
                s = Scratch::new();
            }
        }
    }

    /// The job open and not `last`, waited for; none where the crew is
    /// stopped.
    fn next(&self, last: u64) -> Option<u64> {
        let seen = || Some(self.crew.ahead.open()).filter(|job| *job != 0 && *job != last);
        let mut since = Instant::now();
        loop {
            for _ in 0..LOOKS {
                if let Some(job) = seen() {
                    return (!self.crew.stopped.load(Ordering::SeqCst)).then_some(job);
                }
                std::hint::spin_loop();
            }
            if self.crew.stopped.load(Ordering::SeqCst) {
                return None;
            }
            if since.elapsed() >= AWAKE {
                self.sleep(|| seen().is_some());
                since = Instant::now();
            }
        }
    }

    /// Parks until woken, unless `ready`.
    fn sleep(&self, ready: impl Fn() -> bool) {
        let asleep = &self.crew.seats[self.at].asleep;
        asleep.store(true, Ordering::SeqCst);
        self.crew.parks.fetch_add(1, Ordering::Relaxed);
        // Said before it looks: whoever opens a job after the look sees it
        // asleep, and wakes it.
        while asleep.load(Ordering::SeqCst) && !ready() && !self.crew.stopped.load(Ordering::SeqCst)
        {
            std::thread::park();
        }
        asleep.store(false, Ordering::SeqCst);
    }
}
