//! **A route the caller pins, held to the guard on the market's states**
//! ([`judge`]): the route a client sends back to be built, or a ticket's,
//! which the search did not find for this request.
//!
//! What a client sends back carries words it can edit: an amount, a fee
//! taken out, a flag left off. None of them is read here. The route's
//! pools are priced again by their own modules, on the states the market
//! pins, forward from what the route takes, as the program runs it: each
//! step fed what the step before it paid. The trade is what that pays, and
//! each step's fee is what its module says it keeps; the guard measures
//! them as a search does ([`super::guarded`]): the same steps
//! ([`super::fees`]), against the route's own price before it moves its
//! pools, against **the pair's price** and against the last price of a
//! pool of its pairs that stopped ([`super::references`]). The pair's
//! price is the one a search of the trade would have measured it
//! against: the pair is searched at the trade's input, exact in, up to
//! three steps, on every venue ([`super::quote::priced`]), and the best
//! route it prices that shares no pool with the pinned ones is read at
//! its spot price. So a route a quote flagged against the pair is flagged
//! again when it is sent back. A route through a mint whose pair migrates
//! is measured against a price outside its own pools, or not at all.
//!
//! What a search does beside the guard is not done here: a pinned route
//! through a pool the outlier checks of a hub leg would set aside is
//! still judged, as its client sent it.
//!
//! The answer is the trade's measures and the flags a build must
//! acknowledge ([`Flags`]), as a search would have flagged it; or what
//! declines it under the caller's limits, with its route; or the pool it
//! could not price, and why.

use dad_venue::{Address, Mode, Refusal};

use super::fees::{self, Steps, NO_STEP};
use super::guarded;
use super::price::{Pricer, Prices};
use super::rank::{Hop, Said, Whole};
use super::references::{self, References};
use super::work::Work;
use super::{
    Ask, DeclinedRoute, Fixed, Flags, PoolRefusal, Route, Routes, Scratch, Unpriced, VenueSet,
    ROUTES_MOST,
};
use crate::guard::{self, Amounts, Limits, Reference};
use crate::market::{Market, Pinned, Reading};

/// **What the guard says of a pinned trade it lets pass.**
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judged {
    /// The routes as priced now: each step's amounts, fee and state slot
    /// on the state the market pins. A route's input is what was pinned.
    pub routes: Routes,
    /// What the routes take and pay together, as priced now.
    pub amount_in: u64,
    pub amount_out: u64,
    pub measured: guard::Measured,
    /// The flags a build must acknowledge: each limit the trade is over at
    /// [`Limits::DEFAULT`], an impact nothing measured, a pair that
    /// migrates.
    pub flags: Flags,
    pub migrating: bool,
}

/// **Why a pinned trade is not let pass.**
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unjudged {
    /// No route, more than [`ROUTES_MOST`], a route of no step or of more than four,
    /// or a step that does not take what the one before it pays.
    NotARoute,
    /// The market does not hold this pool under the number the step
    /// names, or does not know this mint.
    Missing(Address),
    /// A pool did not price at what the route feeds it.
    Refused(PoolRefusal),
    /// The market holds no clock: nothing is priced without one.
    NoClock,
    /// The guard declines the trade under the caller's limits.
    Declined(guard::Declined, Box<DeclinedRoute>),
}

/// **`routes` (one, or the two of a split) priced again on `m` and held
/// to the guard under `limits`.** Each step names its pool by its number
/// on `m` and its address ([`super::Step::pool_id`], [`super::Step::pool`]),
/// the mint it takes and the one it pays, and the walk it is built with;
/// a route's first step names what the route takes. The other amounts,
/// and the fees, are not read: the pools are priced again forward from
/// that input, as the program runs the route, and the trade is measured
/// against its own pools' price before it moves them, the pair's price
/// (the best route a search of the pair at that input prices that shares
/// no pool with the trade, searched in `s`), and the last price of a pool
/// of its pairs that stopped. A route through a mint whose pair migrates
/// is measured against a price outside its own pools, or not at all, and
/// is flagged `migrating`. The steps' numbers are read within one ask: a
/// caller that found them on `m` holds its [`Reading`] from then to the
/// answer.
pub fn judge<M: Market>(
    m: &M,
    routes: &[Route],
    limits: Limits,
    s: &mut Scratch,
) -> Result<Judged, Unjudged> {
    let _reading = Reading::new(m);
    if routes.is_empty() || routes.len() > ROUTES_MOST {
        return Err(Unjudged::NotARoute);
    }
    let mut prices = std::mem::take(&mut s.pinned_prices);
    prices.clear();
    // The guard's lists in place, as many as the routes: two for a route
    // alone or two, four for a larger split.
    let answer = if routes.len() <= 2 {
        judge_with::<M, 2>(m, routes, limits, s, &mut prices)
    } else {
        judge_with::<M, ROUTES_MOST>(m, routes, limits, s, &mut prices)
    };
    s.pinned_prices = prices;
    answer
}

