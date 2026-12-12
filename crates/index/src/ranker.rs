//! **The ranker**: what keeps the ranks of every pair of many pools
//! ([`crate::ranks`]), one pass at a time, on a thread that answers no
//! quote.
//!
//! A pass checks first the ranks readers asked to be checked
//! ([`crate::ranks`]). Then it reads the pairs the writer counts at least
//! [`RANKED`] pools of, each with its number; it ranks again each pair
//! whose number moved since it last ranked it, at most once in
//! [`RANK_EVERY`] a pair (every one at once after [`Index::settle`]), lets
//! go of the ranks of a pair that has fewer pools now, and publishes the
//! ranks in one replace when any changed. To rank a pair is to price every
//! pool of its list that a search would price, at every rung of the ladder
//! both ways, on the states the index published: the [`TOP`] that pay
//! most, most first, ties in the fixed order of the list; an account a
//! pool is refused `not_held` for is asked to be read, as no search of
//! the pair meets a pool in no rank. Past the bound
//! of `index.ranks`, the ranks a search read least lately are let go
//! first, counted.
//!
//! [`RANKED`]: dad_search::market::RANKED

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Instant;

use dad_search::market::{Edge, MintId, PoolId, RANK_AMOUNTS, TOP};
use dad_venue::{Mode, Query, Refusal, Walk};

use crate::api::Index;
use crate::mints::ReadAsk;
use crate::ranks::{ranks, RankMap, Ranks, BANDS, RANKS_BYTES, RANK_EVERY};

/// **The ranker of one index** ([`Index::ranker`]): what keeps the ranks
/// of every pair of at least [`RANKED`] pools that
/// [`Market::top`](dad_search::market::Market::top) answers, one pass at
/// a time, on a thread that answers no quote. A pass ranks again each
/// pair whose pools moved since it last ranked it, at most once in
/// [`RANK_EVERY`] a pair (every such pair at once after
/// [`Index::settle`]), lets go of the ranks of a pair of fewer pools now,
/// and publishes them in one replace where any changed. To rank a pair is
/// to price, at every rung of the ladder both ways and on the states the
/// index published, every pool of its list a search would price: the
/// [`TOP`] that pay most, most first, ties in the fixed order of the
/// list. Past the bound of `index.ranks` the ranks a search read least
/// lately are let go first, counted.
///
/// [`RANKED`]: dad_search::market::RANKED
pub struct Ranker {
    index: Arc<Index>,
    /// Each pair ranked: the number it was ranked at, and when.
    seen: BTreeMap<(MintId, MintId), (u32, Instant)>,
    /// The pools of the pair being ranked, and what each paid.
    edges: Vec<Edge>,
    paid: Vec<(u64, usize)>,
    /// What a pool of the pair refused a rung for, `not_held`: asked to be
    /// read.
    wanted: Vec<ReadAsk>,
}

impl Index {
    /// **The index's ranker**, the first time it is asked for; `None`
    /// after: one pass at a time publishes the ranks.
    pub fn ranker(self: &Arc<Self>) -> Option<Ranker> {
        if self.ranker_given.swap(true, Ordering::AcqRel) {
            return None;
        }
        Some(Ranker {
            index: self.clone(),
            seen: BTreeMap::new(),
            edges: Vec::new(),
            paid: Vec::new(),
            wanted: Vec::new(),
        })
    }
}

