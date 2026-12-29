//! **The router's tasks**, a file each, each written by the change that
//! gives it: the watched inputs and the chain's facts, the blockhash and
//! the chain's price a build is made with, repairs, the snapshot, the cold path, the crew that runs
//! ahead of an ask, the self-check, the guard on programs, the
//! live quote streams. Each is a [`Task`](crate::ctx::Task): its part of
//! the start, of readiness, of what the router reports and of its stop.

use std::time::Duration;

pub(crate) mod chain;
pub(crate) mod cold;
pub(crate) mod crew;
pub(crate) mod fresh;
pub(crate) mod repair;
pub(crate) mod selfcheck;
pub(crate) mod snapshot;
pub(crate) mod stream;
pub(crate) mod trial;
pub(crate) mod verify;

/// **The times the tasks keep**: the constants on each task's page. A
/// test of this crate starts a router with shorter ones, so that a fault
/// of a minute plays in a second; the rules are the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Times {
    /// No slot from the feed for this long: `feed_silent`
    /// ([`chain::SILENT`]).
    pub silent: Duration,
    /// A feed quiet this long has the node asked how far the chain is
    /// ([`chain::BEHIND_ASK`]); no slot from either for `blind`:
    /// `store_behind` ([`chain::BLIND`]).
    pub behind_ask: Duration,
    pub blind: Duration,
    /// The node is asked for its slot this often while the feed speaks
    /// ([`chain::LATE_ASK`]).
    pub late_ask: Duration,
    /// The node is asked for the `Clock` at most this often while the
    /// feed's copy is behind ([`chain::CLOCK_EVERY`]).
    pub clock_every: Duration,
    /// The node is asked for a blockhash this often while the feed gives
    /// no block meta ([`fresh::BLOCKHASH_EVERY`]), and for the chain's
    /// recent fees this often ([`fresh::PRICE_EVERY`]).
    pub blockhash_every: Duration,
    pub price_every: Duration,
    /// A blockhash is not served longer than this after it was taken
    /// ([`fresh::BLOCKHASH_MOST_AGE`]): 50 slots of its life, counted by
    /// time.
    pub blockhash_most_age: Duration,
    /// A repair with a backlog and no progress for this long:
    /// `reread_stalled` ([`repair::STALLED`]).
    pub stalled: Duration,
    /// Nearly every pool behind the gate, and no read that lifts it, for
    /// this long: `store_unread` ([`crate::ready::BLOCKED`]).
    pub blocked: Duration,
    /// A read that failed waits this long before it is asked again, doubled
    /// after each failure in a row up to `backoff_most`
    /// ([`repair::BACKOFF_FIRST`], [`repair::BACKOFF_MOST`]).
    pub backoff_first: Duration,
    pub backoff_most: Duration,
    /// The most a stop waits for its snapshot ([`snapshot::SAVE_WAIT`]).
    pub save_wait: Duration,
    /// The deploy of the `swap` program's two accounts are read again this
    /// often, whatever the feed said ([`verify::REREAD_EVERY`]).
    pub deploy_every: Duration,
    /// Accounts of the venues' programs pushed by a feed stated to
    /// stream transactions, for this long with none: `transactions_unseen`
    /// ([`crate::profile::UNSEEN_FOR`]).
    pub unseen: Duration,
    /// The census of the quiet venues' pools waits this long past the
    /// start ([`cold::census::CENSUS_AFTER`]).
    pub census_after: Duration,
}

impl Default for Times {
    fn default() -> Times {
        Times {
            silent: chain::SILENT,
            behind_ask: chain::BEHIND_ASK,
            blind: chain::BLIND,
            late_ask: chain::LATE_ASK,
            clock_every: chain::CLOCK_EVERY,
            blockhash_every: fresh::BLOCKHASH_EVERY,
            price_every: fresh::PRICE_EVERY,
            blockhash_most_age: fresh::BLOCKHASH_MOST_AGE,
            stalled: repair::STALLED,
            blocked: crate::ready::BLOCKED,
            backoff_first: repair::BACKOFF_FIRST,
            backoff_most: repair::BACKOFF_MOST,
            save_wait: snapshot::SAVE_WAIT,
            deploy_every: verify::REREAD_EVERY,
            unseen: crate::profile::UNSEEN_FOR,
            census_after: cold::census::CENSUS_AFTER,
        }
    }
}

impl Times {
    /// The wait after `failures` reads failed in a row (one at least):
    /// `backoff_first`, doubled each time, `backoff_most` at most.
    pub fn backoff(&self, failures: u32) -> Duration {
        let doubled = 1u32 << failures.saturating_sub(1).min(16);
        self.backoff_first
            .saturating_mul(doubled)
            .min(self.backoff_most)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::Times;

    /// **The times of the design**: `feed_silent` at 60 s, the node asked
    /// how far the chain is once the feed is quiet a second, `store_behind`
    /// with no slot from either for 3.2 s, the clock asked
    /// once a second at most, a blockhash every 2 s and served 20 s at
    /// most, the chain's price every 20 s, `reread_stalled` at 300 s, `store_unread`
    /// after 15 s of a gate that refuses nearly every quote, a failed read
    /// asked again after 250 ms doubling to 4 s, a stop's snapshot waited
    /// for 15 s, the deploy read again every minute.
    #[test]
    fn the_times_are_the_designs() {
        let t = Times::default();
        assert_eq!(t.silent, Duration::from_secs(60));
        assert_eq!(t.behind_ask, Duration::from_secs(1));
        assert_eq!(t.blind, Duration::from_millis(3_200));
        assert_eq!(t.late_ask, Duration::from_secs(2));
        assert_eq!(t.clock_every, Duration::from_secs(1));
        assert_eq!(t.blockhash_every, Duration::from_secs(2));
        assert_eq!(t.price_every, Duration::from_secs(20));
        assert_eq!(t.blockhash_most_age, Duration::from_secs(20));
        assert_eq!(t.stalled, Duration::from_secs(300));
        assert_eq!(t.blocked, Duration::from_secs(15));
        assert_eq!(t.save_wait, Duration::from_secs(15));
        assert_eq!(t.deploy_every, Duration::from_secs(60));
        let waits: Vec<u128> = (1..=7).map(|n| t.backoff(n).as_millis()).collect();
        assert_eq!(waits, [250, 500, 1_000, 2_000, 4_000, 4_000, 4_000]);
        assert_eq!(t.backoff(0), Duration::from_millis(250));
        assert_eq!(t.backoff(u32::MAX), Duration::from_secs(4));
    }
}
