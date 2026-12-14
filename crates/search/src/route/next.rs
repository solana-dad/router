//! **The swaps that follow a route in one bundle** ([`next`]): several
//! wallets' swaps of the same pair, sent one after another in a bundle,
//! each priced on the pools as the swaps before it leave them.
//!
//! A search prices a swap on the pools as the market holds them. In a
//! bundle the second swap of a pair runs on the pools the first one left,
//! the third on those the second left, and so on: priced on the state
//! held, every swap after the first is quoted more than it gets, and so is
//! its floor. Here the route the first swap was served is priced again for
//! each swap that follows, on a view of the market whose pools are those
//! the swaps before it leave ([`Pool::quote_after`]), and held to the
//! guard as a route a client pins is ([`judge`]): its amounts, its
//! measures and its flags are those of its own place in the bundle.
//!
//! # Limits
//!
//! - Only where every pool of the route says the pool a swap leaves
//!   ([`Pool::quote_after`]): a route through any other is refused
//!   ([`Unchained::Unmodelled`]).
//! - One route: the first swap served a split is refused
//!   ([`Unchained::Split`]).
//! - The swaps that follow take the first one's route, the pair the same
//!   way, exact in. A bundle that lands in another order, or a swap of
//!   another wallet between two of them, moves the pools from what each
//!   was priced on.

use std::sync::Arc;

use dad_venue::{Clock, Mode, Pool, Query};

use super::pinned::{judge, Judged, Unjudged};
use super::{PoolRefusal, Route, Scratch, Unpriced};
use crate::guard::Limits;
use crate::market::{
    Edges, Held, Looked, Market, MintId, MintInfo, Pinned, PoolId, Reading, VenueIx, TOP,
};

/// **Why the swaps that follow are not priced.**
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unchained {
    /// The first swap was served more than one route.
    Split,
    /// A pool of the route whose module does not say the pool a swap
    /// leaves ([`Pool::quote_after`]).
    Unmodelled {
        pool: dad_venue::Address,
        venue: VenueIx,
    },
    /// The swap at `at` (the first is 0) is not served on the pools the
    /// swaps before it leave: what the guard or a pool said.
    Unjudged { at: usize, why: Unjudged },
}

/// **The swaps of `inputs`, each priced after the one before it**: the
/// route `first` (the first swap, as it was served on `m`, the amounts its
/// steps take) walked on `m`'s pools, then each input in its order priced
/// on the pools the swaps before it leave and held to the guard under
/// `limits` ([`judge`]), one answer for each, in the same order.
///
/// Each input is what the route's first step takes, the integrator's fee
/// on the input already taken out of it. Its answer is a pinned route's:
/// the route priced on its place's pools, the trade's measures there, and
/// the flags a build must acknowledge. Reads `m` within one ask
/// ([`Reading`]), the states each pool holds when it is first read.
pub fn next<M: Market>(
    m: &M,
    first: &[Route],
    inputs: &[u64],
    limits: Limits,
) -> Result<Vec<Judged>, Unchained> {
    let [route] = first else {
        return Err(Unchained::Split);
    };
    let _reading = Reading::new(m);
    let clock = m.clock().ok_or(Unchained::Unjudged {
        at: 0,
        why: Unjudged::NoClock,
    })?;
    let mut view = After {
        m,
        pools: Vec::new(),
    };
    view.advance(route, &clock, 0)?;
    let mut answers = Vec::with_capacity(inputs.len());
    for (place, &input) in inputs.iter().enumerate() {
        let at = place + 1;
        let mut pinned = *route;
        if let Some(step) = pinned.steps.first_mut() {
            step.amount_in = input;
        }
        let judged = judge(&view, &[pinned], limits, &mut Scratch::new())
            .map_err(|why| Unchained::Unjudged { at, why })?;
        if let Some(priced) = judged.routes.first() {
            view.advance(priced, &clock, at)?;
        }
        answers.push(judged);
    }
    Ok(answers)
}

/// **`m` with the pools the swaps so far left**: each pool a swap crossed
/// answered as that swap left it, every other as `m` holds it. What a
/// market keeps of a pool's state beside it (its spot, its ladder) is not
/// answered for one that moved: a search reads the pool.
struct After<'m, M: Market> {
    m: &'m M,
    pools: Vec<(PoolId, Arc<dyn Pool>)>,
}

