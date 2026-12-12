//! **Which legs are the trades**: an aggregator's over the venues' it
//! called, a decoder's over a restatement read from transfers, and none
//! that is dust.
//!
//! - **Hops.** A leg under the call of an aggregator that wrote legs of
//!   its own ([`Kind::Aggregator`]) is a hop of that route
//!   ([`Role::Hop`]): the route's legs are the trades, and a hop is never
//!   counted again. Where routes nest, the outermost one's legs are the
//!   trades. An aggregator whose call wrote no leg (its events did not
//!   read) leaves the legs under it as the trades.
//! - **Pools.** A route names the venue of each hop but not its pool: each
//!   route leg without a pool takes the pool of the first hop under its
//!   call, in the order they ran, of its venue and its two mints, that
//!   names one and gave it to no other, and the reserves that hop states
//!   where the route states none.
//! - **Restatements.** A leg read from the transfers of a call
//!   ([`Source::Transfers`]) with another leg under it is a route's own
//!   moves around its hops; one under the call of a decoder's leg is part
//!   of that leg's swap. Both say a swap again ([`Role::Restated`]).
//! - **Dust.** A leg read from transfers whose input or output is under a
//!   thousandth of the most another leg of the trades moves of that mint
//!   is a keeper's payment or a fee beside a fill, not a swap
//!   ([`Role::Dust`]).
//!
//! "Under" is the tree's ([`crate::walk`]): called by the call, or by a
//! call it made. Where the tree of the instruction was guessed, a guess
//! cannot tell a venue a route called from one called beside it: a leg
//! after a route's call in its instruction is a hop of it where it is of
//! the venue and the two mints of one of the route's legs that no earlier
//! leg matched, and a trade of its own otherwise. A leg called beside the
//! route on the very venue and mints of one of its hops would be taken
//! for that hop; and routes nested in one guessed instruction are read
//! with the outer route's events given to the inner route's call, and
//! counted twice. The trade says it stands on a guess.

use crate::decode::Kind;
use crate::trade::{In, Role, Source, TradeLeg};
use crate::tx::CallAt;
use crate::walk::{Heights, Walk, NONE};

/// Whether the tree of the instruction `outer` is a guess.
fn guessed(walk: &Walk, outer: u16) -> bool {
    !matches!(
        walk.heights.get(outer as usize),
        Some(Heights::Given | Heights::Logged)
    )
}

/// **Whether the call at `inner` ran under the call at `outer`**, as the
/// tree says: called by it, or by a call it made.
pub(crate) fn under(walk: &Walk, outer: CallAt, inner: CallAt) -> bool {
    if outer == inner || outer.outer != inner.outer {
        return false;
    }
    let (Some(target), Some(mut at)) = (walk.index(outer), walk.index(inner)) else {
        return false;
    };
    // Each caller ran before its call: the walk up ends.
    for _ in 0..walk.nodes.len() {
        let Some(node) = walk.nodes.get(at as usize) else {
            return false;
        };
        if node.caller == NONE {
            return false;
        }
        if node.caller == target {
            return true;
        }
        at = node.caller;
    }
    false
}

