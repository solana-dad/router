//! **Two feeds: one of record, one standby; never merged.**
//!
//! The router may run a second feed beside the first, each into a queue of
//! its own ([`standby()`]). The feed of record is asked for everything the
//! router wants; the standby for nothing but its slot lane (an empty
//! [`Want`]). The loop applies the feed of record alone. Of the standby it
//! reads only when its slots came, to know it is alive, and drops the rest
//! unread, counted ([`crate::Report::dropped_standby`]): no account, no
//! transaction and no hole of the standby ever reaches the store.
//!
//! **The switch.** Once the feed of record gave no slot for [`SILENT`]
//! while the standby gave one within it, the loop makes the standby the
//! feed of record: the new one is asked for what the router wants, the old
//! one for nothing, what the old one's queue still holds is dropped
//! (counted), and the hole goes from the head to the first write of the
//! new feed of record ([`dad_source::GapCause::Detached`]). The old feed is
//! the standby from then on, and the switch goes back the same way.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use dad_source::{Abilities, Want, WantCell};

use crate::queue::{Bell, Queue, QueueSink, Shared, BEHIND_AT, LATE_AT};

/// **How long the feed of record may give no slot** before the standby is
/// made the feed of record: as long as a live stream is let be silent.
pub const SILENT: Duration = Duration::from_secs(15);

/// **Which feed is of record**, and what it is asked for: the router's
/// side of the two feeds.
#[derive(Debug, Clone)]
pub struct Switch(Arc<State>);

#[derive(Debug)]
struct State {
    record: AtomicUsize,
    want: Mutex<Want>,
    wants: [Arc<WantCell>; 2],
}

impl Switch {
    /// The feed of record now: 0 or 1.
    pub fn record(&self) -> usize {
        self.0.record.load(Ordering::Acquire)
    }

    /// **What the router wants**: asked of the feed of record, now and
    /// after a switch.
    pub fn want(&self, want: Want) {
        let mut held = self.0.want.lock().unwrap_or_else(PoisonError::into_inner);
        self.0.wants[self.record()].set(want.clone());
        *held = want;
    }

    /// Makes the other feed of record: the new one is asked for what the
    /// router wants, the old one for nothing. The new feed of record.
    fn flip(&self) -> usize {
        let held = self.0.want.lock().unwrap_or_else(PoisonError::into_inner);
        let old = self.record();
        let new = 1 - old;
        self.0.wants[new].set(held.clone());
        self.0.wants[old].set(Want::default());
        self.0.record.store(new, Ordering::Release);
        new
    }
}

/// **The feeds' side of two feeds** ([`standby()`]): each feed's sink and
/// the want it follows, by number; feed 0 is of record at the start.
pub struct Pair {
    pub sinks: [QueueSink; 2],
    pub wants: [Arc<WantCell>; 2],
    pub switch: Switch,
}

/// The loop's state of two feeds.
#[derive(Debug)]
pub(crate) struct Standby {
    pub switch: Switch,
    pub silent: Duration,
    /// When the feed of record and the standby last gave a slot.
    pub record_at: Instant,
    pub standby_at: Option<Instant>,
}

impl Standby {
    /// Whether it is time to switch, at `now`.
    pub fn due(&self, now: Instant) -> bool {
        now.duration_since(self.record_at) >= self.silent
            && self
                .standby_at
                .is_some_and(|at| now.duration_since(at) < self.silent)
    }

    /// Switches: the new feed of record.
    pub fn switch(&mut self, now: Instant) -> usize {
        self.record_at = now;
        self.standby_at = None;
        self.switch.flip()
    }
}

/// **Two feeds into one loop**, each queue of `bound` bytes: feed 0 of
/// record, asked for `want`; feed 1 the standby, asked for nothing.
pub fn standby(bound: u64, want: Want) -> (Queue, Pair) {
    let bell = Arc::new(Bell::default());
    let lanes = [Shared::new(bell.clone()), Shared::new(bell.clone())];
    let wants = [
        Arc::new(WantCell::new(want.clone())),
        Arc::new(WantCell::new(Want::default())),
    ];
    let switch = Switch(Arc::new(State {
        record: AtomicUsize::new(0),
        want: Mutex::new(want),
        wants: wants.clone(),
    }));
    let queue = Queue {
        lanes: lanes.to_vec(),
        bell,
        abilities: Abilities::baseline(),
        standby: Some(Standby {
            switch: switch.clone(),
            silent: SILENT,
            record_at: Instant::now(),
            standby_at: None,
        }),
        mints: false,
        behind: bound / BEHIND_AT,
        late: bound / LATE_AT,
    };
    let [a, b] = lanes;
    let sinks = [
        QueueSink { shared: a, bound },
        QueueSink { shared: b, bound },
    ];
    (
        queue,
        Pair {
            sinks,
            wants,
            switch,
        },
    )
}

impl Queue {
    /// **How long the feed of record may be silent** before the switch
    /// ([`SILENT`] unless said); nothing for a queue of one feed.
    pub fn silent(mut self, silent: Duration) -> Queue {
        if let Some(standby) = self.standby.as_mut() {
            standby.silent = silent;
        }
        self
    }
}
