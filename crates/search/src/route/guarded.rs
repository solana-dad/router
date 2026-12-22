//! **No route is served without the guard.** Every route a search found,
//! the best first, one step or four, is held to [`guard::check`] before it
//! is served:
//!
//! ```text
//! for each route, best first:
//!   steps = each step's amounts and its venue's fee on its side, and what a
//!           mint withholds of each transfer as a step of its own (fees)
//!   refs  = own (both ways) + stopped (a stopped pool's last state in its
//!           step's place) + pair (the best route sharing no pool that
//!           carries the trade's amount)
//!   guard::check(steps, trade, refs, limits): Ok → does it build → serve
//!                                             Err → kept (at most four), the next
//! nothing passed → the best decline, its route
//! ```
//!
//! The limits are the ask's ([`Ask::limits`]); a route served only because
//! the ask raised one past [`guard::Limits::DEFAULT`], or accepted an
//! impact nothing measures, carries the flag of what it was let past, and
//! one through a mint whose pair migrates carries `migrating`
//! ([`Flags`]). The routes declined before the one served are offered
//! after it, with their measures and why ([`Answer::declined`]).

use dad_venue::{Address, Mode};

use super::exact_out;
use super::fees::{self, Steps};
use super::price::Pricer;
use super::quote::Search;
use super::rank::Candidate;
use super::references::{self, Chains, References};
use super::refusals::{self, Nothing};
use super::{Answer, Ask, Buildable, DeclinedRoute, Fixed, Flags, NoAnswer, Route, Routes, Spent};
use crate::guard::{self, Amounts, Declined, Limits, Reference};
use crate::market::{Edges, Looked, Market};

/// The routes declined an answer offers.
pub(super) const OFFERED: usize = 4;

/// **The chains of the route at `at`**, read once an ask, and whether no
/// mint it moves withholds.
fn chains_of<M: Market>(
    p: &mut Pricer<'_, M>,
    epoch: u64,
    routes: &[Candidate],
    cache: &mut [Option<(Chains, bool)>],
    (start, end): (Address, Address),
    at: usize,
) -> Option<(Chains, bool)> {
    if let Some(known) = cache.get(at).copied().flatten() {
        return Some(known);
    }
    let route = routes.get(at)?.said(p.prices, start, end);
    let proportional = fees::proportional(p.m, epoch, &route).ok()?;
    let chains = references::chains(p, &route, proportional);
    if let Some(place) = cache.get_mut(at) {
        *place = Some((chains, proportional));
    }
    Some((chains, proportional))
}

/// **The pair's price of the route at `at`**, and the place of the route
/// it is read from: the best route sharing no pool with it that carries
/// the trade's amount ([`references::pair`]), in the routes' order. Each
/// route looked at has its chains read once an ask ([`chains_of`]).
pub(super) fn pair_of<M: Market>(
    search: &mut Search<'_, M>,
    at: usize,
) -> Option<(usize, Reference)> {
    let epoch = search.p.clock.epoch;
    let ends = (search.ask.input, search.ask.output);
    let found = search.routes[at];
    for j in 0..search.routes.len() {
        if j == at || search.routes[j].shares_a_pool(search.p.prices, &found) {
            continue;
        }
        let Some((chains, proportional)) =
            chains_of(&mut search.p, epoch, search.routes, search.chains, ends, j)
        else {
            continue;
        };
        let other = search.routes[j].said(search.p.prices, ends.0, ends.1);
        if let Some(pair) = references::pair(&other, &chains, proportional) {
            return Some((j, pair));
        }
    }
    None
}

/// **The flags of a route the ask's limits let pass**: each limit it is
/// over at the defaults, and an impact nothing measured.
pub(super) fn flags(
    routes: &[&[guard::Step]],
    limits: Limits,
    measured: &guard::Measured,
) -> Flags {
    let mut flags = match measured.impact {
        Some(impact) if impact.bps > Limits::DEFAULT.impact_bps => Flags::IMPACT_OVER_LIMIT,
        None => Flags::IMPACT_UNKNOWN,
        _ => Flags::NONE,
    };
    // Only an override can have let a fee above the default pass. The
    // measured fee is not enough to tell: the limit allows rounding slack.
    if limits.fee_bps > Limits::DEFAULT.fee_bps && guard::fee_over(routes, Limits::DEFAULT.fee_bps)
    {
        flags = flags.with(Flags::FEE_OVER_LIMIT);
    }
    flags
}

