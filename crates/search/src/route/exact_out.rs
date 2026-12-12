//! **Exact-out**: the least the wallet spends for an output.
//!
//! The same tiers, on the same candidates, walked from the output back
//! ([`face`]): a leg is asked what it takes for what the leg after it
//! needs ([`super::invert`]), the least first, so a route is the leg that
//! asks least into the output, then the leg that asks least for that, and
//! so on to the input. Then each route is:
//!
//! 1. **given its pinning head**: where the first leg's pool does not pin
//!    its output, the route again through the pool of that leg that asks
//!    least among those that pin ([`dad_venue::Info::pins`]): the wallet
//!    spends its quote and a margin through it, where it spends the whole
//!    cap through the other;
//! 2. **turned the right way**: each step takes what the leg was asked and
//!    delivers what the step after it needs, the last the output asked;
//! 3. **walked forwards as it is built** ([`fills`]): a route of two steps
//!    or more from its quoted input, each step an exact-in swap of what
//!    the one before paid; and every route from what its build feeds it
//!    ([`dad_tx::exact_out::ExactOutRoute::head`]): the chain fed with the
//!    cap, every step exact in, one step too; a pinned head, what the first
//!    pool takes for its pin within the cap, and the steps after it fed the
//!    pin. A route that does not fill or does not reach the output there is
//!    not served, and a pool of the pair that does not is listed as
//!    `no_depth`;
//! 4. **ranked by what the wallet spends** ([`spend`]): the rule of
//!    [`dad_tx::exact_out`], the build's own, with the first pool's
//!    [`dad_venue::Info::pins`], whether the route crosses a mint twice
//!    and whether a mint of it may withhold a transfer fee; then the
//!    quoted input, the fewer steps and the pools' texts. A route that
//!    spends its cap is served with `spends_threshold`.
//!
//! Between two hubs, a leg's pools are checked for outliers by what the
//! output costs at each one's spot rate ([`outliers`]), and a route of
//! more steps taking under a quarter of the median of the best eight is
//! dropped, as exact in drops one paying over four times it.
//!
//! A pool enters only as the tiers find it: no curve of the output is
//! tried for itself. Into wrapped SOL, the coins' curves are many, and a
//! route reaches one only through the coin it trades.

use dad_tx::exact_out::{ExactOutRoute, Head};
use dad_venue::{max_in, Address, Mode, Query, Refusal, Walk};

use super::candidates::Ends;
use super::invert;
use super::outlier::{ABOVE_BPS, MONOTONE_SLACK_BPS, OUTLIER_POOLS, TWIN_BPS};
use super::price::{walk, Priced};
use super::quote::{best_first, Path, Search};
use super::rank::{self, Candidate, Hop, Whole, PHANTOM_ROUTES, PHANTOM_TIMES, PHANTOM_TOP};
use super::{PoolRefusal, Unpriced};
use crate::market::{Market, MintId, Pinned, PoolId, RANK_AMOUNTS, TOP};

/// **Faces the walk** of an exact-out ask: from its output back (`back`),
/// or the right way. An exact-in ask is always walked the right way.
pub(super) fn face<M: Market>(search: &mut Search<'_, M>, back: bool) {
    if search.ask.mode != Mode::ExactOut || search.reverse == back {
        return;
    }
    search.reverse = back;
    search.ends = Ends {
        input: search.ends.output,
        output: search.ends.input,
    };
    search.input = if back {
        search.ask.output
    } else {
        search.ask.input
    };
}

/// **The amount whose ranks a leg walked back reads**, where its pair is
/// ranked: what the output asked of `from` costs at the spot rate of the
/// pool that ranks first for the input `to` (the ranks are of an input).
/// `amount` where the pair is not ranked, or nothing answers.
pub(super) fn rank_amount<M: Market>(
    search: &mut Search<'_, M>,
    from: MintId,
    input: Address,
    to: MintId,
    amount: u64,
) -> u64 {
    let m = search.p.m;
    let mut rows = [PoolId::default(); TOP];
    // The middle of the ladder: any rank names a pool of the pair.
    let band = (RANK_AMOUNTS.len() / 2) as u8;
    if m.top(to, from, to, band, &mut rows) == 0 {
        return amount;
    }
    let pool = rows[0];
    let Some(other) = m
        .pool(pool)
        .and_then(|pin| pin.held().pool.pair().other(&input))
    else {
        return amount;
    };
    match search
        .p
        .at_spot(pool, to, other.mint, amount, Mode::ExactOut)
    {
        Some(Ok(cost)) => cost.max(1),
        _ => amount,
    }
}

