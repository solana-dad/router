//! **The routes a build is asked to build**, as a [`PinnedRoutes`]: from a
//! quote a client sends back ([`pinned`]), or from the answer of a quote
//! made for the build ([`of_answer`]). A ticket's routes are its own,
//! signed.
//!
//! # A quote sent back is a chain, checked before anything is read
//!
//! A client may send back a quote it was answered, or one it put together
//! from two (a buy and a sell spliced into a cycle, two quotes chained
//! through a pair): the build builds what it is sent, as it is sent, and
//! does not quote it again. The plan is checked as the program will run
//! it, before any account is read. Malformed plans are refused as 400
//! `bad_request` in this order:
//!
//! 1. a `routePlan` with no step, a `swapMode` that does not read, a
//!    slippage over 10,000;
//! 2. **more steps than one transaction carries** ([`STEPS_ALL`]): refused on
//!    the count alone, before a step is read, so that a plan of hundreds
//!    of made-up steps costs nothing;
//! 3. step by step: a route ends at the first step that pays the output
//!    mint, and the next starts after it; only a route's first step
//!    carries its share; a step names its venue by a label this build
//!    has (`label` is required); a route starts at the input mint and
//!    each step where the one before it ended; a route has at most
//!    [`STEPS`] steps; the pool, the mints and the amounts read;
//! 4. every route ends on the output mint; a single route is whole; two
//!    to [`ROUTES`] routes are a split this router serves: not a cycle,
//!    each taking a share between nothing and the whole, from the input
//!    mint, adding up to the quote's amounts with the fee each route pays
//!    the program; never more;
//! 5. a fee the quote priced (`platformFee.feeMint` there): on the input
//!    or the output mint, a measure the program charges.
//!
//! A pool may come twice and a cycle may lose: a client's plan is its
//! own. Only an exact-in cycle that names a `minProfit` must clear its
//! floor on the amounts it names; each trade is also held to the build's
//! guard.

use dad_search::route::Answer;
use dad_venue::{Address, Mode, VenueId};

use crate::codes::Code;
use crate::labels::Venues;
use crate::parse::{self, echoed, Refused};
use crate::quote::{self, split_percent, QuoteAsk};
use crate::shapes::{QuoteResponse, RoutePlanStep, SwapInfo};
use crate::{PinnedRoute, PinnedRoutes, PinnedStep, PricedFee};

/// The most steps the `swap` program runs in a route.
pub const STEPS: usize = dad_assembler::MAX_STEPS;

/// The most routes a plan has: one, or those of a split.
pub const ROUTES: usize = dad_search::route::ROUTES_MOST;

/// The most steps a plan has in all its routes: what one transaction
/// carries.
pub const STEPS_ALL: usize = dad_assembler::STEPS_ALL;

