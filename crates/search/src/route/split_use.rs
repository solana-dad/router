//! **A split**: the amount over several routes, where that pays more than
//! the route served, or where no route is served.
//!
//! Looked for after a route is served, and only where the ask allows it
//! ([`Ask::split`](super::Ask::split)), is exact in, is no cycle, and the
//! route served moves a price by at least [`SPLIT_IMPACT_BPS`]: the
//! guard's largest impact, which the route served already measured, or
//! where nothing measured one, the route against its own spot price. Under
//! it the route drains nothing another route would spare, and the search
//! spends nothing more.
//!
//! - **The candidates**, at most [`SPLIT_ROUTES`]: the routes priced at the
//!   whole amount, the best first, leaving room for each pool of the pair
//!   alone, up to half the places, whether it filled the whole amount or
//!   not (a pool that refuses past an amount is a split's natural
//!   partner, and the routes found at the whole amount through one middle
//!   are many). Where the route served moves its price by
//!   [`HUB_IMPACT_BPS`] or more, beside them the route through each hub
//!   (at most [`HUBS_MOST`]) on the best pool of each leg for a share of
//!   the amount ([`HUB_SHARE`]), priced on an allowance of its own
//!   ([`HUB_WORK`]): a route of two steps that refuses the whole amount,
//!   or pays less for it than another, may pay best for a part of it. A
//!   route of three steps is no candidate. A pair whose routes found do
//!   not go together, or whose bound ([`crate::split::may_pay`]) cannot
//!   pay the least gain, costs the look nothing more.
//! - **Where no route is served** ([`instead`]): no route found fills the
//!   whole amount, or the guard declined each. Where the ask allows a
//!   split and the pair has a pool, the same look is made, the routes
//!   through the hubs with it, beside no route: a split that passes is
//!   served, and otherwise the search says why it served none, as before.
//! - **The routes that may go together**: no pool in common, at most
//!   [`SPLIT_STEPS`] steps for any two, and none crosses a pool whose
//!   wrapped-SOL side is native SOL (the wallet's lamports, which the
//!   other routes' wrapped account would share).
//! - **The division**: [`crate::split::search`], at most [`ROUTES_MOST`]
//!   routes, each priced on its amount by its pools' own modules, every
//!   step at the walk of a route of several ([`walk`]), never an estimate.
//!   The amounts are priced while the ask's work lasts, with an allowance
//!   of the look's own ([`SPLIT_WORK`]) beside what the search spent; what
//!   the split's look spent is in the answer's ([`Spent`]), served or not. Where the
//!   program takes a fee from the deposit ([`Ask::deposit`](super::Ask::deposit)),
//!   the deposit is divided, and each route is priced on its share less
//!   the fee the program takes of that share.
//! - **The split found**: its routes priced at their amounts; their legs,
//!   built for a made-up wallet each, write no account in common, so the
//!   routes write none but the wallet's; held to the guard as one trade,
//!   at the ask's limits: the fees of all, the impact against the price of
//!   all before the trade moves them and against each route with the last
//!   state of a pool of its pairs that stopped; asked whether they build
//!   as one `swap` instruction each. Where it does not build, each of its
//!   routes is asked alone: those that build on no transaction alone (a
//!   venue the `swap` program's config has no row for) are left out, and
//!   where every one builds alone and not all together (the wire's
//!   limit), the search is made again with a route fewer at the most.
//!   Where it does not pass otherwise, the search is made again without
//!   the route that took least. [`TRIES`] divisions at the most. What
//!   passes is served, each route with its share ([`Route::share_bps`]).

use dad_token::address::WRAPPED_SOL_MINT;
use dad_venue::{Address, LegReq, Mode};

use super::fees::{self, Steps};
use super::guarded::{self, OFFERED};
use super::price::walk;
use super::quote::{Path, Search};
use super::rank::{Candidate, Said, Whole};
use super::references::{self, Chains, References};
use super::ROUTES_MOST;
use super::{
    Answer, Ask, Buildable, DeclinedRoute, Fixed, Flags, NoAnswer, PoolRefusal, Route, Routes,
    Spent,
};
use crate::guard::{self, Amounts, Reference};
use crate::market::{Looked, Market, MintId, Pinned, PoolId, RANKED};
use crate::split::{self as share, Split};

/// The least impact of the route served, in bps, for a split to be looked
/// for: one, any the guard can tell from none.
pub const SPLIT_IMPACT_BPS: u16 = 1;

/// The most routes a split is looked for among.
pub const SPLIT_ROUTES: usize = 24;

/// **The work a split's look has of its own** ([`super::work`]): a probe
/// of each candidate, each division's prices and its routes priced again,
/// [`TRIES`] times, and one search of a pair where routes are not smooth
/// ([`share::PAIR_PRICES`]). A search that spent the cap on its routes (a
/// pair of many pools, its middles walked) still looks for a split: that
/// look found nothing priced and answered one route.
pub const SPLIT_WORK: u32 =
    (SPLIT_ROUTES + TRIES * (share::PRICES_MOST + ROUTES_MOST) + share::PAIR_PRICES) as u32;

/// The most steps two routes of a split take together.
pub const SPLIT_STEPS: usize = 3;

/// **The share of the amount the routes through the hubs are looked for
/// at** ([`HUB_IMPACT_BPS`]): an eighth. A route of two steps that
/// refuses the whole amount, or pays less for it than another, may pay
/// best for a part of it. (Measured on a router's snapshot: of a quarter
/// and an eighth, an eighth found the partners of the most splits.)
pub const HUB_SHARE: u64 = 8;

/// **The impact of the route served, in bps, from which the routes through
/// the hubs are looked for at a share of the amount**: ten. Under it, a
/// route of two steps, which pays two pools' fees, pays less than what the
/// route served gives up for a share.
pub const HUB_IMPACT_BPS: u16 = 10;

/// **The work of the look through the hubs** of its own: the two legs
/// through each hub, each priced as a search prices a leg, the ranked
/// pools of its pair.
pub const HUB_WORK: u32 = (2 * HUBS_MOST * RANKED) as u32;

/// The hubs a split's look goes through at the most.
pub const HUBS_MOST: usize = 5;

/// The divisions a split's look tries at the most: each after one that
/// does not pass leaves out a route that builds on no transaction alone,
/// takes a route fewer, or leaves out the route that took least.
const TRIES: usize = 6;

/// **Why a split found was not served.**
enum Lost {
    /// Some of its routes build on no transaction alone (a venue the
    /// `swap` program's config has no row for): those, by their place
    /// among the candidates.
    Alone(Vec<usize>),
    /// Every route builds alone, not all together (the wire's limit).
    Together,
    /// Anything else: its prices, its legs, the guard.
    Other,
}

