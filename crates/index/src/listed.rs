//! **Whether every pool of a coin is in memory**: the coin's mark, which
//! a pool the store forgets clears.
//!
//! A pool the store forgets whole ([`crate::forget`]), or whose own
//! account it no longer holds at a boundary, is counted on each of its two
//! mints ([`Graph::forget_pool`](crate::apply::Graph)) until it is
//! published again or read off chain, and its address kept until then
//! with the mints it is counted on, its number being given up. While a
//! mint counts one it is not **listed** ([`Index::is_listed`]): what the
//! index holds of it is not all there is, a request for it is to read the
//! directory too (where the pool's note is, unless a coin derived it),
//! and it is not looked at in full
//! ([`Market::looked`](dad_search::market::Market::looked)), so that a
//! search says it is being read and never that there is no route. The
//! count is an atomic on the mint's row that the writer alone moves, down
//! at the end of the boundary that publishes the pool again, after the
//! lists that hold it.
//!
//! **The addresses kept are bounded** ([`FORGOT`], and a share of the
//! state tier, [`FORGOT_SHARE`]): past it the least
//! lately forgotten goes, counted ([`Index::forgot`]), and never a new
//! one. Nothing answered depends on it still being there: each of its
//! mints is then marked **left** ([`Index::left`]) instead of counting it,
//! which keeps the mint unlisted as the count did, until a request has
//! read the directory for the mint, whole, and read every pool it lists
//! that the index does not hold, when it lifts the mark
//! ([`Index::relist`]). A mint is listed again once both are nothing.
//!
//! **A pool the index never held** can be noted in the directory with no
//! read, by a trade that names it, or left unread by a lookup that ended
//! first (a read that failed, a lookup evicted or out of rounds): a coin a
//! request looked at already is then not looked at in full either
//! ([`Index::noted`]), until a request reads the directory for it
//! ([`Index::notes_read`]).

use std::sync::atomic::{AtomicU64, Ordering};

use dad_search::market::MintId;
use dad_venue::Address;

use crate::api::Index;

/// **The most pools the store forgot whose addresses the index keeps**,
/// each until it is in memory again or read off chain; fewer where
/// [`FORGOT_SHARE`] of the state tier holds fewer.
pub const FORGOT: usize = 65_536;

/// **The share of the state tier the addresses kept may take**: one
/// sixteenth, at [`FORGOT_BYTES`](crate::FORGOT_BYTES) each. A tier of
/// 2 MiB keeps 744, one of 176 MiB or more [`FORGOT`]. Past it the least
/// lately forgotten goes as past [`FORGOT`], so that pools that leave
/// and nothing brings back never fill the tier the pools held are in.
pub const FORGOT_SHARE: u64 = 16;

/// **The fewest addresses kept whatever the tier**: 64, 11 KiB, so that a
/// tier too small to hold a sixteenth of them still keeps the pools it
/// forgot last. The least tier a router starts with keeps 2,978.
pub const FORGOT_LEAST: usize = 64;

/// **The pools the store forgot whose addresses the index keeps**
/// ([`Index::forgot`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Forgot {
    /// How many it keeps now.
    pub held: u64,
    /// The most it keeps now: [`FORGOT`] (or the index's setting), or
    /// fewer where [`FORGOT_SHARE`] of the state tier holds fewer. Worked
    /// out when the index is made and again at each pool forgotten, on
    /// the tier's bound as it is then.
    pub bound: u64,
    /// How many it let go past the bound, since it started: their mints
    /// were marked left.
    pub evicted: u64,
    /// **The coins marked left now**: unlisted until a whole read of the
    /// directory lists them again, each request for one reading it. What
    /// a failed write or a merge that left notes out (no whole read again)
    /// costs shows here.
    pub coins_left: u64,
}

/// What the writer says of the pools it keeps the addresses of.
pub(crate) struct Left {
    pub(crate) held: AtomicU64,
    /// The most it keeps, as last worked out.
    pub(crate) bound: AtomicU64,
    pub(crate) evicted: AtomicU64,
    /// The mints whose mark is not nothing.
    pub(crate) coins: AtomicU64,
}

impl Default for Left {
    fn default() -> Left {
        Left {
            held: AtomicU64::new(0),
            bound: AtomicU64::new(FORGOT as u64),
            evicted: AtomicU64::new(0),
            coins: AtomicU64::new(0),
        }
    }
}

impl Index {
    /// **The most pools forgotten whose addresses the index keeps now**:
    /// `setting`, or fewer where [`FORGOT_SHARE`] of the state tier the
    /// pools are counted in holds fewer, but never under [`FORGOT_LEAST`]
    /// of the setting.
    pub(crate) fn forgot_bound(&self, setting: usize) -> usize {
        let room = self.counted.as_ref().map_or(u64::MAX, |c| {
            c.ledger.bound(c.pools) / FORGOT_SHARE / crate::FORGOT_BYTES
        });
        let room = usize::try_from(room).unwrap_or(usize::MAX);
        let bound = setting.min(room.max(FORGOT_LEAST));
        self.left.bound.store(bound as u64, Ordering::Relaxed);
        bound
    }

    /// **Whether every pool of `mint` is in memory**: no pool of it the
    /// store forgot waits to be published again or read off chain, and
    /// none was let go since a request read the directory for it. A mint
    /// the index does not hold is.
    pub fn is_listed(&self, mint: MintId) -> bool {
        !self.forgets(mint)
    }