fn judge_with<M: Market, const N: usize>(
    m: &M,
    routes: &[Route],
    limits: Limits,
    s: &mut Scratch,
    prices: &mut Prices,
) -> Result<Judged, Unjudged> {
    let clock = m.clock().ok_or(Unjudged::NoClock)?;
    // Every pool of a pinned route is priced: the work is counted, never
    // cut.
    let mut work = Work::new(&Ask {
        input: Address::default(),
        output: Address::default(),
        amount: 0,
        mode: Mode::ExactIn,
        slippage_bps: 0,
        max_steps: 4,
        venues: VenueSet::ALL,
        split: false,
        deposit: None,
        reserve_keys: 0,
        limits,
        work: u32::MAX,
        until: None,
        sample_deep: false,
    });
    let mut p = Pricer {
        m,
        clock: &clock,
        prices,
        work: &mut work,
        capped: false,
        role: super::ahead::Role::Alone,
    };
    let mut priced: Fixed<(Whole, u16), N> = Fixed::new();
    for route in routes {
        let candidate = forward(&mut p, route)?;
        let _ = priced.push((candidate, route.share_bps));
    }
    let epoch = clock.epoch;
    let mut steps = [Steps::new(NO_STEP); N];
    let mut chains = [references::Chains::default(); N];
    let mut proportional = [true; N];
    for (at, (candidate, _)) in priced.iter().enumerate() {
        proportional[at] = fees::steps(m, epoch, candidate, &mut steps[at]).map_err(|why| {
            Unjudged::Refused(PoolRefusal {
                pool: candidate
                    .hops
                    .first()
                    .map(|h| h.paid.key)
                    .unwrap_or_default(),
                venue: candidate
                    .hops
                    .first()
                    .map(|h| h.paid.venue)
                    .unwrap_or_default(),
                why: Unpriced::Refused(why),
            })
        })?;
        chains[at] = references::chains(&mut p, candidate, proportional[at]);
    }
    let spot = |at: usize| references::at_spot(&priced[at].0, &chains[at], proportional[at]);
    let own = match priced.len() {
        1 => Reference::own(&[spot(0)]),
        2 => Reference::own(&[spot(0), spot(1)]),
        3 => Reference::own(&[spot(0), spot(1), spot(2)]),
        _ => Reference::own(&[spot(0), spot(1), spot(2), spot(3)]),
    };
    let mut refs = References::new(references::NO_REFERENCE);
    refs.push(own);
    if let Some(pair) = pair(&mut p, &priced, s) {
        refs.push(pair);
    }
    for (candidate, _) in priced.iter() {
        references::stopped(&mut p, candidate, &mut refs);
    }
    let migrating = priced
        .iter()
        .any(|(candidate, _)| candidate.mints().any(|mint| m.migrating(mint)));
    if migrating && !references::beyond_own(&refs) {
        refs.clear();
    }
    let trade = Amounts {
        amount_in: priced
            .iter()
            .fold(0u64, |sum, (c, _)| sum.saturating_add(c.amount_in())),
        amount_out: priced
            .iter()
            .fold(0u64, |sum, (c, _)| sum.saturating_add(c.out())),
    };
    let mut guarded: [&[guard::Step]; N] = [&[]; N];
    for (place, steps) in guarded.iter_mut().zip(steps.iter()) {
        *place = steps;
    }
    let guarded = &guarded[..priced.len()];
    let mut served = Routes::new();
    for (candidate, share) in priced.iter() {
        let mut route = candidate.route();
        route.share_bps = *share;
        let _ = served.push(route);
    }
    match guard::check(guarded, trade, &refs, limits) {
        Err(why) => Err(Unjudged::Declined(
            why,
            Box::new(DeclinedRoute {
                routes: {
                    let mut first_two = Fixed::new();
                    for route in served.iter().take(2) {
                        let _ = first_two.push(*route);
                    }
                    first_two
                },
                amount_in: trade.amount_in,
                amount_out: trade.amount_out,
                fee_bps: guard::trade_fee_bps(guarded),
                why,
            }),
        )),
        Ok(measured) => {
            let mut flags = guarded::flags(guarded, limits, &measured);
            if migrating {
                flags = flags.with(Flags::MIGRATING);
            }
            Ok(Judged {
                routes: served,
                amount_in: trade.amount_in,
                amount_out: trade.amount_out,
                measured,
                flags,
                migrating,
            })
        }
    }
}

