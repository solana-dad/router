//! **The tiers of a cycle**: an ask whose output is its input, served only
//! where a route pays more than it takes; where none does, `no_cycle`
//! ([`NoAnswer::NoCycle`](super::NoAnswer::NoCycle)), however many priced.
//! A cycle also looks at the hubs, and at the shallow tiers of three steps
//! with its one mint at both ends.
//!
//! - **Out and back** (two steps), in place of the neighbours of two
//!   steps: through each neighbour of the mint with at least two pools to
//!   it the ask's venues allow, at most [`CYCLE_MIDDLES`] of them, the
//!   deepest first among the first [`CYCLE_SCAN`] neighbours, hubs passed
//!   over (two steps through a hub are the hubs' tier): the pool that pays
//!   most out, and the two that pay most back among the others. A pool
//!   never carries a cycle out and back alone, and the second best out
//!   with the best back pays at most what it took times the second's rate
//!   over the first's: less than it took.
//! - **Three steps** through two coins: the mint's quote assets, the
//!   neighbours among the first [`CYCLE_SCAN`] with the most pools, at most
//!   [`CYCLE_QUOTE_ASSETS`] (hubs passed over where the mint is a hub);
//!   for each, at most [`CYCLE_THIRDS`] coins that trade with both, the
//!   deepest towards the mint first, among the mint's first
//!   [`CYCLE_SCAN`] neighbours; each pair both ways. The coins are read
//!   from the end with fewer pools, and put in the mint's order. Grouped
//!   by the last coin before the return, the first two steps that deliver
//!   most to it, then the best return, as one route with its alternates.
//!
//! Three bounds, each stated:
//!
//! - **a neighbour is as deep as its deepest pool to the mint**, not its
//!   second deepest: the market says how deep a neighbour is towards a
//!   mint ([`Market::near`]), not how deep each of its pools is;
//! - **the mint's neighbours are read to the first [`CYCLE_SCAN`]**, the
//!   deepest, not all of them: a hub has tens of
//!   thousands, and the coins a cycle can pay through are among the
//!   deepest;
//! - **a quote asset's neighbours, where it is the end with fewer pools,
//!   are read to its first [`CYCLE_SCAN`] too**, the deepest towards it,
//!   not all of them: a coin among the mint's first but
//!   past the quote asset's first is not tried through it.

use dad_venue::Address;

use super::price::{walk, Priced};
use super::quote::Search;
use super::tiers::{Tier, CYCLE_MIDDLES, CYCLE_QUOTE_ASSETS, CYCLE_THIRDS, DEAD_END};
use crate::market::{Market, MintId, PoolId};

/// A step of a route before it is priced: its pool and the two mints.
type Hop = (PoolId, MintId, MintId);

/// **The first neighbours of `mint`, deepest first**, at most `most`, read
/// into `near`, which grows to hold them: how many.
fn read_near<M: Market>(m: &M, mint: MintId, most: usize, near: &mut Vec<MintId>) -> usize {
    let room = most.min(m.degree(mint));
    if near.len() < room {
        near.resize(room, MintId::default());
    }
    m.near(mint, &mut near[..room]).min(room)
}

/// **The deepest neighbours of a mint a cycle reads**: those its tiers go
/// through are taken among them.
pub const CYCLE_SCAN: usize = 4_096;