/// The made-up wallets, one a route, whose accounts are told apart.
const WALLETS: [Address; ROUTES_MOST] = [
    Address::new_from_array([0x5a; 32]),
    Address::new_from_array([0xa5; 32]),
    Address::new_from_array([0x3c; 32]),
    Address::new_from_array([0xc3; 32]),
];

/// **The answer served, or a split that pays more.** See the
/// [module](self).
#[expect(
    clippy::result_large_err,
    reason = "an answer is one value, with no allocation: a declined route is carried in place"
)]
pub(super) fn split<M: Market>(
    search: &mut Search<'_, M>,
    b: &dyn Buildable,
    answer: Answer,
) -> Result<Answer, NoAnswer> {
    if !looked_for(search, &answer) {
        return Ok(answer);
    }
    // Fewer than two routes found and pools of the pair, or one route that
    // is the pair's one pool: nothing to split with, and nothing looked at.
    let (routes_found, pools) = (search.routes.len(), search.seen.pair.len());
    let alone = routes_found == 1
        && pools == 1
        && search
            .routes
            .first()
            .is_some_and(|route| route.hops.len() == 1);
    // A route through a hub found at a share of the amount may go with
    // the pair's one pool, where the route served moves its price enough.
    let hubs = answer
        .measured
        .impact
        .is_some_and(|impact| impact.bps >= HUB_IMPACT_BPS)
        && pools > 0;
    if (routes_found + pools < 2 || alone) && !hubs {
        return Ok(answer);
    }
    // Two routes go together within three steps: one of them takes one.
    if search.seen.pair.is_empty() && search.routes.iter().all(|route| route.hops.len() > 1) {
        return Ok(answer);
    }
    let single = Single::of(&answer);
    match look(search, b, &single, hubs) {
        Look::Not => Ok(answer),
        Look::Priced(served) => {
            // What the answer cost is what the search spent, the split's
            // looking included.
            let mut answer = served.unwrap_or(answer);
            answer.spent.quotes = search.p.work.spent();
            answer.spent.cut = search.p.work.cut();
            Ok(answer)
        }
    }
}

/// **A split where no route was served**: no route found fills the whole
/// amount, or the guard declined each, and routes that each take a part
/// of it may: the pools of the pair, the routes found, and the routes
/// through each hub found at a share of the amount ([`HUB_SHARE`]).
/// `None` where none is served; the search then says why it served no
/// route, as before.
pub(super) fn instead<M: Market>(
    search: &mut Search<'_, M>,
    b: &dyn Buildable,
    declined: Fixed<DeclinedRoute, OFFERED>,
) -> Option<Answer> {
    let ask = search.ask;
    if !ask.split || ask.mode != Mode::ExactIn || search.ends.cycle() {
        return None;
    }
    // Two routes go together within three steps: one of them takes one.
    if search.seen.pair.is_empty() {
        return None;
    }
    let m = search.p.m;
    let single = Single {
        out: 0,
        refusals: search.seen.listed(),
        declined,
        looked: guarded::looked(m, ask),
        context_slot: m.head(),
        deep_sample: None,
    };
    match look(search, b, &single, true) {
        Look::Priced(Some(answer)) => Some(answer),
        _ => None,
    }
}

/// **What a split's answer keeps of the route it would replace**, or of
/// the search where it replaces none ([`instead`]).
struct Single {
    /// What the route pays; nothing where there is none.
    out: u64,
    refusals: Fixed<PoolRefusal, 16>,
    declined: Fixed<DeclinedRoute, OFFERED>,
    looked: Looked,
    context_slot: u64,
    deep_sample: Option<u64>,
}

impl Single {
    fn of(answer: &Answer) -> Single {
        Single {
            out: answer.amount_out,
            refusals: answer.refusals.clone(),
            declined: answer.declined,
            looked: answer.looked,
            context_slot: answer.context_slot,
            deep_sample: answer.deep_sample,
        }
    }
}

/// **How a split's look ended**: nothing priced, and the answer stands as
/// it was; or prices asked, and a split served or none.
#[expect(
    clippy::large_enum_variant,
    reason = "an answer is one value, with no allocation: a declined route is carried in place"
)]
enum Look {
    Not,
    Priced(Option<Answer>),
}

/// **The split's look**, beside `single`: its candidates, with the routes
/// through the hubs at a share of the amount where `hubs`, their division
/// and the split served. See the [module](self).
fn look<M: Market>(
    search: &mut Search<'_, M>,
    b: &dyn Buildable,
    single: &Single,
    hubs: bool,
) -> Look {
    let ask = search.ask;
    let spent = search.p.work.spent();
    if hubs {
        // The legs through the hubs are priced on an allowance of their
        // own, however much the search spent.
        search.p.capped = true;
        search.p.work.allow(HUB_WORK);
    }
    candidates(search, hubs);
    search.p.capped = false;
    // Nothing more is priced where no two of the routes found may go
    // together: their steps and pools first, the pools' sides only for
    // two that do.
    let m = search.p.m;
    let paths_found: &[Path] = search.paths;
    let any_pair = paths_found.iter().enumerate().any(|(i, a)| {
        paths_found[i + 1..]
            .iter()
            .any(|b| apart(a, b) && !native(m, a) && !native(m, b))
    });
    let not = |search: &mut Search<'_, M>| match search.p.work.spent() == spent {
        true => Look::Not,
        false => Look::Priced(None),
    };
    if !any_pair {
        return not(search);
    }
    // The amounts are priced while the work lasts, the split's own
    // allowance beside what the search spent: an amount the work cut is
    // one a route does not price, and every split answered is priced.
    search.p.capped = true;
    search.p.work.allow(SPLIT_WORK);
    let (x, fee_bps) = match ask.deposit {
        Some(deposit) => (deposit.amount, deposit.fee_bps),
        None => (ask.amount, 0),
    };
    let swapped = |deposit: u64| swapped(deposit, fee_bps);
    let paths = std::mem::take(search.paths);
    let mut routes = Vec::with_capacity(paths.len());
    let probe = share::probe(x);
    let hub_spent = search.p.work.spent();
    for path in &paths {
        // A route that builds alone and in no split (a venue with no live
        // row in the program's config) is no candidate.
        let mut pools = [PoolId(0); SPLIT_STEPS];
        let mut n = 0;
        for (slot, &(pool, ..)) in pools.iter_mut().zip(path.iter()) {
            *slot = pool;
            n += 1;
        }
        if !b.joins(&pools[..n]) {
            routes.push(None);
            continue;
        }
        // What a route found pays for the whole amount is what the search
        // priced: the bound is all it is read for, and a walk of a split's
        // is never wider.
        let at_full = search
            .routes
            .iter()
            .find(|route| as_path(route) == *path)
            .map(Candidate::out);
        let at_probe = priced(search, path, swapped(probe)).map(|route| route.out());
        routes.push(at_probe.map(|at_probe| share::Route { at_probe, at_full }));
    }
    // Where the routes found cannot pay the least gain, nothing more is
    // looked for.
    if !share::may_pay(x, single.out, &routes) {
        search.p.capped = false;
        *search.paths = paths;
        // The answer stands as it was where only the probes were priced,
        // as before the hubs were looked through.
        return match hub_spent == spent {
            true => Look::Not,
            false => Look::Priced(None),
        };
    }
    let mut served = None;
    // Each try after one that does not pass: without the routes of it that
    // build on no transaction alone, or with a route fewer at the most
    // where all of them build alone and not together, or else without the
    // route that took least.
    let mut most = ROUTES_MOST;
    for _ in 0..TRIES {
        let Ok(found) = share::search(
            x,
            single.out,
            &routes,
            most,
            |i, j| admits(m, &paths[i], &paths[j]),
            |i, v| priced(search, &paths[i], swapped(v)).map(|route| route.out()),
        ) else {
            break;
        };
        match serve(search, b, &paths, &found, x, fee_bps, single) {
            Ok(more) => {
                served = Some(more);
                break;
            }
            Err(Lost::Alone(unbuilt)) => {
                for route in unbuilt {
                    routes[route] = None;
                }
            }
            Err(Lost::Together) => match found.parts.len() {
                0..=2 => break,
                n => most = n - 1,
            },
            Err(Lost::Other) => match found.parts.last() {
                Some(least) => routes[least.route] = None,
                None => break,
            },
        }
    }
    search.p.capped = false;
    *search.paths = paths;
    Look::Priced(served)
}