/// Whether the two mints were looked for in full, and if not how.
pub(super) fn looked<M: Market>(m: &M, ask: &Ask) -> Looked {
    match (m.looked(&ask.input), m.looked(&ask.output)) {
        (Looked::Complete, Looked::Complete) => Looked::Complete,
        (Looked::Fetching, _) | (_, Looked::Fetching) => Looked::Fetching,
        _ => Looked::Unknown,
    }
}

/// **What the guard and the build say of one route.**
#[expect(
    clippy::large_enum_variant,
    reason = "a judgement is one value, with no allocation: a declined route is carried in place"
)]
pub(super) enum Judged {
    /// A mint the route moves does not read: not served, and its account
    /// asked for where it is not held.
    Unread,
    /// The guard declined it, and why: offered with its measures.
    Declined(Declined, DeclinedRoute),
    /// It passed the guard and does not build, with the build's word.
    Unbuildable(&'static str),
    /// It passed the guard and builds: its measures and flags.
    Passed {
        route: Route,
        measured: guard::Measured,
        flags: Flags,
        migrating: bool,
    },
}

/// **The route at `at` held to the guard and asked whether it builds**,
/// its guard's steps written into `steps`.
pub(super) fn judge<M: Market>(
    search: &mut Search<'_, M>,
    b: &dyn Buildable,
    at: usize,
    steps: &mut Steps,
) -> Judged {
    let ask = search.ask;
    let epoch = search.p.clock.epoch;
    let ends = (ask.input, ask.output);
    let route = search.routes[at].said(search.p.prices, ends.0, ends.1);
    let proportional = match fees::steps(search.p.m, epoch, &route, steps) {
        Ok(proportional) => proportional,
        Err(refusal) => {
            search.seen.unpriced(&super::Unpriced::Refused(refusal));
            return Judged::Unread;
        }
    };
    let own = match search.chains[at] {
        Some((chains, _)) => chains,
        None => {
            let chains = references::chains(&mut search.p, &route, proportional);
            search.chains[at] = Some((chains, proportional));
            chains
        }
    };
    let mut refs = References::new(references::NO_REFERENCE);
    refs.push(Reference::own(&[references::at_spot(
        &route,
        &own,
        proportional,
    )]));
    references::stopped(&mut search.p, &route, &mut refs);
    if let Some((_, pair)) = pair_of(search, at) {
        refs.push(pair);
    }
    let m = search.p.m;
    let migrating = route.mints().any(|mint| m.migrating(mint));
    if migrating && !references::beyond_own(&refs) {
        // A migrating pair is measured against a price outside its own
        // route, or not at all.
        refs.clear();
    }
    let trade = Amounts {
        amount_in: route.amount_in(),
        amount_out: route.out(),
    };
    let routes: [&[guard::Step]; 1] = [steps];
    let served = route.route();
    match guard::check(&routes, trade, &refs, ask.limits) {
        Err(why) => Judged::Declined(
            why,
            DeclinedRoute {
                routes: {
                    let mut routes = Fixed::new();
                    let _ = routes.push(served);
                    routes
                },
                amount_in: trade.amount_in,
                amount_out: trade.amount_out,
                fee_bps: guard::trade_fee_bps(&routes),
                why,
            },
        ),
        Ok(measured) => match b.shape(&[served], ask) {
            Err(word) => Judged::Unbuildable(word),
            Ok(_) => {
                let mut flags = flags(&routes, ask.limits, &measured);
                if migrating {
                    flags = flags.with(Flags::MIGRATING);
                }
                Judged::Passed {
                    route: served,
                    measured,
                    flags,
                    migrating,
                }
            }
        },
    }
}

/// **Why nothing was served**, and the routes the guard declined, the
/// best first, to offer after a route a later look serves.
#[derive(Debug)]
pub(super) struct Failed {
    pub(super) why: NoAnswer,
    pub(super) declined: Fixed<DeclinedRoute, OFFERED>,
    /// No route says why: the words are read from what the pools priced
    /// said ([`refusals::nothing`]), and so from which pools were priced.
    /// `why` is theirs on the whole look; a look that leaves legs out
    /// does not read them, and its `why` is no answer.
    pub(super) worded: bool,
}

/// **The first route from the one at `from` that passes the guard and
/// builds**, or why none is served. See the [module](self). The routes
/// before `from` were held to the guard by an earlier look: they are
/// prices to measure against, and `offered` is what that look declined.
#[expect(
    clippy::result_large_err,
    reason = "an answer is one value, with no allocation: a declined route is carried in place"
)]
pub(super) fn serve<M: Market>(
    search: &mut Search<'_, M>,
    b: &dyn Buildable,
    from: usize,
    offered: Fixed<DeclinedRoute, OFFERED>,
) -> Result<Answer, Failed> {
    let ask = search.ask;
    search.chains.clear();
    search.chains.resize(search.routes.len(), None);
    let mut steps = Steps::new(fees::NO_STEP);
    let mut declined = offered;
    let mut first_decline: Option<(Declined, DeclinedRoute)> = None;
    let mut unbuildable: Option<&'static str> = None;
    for at in from..search.routes.len() {
        match judge(search, b, at, &mut steps) {
            Judged::Unread => {}
            Judged::Declined(why, offered) => {
                first_decline.get_or_insert((why, offered));
                let _ = declined.push(offered);
            }
            Judged::Unbuildable(word) => {
                unbuildable.get_or_insert(word);
            }
            Judged::Passed {
                route,
                measured,
                flags,
                migrating,
            } => {
                let m = search.p.m;
                for step in route.steps.iter() {
                    m.used(step.pool_id);
                }
                let (amount_in, amount_out) =
                    (search.routes[at].amount_in(), search.routes[at].out());
                let refusals = search.seen.listed();
                return Ok(Answer {
                    routes: one(route),
                    amount_in,
                    amount_out,
                    threshold: dad_tx::quote::threshold(
                        ask.mode,
                        amount_in,
                        amount_out,
                        ask.slippage_bps,
                    ),
                    measured,
                    flags,
                    spends_threshold: ask.mode == Mode::ExactOut
                        && exact_out::spends_cap(
                            m,
                            &search.routes[at].said(search.p.prices, ask.input, ask.output),
                            ask.slippage_bps,
                        ),
                    partial: None,
                    refusals,
                    declined,
                    looked: looked(m, ask),
                    migrating,
                    context_slot: m.head(),
                    spent: Spent {
                        quotes: search.p.work.spent(),
                        cut: search.p.work.cut(),
                        memo: false,
                    },
                    deep_sample: None,
                });
            }
        }
    }
    let (why, worded) = nothing_served(search, first_decline, unbuildable);
    Err(Failed {
        why,
        declined,
        worded,
    })
}