impl<M: Market> Search<'_, M> {
    /// **The first neighbours of `mint`, deepest first**, at most `most`,
    /// read into [`Search::near`]: how many.
    fn neighbours_of(&mut self, mint: MintId, most: usize) -> usize {
        read_near(self.p.m, mint, most, self.near)
    }

    /// **A cycle out and back** through each neighbour with two pools or
    /// more: see the [module](super::cycle).
    pub(super) fn out_and_back(&mut self) {
        let h = self.ends.input;
        let m = self.p.m;
        let walk = walk(2);
        let read = self.neighbours_of(h, CYCLE_SCAN);
        let mut tried = 0;
        for at in 0..read {
            if tried == CYCLE_MIDDLES {
                break;
            }
            let x = self.near[at];
            if x == h || self.hub(x) {
                continue;
            }
            if self.lists.count(m, h, x) < 2 {
                continue;
            }
            tried += 1;
            if !self.part(Tier::CycleOutAndBack, tried) {
                continue;
            }
            let Some(&out) = self.leg(h, self.input, x, self.amount, walk).first() else {
                continue;
            };
            let back = self.leg(x, self.output(&out), h, out.out, walk);
            let mut returns = 0;
            for &Priced { pool, .. } in back.iter() {
                if pool == out.pool || returns == 2 {
                    continue;
                }
                returns += 1;
                if let Some(route) = self.path(&[(out.pool, h, x), (pool, x, h)]) {
                    self.routes.push(route);
                }
            }
        }
    }

    /// **Cycles of three steps** through two coins: see the
    /// [module](super::cycle).
    pub(super) fn cycles_of_three(&mut self) {
        let h = self.ends.input;
        let m = self.p.m;
        let hub = self.hub(h);
        let free = |search: &Self, mint: MintId| mint != h && !(hub && search.hub(mint));
        // The quote assets: the neighbours with most pools.
        let read = self.neighbours_of(h, CYCLE_SCAN);
        self.assets.clear();
        for at in 0..read {
            let q = self.near[at];
            let pools = m.degree(q);
            if free(self, q) && pools >= DEAD_END {
                self.assets.push((pools, m.mint_info(q).key, q));
            }
        }
        self.assets
            .sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        self.assets.truncate(CYCLE_QUOTE_ASSETS);
        // The place of each neighbour in the mint's order, by its number.
        self.ranks.clear();
        for at in 0..read {
            self.ranks.push((self.near[at], at as u32));
        }
        self.ranks.sort_unstable();
        // The pairs of coins, each both ways: (the first coin, the last).
        self.pairs.clear();
        for asset in 0..self.assets.len() {
            let (_, q_key, q) = self.assets[asset];
            self.thirds.clear();
            if m.degree(h) <= m.degree(q) {
                // The mint's own list, in its order.
                for at in 0..read {
                    let t = self.near[at];
                    if self.thirds.len() == CYCLE_THIRDS {
                        break;
                    }
                    if t != q && free(self, t) && m.pair(t, q, self.outer) > 0 {
                        self.thirds.push((at as u32, t));
                    }
                }
            } else {
                // The quote asset's list, each coin put at its place in the
                // mint's: one past the mint's first neighbours is not taken.
                let read = read_near(m, q, CYCLE_SCAN, self.far);
                for at in 0..read {
                    let t = self.far[at];
                    if t == q || !free(self, t) {
                        continue;
                    }
                    if let Ok(i) = self.ranks.binary_search_by_key(&t, |rank| rank.0) {
                        self.thirds.push((self.ranks[i].1, t));
                    }
                }
                self.thirds.sort_unstable();
            }
            self.thirds.truncate(CYCLE_THIRDS);
            for third in 0..self.thirds.len() {
                let t = self.thirds[third].1;
                let t_key = m.mint_info(t).key;
                self.pairs.push(((q_key, q), (t_key, t)));
                self.pairs.push(((t_key, t), (q_key, q)));
            }
        }
        // By the last coin, then the first, by their addresses.
        self.pairs
            .sort_unstable_by(|a, b| a.1 .0.cmp(&b.1 .0).then_with(|| a.0 .0.cmp(&b.0 .0)));
        self.pairs.dedup();
        let walk = walk(3);
        let mut at = 0;
        while at < self.pairs.len() {
            let y = self.pairs[at].1 .1;
            if !self.part(Tier::CycleThree, at) {
                while at < self.pairs.len() && self.pairs[at].1 .1 == y {
                    at += 1;
                }
                continue;
            }
            let mut best: Option<(u64, Address, [Hop; 2])> = None;
            while at < self.pairs.len() && self.pairs[at].1 .1 == y {
                let x = self.pairs[at].0 .1;
                at += 1;
                let Some(&first) = self.leg(h, self.input, x, self.amount, walk).first() else {
                    continue;
                };
                let Some(&second) = self.leg(x, self.output(&first), y, first.out, walk).first()
                else {
                    continue;
                };
                let better = best.is_none_or(|(out, ..)| {
                    if self.reverse {
                        second.out < out
                    } else {
                        second.out > out
                    }
                });
                if better {
                    let hops = [(first.pool, h, x), (second.pool, x, y)];
                    best = Some((second.out, self.output(&second), hops));
                }
            }
            let Some((out, output, [one, two])) = best else {
                continue;
            };
            let Some(&three) = self.leg(y, output, h, out, walk).first() else {
                continue;
            };
            self.push_path(&[one, two, (three.pool, y, h)], 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::quote::kit::{self, ask, mint, pools, Kit};
    use super::super::NoAnswer;
    use super::*;

    const E12: u64 = 1_000_000_000_000;

    /// **A cycle out and back through a neighbour that is no hub**: the
    /// pool that pays most out and the other back, where they disagree on
    /// the price; where they agree the cycle loses its fees, and **a
    /// losing cycle is `no_cycle`**, though it priced.
    #[test]
    fn a_cycle_goes_out_and_back_through_a_neighbour_and_a_losing_one_is_no_cycle() {
        let (a, x) = (mint("a"), mint("x"));
        let mut kit = Kit::default();
        let rich = kit.pool(a, x, [E12, 2 * E12], 30);
        let fair = kit.pool(a, x, [E12, E12], 30);
        let market = kit.market();
        let answer = kit::quote(&market, &ask(a, a, 1_000_000, 2)).unwrap();
        assert_eq!(pools(&answer), [rich, fair]);
        assert!(answer.amount_out > answer.amount_in);
        let mut flat = Kit::default();
        flat.pool(a, x, [E12, E12], 30);
        flat.pool(a, x, [E12, E12], 30);
        assert_eq!(
            kit::quote(&flat.market(), &ask(a, a, 1_000_000, 2)),
            Err(NoAnswer::NoCycle)
        );
    }

    /// **A cycle of three steps through two coins from a hub**, which no
    /// other tier reaches: SOL buys Q, Q buys T at twice its price, T buys
    /// SOL back.
    #[test]
    fn a_cycle_of_three_steps_goes_through_two_coins_of_a_quote_asset() {
        let [s, ..] = kit::hubs();
        let (q, t) = (mint("q"), mint("t"));
        let mut kit = Kit::default();
        let first = kit.pool(s, q, [E12, E12], 30);
        let second = kit.pool(q, t, [E12, 2 * E12], 30);
        let third = kit.pool(t, s, [E12, E12], 30);
        let market = kit.market();
        let answer = kit::quote(&market, &ask(s, s, 1_000_000, 3)).unwrap();
        assert_eq!(pools(&answer), [first, second, third]);
        assert!(answer.amount_out > answer.amount_in);
        // Two steps cannot reach it.
        assert_eq!(
            kit::quote(&market, &ask(s, s, 1_000_000, 2)),
            Err(NoAnswer::NoCycle)
        );
        assert_eq!(CYCLE_SCAN, 4_096);
    }

    /// **The coins of a cycle of three steps are the deepest towards the
    /// mint it starts from**, read from the end with fewer pools: A, with
    /// more pools than its quote asset Q, trades with 130 coins that each
    /// trade with Q, past the 128 a quote asset is tried with. The one
    /// that pays a cycle is the deepest towards A and the shallowest
    /// towards Q: it is tried, and the cycle served.
    #[test]
    fn a_cycle_of_three_steps_tries_the_coins_deepest_towards_its_mint() {
        let (a, q, paying) = (mint("a"), mint("q"), mint("paying"));
        let mut kit = Kit::default();
        let first = kit.pool(a, q, [E12, E12], 30);
        let second = kit.pool(q, paying, [1_000_000_000, 1_000_000_000], 30);
        let third = kit.pool(paying, a, [E12, 2 * E12], 30);
        for n in 0..130u64 {
            let t = mint(&format!("coin {n}"));
            kit.pool(q, t, [E12 + n * 1_000_000, E12], 30);
            kit.pool(t, a, [1_000_000, 1_000_000 + n], 30);
            kit.pool(t, mint(&format!("dead end {n}")), [E12, E12], 30);
        }
        for n in 0..3 {
            kit.pool(a, mint(&format!("other {n}")), [E12, E12], 30);
        }
        let market = kit.market();
        assert!(market.degree(kit::id(&market, a)) > market.degree(kit::id(&market, q)));
        let mut asked = ask(a, a, 1_000_000, 3);
        asked.work = 100_000;
        let answer = kit::quote(&market, &asked).unwrap();
        assert_eq!(pools(&answer), [first, second, third]);
        assert_eq!(CYCLE_THIRDS, 128);
    }
}