/// **The outlier checks of a leg walked back**, between two hubs: the
/// pools priced ([`Search::priced`], each with what it takes of `to` for
/// `amount`) set aside into [`Search::aside`] where
///
/// 1. what the output costs at its spot rate is over [`ABOVE_BPS`] under
///    the anchor, the least cost with a twin within [`TWIN_BPS`] over it;
/// 2. what it takes is under that cost, less the bound its pool declares,
///    by more than [`MONOTONE_SLACK_BPS`]: an honest pool never asks less
///    at size than at no size.
///
/// Read as the guard's, counted and never cut. A pool with no spot answer
/// is kept.
pub(super) fn outliers<M: Market>(search: &mut Search<'_, M>, to: MintId, amount: u64) {
    if search.priced.len() < OUTLIER_POOLS {
        return;
    }
    let capped = std::mem::replace(&mut search.p.capped, false);
    search.spots.clear();
    search.known.clear();
    for at in 0..search.priced.len() {
        let priced = search.priced[at];
        let (pool, output) = (priced.pool, search.output(&priced));
        let cost = match search.p.at_spot(pool, to, output, amount, Mode::ExactOut) {
            Some(Ok(cost)) => Some((cost, bound(search, pool, output, amount))),
            Some(Err(_)) | None => None,
        };
        search.spots.push(cost);
        search.known.extend(cost.map(|(cost, _)| cost));
    }
    search.p.capped = capped;
    search.known.sort_unstable();
    let floor = search
        .known
        .windows(2)
        .find(|w| u128::from(w[1]) * 10_000 <= u128::from(w[0]) * u128::from(10_000 + TWIN_BPS))
        .map(|w| u128::from(w[0]) * u128::from(10_000 - ABOVE_BPS) / 10_000);
    let mut at = 0;
    let spots = &*search.spots;
    let aside = &mut *search.aside;
    search.priced.retain(|at_size| {
        let spot = spots.get(at).copied().flatten();
        at += 1;
        let Some((cost, bound)) = spot else {
            return true;
        };
        let agrees = floor.is_none_or(|floor| u128::from(cost) >= floor);
        // The least a swap for the amount takes at no size.
        let least = u128::from(cost.saturating_sub(bound));
        let monotone =
            u128::from(at_size.out) * u128::from(10_000 + MONOTONE_SLACK_BPS) >= least * 10_000;
        let kept = agrees && monotone;
        if !kept {
            aside.push(at_size.pool);
        }
        kept
    });
}

/// The small-trade bound of `pool` for `amount` of its output bought with
/// `input`: the most a swap that pins it takes under its spot answer.
fn bound<M: Market>(search: &Search<'_, M>, pool: PoolId, input: Address, amount: u64) -> u64 {
    search.p.m.pool(pool).map_or(0, |pin| {
        let held = pin.held();
        held.pool.small_trade_bound(&Query {
            accounts: held.accounts,
            clock: search.p.clock,
            input,
            amount,
            mode: Mode::ExactOut,
            walk: Walk::WIDEST,
        })
    })
}

/// Whether `pool`'s venue pins its output for `input`.
fn pins<M: Market>(m: &M, pool: PoolId, input: &Address) -> bool {
    m.pool(pool).is_some_and(|pin| {
        let held = pin.held();
        held.pool.info().pins(&held.pool.pair(), input)
    })
}

/// **The routes walked back from `from` on, served the right way**, in the
/// order they are served in: each given its pinning head, turned, walked
/// forwards, ranked by spend (see the [module](self)).
pub(super) fn settle<M: Market>(search: &mut Search<'_, M>, from: usize) {
    heads(search, from);
    face(search, false);
    turn(search, from);
    forwards(search, from);
    rank_by_spend(search, from);
}

/// **The pinning heads**: for each route of two steps or more walked back
/// whose first leg (its last walked) is a pool that does not pin, the same
/// route through the pool of that leg that asks least among those that
/// pin, where there is one.
fn heads<M: Market>(search: &mut Search<'_, M>, from: usize) {
    let m = search.p.m;
    let walked = search.routes.len();
    for at in from..walked {
        let route = search.routes[at];
        let Some(&last) = route.hops.last() else {
            continue;
        };
        if route.hops.len() < 2 || pins(m, last.priced.pool, &search.output(&last.priced)) {
            continue;
        }
        let walk = walk(route.hops.len());
        let input = route.input(search.p.prices, search.input, route.hops.len() - 1);
        let best = search.leg_priced(last.from, input, last.to, last.amount_in, walk);
        // A leg between two hubs the work cut stands as it was priced.
        if !best.is_empty() {
            let prices = &*search.p.prices;
            search
                .priced
                .sort_unstable_by(|a, b| best_first(m, prices, a, b, search.reverse));
        }
        let head = search
            .priced
            .iter()
            .find(|p| p.pool != last.priced.pool && pins(m, p.pool, &search.output(p)))
            .map(|p| p.pool);
        let Some(head) = head else {
            continue;
        };
        let mut hops = Path::new();
        for hop in route.hops.iter() {
            let _ = hops.push((hop.priced.pool, hop.from, hop.to));
        }
        if let Some(place) = hops.last_mut() {
            place.0 = head;
        }
        if let Some(pinned) = search.path(&hops) {
            search.routes.push(pinned);
        }
    }
}

/// **The routes walked back, turned the right way**: the steps in their
/// order, each taking what its leg was asked and delivering what the next
/// needs.
fn turn<M: Market>(search: &mut Search<'_, M>, from: usize) {
    for route in search.routes[from..].iter_mut() {
        let mut turned = Candidate::default();
        for hop in route.hops.iter().rev() {
            let _ = turned.hops.push(Hop {
                from: hop.to,
                to: hop.from,
                amount_in: hop.priced.out,
                priced: Priced {
                    out: hop.amount_in,
                    ..hop.priced
                },
            });
        }
        *route = turned;
    }
}

