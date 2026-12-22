//! **The routes a search priced, in the order it serves them**: the most
//! output first, then the fewer steps, then the pools' texts, step by
//! step. Nothing else orders them: not the tier that found a route, not a
//! pool's number, not a hash. A route found twice is kept once.
//!
//! Between two hubs, a route of more steps paying over
//! [`PHANTOM_TIMES`] times the median of the best [`PHANTOM_TOP`] is
//! dropped, where there are at least [`PHANTOM_ROUTES`]: two hubs trade
//! near one price on every honest route, and a route far above them all
//! crosses a pool whose price is not the pair's.

use std::cmp::Ordering;

use dad_venue::Address;

use super::price::{walk, Paid, Priced, Prices};
use super::{Fixed, Route, Step};
use crate::market::{text_order, Market, MintId, Pinned};

/// The fewest routes between two hubs for the phantom check.
pub const PHANTOM_ROUTES: usize = 5;

/// The best routes whose median the phantom check anchors on.
pub const PHANTOM_TOP: usize = 8;

/// How many times that median a route of more steps may pay.
pub const PHANTOM_TIMES: u64 = 4;

/// **One step of a route priced**: the mints it crosses, what went in, and
/// what the pool's module answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Hop {
    pub(super) from: MintId,
    pub(super) to: MintId,
    pub(super) amount_in: u64,
    pub(super) priced: Priced,
}

/// **A route priced**, its steps in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Candidate {
    pub(super) hops: Fixed<Hop, 4>,
}

/// **One step of a route held to the guard**: the step, the addresses of
/// its two mints, and what its price says beside the amounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Said {
    pub(super) hop: Hop,
    pub(super) input: Address,
    pub(super) output: Address,
    pub(super) paid: Paid,
}

/// **A route held to the guard**: each step with what its price says
/// ([`Candidate::said`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Whole {
    pub(super) hops: Fixed<Said, 4>,
}

impl Whole {
    /// What the route takes.
    pub(super) fn amount_in(&self) -> u64 {
        self.hops.first().map_or(0, |said| said.hop.amount_in)
    }

    /// What the route pays.
    pub(super) fn out(&self) -> u64 {
        self.hops.last().map_or(0, |said| said.hop.priced.out)
    }

    /// Every mint the route moves, the input first.
    pub(super) fn mints(&self) -> impl Iterator<Item = MintId> + '_ {
        self.hops
            .first()
            .map(|said| said.hop.from)
            .into_iter()
            .chain(self.hops.iter().map(|said| said.hop.to))
    }

    /// Whether the two routes cross a pool in common.
    pub(super) fn shares_a_pool(&self, prices: &Prices, other: &Candidate) -> bool {
        self.hops.iter().any(|said| {
            other
                .hops
                .iter()
                .any(|o| prices.one_account(&o.priced, &said.hop.priced))
        })
    }

    /// **The route as an answer says it**: each step with its amounts, its
    /// fee, the walk it was priced with and the slot of its state.
    pub(super) fn route(&self) -> Route {
        let walk = walk(self.hops.len());
        let mut steps = Fixed::new();
        for Said {
            hop,
            input,
            output,
            paid,
        } in self.hops.iter()
        {
            let _ = steps.push(Step {
                pool: paid.key,
                pool_id: hop.priced.pool,
                venue: paid.venue,
                input: *input,
                output: *output,
                amount_in: hop.amount_in,
                amount_out: hop.priced.out,
                fee_amount: paid.fee_amount,
                fee_mint: paid.fee_mint,
                walk,
                walk_steps: paid.walk_steps,
                state_slot: paid.state_slot,
                unverified: false,
            });
        }
        Route {
            steps,
            share_bps: 10_000,
        }
    }
}

impl Candidate {
    /// What the route takes.
    pub(super) fn amount_in(&self) -> u64 {
        self.hops.first().map_or(0, |hop| hop.amount_in)
    }

    /// What the route pays.
    pub(super) fn out(&self) -> u64 {
        self.hops.last().map_or(0, |hop| hop.priced.out)
    }

    /// **The address of the mint that goes into the step `at`** of a route
    /// as it was walked from `start`: what the step before pays.
    pub(super) fn input(&self, prices: &Prices, start: Address, at: usize) -> Address {
        at.checked_sub(1)
            .and_then(|before| self.hops.get(before))
            .map_or(start, |hop| prices.paid(&hop.priced).output)
    }

