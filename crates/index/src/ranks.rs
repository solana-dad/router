//! **The ranks of a pair of many pools**: for each way and each amount of
//! the ladder ([`RANK_AMOUNTS`]), the [`TOP`] pools of the pair that pay
//! most, most first, ties in the fixed order of the pair's list; a pool
//! that does not price at an amount, or that a search would not price
//! (missing an account, stopped, behind the gate), in no rank of it.
//!
//! - **What is ranked**: every pair of at least [`RANKED`] pools, busy
//!   mints or not. The writer counts each pair's pools as they come and
//!   go, and keeps, for each pair of at least that many, a number that
//!   moves whenever one of its pools comes, goes or is published again
//!   ([`Graph::rank_list`], [`Graph::rank_moved`]), published as one map
//!   when a pair comes into it or leaves.
//! - **Who ranks**: the ranker, one pass at a time on the background, a
//!   pair at most once in [`RANK_EVERY`] and only where its number moved
//!   ([`crate::Ranker`]); at once after [`Index::settle`].
//! - **What a search reads** ([`Market::top`](dad_search::market::Market::top)):
//!   the ranks as last made, copied into its buffer, with no lock and no
//!   allocation, and nothing priced. Now and then, where a pair's ranks
//!   were not checked for [`RANK_CHECK_SLOTS`] slots, the reader asks for
//!   a check of the rank it read: the ranker's next pass, before it ranks
//!   anything again, prices every pool of the pair at that amount and
//!   counts a **miss** where the one that pays most is not in that rank
//!   ([`Index::rank_missed`]). A request never prices a pair to count.
//!
//! **Their memory** is the part `index.ranks` ([`RANKS`]), each pair's at
//! [`RANKS_BYTES`]: past its bound the ranks a search used least lately
//! are forgotten first, and a pair with none is priced whole by the
//! search, as a pair under [`RANKED`] pools is.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;

use dad_budget::{Bound, PartSpec, Tier};
use dad_search::market::{Edge, MintId, PoolId, Status, RANKED, RANK_AMOUNTS, TOP};
use dad_venue::{Mode, Query, Walk};

use crate::api::Index;
use crate::apply::Graph;
use crate::pairs::key;

/// The rungs of the ladder.
pub(crate) const BANDS: usize = RANK_AMOUNTS.len();

/// **The fewest time between two rankings of one pair.**
pub const RANK_EVERY: Duration = Duration::from_millis(250);

/// **How many slots a pair's ranks go between two checks** by a reader
/// against every pool of the pair.
pub const RANK_CHECK_SLOTS: u64 = 64;

/// **What a pair's ranks are counted at**: their place as laid out and
/// the two counts of the `Arc` that holds them, beside the pair's key in
/// the map.
pub const RANKS_BYTES: u64 = (size_of::<Ranks>()
    + 2 * size_of::<usize>()
    + size_of::<((MintId, MintId), Arc<Ranks>)>()) as u64;

/// **The part the ranks are**: a fixed bound of 16 MiB.
pub const RANKS: PartSpec = PartSpec {
    name: "index.ranks",
    tier: Tier::Fixed,
    bound: Bound::Bytes(16 << 20),
};

/// **One pair's ranks**: per way (the input the pair's first mint by
/// number, then its second) and rung, the pools that pay most.
#[derive(Debug)]
pub(crate) struct Ranks {
    pub(crate) rows: [[[PoolId; TOP]; BANDS]; 2],
    pub(crate) lens: [[u8; BANDS]; 2],
    /// The head when a search last read them.
    pub(crate) used: AtomicU64,
    /// The head when a reader last asked that they be checked against
    /// every pool.
    pub(crate) checked: AtomicU64,
    /// The rank a reader asked to be checked, its way and its rung, from
    /// one: none, 0.
    pub(crate) asked: AtomicU8,
}

/// Which rank of a pair, as [`Ranks::asked`] holds it.
fn asked(way: usize, band: usize) -> u8 {
    (way * BANDS + band + 1) as u8
}