/// **The routes from `from` on that fill as they are built** ([`fills`]);
/// a route of one step that does not is its pool's refusal for depth.
fn forwards<M: Market>(search: &mut Search<'_, M>, from: usize) {
    let mut kept = from;
    for at in from..search.routes.len() {
        let route = search.routes[at];
        if fills(search, &route) {
            search.routes[kept] = route;
            kept += 1;
        } else if let [hop] = &route.hops[..] {
            refused(search, hop.priced.pool);
        }
    }
    search.routes.truncate(kept);
}

/// Notes `pool`, a pool of the pair, as refusing for depth.
fn refused<M: Market>(search: &mut Search<'_, M>, pool: PoolId) {
    let Some(place) = search.seen.pair.iter().position(|&p| p == pool) else {
        return;
    };
    if search.seen.refused.iter().any(|(_, p, _)| *p == pool) {
        return;
    }
    let Some(pin) = search.p.m.pool(pool) else {
        return;
    };
    let held = pin.held();
    let refusal = PoolRefusal {
        pool: held.key,
        venue: held.venue,
        why: Unpriced::Refused(Refusal::NoDepth),
    };
    search.seen.refused.push((place, pool, refusal));
}

/// **Whether `route` fills as it is built**, at the route's walk:
///
/// - of two steps or more, its exact-in quotes from its quoted input, each
///   step fed what the one before paid, reach its output;
/// - built as the chain ([`Head::Chain`]), every step exact in from the
///   cap, one step too, fills and reaches its output;
/// - built with its first step pinned ([`Head::Pinned`]), what the first
///   pool takes for the pin is within the cap, and the steps after it fed
///   the pin reach the output;
/// - one step that pins alone ([`Head::Alone`]) is its own quote.
fn fills<M: Market>(search: &mut Search<'_, M>, route: &Candidate) -> bool {
    let walk = walk(route.hops.len());
    let target = route.out();
    let whole = said(search, route);
    let reach = |paid: Option<u64>| paid.is_some_and(|paid| paid >= target);
    if route.hops.len() >= 2 && !reach(walked(search, &whole, 0, route.amount_in(), walk)) {
        return false;
    }
    let (at, withholds) = built(search.p.m, &whole, search.ask.slippage_bps);
    match at.head(withholds) {
        Head::Alone => true,
        Head::Chain => reach(walked(search, &whole, 0, at.cap_in, walk)),
        Head::Pinned(pin) => {
            let Some(first) = whole.hops.first() else {
                return false;
            };
            let takes = invert::invert(
                &mut search.p,
                search.inversions,
                first.hop.priced.pool,
                first.hop.to,
                first.output,
                first.hop.from,
                pin,
                walk,
            );
            matches!(takes, Some(Ok(priced)) if priced.out <= at.cap_in)
                && reach(walked(search, &whole, 1, pin, walk))
        }
    }
}

/// A route turned the right way, with what its prices say.
fn said<M: Market>(search: &Search<'_, M>, route: &Candidate) -> Whole {
    route.said(search.p.prices, search.ask.input, search.ask.output)
}

/// What `route` pays from its step `step` on, fed `amount` there, each step
/// exact in at `walk`: `None` where a step does not fill.
fn walked<M: Market>(
    search: &mut Search<'_, M>,
    route: &Whole,
    step: usize,
    amount: u64,
    walk: Walk,
) -> Option<u64> {
    let mut amount = amount;
    for said in route.hops.iter().skip(step) {
        let hop = &said.hop;
        match search
            .p
            .quote(hop.priced.pool, hop.from, said.input, amount, walk)
        {
            Some(Ok(priced)) => amount = priced.out,
            Some(Err(_)) | None => return None,
        }
    }
    Some(amount)
}

/// **The route as the build reads it** ([`ExactOutRoute`]), and whether a
/// mint it moves may withhold a transfer fee: a mint that does not read
/// may.
fn built<M: Market>(m: &M, route: &Whole, slippage_bps: u32) -> (ExactOutRoute, bool) {
    let first_pins = route
        .hops
        .first()
        .is_some_and(|first| pins(m, first.hop.priced.pool, &first.input));
    let mut seen: crate::route::Fixed<MintId, 5> = crate::route::Fixed::new();
    let mut twice = false;
    for mint in route.mints() {
        twice |= seen.contains(&mint);
        let _ = seen.push(mint);
    }
    let withholds = seen.iter().any(|&mint| {
        m.mint_info(mint)
            .mint
            .map_or(true, |read| read.transfer_fee.is_some())
    });
    let quoted_in = route.amount_in();
    let at = ExactOutRoute {
        steps: route.hops.len(),
        cycle: twice,
        first_pins,
        slippage_bps,
        quoted_in,
        cap_in: max_in(quoted_in, slippage_bps),
        need: route.hops.get(1).map_or(0, |second| second.hop.amount_in),
    };
    (at, withholds)
}

/// **What the wallet spends on `route`**, as it is built
/// ([`ExactOutRoute::spend`]).
pub(super) fn spend<M: Market>(m: &M, route: &Whole, slippage_bps: u32) -> u64 {
    let (at, withholds) = built(m, route, slippage_bps);
    at.spend(withholds)
}

