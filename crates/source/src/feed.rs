//! A feed, where it pushes, and how it is told to stop.

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::abilities::Abilities;
use crate::event::Event;
use crate::want::WantCell;

/// What a [`Sink`] did with an event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pushed {
    Taken,
    /// The router takes nothing for now: the feed waits and pushes it
    /// again, and cuts the session if it waits too long.
    Full(Event),
}

/// Where a feed pushes its events, in the stream's order, on the thread
/// that runs it.
pub trait Sink: Send {
    fn push(&mut self, e: Event) -> Pushed;

    /// **Pushes an account as it was when the session began**: its last
    /// write, at the slot it was written at, however old. Where the sink
    /// drops it nothing written since is lost, and no hole begins there. A
    /// sink that makes no difference takes it for any other write.
    fn push_startup(&mut self, e: Event) -> Pushed {
        self.push(e)
    }
}

/// A stream of what the chain writes.
pub trait Feed: Send {
    fn abilities(&self) -> Abilities;

    /// Streams what `want` asks for into `sink` until `stop` says stop,
    /// on the calling thread. Connects again and asks again by itself,
    /// and follows `want` as it changes. At each subscription it sends it
    /// says in `want` which keys it subscribed ([`WantCell::take`]), and,
    /// where its provider can be heard after it, that it was
    /// ([`WantCell::answered`]): a feed that never says is taken to
    /// follow no key. An error is one it cannot get past by trying again.
    fn run(
        self: Box<Self>,
        want: Arc<WantCell>,
        sink: Box<dyn Sink>,
        stop: Stop,
    ) -> Result<(), FeedError>;
}

/// Why a feed stopped for good.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedError {
    /// Its settings cannot work: an address that does not read, a token
    /// refused.
    Setting(String),
    /// The provider refused the subscription, even narrowed.
    Refused(String),
    /// Anything else it cannot get past.
    Failed(String),
}

impl fmt::Display for FeedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FeedError::Setting(why) => write!(f, "the feed's settings cannot work: {why}"),
            FeedError::Refused(why) => write!(f, "the provider refused the subscription: {why}"),
            FeedError::Failed(why) => write!(f, "the feed failed: {why}"),
        }
    }
}

impl std::error::Error for FeedError {}

#[derive(Debug, Default)]
struct Flag {
    stopped: AtomicBool,
    lock: Mutex<()>,
    wake: Condvar,
}

/// Told once, seen by every clone: stop.
#[derive(Debug, Clone, Default)]
pub struct Stop(Arc<Flag>);

impl Stop {
    pub fn new() -> Stop {
        Stop::default()
    }

    /// Says stop, and wakes whoever sleeps on it.
    pub fn stop(&self) {
        let _held = self.0.lock.lock().unwrap_or_else(PoisonError::into_inner);
        self.0.stopped.store(true, Ordering::Release);
        self.0.wake.notify_all();
    }

    pub fn is_stopped(&self) -> bool {
        self.0.stopped.load(Ordering::Acquire)
    }

    /// Sleeps `d`, or less if told to stop meanwhile; whether it was. A
    /// time too long for the clock sleeps until the stop.
    pub fn sleep(&self, d: Duration) -> bool {
        let until = crate::pacer::later(Instant::now(), d);
        let mut held = self.0.lock.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if self.is_stopped() {
                return true;
            }
            let now = Instant::now();
            if now >= until {
                return false;
            }
            held = self
                .0
                .wake
                .wait_timeout(held, until - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}