/// **The pair's price for the pinned trade**: the best route a search of
/// its ends at its input prices that shares no pool with it and carries
/// that amount, at that route's spot price, as a search measures a route
/// it serves ([`references::pair`]).
fn pair<M: Market>(
    p: &mut Pricer<'_, M>,
    priced: &[(Whole, u16)],
    s: &mut Scratch,
) -> Option<Reference> {
    let first = priced.first()?.0.hops.first()?;
    let last = priced.first()?.0.hops.last()?;
    let amount = priced
        .iter()
        .fold(0u64, |sum, (c, _)| sum.saturating_add(c.amount_in()));
    let ask = Ask {
        input: first.input,
        output: last.output,
        amount,
        mode: Mode::ExactIn,
        slippage_bps: 0,
        max_steps: PAIR_STEPS,
        venues: VenueSet::ALL,
        split: false,
        deposit: None,
        reserve_keys: 0,
        limits: Limits::NONE,
        work: PAIR_WORK,
        until: None,
        sample_deep: false,
    };
    if !super::quote::priced(p.m, &ask, s) {
        return None;
    }
    s.routes
        .iter()
        .filter(|route| {
            !priced
                .iter()
                .any(|(pinned, _)| pinned.shares_a_pool(&s.prices, route))
        })
        .find_map(|route| {
            let other = route.said(&s.prices, ask.input, ask.output);
            let proportional = fees::proportional(p.m, p.clock.epoch, &other).ok()?;
            let chains = references::chains(p, &other, proportional);
            references::pair(&other, &chains, proportional)
        })
}

/// The most steps the pair's search looks at: a search's shallow tiers.
const PAIR_STEPS: u8 = 3;

/// The pool quotes the pair's search may spend: a router's.
const PAIR_WORK: u32 = 1_024;

/// **One route priced forward** from what its first step takes: each
/// pool by its number, which must still be the pool the step names.
fn forward<M: Market>(p: &mut Pricer<'_, M>, route: &Route) -> Result<Whole, Unjudged> {
    let steps = &route.steps;
    if steps.is_empty() || steps.len() > 4 {
        return Err(Unjudged::NotARoute);
    }
    let mut amount = steps.first().map_or(0, |step| step.amount_in);
    let mut candidate = Whole::default();
    for (at, step) in steps.iter().enumerate() {
        if at > 0 && steps[at - 1].output != step.input {
            return Err(Unjudged::NotARoute);
        }
        let m = p.m;
        let held = m
            .pool(step.pool_id)
            .is_some_and(|pin| pin.held().key == step.pool);
        if !held {
            return Err(Unjudged::Missing(step.pool));
        }
        let from = m.mint(&step.input).ok_or(Unjudged::Missing(step.input))?;
        let to = m.mint(&step.output).ok_or(Unjudged::Missing(step.output))?;
        let priced = match p.quote(step.pool_id, from, step.input, amount, step.walk) {
            Some(Ok(priced)) => priced,
            Some(Err(why)) => return Err(refused(step, p.prices.why(why).clone())),
            None => return Err(refused(step, Unpriced::Refused(UNCOUNTED))),
        };
        let paid = *p.prices.paid(&priced);
        if paid.output != step.output {
            return Err(refused(step, Unpriced::Refused(Refusal::NotThePool)));
        }
        let _ = candidate.hops.push(Said {
            hop: Hop {
                from,
                to,
                amount_in: amount,
                priced,
            },
            input: step.input,
            output: paid.output,
            paid,
        });
        amount = priced.out;
    }
    Ok(candidate)
}

/// A pricing the work did not allow, which an uncapped count never is.
const UNCOUNTED: Refusal = Refusal::Degenerate("the pool was not priced");

fn refused(step: &super::Step, why: Unpriced) -> Unjudged {
    Unjudged::Refused(PoolRefusal {
        pool: step.pool,
        venue: step.venue,
        why,
    })
}