/// Whether `route` is built fed with the cap and spends it whole
/// ([`ExactOutRoute::spends_cap`]).
pub(super) fn spends_cap<M: Market>(m: &M, route: &Whole, slippage_bps: u32) -> bool {
    let (at, withholds) = built(m, route, slippage_bps);
    at.spends_cap(withholds)
}

/// **The routes from `from` on in the order they are served in**: the
/// least spend, then the least quoted input, the fewer steps, the pools'
/// texts; each sequence of pools once; between two hubs the phantoms
/// dropped where the routes are the first of the ask.
fn rank_by_spend<M: Market>(search: &mut Search<'_, M>, from: usize) {
    let m = search.p.m;
    let slippage = search.ask.slippage_bps;
    search.keys.clear();
    for at in from..search.routes.len() {
        let route = &search.routes[at];
        let spent = spend(m, &said(search, route), slippage);
        search.keys.push((spent, route.amount_in(), at));
    }
    let routes = &*search.routes;
    let prices = &*search.p.prices;
    search.keys.sort_unstable_by(|a, b| {
        a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then_with(|| {
            let (x, y) = (&routes[a.2], &routes[b.2]);
            x.hops.len().cmp(&y.hops.len()).then_with(|| {
                for (p, q) in x.hops.iter().zip(y.hops.iter()) {
                    let by = rank::by_text(m, prices, &p.priced, &q.priced);
                    if by != std::cmp::Ordering::Equal {
                        return by;
                    }
                }
                std::cmp::Ordering::Equal
            })
        })
    });
    search.sorted.clear();
    for &(_, _, at) in search.keys.iter() {
        let route = search.routes[at];
        let same = search.sorted.last().is_some_and(|last| {
            last.hops.len() == route.hops.len()
                && last
                    .hops
                    .iter()
                    .zip(route.hops.iter())
                    .all(|(a, b)| a.priced.pool == b.priced.pool)
        });
        if !same {
            search.sorted.push(route);
        }
    }
    search.routes.truncate(from);
    search.routes.extend(search.sorted.iter().copied());
    let Ends { input, output } = search.ends;
    let hubs = search.hub(input) && search.hub(output);
    if from == 0 && hubs && search.routes.len() >= PHANTOM_ROUTES {
        let top = PHANTOM_TOP.min(search.routes.len());
        let floor = search.routes[top / 2].amount_in() / PHANTOM_TIMES;
        search
            .routes
            .retain(|route| route.hops.len() == 1 || route.amount_in() >= floor);
    }
}

#[cfg(test)]
mod tests {
    use super::super::price::Paid;
    use super::super::quote::kit::{self, mint, pools, Kit};
    use super::super::rank::Said;
    use super::super::{Answer, Ask, NoAnswer};
    use super::*;

    use dad_testkit::curve::CurveState;
    use dad_testkit::CLOCK;

    use crate::market::memory::MemoryMarket;

    const E12: u64 = 1_000_000_000_000;

    /// An exact-out ask of `amount` of `output` for `input`.
    fn ask(input: Address, output: Address, amount: u64, steps: u8) -> Ask {
        Ask {
            mode: Mode::ExactOut,
            ..kit::ask(input, output, amount, steps)
        }
    }

    /// What `amount` of `input` pays on `pool`, exact in, at `walk`.
    fn pays(market: &MemoryMarket, pool: Address, input: Address, amount: u64, walk: Walk) -> u64 {
        let pin = market.pool(kit::pool_id(market, pool)).unwrap();
        let held = pin.held();
        held.pool
            .quote(&Query {
                accounts: held.accounts,
                clock: &CLOCK,
                input,
                amount,
                mode: Mode::ExactIn,
                walk,
            })
            .map_or(0, |quoted| quoted.amount)
    }

    /// What the output costs at `pool`'s spot rate.
    fn costs(market: &MemoryMarket, pool: Address, input: Address, amount: u64) -> u64 {
        let pin = market.pool(kit::pool_id(market, pool)).unwrap();
        let held = pin.held();
        held.pool
            .at_spot(&Query {
                accounts: held.accounts,
                clock: &CLOCK,
                input,
                amount,
                mode: Mode::ExactOut,
                walk: Walk::WIDEST,
            })
            .unwrap()
    }

    /// The steps of an answer are a chain: each takes what the one before
    /// delivered, the last the output asked.
    fn chained(answer: &Answer, amount: u64) {
        let steps = &answer.routes[0].steps;
        for pair in steps.windows(2) {
            assert_eq!(pair[0].amount_out, pair[1].amount_in, "{steps:?}");
            assert_eq!(pair[0].output, pair[1].input);
        }
        assert_eq!(steps.last().unwrap().amount_out, amount);
        assert_eq!(answer.amount_out, amount);
        assert_eq!(answer.amount_in, steps[0].amount_in);
    }