/// **A quote sent back, read as the routes to build**, or the 400 it is
/// refused with. See the [module](self) for the checks, in order.
pub fn pinned(q: &QuoteResponse, venues: &Venues<'_>) -> Result<PinnedRoutes, Refused> {
    if q.route_plan.is_empty() {
        return Err(Refused::bad("quoteResponse.routePlan is empty"));
    }
    let mode = parse::mode(Some(q.swap_mode.as_str()))?;
    if q.slippage_bps > parse::SLIPPAGE_MOST {
        return Err(Refused::bad("quoteResponse.slippageBps above 10000"));
    }
    if q.route_plan.len() > STEPS_ALL {
        return Err(Refused::bad(format!(
            "routePlan: {} steps, at most {STEPS} per route and {STEPS_ALL} in all",
            q.route_plan.len()
        )));
    }
    let mut routes: Vec<PinnedRoute> = vec![PinnedRoute {
        steps: Vec::new(),
        share_bps: 10_000,
    }];
    // The share the first step of each route carries: `bps`, else
    // `percent`.
    let mut shares: Vec<Option<u16>> = Vec::new();
    for (i, step) in q.route_plan.iter().enumerate() {
        let info = &step.swap_info;
        if ends(&routes, &q.output_mint) {
            routes.push(PinnedRoute {
                steps: Vec::new(),
                share_bps: 10_000,
            });
        }
        let first = routes.last().is_none_or(|route| route.steps.is_empty());
        if first {
            shares.push(step.bps.or(step.percent.map(|p| u16::from(p) * 100)));
        } else if step.percent.is_some_and(|p| p != 100) || step.bps.is_some_and(|b| b != 10_000) {
            return Err(Refused::bad(format!(
                "routePlan[{i}].percent: only the first step of a route carries its share"
            )));
        }
        let label = info
            .label
            .as_deref()
            .filter(|label| !label.is_empty())
            .ok_or_else(|| Refused::bad(format!("routePlan[{i}].swapInfo.label missing")))?;
        let (_, venue) = venues
            .named(label)
            .ok_or_else(|| Refused::bad(format!("unknown dex {}", echoed(label))))?;
        let Some(route) = routes.last_mut() else {
            break;
        };
        let previous = route.steps.last().map(|before| before.output.to_string());
        let expected = previous.as_deref().unwrap_or(&q.input_mint);
        if info.input_mint != expected {
            return Err(Refused::bad(format!(
                "routePlan[{i}].swapInfo.inputMint: a route is a chain, {} expected",
                echoed(expected)
            )));
        }
        if route.steps.len() >= STEPS {
            return Err(Refused::bad(format!(
                "routePlan[{i}]: a route has at most {STEPS} steps"
            )));
        }
        let field = |name: &str| Refused::bad(format!("routePlan[{i}].swapInfo.{name}"));
        route.steps.push(PinnedStep {
            pool: info.amm_key.parse().map_err(|_| field("ammKey"))?,
            venue: venue.id,
            input: info.input_mint.parse().map_err(|_| field("inputMint"))?,
            output: info.output_mint.parse().map_err(|_| field("outputMint"))?,
            amount_in: parse::amount(&info.in_amount)?,
            amount_out: parse::amount(&info.out_amount)?,
            walk_steps: info.walk_steps.filter(|turns| *turns > 0),
        });
    }
    if routes.iter().any(|route| {
        route
            .steps
            .last()
            .is_none_or(|last| last.output.to_string() != q.output_mint)
    }) {
        return Err(Refused::bad("routePlan: a route ends on outputMint"));
    }
    match routes.len() {
        1 => {
            if shares
                .first()
                .copied()
                .flatten()
                .is_some_and(|p| p != 10_000)
            {
                return Err(Refused::bad(
                    "routePlan: a single route is not a split: its percent is 100",
                ));
            }
        }
        2..=ROUTES => split(q, &mut routes, &shares, priced_fee(q, mode)?)?,
        _ => {
            return Err(Refused::bad(format!(
                "routePlan: at most {ROUTES} routes are served"
            )))
        }
    }
    let fee = priced_fee(q, mode)?;
    let (input, output) = ends_of(&routes);
    let (amount_in, amount_out) = match fee {
        Some((_, amount_in, amount_out)) => (amount_in, amount_out),
        None => sums(&routes),
    };
    let min_profit = q.min_profit.as_deref().map(parse::amount).transpose()?;
    quote::check_min_profit(input, output, mode, min_profit.is_some())?;
    if let Some(profit) = min_profit {
        if dad_assembler::cycle_floor(amount_in, amount_out, profit).is_none() {
            return Err(Refused::new(Code::NoCycle, ""));
        }
    }
    Ok(PinnedRoutes {
        input,
        output,
        mode,
        amount_in,
        amount_out,
        slippage_bps: q.slippage_bps,
        min_profit,
        routes,
        fee: fee.map(|(fee, _, _)| fee),
        // As the router has always read it: the digits alone, or no
        // amount asked.
        requested: q
            .requested_amount
            .as_deref()
            .and_then(|text| text.parse().ok()),
        quote_id: q
            .quote_id
            .as_deref()
            .and_then(parse::read_quote_id)
            .map(parse::quote_id),
    })
}