/// **Whether the route at `at` passes the guard and builds**, served or
/// not: what a sample of a later look reads.
pub(super) fn passes<M: Market>(search: &mut Search<'_, M>, b: &dyn Buildable, at: usize) -> bool {
    search.chains.clear();
    search.chains.resize(search.routes.len(), None);
    let mut steps = Steps::new(fees::NO_STEP);
    matches!(judge(search, b, at, &mut steps), Judged::Passed { .. })
}

/// **Whether the one step is every route there is**: one end of the ask
/// has pools, and each of them with the other end. The one step is never
/// cut (the search's first tier), so a work spent on longer routes left nothing
/// unpriced, and what the pair's pools said is the answer: a coin whose
/// only pool is a curve with no SOL in it is `no_depth`, not
/// `work_spent`, sold for an exact amount of SOL as for an exact amount
/// of itself. A hub's or a busy mint's pools are not listed, and say
/// nothing here.
fn one_step_is_all<M: Market>(search: &Search<'_, M>) -> bool {
    let (a, b) = (search.ends.input, search.ends.output);
    let mut edges = Edges::new();
    [(a, b), (b, a)].into_iter().any(|(end, other)| {
        edges.clear();
        search.p.m.edges(end, &mut edges) > 0 && edges.iter().all(|e| e.other == other)
    })
}