impl<M: Market> After<'_, M> {
    fn moved(&self, at: PoolId) -> Option<&dyn Pool> {
        self.pools
            .iter()
            .find(|(id, _)| *id == at)
            .map(|(_, pool)| &**pool)
    }

    /// **The swap of `route` at `at` made on the view**: each step, at the
    /// amount it takes, on its pool as the view holds it, which is then
    /// the pool it leaves.
    fn advance(&mut self, route: &Route, clock: &Clock, at: usize) -> Result<(), Unchained> {
        for step in route.steps.iter() {
            let after = {
                let Some(pin) = self.m.pool(step.pool_id) else {
                    return Err(Unchained::Unjudged {
                        at,
                        why: Unjudged::Missing(step.pool),
                    });
                };
                let held = pin.held();
                if held.key != step.pool {
                    return Err(Unchained::Unjudged {
                        at,
                        why: Unjudged::Missing(step.pool),
                    });
                }
                let pool = self.moved(step.pool_id).unwrap_or(held.pool);
                let query = Query {
                    accounts: held.accounts,
                    clock,
                    input: step.input,
                    amount: step.amount_in,
                    mode: Mode::ExactIn,
                    walk: step.walk,
                };
                match pool.quote_after(&query) {
                    None => {
                        return Err(Unchained::Unmodelled {
                            pool: step.pool,
                            venue: step.venue,
                        })
                    }
                    Some(Err(why)) => {
                        return Err(Unchained::Unjudged {
                            at,
                            why: Unjudged::Refused(PoolRefusal {
                                pool: step.pool,
                                venue: step.venue,
                                why: Unpriced::Refused(why),
                            }),
                        })
                    }
                    Some(Ok((_, after))) => after,
                }
            };
            match self.pools.iter_mut().find(|(id, _)| *id == step.pool_id) {
                Some(place) => place.1 = after,
                None => self.pools.push((step.pool_id, after)),
            }
        }
        Ok(())
    }
}

/// **A pool of the view**: `m`'s hold on it, and the pool a swap left
/// where one did.
struct AfterPin<'p, P> {
    pin: P,
    moved: Option<&'p dyn Pool>,
}

impl<P: Pinned> Pinned for AfterPin<'_, P> {
    fn held(&self) -> Held<'_> {
        let held = self.pin.held();
        match self.moved {
            Some(pool) => Held { pool, ..held },
            None => held,
        }
    }
}

impl<M: Market> Market for After<'_, M> {
    type Pin<'p>
        = AfterPin<'p, M::Pin<'p>>
    where
        Self: 'p;

    fn mint(&self, key: &dad_venue::Address) -> Option<MintId> {
        self.m.mint(key)
    }

    fn mint_info(&self, mint: MintId) -> MintInfo {
        self.m.mint_info(mint)
    }

    fn edges(&self, mint: MintId, out: &mut Edges) -> usize {
        self.m.edges(mint, out)
    }

    fn pair(&self, a: MintId, b: MintId, out: &mut Edges) -> usize {
        self.m.pair(a, b, out)
    }

    fn top(&self, a: MintId, b: MintId, input: MintId, band: u8, out: &mut [PoolId; TOP]) -> usize {
        self.m.top(a, b, input, band, out)
    }

    fn near(&self, mint: MintId, out: &mut [MintId]) -> usize {
        self.m.near(mint, out)
    }

    fn near_any(&self, mint: MintId, out: &mut [MintId]) -> usize {
        self.m.near_any(mint, out)
    }

    fn depth(&self, pool: PoolId, mint: MintId) -> u64 {
        self.m.depth(pool, mint)
    }

    fn degree(&self, mint: MintId) -> usize {
        self.m.degree(mint)
    }

    fn hubs(&self) -> &[MintId] {
        self.m.hubs()
    }

    /// The pool a swap left, where one did; else `m`'s.
    fn pool(&self, at: PoolId) -> Option<Self::Pin<'_>> {
        let pin = self.m.pool(at)?;
        Some(AfterPin {
            pin,
            moved: self.moved(at),
        })
    }

    fn looked(&self, mint: &dad_venue::Address) -> Looked {
        self.m.looked(mint)
    }

    fn stopped(&self, a: MintId, b: MintId) -> Option<Self::Pin<'_>> {
        let pin = self.m.stopped(a, b)?;
        Some(AfterPin { pin, moved: None })
    }

    fn migrating(&self, mint: MintId) -> bool {
        self.m.migrating(mint)
    }

    fn epoch(&self, mint: MintId) -> u32 {
        self.m.epoch(mint)
    }

    fn clock(&self) -> Option<Clock> {
        self.m.clock()
    }

    fn head(&self) -> u64 {
        self.m.head()
    }

    fn used(&self, pool: PoolId) {
        self.m.used(pool);
    }

    fn read_begin(&self) -> u64 {
        self.m.read_begin()
    }

    fn read_done(&self, begun: u64) {
        self.m.read_done(begun);
    }
}