/// Whether the last route ends on the output mint: a step after it starts
/// another.
fn ends(routes: &[PinnedRoute], output_mint: &str) -> bool {
    routes
        .last()
        .and_then(|route| route.steps.last())
        .is_some_and(|last| last.output.to_string() == output_mint)
}

/// **Routes of a split this router serves**: not a cycle, each a share
/// between nothing and the whole, each from the input mint, adding up to
/// the quote's amounts, with the fee the program takes route by route
/// where the quote priced one ([`quote::served`]).
fn split(
    q: &QuoteResponse,
    routes: &mut [PinnedRoute],
    shares: &[Option<u16>],
    fee: Option<(PricedFee, u64, u64)>,
) -> Result<(), Refused> {
    let not_served = || Refused::bad("routePlan: not a split this router serves");
    let summed = |each: fn(&PinnedRoute) -> Option<u64>| {
        routes
            .iter()
            .map(each)
            .try_fold(0u64, |sum, amount| sum.checked_add(amount?))
    };
    let fee = fee.map(|(fee, _, _)| fee);
    let taken = match fee.filter(|fee| fee.on_input) {
        Some(fee) => routes.iter().try_fold(0u64, |sum, route| {
            sum.checked_add(fee.gross_in(route.steps.first()?.amount_in))
        }),
        None => summed(|route| route.steps.first().map(|step| step.amount_in)),
    };
    let paid = match fee.filter(|fee| !fee.on_input) {
        Some(fee) => routes.iter().try_fold(0u64, |sum, route| {
            sum.checked_add(fee.net_out(route.steps.last()?.amount_out))
        }),
        None => summed(|route| route.steps.last().map(|step| step.amount_out)),
    };
    if q.input_mint == q.output_mint
        || shares
            .iter()
            .any(|share| share.is_none_or(|bps| bps == 0 || bps >= 10_000))
        || routes.iter().any(|route| {
            route
                .steps
                .first()
                .is_none_or(|step| step.input.to_string() != q.input_mint)
        })
        || taken != Some(parse::amount(&q.in_amount)?)
        || paid != Some(parse::amount(&q.out_amount)?)
    {
        return Err(not_served());
    }
    for (route, share) in routes.iter_mut().zip(shares) {
        route.share_bps = share.unwrap_or(10_000);
    }
    Ok(())
}

/// **The fee a quote priced**, with the quote's two amounts it is in: there
/// where `platformFee.feeMint` is, the input or the output mint.
fn priced_fee(q: &QuoteResponse, mode: Mode) -> Result<Option<(PricedFee, u64, u64)>, Refused> {
    let Some(platform) = q.platform_fee.as_ref() else {
        return Ok(None);
    };
    let Some(mint) = platform.fee_mint.as_deref() else {
        return Ok(None);
    };
    let on_input = if mint == q.input_mint {
        true
    } else if mint == q.output_mint {
        false
    } else {
        return Err(Refused::bad(
            "quoteResponse.platformFee.feeMint is neither inputMint nor outputMint",
        ));
    };
    let input = parse::address(&q.input_mint, "quoteResponse.inputMint")?;
    let fee = PricedFee::resolve(mode, &input, platform.fee_bps, Some(on_input))?
        .filter(|fee| fee.bps == platform.fee_bps)
        .ok_or_else(|| {
            Refused::bad("quoteResponse.platformFee.feeBps is not a fee the program charges")
        })?;
    Ok(Some((
        fee,
        parse::amount(&q.in_amount)?,
        parse::amount(&q.out_amount)?,
    )))
}

/// The input of the first route and the output of the last.
fn ends_of(routes: &[PinnedRoute]) -> (Address, Address) {
    let input = routes
        .first()
        .and_then(|route| route.steps.first())
        .map_or_else(Address::default, |step| step.input);
    let output = routes
        .last()
        .and_then(|route| route.steps.last())
        .map_or_else(Address::default, |step| step.output);
    (input, output)
}