/// Why nothing was served, where routes were held to the guard and none
/// passed, or none was priced; and whether it is for what the pools
/// priced said to word ([`Failed::worded`]).
fn nothing_served<M: Market>(
    search: &mut Search<'_, M>,
    first_decline: Option<(Declined, DeclinedRoute)>,
    unbuildable: Option<&'static str>,
) -> (NoAnswer, bool) {
    let ask = search.ask;
    if search.p.work.cut().is_some() && !one_step_is_all(search) {
        return (NoAnswer::WorkSpent, false);
    }
    // Routes priced and none passed, where the pair's only market is its
    // own pools, each dust: how little it holds, rather than what the
    // guard said of a trade it cannot carry.
    let ends = search.ends;
    let direct_only = search.routes.iter().all(|route| route.hops.len() == 1);
    if !search.routes.is_empty() && direct_only {
        let input = (ends.input, ask.input);
        let output = (ends.output, ask.output);
        if let Some(dust) = refusals::dust(search.p.m, &search.seen.pair, input, output) {
            return (NoAnswer::LowLiquidity(dust), false);
        }
    }
    if let Some((why, route)) = first_decline {
        return (NoAnswer::Declined(why, route), false);
    }
    if let Some(word) = unbuildable {
        return (NoAnswer::Unbuildable(word), false);
    }
    if !search.whole {
        // The words are the whole look's to read: reading them here
        // would spend spot answers that look does not spend before its
        // four steps ([`refusals::nothing`]).
        return (NoAnswer::NoRoute, true);
    }
    let what = Nothing {
        input: (ends.input, ask.input),
        output: (ends.output, ask.output),
        amount: ask.amount,
        seen: search.seen,
    };
    (refusals::nothing(&mut search.p, what), true)
}