/// What the program leaves of `deposit` to swap once it took a fee of
/// `fee_bps` from it: `⌊deposit · bps / 10⁴⌋` leaves first.
fn swapped(deposit: u64, fee_bps: u16) -> u64 {
    // Never above `deposit`: it fits.
    deposit - (u128::from(deposit) * u128::from(fee_bps) / 10_000) as u64
}

/// **Whether a split is looked for beside `answer`**: the ask allows it,
/// is exact in, is no cycle, and the route served moves a price by at
/// least [`SPLIT_IMPACT_BPS`]. The impact the guard measured is the
/// largest of the route's: under the least, nothing else is worked out.
pub(super) fn looked_for<M: Market>(search: &mut Search<'_, M>, answer: &Answer) -> bool {
    let ask = search.ask;
    if !ask.split || ask.mode != Mode::ExactIn || search.ends.cycle() {
        return false;
    }
    let impact = match answer.measured.impact {
        Some(impact) => Some(impact.bps),
        None => own_impact(search, answer),
    };
    impact.is_some_and(|bps| bps >= SPLIT_IMPACT_BPS)
}

/// **The impact of the route served against its own price**, in bps:
/// `None` where it has none.
fn own_impact<M: Market>(search: &mut Search<'_, M>, answer: &Answer) -> Option<u16> {
    let served = &answer.routes.first()?.steps;
    let at = search.routes.iter().position(|route| {
        route.hops.len() == served.len()
            && route
                .hops
                .iter()
                .zip(served.iter())
                .all(|(hop, step)| hop.priced.pool == step.pool_id)
    })?;
    own_impact_at(search, at)
}

/// **The impact of the route at `at` against its own price**, in bps:
/// `None` where it has none.
pub(super) fn own_impact_at<M: Market>(search: &mut Search<'_, M>, at: usize) -> Option<u16> {
    let route = *search.routes.get(at)?;
    let epoch = search.p.clock.epoch;
    let route = said(search, &route);
    let proportional = fees::proportional(search.p.m, epoch, &route).ok()?;
    let chains = references::chains(&mut search.p, &route, proportional);
    let own = Reference::own(&[references::at_spot(&route, &chains, proportional)]);
    let trade = Amounts {
        amount_in: route.amount_in(),
        amount_out: route.out(),
    };
    guard::impact_bps(trade, own.price)
}

/// **The candidates of a split found without a search**, into
/// [`Search::paths`]: the routes priced at the whole amount and each pool
/// of the pair alone (see the [module](self)); and where `hubs`, the route
/// through each hub on the best pool of each leg for a share of the
/// amount ([`HUB_SHARE`]), at most [`HUBS_MOST`] hubs, beside them.
fn candidates<M: Market>(search: &mut Search<'_, M>, hubs: bool) {
    let mut paths = std::mem::take(search.paths);
    paths.clear();
    // The routes found, the best first, leave room for the pools of the
    // pair, up to half the candidates: a pool that refuses the whole
    // amount is a split's natural partner, and the routes found at the
    // whole amount through one middle are many.
    let kept = SPLIT_ROUTES - search.seen.pair.len().min(SPLIT_ROUTES / 2);
    for route in search.routes.iter() {
        add(&mut paths, as_path(route), kept);
    }
    let (input, output) = (search.ends.input, search.ends.output);
    for &pool in search.seen.pair.iter() {
        let mut path = Path::new();
        let _ = path.push((pool, input, output));
        add(&mut paths, path, SPLIT_ROUTES);
    }
    for route in search.routes.iter() {
        add(&mut paths, as_path(route), SPLIT_ROUTES);
    }
    if hubs {
        let share = (search.amount / HUB_SHARE).max(1);
        let walk = walk(SPLIT_STEPS);
        let m = search.p.m;
        let mut through: Fixed<MintId, HUBS_MOST> = Fixed::new();
        for &hub in m
            .hubs()
            .iter()
            .filter(|&&hub| hub != input && hub != output)
        {
            if through.push(hub).is_err() {
                break;
            }
        }
        for &hub in through.iter() {
            if !search.joined(input, hub) || !search.joined(hub, output) {
                continue;
            }
            let Some(&one) = search.leg(input, search.input, hub, share, walk).first() else {
                continue;
            };
            let to_hub = search.output(&one);
            let Some(&two) = search.leg(hub, to_hub, output, one.out, walk).first() else {
                continue;
            };
            let mut path = Path::new();
            let _ = path.push((one.pool, input, hub));
            let _ = path.push((two.pool, hub, output));
            add(&mut paths, path, SPLIT_ROUTES + HUBS_MOST);
        }
    }
    *search.paths = paths;
}

/// `path` among the candidates, where it is no candidate yet, of fewer
/// than three steps, and there is room: fewer than `room` candidates.
fn add(paths: &mut Vec<Path>, path: Path, room: usize) {
    if paths.len() < room && path.len() < SPLIT_STEPS && !paths.contains(&path) {
        paths.push(path);
    }
}