/// **The roles of `legs`**, in the order the calls ran, and the pools
/// the hops give their routes' legs.
pub(crate) fn layer(x: &In<'_>, legs: &mut [TradeLeg], used: &mut Vec<bool>) {
    let walk = x.walk;
    let route_of = |l: &TradeLeg| l.source == Source::Decoder(Kind::Aggregator);
    let program_of = |at: CallAt| {
        walk.index(at)
            .and_then(|i| x.tx.calls.get(i as usize))
            .and_then(|c| x.tx.key(c.program))
            .copied()
    };
    used.clear();
    used.resize(legs.len(), false);
    // Hops: under the outermost route call with legs of its own; under a
    // guess, after one in the instruction and matching one of its legs
    // that no earlier leg matched.
    for j in 0..legs.len() {
        let at = legs[j].leg.at;
        let known = legs
            .iter()
            .filter(|r| route_of(r) && !guessed(walk, r.leg.at.outer) && under(walk, r.leg.at, at))
            .map(|r| r.leg.at)
            .min();
        let mut route = known;
        if known.is_none() && guessed(walk, at.outer) {
            let (program, call) = (legs[j].leg.program, program_of(at));
            let (input, output) = (legs[j].leg.input.mint, legs[j].leg.output.mint);
            let matched = (0..legs.len()).find(|&h| {
                let r = &legs[h];
                let named = r.leg.program == program
                    || Some(r.leg.program) == call
                    || Some(r.leg.program) == program_of(r.leg.at);
                route_of(r)
                    && !used[h]
                    && r.leg.at.outer == at.outer
                    && r.leg.at < at
                    && named
                    && r.leg.input.mint == input
                    && r.leg.output.mint == output
            });
            if let Some(h) = matched {
                used[h] = true;
                // The outermost route before it, as with a known tree.
                route = legs
                    .iter()
                    .filter(|r| route_of(r) && r.leg.at.outer == at.outer && r.leg.at < at)
                    .map(|r| r.leg.at)
                    .min();
            }
        }
        if let Some(route) = route {
            legs[j].role = Role::Hop { route };
        }
    }
    // Restatements: read from transfers, with a leg under the call, or
    // under a decoder's leg's call.
    for j in 0..legs.len() {
        if legs[j].source != Source::Transfers || legs[j].role != Role::Trade {
            continue;
        }
        let at = legs[j].leg.at;
        let restated = legs.iter().any(|k| {
            under(walk, at, k.leg.at)
                || (k.source != Source::Transfers && under(walk, k.leg.at, at))
        });
        if restated {
            legs[j].role = Role::Restated;
        }
    }
    // Hops: each route leg takes from the first unused hop of its venue
    // and mints under its call what it does not say itself: the pool, the
    // reserves after, the mint the pool prices. A route leg that names its
    // pool takes a hop of that pool, else one that names none; one that
    // names none takes a hop that names a pool first.
    used.clear();
    used.resize(legs.len(), false);
    for h in 0..legs.len() {
        let route = &legs[h];
        if !route_of(route) || route.role != Role::Trade {
            continue;
        }
        let (at, program, pool) = (route.leg.at, route.leg.program, route.leg.pool);
        let (input, output) = (route.leg.input.mint, route.leg.output.mint);
        let hop_of = |k: usize, hop: &TradeLeg| {
            !used[k]
                && hop.role == Role::Hop { route: at }
                && hop.leg.program == program
                && hop.leg.input.mint == input
                && hop.leg.output.mint == output
                && (pool.is_none() || hop.leg.pool.is_none() || hop.leg.pool == pool)
        };
        let found = legs
            .iter()
            .enumerate()
            .position(|(k, hop)| hop_of(k, hop) && hop.leg.pool.is_some())
            .or_else(|| legs.iter().enumerate().position(|(k, hop)| hop_of(k, hop)));
        if let Some(k) = found {
            used[k] = true;
            let hop = legs[k].leg;
            let leg = &mut legs[h].leg;
            leg.pool = leg.pool.or(hop.pool);
            leg.reserves_after = leg.reserves_after.or(hop.reserves_after);
            leg.base = leg.base.or(hop.base);
        }
    }
    // Dust: a side under a thousandth of the most the trades' legs move of
    // its mint.
    for j in 0..legs.len() {
        if legs[j].source != Source::Transfers || legs[j].role != Role::Trade {
            continue;
        }
        let sides = [legs[j].leg.input, legs[j].leg.output];
        let dust = sides.into_iter().any(|side| {
            let most = legs
                .iter()
                .filter(|l| l.role == Role::Trade)
                .flat_map(|l| [l.leg.input, l.leg.output])
                .filter(|s| s.mint == side.mint)
                .map(|s| s.atoms)
                .max()
                .unwrap_or(0);
            side.atoms.saturating_mul(1_000) < most
        });
        if dust {
            legs[j].role = Role::Dust;
        }
    }
}