/// One route, as an answer's list of routes.
pub(super) fn one(route: Route) -> Routes {
    let mut routes = Routes::new();
    let _ = routes.push(route);
    routes
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use dad_testkit::vaults::VaultsSpec;

    use super::super::quote::kit::{self, ask, mint, pools, Kit};
    use super::*;
    use crate::guard::Against;

    const E12: u64 = 1_000_000_000_000;

    /// **A pool that keeps seventy percent is declined**, in a
    /// route of one step as of two, for its fee; served where the ask
    /// raises the fee limit, and flagged so.
    #[test]
    fn a_pool_that_keeps_seventy_percent_is_declined_and_flagged_when_let_pass() {
        let [s, u, ..] = kit::hubs();
        let (c, d) = (mint("c"), mint("d"));
        let mut kit = Kit::default();
        let dear = kit.pool(c, s, [E12, E12], 7_000);
        kit.pool(d, u, [E12, E12], 7_000);
        kit.pool(u, s, [10 * E12, 10 * E12], 30);
        let market = kit.market();
        for (input, steps) in [(c, 1), (d, 2)] {
            let asked = ask(input, s, 1_000_000_000, steps);
            match kit::quote(&market, &asked) {
                Err(NoAnswer::Declined(Declined::Fee { bps, limit, .. }, route)) => {
                    assert!((6_990..=7_010).contains(&bps), "{bps}");
                    assert_eq!(limit, 1_000);
                    assert_eq!(route.routes[0].steps.len(), usize::from(steps));
                }
                other => panic!("{input}: {other:?}"),
            }
        }
        let mut raised = ask(c, s, 1_000_000_000, 1);
        raised.limits.fee_bps = 10_000;
        let answer = kit::quote(&market, &raised).unwrap();
        assert_eq!(pools(&answer), [dear]);
        assert!(
            answer.flags.has(Flags::FEE_OVER_LIMIT),
            "{:?}",
            answer.flags
        );
        assert!(!answer.flags.has(Flags::IMPACT_OVER_LIMIT));
        assert!(answer.measured.fee_bps >= 6_990);
    }

    /// **A declined route is offered after the next that passes.** The
    /// pool that keeps seventy percent pays more than the honest pool,
    /// which prices the coin at a quarter: the honest one is served,
    /// measured against the other's price too, and the dear one offered
    /// after it with why.
    #[test]
    fn a_declined_route_is_offered_after_the_next_that_passes() {
        let [s, ..] = kit::hubs();
        let c = mint("c");
        let mut kit = Kit::default();
        let dear = kit.pool(c, s, [E12, E12], 7_000);
        let honest = kit.pool(c, s, [E12, E12 / 4], 30);
        let market = kit.market();
        let mut asked = ask(c, s, 1_000_000_000, 1);
        asked.limits = kit::HALF;
        let answer = kit::quote(&market, &asked).unwrap();
        assert_eq!(pools(&answer), [honest]);
        // Its impact is over the default limit, which the ask raised: a
        // build acknowledges it.
        assert_eq!(answer.flags, Flags::IMPACT_OVER_LIMIT, "{:?}", answer.flags);
        assert_eq!(answer.declined.len(), 1);
        let offered = answer.declined[0];
        assert_eq!(offered.routes[0].steps[0].pool, dear);
        assert!(offered.amount_out > answer.amount_out);
        assert!(
            matches!(offered.why, Declined::Fee { .. }),
            "{:?}",
            offered.why
        );
        assert!(offered.fee_bps >= 6_990);
        // Measured against the dear pool's price too, under which it pays.
        let impact = answer.measured.impact.unwrap();
        assert_eq!(impact.against, Against::Pair);
        assert!((1_600..=1_800).contains(&impact.bps), "{impact:?}");
    }

    /// **The impact against a stopped pool's last state and
    /// against another route**, not the route's own price alone. A pool
    /// that prices the coin at a tenth, at any size, reads no impact
    /// against itself.
    #[test]
    fn a_pool_bad_at_every_size_is_measured_against_the_stopped_state_and_another_route() {
        let [s, u, ..] = kit::hubs();
        let c = mint("c");
        let open = VaultsSpec::new(mint("stopping pool"), c, s, [E12, E12]);
        let mut kit = Kit::default();
        kit.vaults(open);
        let tenth = kit.pool(c, s, [E12, E12 / 10], 30);
        let mut market = kit.market();
        let stopping = kit::pool_id(&market, open.key);
        market.keep_stopped(stopping);
        let mut chain = kit.chain.clone();
        open.stopped(true).put(&mut chain);
        market.set_accounts(Arc::new(chain));
        let asked = ask(c, s, 1_000_000_000, 2);
        match kit::quote(&market, &asked) {
            Err(NoAnswer::Declined(Declined::Impact { bps, against, .. }, route)) => {
                assert_eq!(against, Against::Stopped);
                assert!(bps > 8_900, "{bps}");
                assert_eq!(route.routes[0].steps[0].pool, tenth);
            }
            other => panic!("{other:?}"),
        }

        // The stopped pair is the second step's: a coin buys C through S,
        // on a pool that prices C ten times over the stopped one.
        let a = mint("a");
        let mut kit = Kit::default();
        kit.pool(a, s, [10 * E12, 10 * E12], 30);
        kit.vaults(open);
        let dear = kit.pool(c, s, [E12, 10 * E12], 30);
        let mut market = kit.market();
        market.keep_stopped(kit::pool_id(&market, open.key));
        let mut chain = kit.chain.clone();
        open.stopped(true).put(&mut chain);
        market.set_accounts(Arc::new(chain));
        match kit::quote(&market, &ask(a, c, 100_000_000, 2)) {
            Err(NoAnswer::Declined(Declined::Impact { bps, against, .. }, route)) => {
                assert_eq!(against, Against::Stopped);
                assert!(bps > 8_900, "{bps}");
                assert_eq!(route.routes[0].steps[1].pool, dear);
            }
            other => panic!("{other:?}"),
        }

        // No stopped pool; a route through U at the coin's price, which
        // keeps fifteen percent and is declined for it: the pool at a tenth
        // is measured against it.
        let mut kit = Kit::default();
        kit.pool(c, s, [E12, E12 / 10], 30);
        kit.pool(c, u, [E12, E12], 1_500);
        kit.pool(u, s, [10 * E12, 10 * E12], 30);
        let market = kit.market();
        match kit::quote(&market, &asked) {
            Err(NoAnswer::Declined(Declined::Fee { .. }, route)) => {
                assert_eq!(route.routes[0].steps.len(), 2);
            }
            other => panic!("{other:?}"),
        }
        // With the fee let pass, the route through U is served, and the
        // pool at a tenth is not.
        let mut raised = asked;
        raised.limits.fee_bps = 2_000;
        let answer = kit::quote(&market, &raised).unwrap();
        assert_eq!(answer.routes[0].steps.len(), 2);
    }

    /// **A pair that migrates says so**, with no stopped state
    /// held: measured against its own route alone it is not measured, and
    /// declined unless the ask accepts that; accepted, it is served and
    /// flagged `migrating`. Against another route it is measured, and
    /// still flagged.
    #[test]
    fn a_migrating_pair_is_said_and_measured_outside_its_own_route() {
        let [s, u, ..] = kit::hubs();
        let c = mint("c");
        let mut kit = Kit::default();
        let direct = kit.pool(c, s, [E12, E12], 30);
        let mut market = kit.market();
        market.set_migrating(kit::id(&market, c), true);
        let asked = ask(c, s, 1_000_000_000, 2);
        assert!(matches!(
            kit::quote(&market, &asked),
            Err(NoAnswer::Declined(Declined::ImpactUnknown, _))
        ));
        let mut accepting = asked;
        accepting.limits.unknown_impact = true;
        let answer = kit::quote(&market, &accepting).unwrap();
        assert_eq!(pools(&answer), [direct]);
        assert!(answer.migrating);
        assert!(answer.flags.has(Flags::MIGRATING) && answer.flags.has(Flags::IMPACT_UNKNOWN));

        // Another route of the pair, through U: measured, served, flagged.
        let mut kit = kit.clone();
        kit.pool(c, u, [E12, E12], 30);
        kit.pool(u, s, [10 * E12, 10 * E12], 30);
        let mut market = kit.market();
        market.set_migrating(kit::id(&market, c), true);
        let answer = kit::quote(&market, &asked).unwrap();
        assert_eq!(pools(&answer), [direct]);
        assert!(answer.migrating && answer.flags.has(Flags::MIGRATING));
        assert!(!answer.flags.has(Flags::IMPACT_UNKNOWN));
        assert!(answer.measured.impact.is_some());
    }

    /// **The pair's price is a route that shares no pool with the one
    /// measured.** The route through U's deep pool to S shares its first
    /// pool with the route through a thin pool priced ten times higher;
    /// against that one's price it would read a loss of nine tenths. It
    /// has no route sharing no pool, and is served.
    #[test]
    fn the_pair_price_is_never_a_route_sharing_a_pool() {
        let [s, u, ..] = kit::hubs();
        let c = mint("c");
        let mut kit = Kit::default();
        let first = kit.pool(c, u, [10 * E12, 10 * E12], 30);
        let deep = kit.pool(u, s, [10 * E12, 10 * E12], 30);
        kit.pool(u, s, [1_000_000, 10_000_000], 30);
        let market = kit.market();
        let answer = kit::quote(&market, &ask(c, s, 1_000_000_000, 2)).unwrap();
        assert_eq!(pools(&answer), [first, deep]);
        assert_eq!(
            answer.measured.impact.map(|i| i.against),
            Some(Against::Own)
        );
    }

    /// **A pool too small for the trade is not the pair's price.** A coin
    /// with a deep pool and a thin one that prices it four times cheaper:
    /// the thin pool's own impact at the trade's amount is past the limit,
    /// so its spot price is not what the pair trades at for that size. The
    /// deep route is measured against its own price and served (a pool that
    /// carries the trade stays the pair's price:
    /// `a_declined_route_is_offered_after_the_next_that_passes`).
    #[test]
    fn a_pool_too_small_for_the_trade_is_not_the_pair_price() {
        let [s, ..] = kit::hubs();
        let c = mint("c");
        let mut kit = Kit::default();
        let deep = kit.pool(c, s, [E12, E12], 30);
        kit.pool(c, s, [4_000_000, 1_000_000], 30);
        let market = kit.market();
        let answer = kit::quote(&market, &ask(s, c, 1_000_000_000, 1)).unwrap();
        assert_eq!(pools(&answer), [deep]);
        assert_eq!(
            answer.measured.impact.map(|i| i.against),
            Some(Against::Own)
        );
    }
}