/// A route's pools, as a path.
fn as_path(route: &Candidate) -> Path {
    let mut path = Path::new();
    for hop in route.hops.iter() {
        let _ = path.push((hop.priced.pool, hop.from, hop.to));
    }
    path
}

/// Whether a route of `path` crosses a pool whose wrapped-SOL side is
/// native SOL.
fn native<M: Market>(m: &M, path: &Path) -> bool {
    path.iter().any(|&(pool, ..)| {
        m.pool(pool).is_some_and(|pin| {
            pin.held()
                .pool
                .pair()
                .side(&WRAPPED_SOL_MINT)
                .is_some_and(|side| side.native)
        })
    })
}

/// **Whether two routes may go together in a split**: no pool in common,
/// at most [`SPLIT_STEPS`] steps together, neither through native SOL.
fn admits<M: Market>(m: &M, a: &Path, b: &Path) -> bool {
    apart(a, b) && !native(m, a) && !native(m, b) && !one_account(m, a, b)
}

/// Whether two routes of no pool in common cross two pairs of one account.
fn one_account<M: Market>(m: &M, a: &Path, b: &Path) -> bool {
    a.iter().any(|&(pool, ..)| {
        let Some(key) = m.pool(pool).map(|pin| pin.held().key) else {
            return false;
        };
        b.iter()
            .any(|&(other, ..)| m.pool(other).is_some_and(|pin| pin.held().key == key))
    })
}

/// No pool in common, and at most [`SPLIT_STEPS`] steps together.
fn apart(a: &Path, b: &Path) -> bool {
    a.len() + b.len() <= SPLIT_STEPS
        && !a
            .iter()
            .any(|(pool, ..)| b.iter().any(|(other, ..)| other == pool))
}

/// **The route of `path` priced for `amount`**, every step at the walk of
/// a split.
fn priced<M: Market>(search: &mut Search<'_, M>, path: &Path, amount: u64) -> Option<Candidate> {
    search.path_walked(path, amount, walk(SPLIT_STEPS))
}

/// A route with what its prices say.
fn said<M: Market>(search: &Search<'_, M>, route: &Candidate) -> Whole {
    route.said(search.p.prices, search.ask.input, search.ask.output)
}

/// **The accounts the legs of `route` write**, measured for `wallet`, one
/// nobody has ([`dad_venue::Pool::leg_shape`]): `None` where a leg does not
/// build.
fn writes<M: Market>(
    search: &Search<'_, M>,
    route: &Route,
    wallet: Address,
) -> Option<Vec<Address>> {
    let m = search.p.m;
    let mut written = Vec::new();
    for step in route.steps.iter() {
        let pin = m.pool(step.pool_id)?;
        let held = pin.held();
        let req = LegReq {
            trader: wallet,
            recipient: wallet,
            payer: wallet,
            input: step.input,
            output: step.output,
            amount_in: step.amount_in,
            amount_out: step.amount_out,
            slippage_bps: search.ask.slippage_bps,
            mode: Mode::ExactIn,
            walk_steps: step.walk_steps,
            walk: step.walk,
        };
        let leg = held
            .pool
            .leg_shape(&req, held.accounts, search.p.clock)
            .ok()?;
        let metas = leg
            .before
            .iter()
            .chain(std::iter::once(&leg.swap))
            .flat_map(|ix| ix.accounts.iter());
        written.extend(
            metas
                .filter(|meta| meta.is_writable)
                .map(|meta| meta.pubkey),
        );
    }
    Some(written)
}

/// **The shares of a split in bps**, each route's deposit of `x` rounded,
/// none under one, adding up to 10,000: the largest takes what rounding
/// left over.
fn shares_bps(deposits: &[u64], x: u64) -> Fixed<u16, ROUTES_MOST> {
    let mut bps: Fixed<u16, ROUTES_MOST> = Fixed::new();
    for deposit in deposits {
        let share = (u128::from(*deposit) * 10_000 + u128::from(x) / 2) / u128::from(x.max(1));
        let _ = bps.push((share as u16).clamp(1, 9_999));
    }
    let sum: i32 = bps.iter().map(|b| i32::from(*b)).sum();
    if let Some(largest) = bps.iter_mut().max_by_key(|b| **b) {
        *largest = u16::try_from(i32::from(*largest) + 10_000 - sum).unwrap_or(*largest);
    }
    bps
}

/// **A split found, served**: its routes priced at their amounts, writing
/// no account in common but the wallet's, passing the guard as one trade
/// and building; else why not.
fn serve<M: Market>(
    search: &mut Search<'_, M>,
    b: &dyn Buildable,
    paths: &[Path],
    split: &Split,
    x: u64,
    fee_bps: u16,
    single: &Single,
) -> Result<Answer, Lost> {
    let mut lost = Lost::Other;
    served(search, b, paths, split, (x, fee_bps), single, &mut lost).ok_or(lost)
}

/// **Why the routes of a split do not build**: those that build on no
/// transaction alone, by their place among the candidates, or none, where
/// every one does and not all together.
fn unbuilt(b: &dyn Buildable, routes: &Routes, split: &Split, ask: &Ask) -> Lost {
    let mut alone = Vec::new();
    for (route, part) in routes.iter().zip(split.parts.iter()) {
        let mut one = *route;
        one.share_bps = 10_000;
        if b.shape(std::slice::from_ref(&one), ask).is_err() {
            alone.push(part.route);
        }
    }
    if alone.is_empty() {
        Lost::Together
    } else {
        Lost::Alone(alone)
    }
}

