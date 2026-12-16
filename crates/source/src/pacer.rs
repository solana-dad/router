//! **The pacer's arithmetic**: how fast a reader may call its provider,
//! as functions of time.
//!
//! One pacer for each endpoint, shared by every caller of it, holds a
//! budget of calls a second. It is a bucket that fills at that rate and
//! holds one second of calls. Calls go on two [`Lane`](crate::Lane)s:
//!
//! - an **immediate** call never waits and is never asked again: it takes
//!   a call at once, into debt where the bucket is empty, as far as one
//!   second of calls and [`DEBT_LEAST`] calls at least; past that, or
//!   while the provider asked to wait, it is refused ([`Shut`]) and the
//!   request it serves answers so;
//! - a **background** call waits: for a whole call in the bucket, for the
//!   end of a wait the provider asked for, and for [`YIELD`] after an
//!   immediate call found the bucket short, so that work nobody waits on
//!   gives way to work somebody does. Refused, it repeats a block up to
//!   [`ATTEMPTS`] times, waiting [`backoff`] between.
//!
//! An answer that says the provider is limited closes the pacer for both
//! lanes for as long as [`limited_wait`] says, and never longer than
//! [`LIMITED_MOST`], whatever the provider asks: a wait of any number a
//! header can carry closes the pacer for 4 s at most, and then calls ask
//! again, while the blockhash and the repairs keep moving. The bucket
//! does not fill while the pacer is closed: it reopens with one call and
//! goes at the rate. A provider that answers every call so, 50 ms later,
//! gets six calls each time it reopens at 120 a second, the first and those
//! that go at the rate before its answer comes: 84 in a minute, after the
//! first second's. A call taken and never sent (its reading dropped) is
//! given back.
//!
//! Nothing here reads a clock: every call is told the time, so that each
//! is a function of it.

use std::num::NonZeroU32;
use std::time::{Duration, Instant};

/// A full bucket holds this much of the rate.
pub const RESERVE: Duration = Duration::from_secs(1);
/// An immediate call may take this much of the rate in debt.
pub const DEBT: Duration = Duration::from_secs(1);
/// **And this many calls at least**, at a rate below it. A request for a
/// coin the router does not hold reads what it knows of the coin, asks
/// the provider's lookup, then reads the pools found: at one call a
/// second (the free endpoint's rate, which takes a burst of five), a
/// second of debt is one call, and the lookup after the first read was
/// refused every time.
pub const DEBT_LEAST: u32 = 4;
/// A background call waits this long after an immediate call found the
/// bucket short.
pub const YIELD: Duration = Duration::from_millis(100);
/// The wait a limited answer that says none asks for.
pub const LIMITED_WAIT: Duration = Duration::from_secs(1);
/// The longest wait a limited answer closes the pacer for, whatever it
/// asks: the longest wait between two attempts of a background block.
pub const LIMITED_MOST: Duration = BACKOFF_MOST;
/// A background block is asked this many times at most.
pub const ATTEMPTS: u32 = 6;
/// The wait after a background block's first failure, doubled after each.
pub const BACKOFF_FIRST: Duration = Duration::from_millis(250);
/// The longest wait between two attempts of a background block.
pub const BACKOFF_MOST: Duration = Duration::from_secs(4);

/// A call, in the bucket's units: the rate fills `per_second` units a
/// nanosecond.
const CALL: i128 = 1_000_000_000;

/// Why an immediate call may not go now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shut {
    /// The provider asked to wait until then.
    Closed { until: Instant },
    /// The lane is as far in debt as it may go; a call may go at `until`.
    Spent { until: Instant },
}

/// The pacer of one endpoint.
#[derive(Debug, Clone)]
pub struct Pacer {
    per_second: i128,
    /// What the bucket holds, in units of [`CALL`]; below zero in debt.
    level: i128,
    /// The time `level` is of.
    at: Instant,
    closed_until: Option<Instant>,
    /// The last time an immediate call found the bucket short.
    short_at: Option<Instant>,
}

impl Pacer {
    /// A pacer of `per_second` calls a second, its bucket full at `now`.
    pub fn new(per_second: NonZeroU32, now: Instant) -> Pacer {
        let per_second = i128::from(per_second.get());
        Pacer {
            per_second,
            level: Self::full(per_second),
            at: now,
            closed_until: None,
            short_at: None,
        }
    }

    /// An immediate call at `now`: taken at once, into debt if it must,
    /// or refused; never a wait.
    pub fn immediate(&mut self, now: Instant) -> Result<(), Shut> {
        self.fill(now);
        if let Some(until) = self.closed(now) {
            return Err(Shut::Closed { until });
        }
        let floor = -self.debt();
        if self.level - CALL < floor {
            return Err(Shut::Spent {
                until: self.when(now, floor + CALL - self.level),
            });
        }
        if self.level < CALL {
            self.short_at = Some(now);
        }
        self.level -= CALL;
        Ok(())
    }