    /// **The pools the store forgot whose addresses the index keeps**: how
    /// many, the bound, and how many it let go.
    pub fn forgot(&self) -> Forgot {
        Forgot {
            held: self.left.held.load(Ordering::Relaxed),
            bound: self.left.bound.load(Ordering::Relaxed),
            evicted: self.left.evicted.load(Ordering::Relaxed),
            coins_left: self.left.coins.load(Ordering::Relaxed),
        }
    }

    /// **How many pools of the mint at `key` the index let go past its
    /// bound** since a request last read the directory for it: what a
    /// request reads before it reads the directory, and hands
    /// [`Index::relist`] once it read every pool listed.
    pub fn left(&self, key: &Address) -> u32 {
        self.keys
            .get(key)
            .and_then(|id| self.mints.get(id.0))
            .map_or(0, |row| row.left.load(Ordering::Acquire))
    }

    /// **The directory was read for the mint at `key`**, whole, and every
    /// pool it lists the index does not hold was read: its mark is lifted
    /// where it is still `seen`, as [`Index::left`] said before that read.
    /// A pool let go since is not in that read: the mark stays. Whether
    /// it was lifted.
    pub fn relist(&self, key: &Address, seen: u32) -> bool {
        if seen == 0 {
            return false;
        }
        self.keys
            .get(key)
            .and_then(|id| self.mints.get(id.0))
            .is_some_and(|row| {
                let lifted = row
                    .left
                    .compare_exchange(seen, 0, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok();
                if lifted {
                    self.left.coins.fetch_sub(1, Ordering::Relaxed);
                }
                lifted
            })
    }

    /// **The directory was given a pool of the mint at `key`** that nobody
    /// read: one a trade named, or one a lookup that ended first did not
    /// read. A coin a request looked at is not looked at in full any more,
    /// until a request reads the directory for it ([`Index::notes_read`]).
    /// Nothing is kept for a coin the memo does not hold: the first request
    /// for it reads the directory.
    pub fn noted(&self, key: &Address) {
        if let Some(coin) = self.derived.get(key) {
            coin.set_noted(true);
        }
    }

    /// **A request is about to read the directory for the mint at `key`**:
    /// said before the read, so that a pool given since counts again.
    /// Whether one was given since the last.
    pub fn notes_read(&self, key: &Address) -> bool {
        self.derived
            .get(key)
            .is_some_and(|coin| coin.set_noted(false))
    }
}

#[cfg(test)]
mod tests {
    use crate::api::kit::{mint, parts, pool_key};
    use crate::apply::Graph;
    use dad_search::market::Market;

    /// **The addresses of pools forgotten are bounded, and nothing
    /// answered depends on them**: in room for three, five pools of one
    /// coin are forgotten. The map holds three, the two least lately
    /// forgotten went, counted, and the coin is still not listed, marked
    /// left; the three are published again and it is still not listed
    /// (the two that went are on disk only). A read of the directory lifts
    /// the mark it saw, not one a later pool added.
    ///
    /// Red (the entry let go and its mints' counts with it, no mark): the
    /// coin is listed while two of its pools are known to no memory.
    #[test]
    fn past_its_bound_a_pool_forgotten_leaves_its_coin_unlisted_until_the_directory_is_read() {
        let (store, index, _) = parts();
        let mut g = Graph::new(&index, &store, &[], [None, None]);
        g.forgot_bound = 3;
        let (coin, other) = (
            g.mint(&index, &store, mint(1)),
            g.mint(&index, &store, mint(2)),
        );
        g.publish_keys(&index);
        assert!(index.is_listed(coin));
        for n in 1..=5 {
            index
                .head
                .store(n as u64, std::sync::atomic::Ordering::Relaxed);
            g.forget_pool(&index, pool_key(n), [coin, other]);
        }
        let forgot = index.forgot();
        // The bound reported is the one kept: the setting's.
        assert_eq!((forgot.held, forgot.bound, forgot.evicted), (3, 3, 2));
        assert_eq!(g.forgot.len(), 3);
        assert!(!g.forgot.contains_key(&pool_key(1)) && !g.forgot.contains_key(&pool_key(2)));
        assert!(!index.is_listed(coin) && !index.is_listed(other));
        assert_eq!(index.left(&mint(1)), 2);
        assert_eq!(index.forgot().coins_left, 2, "both mints marked");

        // The three kept, in memory again: still not listed.
        g.returned.extend([pool_key(3), pool_key(4), pool_key(5)]);
        g.settle_derived(&index, &store, 6, false, &mut Vec::new());
        assert!(g.forgot.is_empty());
        assert_eq!(index.forgot().held, 0, "the map's size, back down");
        assert!(
            !index.is_listed(coin),
            "two of its pools are known to no memory"
        );
        assert_eq!(
            index.looked(&mint(1)),
            dad_search::market::Looked::Unknown,
            "never 'no route'"
        );

        // A read of the directory that saw the mark lifts it; one that saw
        // an older mark does not.
        let seen = index.left(&mint(1));
        assert!(!index.relist(&mint(1), seen - 1));
        assert!(index.relist(&mint(1), seen));
        assert!(index.is_listed(coin));
        assert_eq!(index.forgot().coins_left, 1, "the other still");
        assert!(!index.is_listed(other), "its own mark, until read");
        assert!(!index.relist(&mint(1), 0));
    }
}