    /// **The least input that reaches the output, never under the spot
    /// bound**, one step and two. A sale on a curve (which pins no sale)
    /// and a walking pool (which pins nothing) are searched on their
    /// exact-in quotes: each step takes the least that delivers what the
    /// step after it needs, an atom less does not, and no step takes less
    /// than its output costs at its pool's spot rate. A route of two
    /// steps reaches the output walked forwards from its input.
    #[test]
    fn exact_out_takes_the_least_input_that_reaches_the_output() {
        let [s, ..] = kit::hubs();
        let (coin, x) = (mint("coin"), mint("x"));
        let mut kit = Kit::default();
        let curve = kit.curve(
            coin,
            CurveState {
                real_quote: 20_000_000_000,
                virtual_quote: 45_000_000_000,
                ..CurveState::LAUNCH
            },
        );
        let walking = kit.walk(x, s);
        let market = kit.market();
        // One step: a sale on the curve.
        let amount = 1_234_567_891;
        let one = kit::quote(&market, &ask(coin, s, amount, 1)).unwrap();
        assert_eq!(pools(&one), [curve]);
        chained(&one, amount);
        let need = one.amount_in;
        assert!(pays(&market, curve, coin, need, Walk(20)) >= amount);
        assert!(pays(&market, curve, coin, need - 1, Walk(20)) < amount);
        assert!(need >= costs(&market, curve, coin, amount));
        // Two steps: the coin through SOL into X.
        let amount = 2_000_000;
        let two = kit::quote(&market, &ask(coin, x, amount, 2)).unwrap();
        assert_eq!(pools(&two), [curve, walking]);
        chained(&two, amount);
        for (step, input) in two.routes[0].steps.iter().zip([coin, s]) {
            let pool = step.pool;
            assert_eq!(step.walk, Walk(12));
            assert!(pays(&market, pool, input, step.amount_in, step.walk) >= step.amount_out);
            assert!(pays(&market, pool, input, step.amount_in - 1, step.walk) < step.amount_out);
            assert!(step.amount_in >= costs(&market, pool, input, step.amount_out));
        }
        let mut forwards = two.amount_in;
        for (step, input) in two.routes[0].steps.iter().zip([coin, s]) {
            forwards = pays(&market, step.pool, input, forwards, step.walk);
        }
        assert!(forwards >= amount);
        // Neither route pins its first step: each spends its cap.
        assert!(one.spends_threshold && two.spends_threshold);
        assert_eq!(one.threshold, max_in(one.amount_in, 50));
    }

    /// **Exact-out is ranked by what the wallet spends.** One
    /// step: a walking pool (which pins nothing) asks a fifth of a percent
    /// less than a pool of vaults (which pins its output); fed with the
    /// cap, it spends half a percent more. Two steps: the same at the head
    /// of a route into Y. The pinning head is served, and does not spend
    /// its threshold; at no slippage the cap is the quote, and the pool
    /// that asks least is served.
    #[test]
    fn exact_out_serves_the_route_the_wallet_spends_least_through() {
        let [s, ..] = kit::hubs();
        let (x, y) = (mint("x"), mint("y"));
        let mut kit = Kit::default();
        let walking = kit.walk(x, s);
        let market = kit.market();
        let amount = 3_000_000;
        let walked = kit::quote(&market, &ask(x, s, amount, 1)).unwrap();
        assert_eq!(pools(&walked), [walking]);
        // A pool of vaults that asks 20 bps more for the same output.
        let need = walked.amount_in;
        let mut kit = kit.clone();
        let reserve_out = 1_000 * E12;
        let reserve_in = (u128::from(need) * u128::from(reserve_out) / u128::from(amount) * 9_950
            / 9_970) as u64;
        let pinning = kit.pool(x, s, [reserve_in, reserve_out], 30);
        kit.pool(s, y, [100 * E12, 100 * E12], 30);
        let market = kit.market();
        let answer = kit::quote(&market, &ask(x, s, amount, 1)).unwrap();
        assert_eq!(pools(&answer), [pinning]);
        assert!(!answer.spends_threshold);
        assert!(answer.amount_in > need, "{} {need}", answer.amount_in);
        assert!(answer.amount_in < max_in(need, 50));
        // The walking pool is ranked behind, as spending its cap.
        let mut tight = ask(x, s, amount, 1);
        tight.slippage_bps = 0;
        let answer = kit::quote(&market, &tight).unwrap();
        assert_eq!(pools(&answer), [walking]);
        // Two steps: the pinning head into Y.
        let answer = kit::quote(&market, &ask(x, y, 1_000_000, 2)).unwrap();
        assert_eq!(pools(&answer)[0], pinning);
        assert!(!answer.spends_threshold);
        let mut tight = ask(x, y, 1_000_000, 2);
        tight.slippage_bps = 0;
        assert_eq!(pools(&kit::quote(&market, &tight).unwrap())[0], walking);
    }