    /// **The route with what its prices say**, the right way, from the
    /// mint `start` to the mint `end`: a step priced as it goes pays what
    /// its price says; one turned round (its price is from the mint it
    /// pays, [`super::exact_out`]) takes it.
    pub(super) fn said(&self, prices: &Prices, start: Address, end: Address) -> Whole {
        let mut whole = Whole::default();
        let mut input = start;
        for (at, hop) in self.hops.iter().enumerate() {
            let paid = *prices.paid(&hop.priced);
            let output = if paid.from == hop.from {
                paid.output
            } else {
                self.hops
                    .get(at + 1)
                    .map_or(end, |next| prices.paid(&next.priced).output)
            };
            let _ = whole.hops.push(Said {
                hop: *hop,
                input,
                output,
                paid,
            });
            input = output;
        }
        whole
    }

    /// Whether the two routes cross a pool in common.
    pub(super) fn shares_a_pool(&self, prices: &Prices, other: &Candidate) -> bool {
        self.hops.iter().any(|hop| {
            other
                .hops
                .iter()
                .any(|o| prices.one_account(&o.priced, &hop.priced))
        })
    }

    /// Whether the two routes cross the same pools in the same order.
    fn same_pools(&self, other: &Candidate) -> bool {
        self.hops.len() == other.hops.len()
            && self
                .hops
                .iter()
                .zip(other.hops.iter())
                .all(|(a, b)| a.priced.pool == b.priced.pool)
    }
}

/// The fixed order of two pools of a market: by their texts.
pub(super) fn by_text<M: Market>(m: &M, prices: &Prices, a: &Priced, b: &Priced) -> Ordering {
    if a.pool == b.pool {
        return Ordering::Equal;
    }
    if a.order != b.order {
        return a.order.cmp(&b.order);
    }
    match (m.pool(a.pool), m.pool(b.pool)) {
        (Some(x), Some(y)) => {
            let (x, y) = (x.held(), y.held());
            text_order((a.order, x.text), (b.order, y.text))
        }
        _ => prices.paid(a).key.cmp(&prices.paid(b).key),
    }
}

/// **The order routes are served in**: more output, then fewer steps,
/// then the pools' texts, step by step.
pub(super) fn order<M: Market>(m: &M, prices: &Prices, a: &Candidate, b: &Candidate) -> Ordering {
    b.out()
        .cmp(&a.out())
        .then(a.hops.len().cmp(&b.hops.len()))
        .then_with(|| {
            for (x, y) in a.hops.iter().zip(b.hops.iter()) {
                let by = by_text(m, prices, &x.priced, &y.priced);
                if by != Ordering::Equal {
                    return by;
                }
            }
            Ordering::Equal
        })
}

/// **The routes in the order they are served in**, each sequence of pools
/// once, and between two hubs the phantoms dropped. In place: nothing is
/// allocated.
pub(super) fn rank<M: Market>(m: &M, prices: &Prices, routes: &mut Vec<Candidate>, hubs: bool) {
    routes.sort_unstable_by(|a, b| order(m, prices, a, b));
    // The same pools in the same order compare equal, and only they: they
    // are next to each other.
    routes.dedup_by(|later, kept| later.same_pools(kept));
    if hubs && routes.len() >= PHANTOM_ROUTES {
        let top = PHANTOM_TOP.min(routes.len());
        let cap = routes[top / 2].out().saturating_mul(PHANTOM_TIMES);
        if cap > 0 {
            routes.retain(|route| route.hops.len() == 1 || route.out() <= cap);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::quote::kit::{self, ask, Kit};
    use super::*;

    const E12: u64 = 1_000_000_000_000;

    /// **A route of more steps between two hubs paying over four times the
    /// median of the best eight is dropped**; a route of one step is
    /// never dropped by it.
    #[test]
    fn a_route_between_two_hubs_far_over_the_others_is_dropped() {
        let [s, u, t, j, m] = kit::hubs();
        let mut kit = Kit::default();
        // Five pools of the pair at its price.
        for _ in 0..5 {
            kit.pool(s, u, [E12, E12], 30);
        }
        // Through T and J at the pair's price, through M at ten times it.
        for hub in [t, j] {
            kit.pool(s, hub, [E12, E12], 30);
            kit.pool(hub, u, [E12, E12], 30);
        }
        kit.pool(s, m, [E12, E12], 30);
        let phantom = kit.pool(m, u, [E12, 10 * E12], 30);
        let market = kit.market();
        let answer = kit::quote(&market, &ask(s, u, 1_000_000_000, 2)).unwrap();
        assert_eq!(answer.routes[0].steps.len(), 1);
        let crosses = |route: &Route| route.steps.iter().any(|step| step.pool == phantom);
        assert!(!crosses(&answer.routes[0]));
        assert!(answer.declined.iter().all(|d| !crosses(&d.routes[0])));
        assert_eq!((PHANTOM_ROUTES, PHANTOM_TOP, PHANTOM_TIMES), (5, 8, 4));
    }
}