/// [`serve`]: `None` where the split is not served, `lost` saying why
/// where its routes do not build.
fn served<M: Market>(
    search: &mut Search<'_, M>,
    b: &dyn Buildable,
    paths: &[Path],
    split: &Split,
    (x, fee_bps): (u64, u16),
    single: &Single,
    lost: &mut Lost,
) -> Option<Answer> {
    let ask = search.ask;
    let m = search.p.m;
    if split.parts.len() > ROUTES_MOST {
        return None;
    }
    let mut said_routes: Vec<Whole> = Vec::with_capacity(split.parts.len());
    let mut deposits: Fixed<u64, ROUTES_MOST> = Fixed::new();
    for part in &split.parts {
        let route = priced(
            search,
            paths.get(part.route)?,
            swapped(part.amount_in, fee_bps),
        )?;
        said_routes.push(said(search, &route));
        deposits.push(part.amount_in).ok()?;
    }
    let shares = shares_bps(&deposits, x);
    let mut routes = Routes::new();
    for (route, share) in said_routes.iter().zip(shares.iter()) {
        let mut served = route.route();
        served.share_bps = *share;
        for step in served.steps.iter_mut() {
            step.walk = walk(SPLIT_STEPS);
        }
        routes.push(served).ok()?;
    }
    // No account written by two but the wallet's.
    let mut written: Vec<Vec<Address>> = Vec::with_capacity(routes.len());
    for (at, route) in routes.iter().enumerate() {
        let these = writes(search, route, WALLETS[at])?;
        if written
            .iter()
            .any(|before| these.iter().any(|key| before.contains(key)))
        {
            return None;
        }
        written.push(these);
    }
    // The guard, on all as one trade.
    let epoch = search.p.clock.epoch;
    let n = said_routes.len();
    let mut steps = [Steps::new(fees::NO_STEP); ROUTES_MOST];
    let mut chains = [Chains::default(); ROUTES_MOST];
    let mut proportional = [true; ROUTES_MOST];
    for (at, route) in said_routes.iter().enumerate() {
        proportional[at] = fees::steps(m, epoch, route, &mut steps[at]).ok()?;
        chains[at] = references::chains(&mut search.p, route, proportional[at]);
    }
    let mut refs = References::new(references::NO_REFERENCE);
    let at_spot: Vec<_> = said_routes
        .iter()
        .enumerate()
        .map(|(at, route)| references::at_spot(route, &chains[at], proportional[at]))
        .collect();
    refs.push(Reference::own(&at_spot));
    for route in said_routes.iter() {
        references::stopped(&mut search.p, route, &mut refs);
    }
    let migrating = said_routes
        .iter()
        .flat_map(|route| route.mints())
        .any(|mint| m.migrating(mint));
    if migrating && !references::beyond_own(&refs) {
        // A migrating pair is measured against a price outside its own
        // routes, or not at all.
        refs.clear();
    }
    let mut taken = 0u64;
    for route in routes.iter() {
        taken = taken.checked_add(route.steps.first()?.amount_in)?;
    }
    let trade = Amounts {
        amount_in: taken,
        amount_out: split.out,
    };
    let guarded: Vec<&[guard::Step]> = steps[..n].iter().map(|steps| &steps[..]).collect();
    let measured = guard::check(&guarded, trade, &refs, ask.limits).ok()?;
    if b.shape(&routes, ask).is_err() {
        *lost = unbuilt(b, &routes, split, ask);
        return None;
    }
    let mut flags = guarded::flags(&guarded, ask.limits, &measured);
    if migrating {
        flags = flags.with(Flags::MIGRATING);
    }
    for route in said_routes.iter() {
        for Said { hop, .. } in route.hops.iter() {
            m.used(hop.priced.pool);
        }
    }
    let declined: Fixed<DeclinedRoute, OFFERED> = single.declined;
    Some(Answer {
        routes,
        amount_in: trade.amount_in,
        amount_out: trade.amount_out,
        threshold: dad_tx::quote::threshold(
            Mode::ExactIn,
            trade.amount_in,
            trade.amount_out,
            ask.slippage_bps,
        ),
        measured,
        flags,
        spends_threshold: false,
        partial: None,
        refusals: single.refusals.clone(),
        declined,
        looked: single.looked,
        migrating,
        context_slot: single.context_slot,
        spent: Spent {
            quotes: search.p.work.spent(),
            cut: search.p.work.cut(),
            memo: false,
        },
        deep_sample: single.deep_sample,
    })
}

#[cfg(test)]
mod tests {
    use dad_testkit::vaults::VaultsSpec;
    use dad_testkit::walk::Bin;
    use dad_testkit::CLOCK;
    use dad_venue::{Query, Walk};

    use super::super::quote::kit::{self, ask, mint, Kit};
    use super::super::{Ask, Scratch, Shape, Step};
    use super::*;
    use crate::market::memory::MemoryMarket;
    use crate::market::PoolId;

    const E12: u64 = 1_000_000_000_000;
    const DEEP: u64 = 30_000;

    /// What `amount` of `input` pays on `pool`, exact in, at `walk`.
    fn pays(
        market: &MemoryMarket,
        pool: Address,
        input: Address,
        amount: u64,
        walk: Walk,
    ) -> Option<u64> {
        let pin = market.pool(kit::pool_id(market, pool))?;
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
            .ok()
            .map(|quoted| quoted.amount)
    }

    /// Each step of a split is what its pool pays for what it takes, at
    /// the walk of a split.
    fn repriced(market: &MemoryMarket, answer: &Answer) {
        for route in answer.routes.iter() {
            for step in route.steps.iter() {
                let Step {
                    pool,
                    input,
                    amount_in,
                    amount_out,
                    walk,
                    ..
                } = *step;
                assert_eq!(walk, super::walk(SPLIT_STEPS));
                assert_eq!(pays(market, pool, input, amount_in, walk), Some(amount_out));
            }
        }
    }

    /// **A split is served from a basis point of gain, and each share is
    /// priced.** Two pools of A against B alike: an amount that moves the
    /// route served by seven basis points is split, half on each, every
    /// step what its pool pays for its share, and the two shares the
    /// whole. (A split was looked for only from ten basis points of
    /// impact, and this amount was served on one pool though half on each
    /// paid four basis points more.)
    #[test]
    fn a_split_is_served_from_a_basis_point_of_gain_and_its_shares_are_priced() {
        let (a, b) = (mint("a"), mint("b"));
        let mut kit = Kit::default();
        let one = kit.pool(a, b, [E12, E12], 30);
        let two = kit.pool(a, b, [E12, E12], 30);
        let market = kit.market();
        let mut asked = ask(a, b, 800_000_000, 2);
        let alone = kit::quote(&market, &asked).unwrap();
        assert_eq!(alone.routes.len(), 1);
        assert_eq!(alone.measured.impact.unwrap().bps, 7);
        asked.split = true;
        let answer = kit::quote(&market, &asked).unwrap();
        assert_eq!(answer.routes.len(), 2, "{answer:?}");
        assert!(
            share::gain_bps(answer.amount_out, alone.amount_out) >= 3,
            "{answer:?}"
        );
        let served: Vec<Address> = answer.routes.iter().map(|r| r.steps[0].pool).collect();
        assert!(served.contains(&one) && served.contains(&two));
        let shares: u32 = answer.routes.iter().map(|r| u32::from(r.share_bps)).sum();
        assert_eq!(shares, 10_000);
        let taken: u64 = answer.routes.iter().map(|r| r.steps[0].amount_in).sum();
        let paid: u64 = answer.routes.iter().map(|r| r.steps[0].amount_out).sum();
        assert_eq!((taken, paid), (answer.amount_in, answer.amount_out));
        repriced(&market, &answer);
        // A venue that judges every wallet is split the same: what its legs
        // write is measured, for a wallet nobody can judge.
        assert_eq!(
            kit::quote(&kit.judging_market(), &asked).unwrap().routes,
            answer.routes
        );
        // Not asked: one route.
        asked.split = false;
        assert_eq!(kit::quote(&market, &asked).unwrap().routes.len(), 1);
    }