    /// **A sale on a curve that holds no SOL, for an exact amount of SOL,
    /// is `no_depth` whatever the work**, as the sale of an exact amount of
    /// the coin is: the coin's one pool is with SOL, the one step is never
    /// cut, and a work spent on SOL's other pools left no route unpriced.
    /// A coin with a pool into another hub as well is `work_spent` where
    /// the work cut the search: a route through it may pay.
    #[test]
    fn a_sale_on_an_empty_curve_is_no_depth_whatever_the_work() {
        let [s, u, t, ..] = kit::hubs();
        let coin = mint("coin");
        let mut kit = Kit::default();
        kit.curve(coin, CurveState::LAUNCH);
        for n in 0..50 {
            kit.pool(s, u, [E12 + n, E12], 30);
            kit.pool(s, t, [E12 + n, E12], 30);
        }
        let market = kit.market();
        let mut asked = ask(coin, s, 10_000_000, 3);
        for work in [1, 1_024] {
            asked.work = work;
            assert_eq!(
                kit::quote(&market, &asked),
                Err(NoAnswer::NoDepth),
                "work {work}"
            );
        }
        kit.pool(coin, u, [E12, E12], 30);
        let market = kit.market();
        asked.work = 1;
        assert_eq!(kit::quote(&market, &asked), Err(NoAnswer::WorkSpent));
    }

    /// **Exact-out into SOL prices the coin's own pools**, not
    /// a curve of every coin: a sale of one coin for an exact amount of
    /// SOL, among two hundred curves of other coins into SOL and among two
    /// thousand, is priced on its own curve, and spends the same work.
    #[test]
    fn exact_out_into_sol_prices_only_the_coins_own_pools() {
        let [s, u, ..] = kit::hubs();
        let coin = mint("coin");
        let state = CurveState {
            real_quote: 20_000_000_000,
            virtual_quote: 45_000_000_000,
            ..CurveState::LAUNCH
        };
        let mut spent = Vec::new();
        for curves in [200, 2_000] {
            let mut kit = Kit::default();
            let curve = kit.curve(coin, state);
            // A pool of SOL's own, so that its mint is on the chain.
            kit.pool(s, u, [E12, E12], 30);
            for n in 0..curves {
                kit.curve(mint(&format!("curve {n}")), state);
            }
            let market = kit.market();
            let answer = kit::quote(&market, &ask(coin, s, 1_000_000_000, 3)).unwrap();
            assert_eq!(pools(&answer), [curve]);
            spent.push(answer.spent);
        }
        assert_eq!(spent[0], spent[1]);
        assert!(
            spent[0].quotes <= 2 * crate::route::invert::INVERT_QUOTES,
            "{spent:?}"
        );
    }

    /// **A route that crosses a mint twice, or through a mint that
    /// withholds, spends its cap** whatever its first venue pins, as it is
    /// built.
    #[test]
    fn the_spend_holds_the_two_conditions_of_the_build() {
        let [s, ..] = kit::hubs();
        let (x, y) = (mint("x"), mint("y"));
        let mut kit = Kit::default();
        let first = kit.pool(x, s, [10 * E12, 10 * E12], 30);
        let second = kit.pool(s, y, [10 * E12, 10 * E12], 30);
        let market = kit.market();
        let answer = kit::quote(&market, &ask(x, y, 1_000_000, 2)).unwrap();
        assert_eq!(pools(&answer), [first, second]);
        assert!(!answer.spends_threshold);
        let m = &market;
        let hop = |pool: Address, from: Address, to: Address, amount_in: u64| Said {
            hop: Hop {
                from: kit::id(m, from),
                to: kit::id(m, to),
                amount_in,
                priced: Priced {
                    pool: kit::pool_id(m, pool),
                    out: 1,
                    ..Priced::default()
                },
            },
            input: from,
            output: to,
            paid: Paid::default(),
        };
        let mut route = Whole::default();
        let _ = route.hops.push(hop(first, x, s, 5_000_000));
        let _ = route.hops.push(hop(second, s, y, 4_000_000));
        assert!(!spends_cap(m, &route, 50));
        assert_eq!(spend(m, &route, 50), max_in(5_000_000, 25));
        // Back through S twice: X → S → Y → S.
        let mut twice = route;
        let _ = twice.hops.push(hop(second, y, s, 3_000_000));
        assert!(spends_cap(m, &twice, 50));
        assert_eq!(spend(m, &twice, 50), max_in(5_000_000, 50));
        let _ = NoAnswer::NoRoute;
    }

    /// **The first leg keeps the pool the wallet spends least through**:
    /// X buys Y through a coin M, the leg X to M on three pools, two
    /// walking pools that ask least and pin nothing, and a pool of vaults
    /// that asks a little more and pins its output. The tiers keep the
    /// best of the leg and its alternate, both walking; the route through
    /// the pool that pins is added and served, and spends its quote and a
    /// margin, not its cap.
    #[test]
    fn the_first_leg_keeps_the_pool_that_pins() {
        let (x, m, y) = (mint("x"), mint("m"), mint("y"));
        let mut kit = Kit::default();
        let cheap = kit.walk_with(x, m, |spec| spec.fee(1));
        kit.walk_with(x, m, |spec| spec.fee(2));
        kit.pool(m, y, [100 * E12, 100 * E12], 30);
        let market = kit.market();
        let amount = 1_000_000_000;
        let walked = kit::quote(&market, &ask(x, y, amount, 2)).unwrap();
        assert_eq!(pools(&walked)[0], cheap);
        assert!(walked.spends_threshold);
        // A pool of vaults that asks 10 bps more for the leg.
        let need = walked.routes[0].steps[1].amount_in;
        let first_in = walked.amount_in;
        let mut kit = kit.clone();
        let reserve_out = 1_000 * E12;
        let reserve_in = (u128::from(first_in) * u128::from(reserve_out) / u128::from(need) * 9_960
            / 9_970) as u64;
        let pinning = kit.pool(x, m, [reserve_in, reserve_out], 30);
        let market = kit.market();
        let answer = kit::quote(&market, &ask(x, y, amount, 2)).unwrap();
        assert_eq!(pools(&answer)[0], pinning, "{answer:?}");
        assert!(!answer.spends_threshold);
        assert!(answer.amount_in > first_in);
    }