    /// A background call at `now`: taken, or the earliest time it could
    /// be, which the caller waits for and asks again at.
    pub fn background(&mut self, now: Instant) -> Result<(), Instant> {
        self.fill(now);
        let mut earliest = now;
        if let Some(until) = self.closed(now) {
            earliest = earliest.max(until);
        }
        if let Some(short) = self.short_at {
            earliest = earliest.max(later(short, YIELD));
        }
        if self.level < CALL {
            earliest = earliest.max(self.when(now, CALL - self.level));
        }
        if earliest > now {
            return Err(earliest);
        }
        self.level -= CALL;
        Ok(())
    }

    /// The provider answered at `now` that it is limited, and to wait
    /// `wait`, held to [`LIMITED_MOST`]: both lanes wait. A shorter wait
    /// never shortens one asked. The bucket holds one call at most until
    /// the wait ends and fills from then, so that the calls that waited go
    /// at the rate, not a second of them at once.
    pub fn limited(&mut self, now: Instant, wait: Duration) {
        self.fill(now);
        let until = later(now, wait.min(LIMITED_MOST));
        let until = self.closed_until.map_or(until, |was| was.max(until));
        self.closed_until = Some(until);
        self.level = self.level.min(CALL);
        self.at = self.at.max(until);
    }

    /// A call taken and never sent: it is in the bucket again.
    pub fn give_back(&mut self, now: Instant) {
        self.fill(now);
        self.level = (self.level + CALL).min(Self::full(self.per_second));
    }

    /// Whole calls in the bucket at `now`; below zero in debt.
    pub fn balance(&mut self, now: Instant) -> i64 {
        self.fill(now);
        (self.level.div_euclid(CALL)) as i64
    }

    /// The end of the wait the provider asked for, if it is after `now`.
    pub fn closed(&self, now: Instant) -> Option<Instant> {
        self.closed_until.filter(|until| *until > now)
    }

    fn full(per_second: i128) -> i128 {
        per_second * CALL * i128::from(RESERVE.as_millis() as u64) / 1000
    }

    fn debt(&self) -> i128 {
        let rate = self.per_second * CALL * i128::from(DEBT.as_millis() as u64) / 1000;
        rate.max(i128::from(DEBT_LEAST) * CALL)
    }

    /// The bucket filled from its time to `now`; a time before its own
    /// fills nothing.
    fn fill(&mut self, now: Instant) {
        let Some(elapsed) = now.checked_duration_since(self.at) else {
            return;
        };
        let nanos = i128::try_from(elapsed.as_nanos()).unwrap_or(i128::MAX / 2);
        let full = Self::full(self.per_second);
        self.level = self
            .level
            .saturating_add(self.per_second.saturating_mul(nanos))
            .min(full);
        self.at = now;
    }

    /// When the bucket, at `now`, will have filled `units` more.
    fn when(&self, now: Instant, units: i128) -> Instant {
        let nanos = (units + self.per_second - 1) / self.per_second;
        later(
            now,
            Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX)),
        )
    }
}

/// How long a limited answer asks to wait: the milliseconds the provider's
/// own header says, where it has the ability, else the standard header's
/// seconds, else [`LIMITED_WAIT`]; never more than [`LIMITED_MOST`].
pub fn limited_wait(millis: Option<u64>, seconds: Option<u64>) -> Duration {
    let asked = match (millis, seconds) {
        (Some(ms), _) => Duration::from_millis(ms),
        (None, Some(s)) => Duration::from_secs(s),
        (None, None) => LIMITED_WAIT,
    };
    asked.min(LIMITED_MOST)
}

/// `d` after `at`, or a far time short of it where the clock cannot hold
/// it: a wait too long for the clock is never a panic.
pub(crate) fn later(at: Instant, d: Duration) -> Instant {
    let mut d = d;
    loop {
        if let Some(t) = at.checked_add(d) {
            return t;
        }
        d /= 2;
    }
}

/// The wait before the next attempt of a background block that failed
/// `failed` times: [`BACKOFF_FIRST`] doubled after each failure, at most
/// [`BACKOFF_MOST`]; none before the first attempt, and `None` once
/// [`ATTEMPTS`] failed.
pub fn backoff(failed: u32) -> Option<Duration> {
    if failed >= ATTEMPTS {
        return None;
    }
    if failed == 0 {
        return Some(Duration::ZERO);
    }
    Some((BACKOFF_FIRST * (1 << (failed - 1))).min(BACKOFF_MOST))
}