    /// **A search that spent its work still looks for a split**: two pools
    /// of A against B alike, at a work of two, which pricing the pair's
    /// two pools spends. The split's look has work of its own, and half on
    /// each is served, where a search that cut its prices would leave every
    /// candidate unpriced and serve one route.
    #[test]
    fn a_search_that_spent_its_work_still_looks_for_a_split() {
        let (a, b) = (mint("a"), mint("b"));
        let mut kit = Kit::default();
        kit.pool(a, b, [E12, E12], 30);
        kit.pool(a, b, [E12, E12], 30);
        let market = kit.market();
        let mut asked = ask(a, b, 800_000_000, 2);
        asked.work = 2;
        asked.split = true;
        let answer = kit::quote(&market, &asked).unwrap();
        assert_eq!(answer.routes.len(), 2, "{answer:?}");
        assert!(answer.spent.quotes > 2);
        repriced(&market, &answer);
    }

    /// **Up to four routes, where more pay more.** Four pools of A against
    /// B alike, and an amount that moves one by a hundred basis points:
    /// the four take a quarter each, and pay more than two halves would.
    #[test]
    fn four_pools_alike_take_a_quarter_each() {
        let (a, b) = (mint("a"), mint("b"));
        let mut kit = Kit::default();
        for _ in 0..4 {
            kit.pool(a, b, [E12, E12], 30);
        }
        let market = kit.market();
        let mut asked = ask(a, b, 10_000_000_000, 2);
        asked.split = true;
        let answer = kit::quote(&market, &asked).unwrap();
        assert_eq!(answer.routes.len(), 4, "{answer:?}");
        for route in answer.routes.iter() {
            assert!(route.share_bps.abs_diff(2_500) <= 20, "{answer:?}");
        }
        repriced(&market, &answer);
        let walk = walk(SPLIT_STEPS);
        let half = pays(
            &market,
            answer.routes[0].steps[0].pool,
            a,
            5_000_000_000,
            walk,
        )
        .unwrap();
        assert!(answer.amount_out > 2 * half, "{} {half}", answer.amount_out);
    }

    /// A build that takes a route through `no_row` alone (its venue's own
    /// instruction) and in no split (`venue_not_allowed`), as the `swap`
    /// program's config with no row for its venue, and no more than
    /// `fits` routes together (`wire_limit`).
    struct Rows {
        no_row: Option<(Address, PoolId)>,
        fits: usize,
    }

    impl Buildable for Rows {
        fn shape(&self, routes: &[Route], ask: &Ask) -> Result<Shape, &'static str> {
            let crosses = |(pool, _): (Address, PoolId)| {
                routes
                    .iter()
                    .flat_map(|route| route.steps.iter())
                    .any(|step| step.pool == pool)
            };
            if routes.len() > 1 && self.no_row.is_some_and(crosses) {
                return Err("venue_not_allowed");
            }
            if routes.len() > self.fits {
                return Err("wire_limit");
            }
            kit::Builds::default().shape(routes, ask)
        }

