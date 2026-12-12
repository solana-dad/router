//! **The prices a route is measured against** ([`crate::guard::Reference`]),
//! each from what the pools' modules say an amount is worth at their spot
//! rates before a swap moves them ([`Pool::at_spot`](dad_venue::Pool::at_spot)):
//!
//! - **own**: the route's own pools, both ways ([`crate::guard::AtSpot`]): what
//!   its input is worth through them, and what its output costs, each read
//!   with the bound its pool declares for its step;
//! - **stopped**: for a step whose pair has a pool that stopped trading,
//!   the route again with that pool's last state in the step's place
//!   ([`Market::stopped`]): what the pair was worth while its market was
//!   open;
//! - **pair**: the best other route the search priced that shares no pool
//!   with this one and carries the trade's amount, at its own spot price:
//!   what the pair is worth on a market the trade does not move. A route
//!   whose own impact at that amount is past the default limit is a market
//!   too small for the trade: its spot price is not one the pair trades at
//!   for that size, and it is passed over for the next.
//!
//! A route through a mint whose pair migrates ([`Market::migrating`]) is
//! not measured against itself alone: with neither a stopped nor a pair
//! price, nothing measures it, and it is declined as unmeasured unless the
//! request accepts that.
//!
//! Each spot answer read is one unit of work, never cut
//! ([`super::work`]).

use dad_venue::{Mode, Query, Walk};

use super::fees::Few;
use super::price::Pricer;
use super::rank::{Said, Whole};
use super::Fixed;
use crate::guard::{self, Against, Amounts, AtSpot, Limits, Reference};
use crate::market::{Market, Pinned};

/// **A route's own spot chains**, both ways: each empty where a pool of
/// the way has no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Chains {
    worth: Fixed<u64, 4>,
    cost: Fixed<u64, 4>,
}

/// The references a route is measured against: its own, one stopped price
/// a step, and the pair's.
pub(super) type References = Few<Reference, 6>;

/// A price of nothing, which an empty list's places hold.
pub(super) const NO_REFERENCE: Reference = Reference {
    against: Against::Own,
    price: Amounts {
        amount_in: 0,
        amount_out: 0,
    },
};

/// **The spot chains of `route`**: forward from what it takes, and
/// backward from what it pays only if the guard can use that fallback.
pub(super) fn chains<M: Market>(
    p: &mut Pricer<'_, M>,
    route: &Whole,
    proportional: bool,
) -> Chains {
    let mut chains = Chains::default();
    // Forward: each pool's answer for what the one before was worth, with
    // the bound it declares for what its step took.
    let mut worth = route.amount_in();
    for Said { hop, input, .. } in route.hops.iter() {
        match p.spot(hop.priced.pool, hop.from, *input, worth, hop.amount_in) {
            Some(Ok((answer, bound))) => {
                worth = answer.saturating_add(bound);
                let _ = chains.worth.push(worth);
                if worth == u64::MAX {
                    // Cut: no number, and the way is not read.
                    break;
                }
            }
            Some(Err(_)) | None => {
                chains.worth.clear();
                break;
            }
        }
    }
    if chains.worth.last().is_some_and(|&worth| worth != u64::MAX) || !proportional {
        return chains;
    }
    // Backward: each pool asked for what the one after cost, less the bound
    // it declares for what its step took.
    let mut cost = route.out();
    for Said { hop, input, .. } in route.hops.iter().rev() {
        let asked = cost.saturating_sub(p.bound(hop.priced.pool, *input, hop.amount_in));
        let answer = if asked == 0 {
            None
        } else {
            p.at_spot(hop.priced.pool, hop.from, *input, asked, Mode::ExactOut)
                .and_then(Result::ok)
        };
        match answer {
            Some(answer) => {
                cost = answer;
                let _ = chains.cost.push(cost);
            }
            None => {
                chains.cost.clear();
                break;
            }
        }
    }
    chains
}

/// The route and its chains, as the guard reads them.
pub(super) fn at_spot<'c>(route: &Whole, chains: &'c Chains, proportional: bool) -> AtSpot<'c> {
    AtSpot {
        route: Amounts {
            amount_in: route.amount_in(),
            amount_out: route.out(),
        },
        worth: &chains.worth,
        cost: &chains.cost,
        proportional,
    }
}

/// **The route's price at the last state of each pool of its pairs that
/// stopped**, one a step whose pair has one: the route's own forward chain
/// with that state in the step's place. None where a way has no answer.
pub(super) fn stopped<M: Market>(p: &mut Pricer<'_, M>, route: &Whole, out: &mut References) {
    for (at, step) in route.hops.iter().enumerate() {
        let m = p.m;
        let Some(last) = m.stopped(step.hop.from, step.hop.to) else {
            continue;
        };
        let mut worth = route.amount_in();
        let mut read = true;
        for (k, Said { hop, input, .. }) in route.hops.iter().enumerate() {
            let answer = if k == at {
                let held = last.held();
                p.work.spend();
                let query = |amount| Query {
                    accounts: held.accounts,
                    clock: p.clock,
                    input: *input,
                    amount,
                    mode: Mode::ExactIn,
                    walk: Walk::WIDEST,
                };
                held.pool.at_spot(&query(worth)).ok().map(|answer| {
                    answer.saturating_add(held.pool.small_trade_bound(&query(hop.amount_in)))
                })
            } else {
                match p.spot(hop.priced.pool, hop.from, *input, worth, hop.amount_in) {
                    Some(Ok((answer, bound))) => Some(answer.saturating_add(bound)),
                    Some(Err(_)) | None => None,
                }
            };
            match answer {
                Some(answer) if answer != u64::MAX => worth = answer,
                _ => {
                    read = false;
                    break;
                }
            }
        }
        if read {
            out.push(Reference {
                against: Against::Stopped,
                price: Amounts {
                    amount_in: route.amount_in(),
                    amount_out: worth,
                },
            });
        }
    }
}

/// **The pair's price for a route**: the own price of `other`, a route
/// that shares no pool with it, where it has one and `other` carries what
/// it was priced for: its own impact at its amount is within the default
/// impact limit ([`Limits::DEFAULT`]), whatever limits the ask sets, as
/// whether a market can take a trade is the market's, not the caller's. A
/// pool too small for the trade prices a small amount well and the
/// trade's amount badly; its spot price would read a large impact on
/// every route that can carry the trade.
pub(super) fn pair(other: &Whole, chains: &Chains, proportional: bool) -> Option<Reference> {
    let price = Reference::own(&[at_spot(other, chains, proportional)]).price;
    let trade = Amounts {
        amount_in: other.amount_in(),
        amount_out: other.out(),
    };
    let carries =
        guard::impact_bps(trade, price).is_some_and(|bps| bps <= Limits::DEFAULT.impact_bps);
    (price.amount_in > 0 && carries).then_some(Reference {
        against: Against::Pair,
        price,
    })
}

/// Whether a route of these references is measured against more than its
/// own price.
pub(super) fn beyond_own(references: &References) -> bool {
    references
        .iter()
        .any(|reference| reference.against != Against::Own)
}