    /// **Of the pools of a first leg that pin, the one that asks least**,
    /// whatever their order and whatever leg was priced last: two that pin,
    /// the dearer first in the fixed order, on the leg of the route served;
    /// and a route through another coin, whose first leg has none.
    #[test]
    fn the_first_leg_keeps_the_pool_that_pins_at_the_least() {
        let (x, m, n, y) = (mint("x"), mint("m"), mint("n"), mint("y"));
        let mut kit = Kit::default();
        kit.walk_with(x, m, |spec| spec.fee(1));
        kit.walk_with(x, m, |spec| spec.fee(2));
        kit.pool(m, y, [100 * E12, 100 * E12], 30);
        kit.walk_with(x, n, |spec| spec.fee(5));
        kit.pool(n, y, [10 * E12, 10 * E12], 30);
        let amount = 1_000_000_000;
        let walked = kit::quote(&kit.market(), &ask(x, y, amount, 2)).unwrap();
        let need = walked.routes[0].steps[1].amount_in;
        // Two pools of vaults that ask 10 and 20 bps more for the leg, the
        // one that asks more first in the fixed order.
        let out = 1_000 * E12;
        let at = |bps: u64| {
            (u128::from(walked.amount_in) * u128::from(out) / u128::from(need)
                * u128::from(9_970 - bps)
                / 9_970) as u64
        };
        let both = |held: [u64; 2]| {
            let mut kit = kit.clone();
            let keys = held.map(|held| kit.pool(x, m, [held, out], 30));
            (kit, keys)
        };
        let (_, keys) = both([out; 2]);
        let cheap_last = keys[0].to_string() < keys[1].to_string();
        let (dear, cheap) = (at(0), at(10));
        let held = if cheap_last {
            [dear, cheap]
        } else {
            [cheap, dear]
        };
        let (kit, keys) = both(held);
        let answer = kit::quote(&kit.market(), &ask(x, y, amount, 2)).unwrap();
        assert_eq!(pools(&answer)[0], keys[usize::from(cheap_last)]);
        assert!(!answer.spends_threshold);
    }

    /// **The first leg between two hubs, cut before all its pools were
    /// priced**, keeps the first pool that pins in the fixed order of those
    /// it priced; whole, the one that asks least. Its pools that pin are
    /// turned by their quotes, at about ten a pool.
    #[test]
    fn a_first_leg_the_work_cut_keeps_the_first_pool_that_pins() {
        let [s, u, t, ..] = kit::hubs();
        let y = mint("y");
        let mut kit = Kit::default();
        let mut refuse = vec![kit.pool(t, y, [1_000 * E12, 1_000 * E12], 4)];
        kit.pool(t, y, [1_000 * E12, 1_000 * E12], 5);
        kit.pool(u, t, [1_000 * E12, 1_000 * E12], 4);
        refuse.extend((1..4).map(|fee| kit.walk_with(s, u, |spec| spec.fee(fee))));
        let mut pin: Vec<_> = (0..10u16)
            .map(|n| kit.pool(s, u, [1_000 * E12, 1_000 * E12], 2 + 3 * (n * 7 % 10)))
            .collect();
        let least = pin[0];
        pin.sort_by_key(|key| key.to_string());
        assert_ne!(pin[0], least);
        let market = kit.lying_market();
        let build = kit::Builds { refuse };
        let first = |work: u32| {
            let mut asked = ask(s, y, 1_000_000_000, 3);
            asked.work = work;
            asked.slippage_bps = 0;
            asked.limits = crate::guard::Limits::NONE;
            let scratch = &mut super::super::Scratch::new();
            let answer = super::super::quote(&market, &build, &asked, None, scratch).unwrap();
            (pools(&answer)[0], answer.spent.cut)
        };
        assert_eq!(first(100), (pin[0], Some(super::super::Cut::Work)));
        assert_eq!(first(100_000), (least, None));
    }

    /// **A route through a mint that withholds spends its cap**, as it is
    /// built, though its first venue pins: a coin of Token-2022 that
    /// withholds one percent of each transfer, sold for Y through S.
    #[test]
    fn a_route_through_a_mint_that_withholds_spends_its_cap() {
        let [s, ..] = kit::hubs();
        let y = mint("y");
        let coin = mint("taxed");
        let mut kit = Kit::default();
        kit.chain.put(
            coin,
            dad_testkit::accounts::Mint::spl(6)
                .with_fee(100, u64::MAX)
                .account(),
        );
        let spec = dad_testkit::vaults::VaultsSpec::new(mint("taxed pool"), coin, s, [E12, E12])
            .programs(
                dad_token::address::TOKEN_2022_PROGRAM,
                dad_token::address::TOKEN_PROGRAM,
            );
        kit.vaults(spec);
        kit.pool(s, y, [10 * E12, 10 * E12], 30);
        let market = kit.market();
        let answer = kit::quote(&market, &ask(coin, y, 1_000_000, 2)).unwrap();
        assert_eq!(answer.routes[0].steps.len(), 2);
        assert!(answer.spends_threshold);
    }