        fn joins(&self, pools: &[PoolId]) -> bool {
            self.no_row.is_none_or(|(_, id)| !pools.contains(&id))
        }
    }

    /// **A split leaves out a route of a venue the program's config has no
    /// row for, and pays on the others.** Four pools of A against B, the
    /// deepest of a venue with no row: served alone, as its venue's own
    /// instruction, and in no split. As a candidate it would take most of
    /// every division and leave out the route that took least in its
    /// place, try after try, so that no split was served. It is no
    /// candidate, and the other three are split, paying more than it alone.
    #[test]
    fn a_split_leaves_out_a_route_that_builds_in_no_split() {
        let (a, b) = (mint("a"), mint("b"));
        let mut kit = Kit::default();
        let deepest = kit.pool(a, b, [3 * E12 / 2, 3 * E12 / 2], 30);
        for _ in 0..3 {
            kit.pool(a, b, [E12, E12], 30);
        }
        let market = kit.market();
        let build = Rows {
            no_row: Some((deepest, kit::pool_id(&market, deepest))),
            fits: ROUTES_MOST,
        };
        let mut asked = ask(a, b, 10_000_000_000, 2);
        let alone =
            crate::route::quote(&market, &build, &asked, None, &mut Scratch::new()).unwrap();
        assert_eq!(alone.routes.len(), 1);
        assert_eq!(alone.routes[0].steps[0].pool, deepest);
        asked.split = true;
        let answer =
            crate::route::quote(&market, &build, &asked, None, &mut Scratch::new()).unwrap();
        assert!(answer.routes.len() >= 2, "{answer:?}");
        assert!(
            answer.routes.iter().all(|r| r.steps[0].pool != deepest),
            "{answer:?}"
        );
        assert!(answer.amount_out > alone.amount_out);
        repriced(&market, &answer);
    }

    /// **A split that builds only with fewer routes is served with fewer.**
    /// Eight pools of A against B alike, a build that takes two routes at
    /// the most: four routes did not build, a route was left out, and the
    /// next division took four again of the seven left, try after try
    /// (5,000 SOL on three concentrated venues: `wire_limit` three times,
    /// one route served). Now the next division takes a route
    /// fewer, and two are served.
    #[test]
    fn a_split_too_large_to_build_is_served_with_fewer_routes() {
        let (a, b) = (mint("a"), mint("b"));
        let mut kit = Kit::default();
        for _ in 0..8 {
            kit.pool(a, b, [E12, E12], 30);
        }
        let market = kit.market();
        let build = Rows {
            no_row: None,
            fits: 2,
        };
        let mut asked = ask(a, b, 10_000_000_000, 2);
        let alone =
            crate::route::quote(&market, &build, &asked, None, &mut Scratch::new()).unwrap();
        asked.split = true;
        let answer =
            crate::route::quote(&market, &build, &asked, None, &mut Scratch::new()).unwrap();
        assert_eq!(answer.routes.len(), 2, "{answer:?}");
        assert!(answer.amount_out > alone.amount_out);
        repriced(&market, &answer);
    }

    /// **Two routes whose legs write an account in common are not split**:
    /// the same two pools, the second naming the first's vault of A as its
    /// own. The single route is served.
    #[test]
    fn two_routes_that_write_a_common_account_are_not_split() {
        let (a, b) = (mint("a"), mint("b"));
        let first = VaultsSpec::new(mint("pool one"), a, b, [E12, E12]);
        let mut second = VaultsSpec::new(mint("pool two"), a, b, [E12, E12]);
        second.state.base_vault = first.state.base_vault;
        let mut kit = Kit::default();
        kit.vaults(first);
        kit.vaults(second);
        let market = kit.market();
        let mut asked = ask(a, b, 1_200_000_000, 2);
        asked.split = true;
        let answer = kit::quote(&market, &asked).unwrap();
        assert_eq!(answer.routes.len(), 1, "{answer:?}");
    }

    /// **The ascent stops within 0.3 % of the best share where a partner
    /// refuses past an amount.** A walking pool that holds eight bins of X
    /// fills no more than that, and a pool of vaults takes the rest: the
    /// split served pays within thirty basis points of the best of every
    /// share of the amount, each priced on its pools.
    #[test]
    fn a_split_with_a_partner_that_refuses_past_an_amount_is_within_its_bound() {
        let [s, ..] = kit::hubs();
        let x = mint("x");
        let mut kit = Kit::default();
        let walking = kit.walk_with(x, s, |spec| {
            (28..40).fold(spec, |spec, i| spec.bin(i, Bin { base: 0, quote: 0 }))
        });
        let vaults = kit.pool(x, s, [50 * E12, 50 * E12], 30);
        let market = kit.market();
        let amount = 16 * E12;
        let mut asked = ask(s, x, amount, 2);
        asked.limits = kit::HALF;
        asked.split = true;
        let answer = kit::quote(&market, &asked).unwrap();
        assert_eq!(answer.routes.len(), 2, "{answer:?}");
        repriced(&market, &answer);
        let walk = walk(SPLIT_STEPS);
        assert_eq!(pays(&market, walking, s, amount, walk), None);
        let mut best = 0;
        for bps in 1..10_000u64 {
            let on_walk = amount * bps / 10_000;
            let (Some(p), Some(q)) = (
                pays(&market, walking, s, on_walk, walk),
                pays(&market, vaults, s, amount - on_walk, walk),
            ) else {
                continue;
            };
            best = best.max(p + q);
        }
        // The grid is a basis point of the amount; the search takes the
        // walking pool nearer the edge of what it fills, and may pay up to
        // that basis point more than the grid's best.
        assert!(
            u128::from(answer.amount_out) * 10_000 <= u128::from(best) * 10_001,
            "{} {best}",
            answer.amount_out
        );
        assert!(
            u128::from(answer.amount_out) * 10_000 >= u128::from(best) * 9_970,
            "{} {best}",
            answer.amount_out
        );
    }

    /// **A split is held to the ask's limits as one trade.** A pool of the
    /// pair keeps a fifth of what it takes and prices B a third over the
    /// honest pool: alone it is declined for its fee, and the honest pool
    /// is served. Half the amount through each would pay more, at a fee of
    /// a tenth or more of the trade: it is not served either.
    #[test]
    fn a_split_over_the_asks_limits_is_not_served() {
        let (a, b) = (mint("a"), mint("b"));
        let mut kit = Kit::default();
        let honest = kit.pool(a, b, [E12, E12], 30);
        kit.pool(a, b, [E12, 13 * E12 / 8], 2_000);
        let market = kit.market();
        let mut asked = ask(a, b, 20_000_000_000, 2);
        asked.limits = kit::HALF;
        asked.split = true;
        let answer = kit::quote(&market, &asked).unwrap();
        assert_eq!(answer.routes.len(), 1, "{answer:?}");
        assert_eq!(answer.routes[0].steps[0].pool, honest);
    }

    /// **Under a basis point of impact no split is looked for**: nothing
    /// is priced past what the route served spent.
    #[test]
    fn under_a_basis_point_of_impact_no_split_is_looked_for() {
        let (a, b) = (mint("a"), mint("b"));
        let mut kit = Kit::default();
        kit.pool(a, b, [E12, E12], 30);
        kit.pool(a, b, [E12, E12], 30);
        let market = kit.market();
        let mut asked = ask(a, b, 50_000_000, 2);
        let alone = kit::quote(&market, &asked).unwrap();
        assert!(alone.measured.impact.unwrap().bps < SPLIT_IMPACT_BPS);
        asked.split = true;
        let answer = kit::quote(&market, &asked).unwrap();
        assert_eq!(answer.routes.len(), 1);
        assert_eq!(answer.spent.quotes, alone.spent.quotes);
    }

    /// **A split is measured against a stopped pool of its routes' pairs.**
    /// A buys B on its own pool, served, or half through M, where a pool of
    /// M and B stopped at three times the price of the one that trades: the
    /// split pays more, and against that pool's last state it loses two
    /// thirds; it is not served.
    #[test]
    fn a_split_is_measured_against_a_stopped_pool_of_its_pairs() {
        let (a, b, m) = (mint("a"), mint("b"), mint("m"));
        let stopping = VaultsSpec::new(mint("stopping pool"), m, b, [E12, 3 * E12]);
        let mut kit = Kit::default();
        let direct = kit.pool(a, b, [E12, E12], 30);
        kit.pool(a, m, [E12, E12], 30);
        kit.pool(m, b, [E12, E12], 30);
        kit.vaults(stopping);
        let mut market = kit.market();
        market.keep_stopped(kit::pool_id(&market, stopping.key));
        let mut chain = kit.chain.clone();
        stopping.stopped(true).put(&mut chain);
        market.set_accounts(std::sync::Arc::new(chain));
        let mut asked = ask(a, b, 50_000_000_000, 2);
        asked.split = true;
        let answer = kit::quote(&market, &asked).unwrap();
        assert_eq!(answer.routes.len(), 1, "{answer:?}");
        assert_eq!(answer.routes[0].steps[0].pool, direct);
        // With the impact let pass, the split pays more and is served.
        asked.limits.impact_bps = 10_000;
        assert_eq!(kit::quote(&market, &asked).unwrap().routes.len(), 2);
    }

    /// **A pool that cannot take the whole amount takes the share it
    /// fills, under ten basis points of impact.** A deep pool of vaults
    /// that keeps 3 % and is moved by a few basis points, and a walking
    /// pool at a better price that holds fewer bins than the amount needs,
    /// refused for the whole of it: the split
    /// gives the walking pool a share, and pays more than the deep pool
    /// alone. (A split was looked for only from ten basis points of impact,
    /// and the deep pool was served alone.)
    #[test]
    fn a_pool_that_cannot_take_the_whole_amount_takes_a_share() {
        let [s, ..] = kit::hubs();
        let x = mint("x");
        let mut kit = Kit::default();
        let walking = kit.walk_with(x, s, |spec| {
            (28..40).fold(spec, |spec, i| spec.bin(i, Bin { base: 0, quote: 0 }))
        });
        let deep = kit.pool(x, s, [DEEP * E12, DEEP * E12], 300);
        let market = kit.market();
        let amount = 16 * E12;
        let walk = walk(SPLIT_STEPS);
        assert_eq!(pays(&market, walking, s, amount, walk), None);
        let mut asked = ask(s, x, amount, 2);
        asked.split = false;
        let alone = kit::quote(&market, &asked).unwrap();
        assert_eq!(alone.routes[0].steps[0].pool, deep);
        let impact = alone.measured.impact.unwrap().bps;
        assert!((SPLIT_IMPACT_BPS..10).contains(&impact), "{impact}");
        asked.split = true;
        let answer = kit::quote(&market, &asked).unwrap();
        let pools: Vec<Address> = answer.routes.iter().map(|r| r.steps[0].pool).collect();
        assert!(
            pools.contains(&walking) && pools.contains(&deep),
            "{answer:?}"
        );
        assert!(
            share::gain_bps(answer.amount_out, alone.amount_out) >= 1,
            "{answer:?}"
        );
        repriced(&market, &answer);
    }

    /// The most a pool takes of `input` at `walk`, to a quarter of an
    /// `E12`: what it pays for, and not past it.
    fn fills(market: &MemoryMarket, pool: Address, input: Address, walk: Walk) -> u64 {
        (1..=4_096u64)
            .map(|k| k * E12 / 4)
            .take_while(|&v| pays(market, pool, input, v, walk).is_some())
            .last()
            .unwrap_or(0)
    }

    /// A walking pool of `base` against `quote` that holds fewer bins
    /// than the amounts here need: it refuses past what they hold.
    fn narrow(kit: &mut Kit, base: Address, quote: Address) -> Address {
        kit.walk_with(base, quote, |spec| {
            (28..40).fold(spec, |spec, i| spec.bin(i, Bin { base: 0, quote: 0 }))
        })
    }

    /// **Where no route fills the whole amount, routes that each fill a
    /// part of it are served as a split.** Two walking pools of X against S,
    /// each refusing the amount alone and the two together taking it: the
    /// ask is refused without a split, and served on both with one. (No
    /// route was served, and a split was looked for only beside one: the
    /// ask was refused.)
    #[test]
    fn where_no_route_fills_the_amount_pools_that_each_fill_a_part_are_split() {
        let [s, ..] = kit::hubs();
        let x = mint("x");
        let mut kit = Kit::default();
        let one = narrow(&mut kit, x, s);
        let two = narrow(&mut kit, x, s);
        let market = kit.market();
        let (alone, shared) = (
            fills(&market, one, s, walk(1)),
            fills(&market, one, s, walk(SPLIT_STEPS)),
        );
        let amount = alone + E12 / 4;
        assert!(amount < 2 * shared, "{alone} {shared}");
        let mut asked = ask(s, x, amount, 2);
        asked.limits = kit::HALF;
        assert!(kit::quote(&market, &asked).is_err());
        asked.split = true;
        let answer = kit::quote(&market, &asked).unwrap();
        let pools: Vec<Address> = answer.routes.iter().map(|r| r.steps[0].pool).collect();
        assert!(pools.contains(&one) && pools.contains(&two), "{answer:?}");
        assert_eq!(answer.amount_in, amount);
        repriced(&market, &answer);
    }

    /// **A route through a hub that refuses the whole amount takes a
    /// share.** A buys B on a pool of vaults its amount moves by about two
    /// percent, or through the hub U, on a deep pool of A and U and a
    /// walking pool of U and B at a better price that refuses the whole
    /// amount: the split gives the route through U a share, found at a
    /// share of the amount, and pays more than the pool of the pair alone.
    /// (The route through U was priced at the whole amount only, refused,
    /// and no candidate: the pool of the pair was served alone.)
    #[test]
    fn a_route_through_a_hub_that_refuses_the_whole_amount_takes_a_share() {
        let [_, u, ..] = kit::hubs();
        let (a, b) = (mint("a"), mint("b"));
        let mut kit = Kit::default();
        kit.pool(a, u, [DEEP * E12, DEEP * E12], 1);
        let walking = narrow(&mut kit, b, u);
        let market = kit.market();
        let amount = 2 * fills(&market, walking, u, walk(SPLIT_STEPS));
        let direct = kit.pool(a, b, [50 * amount, 50 * amount], 30);
        let market = kit.market();
        let mut asked = ask(a, b, amount, 2);
        asked.limits = kit::HALF;
        let alone = kit::quote(&market, &asked).unwrap();
        assert_eq!(kit::pools(&alone), [direct], "{alone:?}");
        asked.split = true;
        let answer = kit::quote(&market, &asked).unwrap();
        let through: Vec<Vec<Address>> = answer
            .routes
            .iter()
            .map(|r| r.steps.iter().map(|step| step.pool).collect())
            .collect();
        assert!(
            through.iter().any(|pools| pools.contains(&walking)),
            "{answer:?}"
        );
        assert!(
            share::gain_bps(answer.amount_out, alone.amount_out) >= 1,
            "{answer:?}"
        );
        repriced(&market, &answer);
    }

    /// **The pools of the pair keep their room among a split's candidates
    /// where the routes found are many.** A buys B on a pool of vaults its
    /// amount moves, through thirty middles, each a route found at the
    /// whole amount, or on a walking pool of the pair at a better price
    /// that refuses the whole amount: the walking pool takes a share.
    /// (The routes found filled every candidate's place, the pool of the
    /// pair was none, and the split went without it.)
    #[test]
    fn the_pools_of_the_pair_keep_their_room_where_the_routes_found_are_many() {
        let (a, b) = (mint("a"), mint("b"));
        let mut kit = Kit::default();
        let walking = narrow(&mut kit, b, a);
        let market = kit.market();
        let amount = 2 * fills(&market, walking, a, walk(SPLIT_STEPS));
        kit.pool(a, b, [50 * amount, 50 * amount], 30);
        for i in 0..30 {
            let m = mint(&format!("middle {i}"));
            kit.pool(a, m, [20 * amount, 20 * amount], 30);
            kit.pool(m, b, [20 * amount, 20 * amount], 30);
        }
        let market = kit.market();
        let mut asked = ask(a, b, amount, 2);
        asked.limits = kit::HALF;
        asked.split = true;
        let answer = kit::quote(&market, &asked).unwrap();
        let pools: Vec<Address> = answer
            .routes
            .iter()
            .flat_map(|r| r.steps.iter().map(|step| step.pool))
            .collect();
        assert!(pools.contains(&walking), "{answer:?}");
        repriced(&market, &answer);
    }
}