impl Ranks {
    /// The rank a reader asked to be checked since this was last asked:
    /// its way and its rung.
    pub(crate) fn to_check(&self) -> Option<(usize, usize)> {
        let at = usize::from(self.asked.swap(0, Ordering::AcqRel)).checked_sub(1)?;
        Some((at / BANDS, at % BANDS))
    }
}

/// The ranks of every pair ranked, by the pair, the smaller number first.
pub(crate) type RankMap = BTreeMap<(MintId, MintId), Arc<Ranks>>;

/// The pairs of at least [`RANKED`] pools, each with the number that
/// moves whenever one of its pools does.
pub(crate) type Ranked = BTreeMap<(MintId, MintId), Arc<AtomicU32>>;

/// **Whether a search prices a pool of this status**: one that trades,
/// narrowed or not.
pub(crate) fn ranks(status: &Status) -> bool {
    matches!(status, Status::Trades | Status::Narrowed)
}

impl Index {
    /// **The ranks of `a` and `b` for `input` at `band`**, as the ranker
    /// last made them, written into `out` (see [`Market::top`]): how
    /// many. Nothing is priced; now and then a check is asked for
    /// ([`RANK_CHECK_SLOTS`]).
    ///
    /// [`Market::top`]: dad_search::market::Market::top
    pub(crate) fn ranked_top(
        &self,
        a: MintId,
        b: MintId,
        input: MintId,
        band: u8,
        out: &mut [PoolId; TOP],
    ) -> usize {
        let band = usize::from(band);
        if a == b || band >= BANDS || (input != a && input != b) {
            return 0;
        }
        let pair = key(a, b);
        let way = usize::from(input != pair.0);
        let head = self.head.load(Ordering::Relaxed);
        self.ranks
            .with(|ranks| {
                let ranks = ranks.and_then(|r| r.get(&pair))?;
                let n = usize::from(ranks.lens[way][band]).min(TOP);
                out[..n].copy_from_slice(&ranks.rows[way][band][..n]);
                if head
                    >= ranks
                        .used
                        .load(Ordering::Relaxed)
                        .saturating_add(RANK_CHECK_SLOTS)
                {
                    ranks.used.store(head, Ordering::Relaxed);
                }
                let checked = ranks.checked.load(Ordering::Relaxed);
                if head >= checked.saturating_add(RANK_CHECK_SLOTS)
                    && ranks
                        .checked
                        .compare_exchange(checked, head, Ordering::Relaxed, Ordering::Relaxed)
                        .is_ok()
                {
                    ranks.asked.store(asked(way, band), Ordering::Release);
                }
                Some(n)
            })
            .unwrap_or(0)
    }

    /// **The ranker's check of a rank a reader read** (see the
    /// [module](self)): every pool of `pair` priced for its `way` input at
    /// `band`, a miss counted where the one that pays most is not in the
    /// rank.
    pub(crate) fn check(&self, pair: (MintId, MintId), ranks: &Ranks, (way, band): (usize, usize)) {
        let n = usize::from(ranks.lens[way][band]).min(TOP);
        if self.missed(pair, way, band, &ranks.rows[way][band][..n]) {
            self.rank_missed.inc();
        }
    }

    /// **Whether the pool of `pair` that pays most for its `way` input at
    /// `band` is not in `rank`**: every pool of the pair priced, as the
    /// ranker prices them.
    fn missed(&self, pair: (MintId, MintId), way: usize, band: usize, rank: &[PoolId]) -> bool {
        let (Some(clock), Some(&amount)) =
            (self.clock.with(|c| c.copied()), RANK_AMOUNTS.get(band))
        else {
            return false;
        };
        let input = self.mint_key(if way == 0 { pair.0 } else { pair.1 });
        let mut best: Option<(u64, PoolId)> = None;
        self.each_of_pair(pair, &mut |edge| {
            let Some(state) = self.state_or_wake(edge.pool, false) else {
                return;
            };
            if !ranks(state.status()) {
                return;
            }
            let paid = state.pool.quote(&Query {
                accounts: &*state,
                clock: &clock,
                input,
                amount,
                mode: Mode::ExactIn,
                walk: Walk::WIDEST,
            });
            if let Ok(q) = paid {
                if best.is_none_or(|(most, _)| q.amount > most) {
                    best = Some((q.amount, edge.pool));
                }
            }
        });
        best.is_some_and(|(_, pool)| !rank.contains(&pool))
    }