/// What the routes take and pay together, as their steps were quoted.
fn sums(routes: &[PinnedRoute]) -> (u64, u64) {
    routes.iter().fold((0u64, 0u64), |(taken, paid), route| {
        (
            taken.saturating_add(route.steps.first().map_or(0, |step| step.amount_in)),
            paid.saturating_add(route.steps.last().map_or(0, |step| step.amount_out)),
        )
    })
}

/// **A quote made for a build, as the routes to build**: its routes and
/// their steps by their venues' numbers; the amounts the fee is in where
/// the quote priced one, else what the routes take and pay; the amount
/// the request named. `Internal` for a step of a venue the build does not
/// have, which a search on the build's venues never answers.
pub fn of_answer(
    found: &Answer,
    asked: &QuoteAsk,
    venues: &Venues<'_>,
) -> Result<PinnedRoutes, Refused> {
    let mut routes = Vec::with_capacity(found.routes.len());
    for route in found.routes.iter() {
        let mut steps = Vec::with_capacity(route.steps.len());
        for step in route.steps.iter() {
            let Some(info) = venues.info(step.venue) else {
                return Err(Refused::new(
                    Code::Internal,
                    "a route names a venue this build does not have",
                ));
            };
            steps.push(PinnedStep {
                pool: step.pool,
                venue: info.id,
                input: step.input,
                output: step.output,
                amount_in: step.amount_in,
                amount_out: step.amount_out,
                walk_steps: step.walk_steps.filter(|turns| *turns > 0),
            });
        }
        routes.push(PinnedRoute {
            steps,
            share_bps: route.share_bps,
        });
    }
    let (amount_in, amount_out) = match asked.fee {
        Some(_) => {
            let served = quote::served(found, asked);
            (served.amount_in, served.amount_out)
        }
        None => sums(&routes),
    };
    Ok(PinnedRoutes {
        input: asked.ask.input,
        output: asked.ask.output,
        mode: asked.ask.mode,
        amount_in,
        amount_out,
        slippage_bps: asked.ask.slippage_bps,
        min_profit: asked.min_profit,
        routes,
        fee: asked.fee,
        requested: Some(asked.requested),
        quote_id: None,
    })
}

/// **The routes built, as a build's `routePlan` lists them**: each
/// route's share recomputed from what its first step takes, rounded, the
/// first step of each route of a split carrying it; the venue by its
/// label.
pub fn route_plan(routes: &PinnedRoutes, venues: &Venues<'_>) -> Vec<RoutePlanStep> {
    let split = routes.routes.len() > 1;
    let mut shares = [(100u8, 10_000u16); ROUTES];
    if split {
        let firsts: Vec<u64> = routes
            .routes
            .iter()
            .map(|route| route.steps.first().map_or(0, |step| step.amount_in))
            .collect();
        let bps = quote::shares_bps(&firsts);
        for (share, (percent, bps)) in shares
            .iter_mut()
            .zip(split_percent(&bps).into_iter().zip(bps))
        {
            *share = (percent, bps);
        }
    }
    routes
        .routes
        .iter()
        .enumerate()
        .flat_map(|(r, route)| {
            let (percent, bps) = shares.get(r).copied().unwrap_or((100, 10_000));
            route.steps.iter().enumerate().map(move |(at, step)| {
                let shared = at == 0 && split;
                RoutePlanStep {
                    swap_info: SwapInfo {
                        amm_key: step.pool.to_string(),
                        label: label(venues, step.venue),
                        input_mint: step.input.to_string(),
                        output_mint: step.output.to_string(),
                        in_amount: step.amount_in.to_string(),
                        out_amount: step.amount_out.to_string(),
                        walk_steps: step.walk_steps.filter(|turns| *turns > 0),
                        fee_amount: None,
                        fee_mint: None,
                        state_slot: None,
                        unverified: None,
                    },
                    percent: Some(if shared { percent } else { 100 }),
                    bps: Some(if shared { bps } else { 10_000 }),
                }
            })
        })
        .collect()
}

fn label(venues: &Venues<'_>, venue: VenueId) -> Option<String> {
    venues.label_by_id(venue).map(str::to_string)
}