    /// **Exact out, a pool between two hubs that asks far less than two
    /// that agree is set aside and listed**: what the output costs at its
    /// spot rate is half theirs.
    #[test]
    fn a_pool_between_two_hubs_far_under_two_that_agree_is_set_aside() {
        let [s, u, ..] = kit::hubs();
        let mut kit = Kit::default();
        let deep = kit.pool(s, u, [10 * E12, 10 * E12], 30);
        kit.pool(s, u, [E12, E12], 30);
        let phantom = kit.pool(s, u, [E12, 2 * E12], 30);
        let market = kit.market();
        let answer = kit::quote(&market, &ask(s, u, 1_000_000_000, 1)).unwrap();
        assert_eq!(pools(&answer), [deep]);
        assert_eq!(answer.refusals.len(), 1);
        assert_eq!(answer.refusals[0].pool, phantom);
        assert_eq!(
            answer.refusals[0].why,
            super::super::Unpriced::Refused(super::super::outlier::SET_ASIDE)
        );
    }

    /// **A route is served only where it fills as it is built.** A sale on
    /// a curve for an exact amount of SOL a little under what the curve
    /// holds: its quoted input reaches the output, but the build feeds the
    /// curve the cap, half a percent more, which asks more SOL than it
    /// holds. The route is not served, and the curve is listed as unable
    /// to fill; at no slippage the cap is the quote, and it is served.
    #[test]
    fn a_route_whose_build_does_not_fill_is_not_served() {
        let [s, ..] = kit::hubs();
        let coin = mint("coin");
        let mut kit = Kit::default();
        let curve = kit.curve(
            coin,
            CurveState {
                real_quote: 20_000_000_000,
                virtual_quote: 45_000_000_000,
                ..CurveState::LAUNCH
            },
        );
        // A pool of SOL's own, so that its mint is on the chain.
        kit.pool(s, kit::hubs()[1], [E12, E12], 30);
        let market = kit.market();
        let amount = 19_750_000_000;
        let asked = ask(coin, s, amount, 1);
        let answer = kit::quote(&market, &asked);
        assert_eq!(answer, Err(NoAnswer::NoDepth), "{answer:?}");
        let mut tight = asked;
        tight.slippage_bps = 0;
        let answer = kit::quote(&market, &tight).unwrap();
        assert_eq!(pools(&answer), [curve]);
        assert!(pays(&market, curve, coin, answer.threshold, Walk(20)) >= amount);
    }

    /// **An output deep into a pool's reserve is priced, and declined for
    /// what it moves the price**: a sale for 80 % of the SOL a curve is
    /// priced on is `impact_over_limit` at the default limits, not
    /// `no_depth`, and served where the ask accepts the impact.
    #[test]
    fn an_output_deep_into_the_reserve_is_declined_for_its_impact() {
        let [s, ..] = kit::hubs();
        let coin = mint("coin");
        let mut kit = Kit::default();
        let curve = kit.curve(
            coin,
            CurveState {
                real_quote: 44_000_000_000,
                virtual_quote: 45_000_000_000,
                ..CurveState::LAUNCH
            },
        );
        // A pool of SOL's own, so that its mint is on the chain.
        kit.pool(s, kit::hubs()[1], [E12, E12], 30);
        let market = kit.market();
        let mut asked = ask(coin, s, 36_000_000_000, 1);
        asked.slippage_bps = 0;
        match kit::quote(&market, &asked) {
            Err(NoAnswer::Declined(crate::guard::Declined::Impact { .. }, _)) => {}
            other => panic!("{other:?}"),
        }
        asked.limits.impact_bps = 10_000;
        let answer = kit::quote(&market, &asked).unwrap();
        assert_eq!(pools(&answer), [curve]);
    }

    /// **A pinned head is served only where the first pool fills its pin
    /// within the cap.** X buys Y through M, the first pool of vaults (it
    /// pins its output) holding little more M than the route needs: the
    /// pin, the need and a quarter of a percent, costs more than the
    /// quote and half a percent. The route is not served at 50 bps; at no
    /// slippage it is the chain fed its quote, and served.
    #[test]
    fn a_pinned_head_whose_pin_costs_more_than_the_cap_is_not_served() {
        let (x, m, y) = (mint("x"), mint("m"), mint("y"));
        let mut kit = Kit::default();
        let first = kit.pool(x, m, [E12, E12], 30);
        let second = kit.pool(m, y, [100 * E12, 100 * E12], 30);
        let market = kit.market();
        let mut asked = ask(x, y, 900_000_000_000, 2);
        asked.limits = crate::guard::Limits::NONE;
        assert!(kit::quote(&market, &asked).is_err());
        asked.slippage_bps = 0;
        let answer = kit::quote(&market, &asked).unwrap();
        assert_eq!(pools(&answer), [first, second]);
        assert!(answer.spends_threshold);
    }
}