    /// **Each pool between the two mints of `pair`**, as the lists
    /// publish them, in the fixed order: the list of a mint that is not
    /// busy, else the pair's own.
    pub(crate) fn each_of_pair(&self, pair: (MintId, MintId), f: &mut dyn FnMut(&Edge)) {
        let (a, b) = pair;
        for (mint, other) in [(a, b), (b, a)] {
            let listed = self.mints.get(mint.0).is_some_and(|row| {
                row.list.with(|list| {
                    let Some(list) = list.filter(|l| !l.busy) else {
                        return false;
                    };
                    for edge in list.edges.iter().filter(|e| e.other == other) {
                        f(edge);
                    }
                    true
                })
            });
            if listed {
                return;
            }
        }
        self.pairs.with(|pairs| {
            if let Some(edges) = pairs.and_then(|p| p.get(&pair)) {
                for edge in edges.iter() {
                    f(edge);
                }
            }
        });
    }

    /// **How often a reader found that the pool of a ranked pair that
    /// pays most at the amount it asked was not in the rank it read.**
    pub fn rank_missed(&self) -> u64 {
        self.rank_missed.get()
    }
}

impl Graph {
    /// **The pool `pool` leaves the pair `was` and comes into `now`**: the
    /// pairs' counts, the pairs of at least [`RANKED`] pools, and the
    /// numbers of both moved.
    pub(crate) fn rank_list(&mut self, was: Option<[MintId; 2]>, now: Option<[MintId; 2]>) {
        if let Some([a, b]) = was {
            let pair = key(a, b);
            if let Some(n) = self.counts.get_mut(&pair) {
                *n = n.saturating_sub(1);
                if *n == 0 {
                    self.counts.remove(&pair);
                }
            }
            self.rank_count(pair);
        }
        if let Some([a, b]) = now {
            let pair = key(a, b);
            *self.counts.entry(pair).or_default() += 1;
            self.rank_count(pair);
        }
    }

    /// The pair `pair` in the map of pairs ranked, or out of it, as its
    /// count says; its number moved.
    fn rank_count(&mut self, pair: (MintId, MintId)) {
        let many = self
            .counts
            .get(&pair)
            .is_some_and(|n| *n as usize >= RANKED);
        match (many, self.ranked.contains_key(&pair)) {
            (true, false) => {
                self.ranked.insert(pair, Arc::new(AtomicU32::new(0)));
                self.ranked_changed = true;
            }
            (false, true) => {
                self.ranked.remove(&pair);
                self.ranked_changed = true;
            }
            _ => {}
        }
        self.rank_moved(pair);
    }

    /// A pool of `pair` was published again: its number moves.
    pub(crate) fn rank_moved(&self, pair: (MintId, MintId)) {
        if let Some(version) = self.ranked.get(&pair) {
            version.fetch_add(1, Ordering::Release);
        }
    }

    /// **Every pair ranked moved**: the gate lifted on the pools a repair
    /// held behind it, which no rank made meanwhile holds.
    pub(crate) fn rank_all_moved(&self) {
        for version in self.ranked.values() {
            version.fetch_add(1, Ordering::Release);
        }
    }

    /// The map of pairs ranked, published where a pair came or left.
    pub(crate) fn publish_ranked(&mut self, index: &Index) {
        if std::mem::take(&mut self.ranked_changed) {
            index.ranked.replace(Some(Arc::new(self.ranked.clone())));
        }
    }
}