impl Ranker {
    /// **One pass** at `now` (see [`Ranker`]): how many pairs it ranked.
    pub fn pass(&mut self, now: Instant) -> usize {
        let index = self.index.clone();
        // A pass is an ask: the numbers it ranks name their pools to its
        // end.
        let _reading = dad_search::market::Reading::new(&*index);
        let settle = index.settle_ranks.swap(false, Ordering::AcqRel);
        let Some(ranked) = index.ranked.load() else {
            return 0;
        };
        let was: Arc<RankMap> = index.ranks.load().unwrap_or_default();
        // The ranks readers asked to be checked, as they read them: before
        // any is made again.
        for (&pair, ranks) in was.iter() {
            if let Some(rank) = ranks.to_check() {
                index.check(pair, ranks, rank);
            }
        }
        let mut map: RankMap = (*was).clone();
        let mut changed = false;
        // Pairs with fewer pools now: their ranks let go.
        let gone: Vec<(MintId, MintId)> = map
            .keys()
            .filter(|pair| !ranked.contains_key(pair))
            .copied()
            .collect();
        for pair in gone {
            map.remove(&pair);
            self.seen.remove(&pair);
            if let Some(c) = &index.counted {
                c.ledger.credit(c.ranks, 1, RANKS_BYTES);
            }
            changed = true;
        }
        self.seen.retain(|pair, _| ranked.contains_key(pair));
        let mut done = 0;
        for (&pair, version) in ranked.iter() {
            let version = version.load(Ordering::Acquire);
            let due = match self.seen.get(&pair) {
                None => true,
                Some(&(v, at)) => {
                    v != version && (settle || now.saturating_duration_since(at) >= RANK_EVERY)
                }
            };
            if !due {
                continue;
            }
            let Some(made) = self.rank(&index, pair) else {
                continue;
            };
            let old = map.insert(pair, Arc::new(made));
            if let (None, Some(c)) = (&old, &index.counted) {
                c.ledger.charge(c.ranks, 1, RANKS_BYTES);
            }
            if let Some(old) = old {
                // What a search read of the pair carries over.
                if let Some(new) = map.get(&pair) {
                    new.used
                        .store(old.used.load(Ordering::Relaxed), Ordering::Relaxed);
                }
            }
            self.seen.insert(pair, (version, now));
            changed = true;
            done += 1;
        }
        if let Some(c) = &index.counted {
            let bound = c.ledger.bound(c.ranks);
            while map.len() as u64 * RANKS_BYTES > bound {
                let Some(least) = map
                    .iter()
                    .min_by_key(|(pair, r)| (r.used.load(Ordering::Relaxed), **pair))
                    .map(|(pair, _)| *pair)
                else {
                    break;
                };
                map.remove(&least);
                c.ledger.evicted(c.ranks, 1, RANKS_BYTES);
            }
        }
        // How long ago the ranks a search read least lately were read.
        if let (Some(c), Some(least)) = (
            &index.counted,
            map.values().map(|r| r.used.load(Ordering::Relaxed)).min(),
        ) {
            c.ledger.oldest(
                c.ranks,
                index.head.load(Ordering::Relaxed).saturating_sub(least),
            );
        }
        if changed {
            index.ranks.replace(Some(Arc::new(map)));
        }
        done
    }

    /// **The ranks of `pair`** on the states published now; `None` where
    /// the pair has no list.
    fn rank(&mut self, index: &Index, pair: (MintId, MintId)) -> Option<Ranks> {
        let clock = index.clock.with(|c| c.copied())?;
        let head = index.head.load(Ordering::Relaxed);
        self.wanted.clear();
        self.edges.clear();
        let edges = &mut self.edges;
        index.each_of_pair(pair, &mut |edge| edges.push(*edge));
        let states: Vec<_> = self
            .edges
            .iter()
            .map(|e| {
                index
                    .state_or_wake(e.pool, false)
                    .filter(|s| ranks(s.status()))
            })
            .collect();
        let mut made = Ranks {
            rows: [[[PoolId::default(); TOP]; BANDS]; 2],
            lens: [[0; BANDS]; 2],
            // As fresh as now: a pair ranked for the first time is not the
            // first to go for want of room.
            used: AtomicU64::new(index.head.load(Ordering::Relaxed)),
            checked: AtomicU64::new(index.head.load(Ordering::Relaxed)),
            asked: AtomicU8::new(0),
        };
        for (way, input) in [pair.0, pair.1].into_iter().enumerate() {
            let input = index.mint_key(input);
            for (band, &amount) in RANK_AMOUNTS.iter().enumerate() {
                self.paid.clear();
                for (at, state) in states.iter().enumerate() {
                    let Some(state) = state else { continue };
                    let quoted = state.pool.quote(&Query {
                        accounts: &**state,
                        clock: &clock,
                        input,
                        amount,
                        mode: Mode::ExactIn,
                        walk: Walk::WIDEST,
                    });
                    match quoted {
                        Ok(q) => self.paid.push((q.amount, at)),
                        // A pool that would price this rung but for an
                        // account not held (a far array of a pool
                        // narrowed, a tick array past what it holds) is in
                        // no rank, so no search of the pair meets it and
                        // none says what it misses: asked of the reader
                        // here, from the head, so that a `null` at the head
                        // or past it is its absence.
                        Err(Refusal::NotHeld(key)) => {
                            if !self.wanted.iter().any(|a| a.key == key) {
                                self.wanted.push(ReadAsk::new(key, head));
                            }
                        }
                        Err(_) => {}
                    }
                }
                // Most first; of equal ones, the fixed order of the list.
                self.paid
                    .sort_unstable_by(|x, y| y.0.cmp(&x.0).then(x.1.cmp(&y.1)));
                let n = self.paid.len().min(TOP);
                for (place, (_, at)) in self.paid[..n].iter().enumerate() {
                    made.rows[way][band][place] = self.edges[*at].pool;
                }
                made.lens[way][band] = n as u8;
            }
        }
        if !self.wanted.is_empty() {
            index.asked.extend(self.wanted.iter().copied());
        }
        Some(made)
    }
}
