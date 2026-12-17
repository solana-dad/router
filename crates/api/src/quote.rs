//! **`/quote`, as pure functions**: a request read into what the search
//! is asked ([`read`]), a route served written as the answer clients have
//! always parsed ([`answer`]), and no route written as the error they have
//! always matched ([`refused`]).
//!
//! # What is read, in the order the router has always read it
//!
//! `inputMint`, `outputMint` (equal: a cycle), `swapMode` (`ExactIn`
//! where it is not named, and `exactIn`, `ExactOut`, `exactOut`),
//! `slippageBps` (50; over 10,000 a 400), `asLegacyTransaction` (`true` a
//! 400), the integrator's fee (`platformFeeBps`, `feeOnInput`), then the
//! venues (`includeDex`, `excludeDex`, `forJitoBundle`), the steps
//! (`maxHops`, which only tightens, and `onlyDirectRoutes`), whether a
//! split may be served (`allowSplit`, yes unless it says `false`), the keys a client
//! keeps (`reserveKeys`), and the trade's limits (`maxFeeBps`,
//! `maxImpactBps`, `acceptUnknownImpact`). Each refusal is a 400
//! `bad_request` with today's sentence.
//!
//! # The integrator's fee is in the amounts
//!
//! The `swap` program takes it ([`PricedFee`]): exact-in on the input, the
//! steps swap what is left of the deposit, and the search is asked for
//! that; exact-in on the output, the wallet receives what is left of the
//! last step's output; exact-out always on the input, the deposit the
//! least that leaves the first step its input. `inAmount` is what leaves
//! the wallet, `outAmount` what reaches it, `platformFee.amount` the fee
//! in the mint of its side: the numbers a build delivers and no other. A
//! fee's side is the input where the request does not say and the input
//! is SOL, USDC, USDT or USD1, else the output; an exact-out fee on the
//! output is refused. A split pays it route by route, as the program
//! takes it: on the input each route's deposit is the least that leaves
//! its first step what it takes, so `inAmount` can be a few atoms under
//! the amount asked. A cycle that pays on the net and loses on the gross
//! is no cycle.
//!
//! # What the answer says beside today's fields
//!
//! Each step what its venue kept and in which mint (`feeAmount`,
//! `feeMint`), the slot of the state it was priced on (`stateSlot`), and
//! whether its venue is one the build serves only when asked for by name
//! (`unverified`); the trade's fee as a share of it (`feeBps`) and its
//! impact with what it was measured against (`priceImpact`); the flags a
//! build must acknowledge, `migrating`, the pools of the pair that did not
//! price and why (`refusals`), the routes the limits declined
//! (`declinedRoutes`). `priceImpactPct` is the measured impact as a
//! fraction, `"0"` where nothing measured it.

use dad_search::guard::Limits;
use dad_search::route::{Answer, Ask, Deposit, NoAnswer, Route};
use dad_venue::{Address, Mode};

use crate::codes::Code;
use crate::labels::Venues;
use crate::parse::{self, Over, Refused};
use crate::shapes::{
    DeclinedRoute, Liquidity, PlatformFee, PriceImpact, QuoteRequest, QuoteResponse, RefusedPool,
    RoutePlanStep, SwapInfo,
};
use crate::PricedFee;

const BPS: u128 = 10_000;

/// **The mints a fee is taken on by default when it is the input**: SOL,
/// USDC, USDT and USD1. Elsewhere it is taken on the output.
pub const FEE_ON_INPUT: [Address; 4] = [
    Address::from_str_const("So11111111111111111111111111111111111111112"),
    Address::from_str_const("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"),
    Address::from_str_const("Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB"),
    Address::from_str_const("USD1ttGY1N17NEEHLmELoaybftRBUSErhqYiQzvEmuB"),
];

/// The most a fee takes: what the `swap` program's config may ever charge.
pub const FEE_MOST_BPS: u16 = dad_wire::consts::MAX_FEE_BPS_CAP;

impl PricedFee {
    /// **The fee a request asks for**, or none: 0 basis points is none;
    /// more than [`FEE_MOST_BPS`] is taken at it, as it has always been.
    /// Exact-out takes it on the input, and refuses it on the output;
    /// exact-in on the side asked, or by default on an input of
    /// [`FEE_ON_INPUT`].
    pub fn resolve(
        mode: Mode,
        input: &Address,
        bps: u16,
        on_input: Option<bool>,
    ) -> Result<Option<PricedFee>, Refused> {
        if bps == 0 {
            return Ok(None);
        }
        let on_input = match mode {
            Mode::ExactOut => match on_input {
                Some(false) => {
                    return Err(Refused::bad(
                        "an exact-out platform fee is charged on the input",
                    ))
                }
                _ => true,
            },
            Mode::ExactIn => on_input.unwrap_or_else(|| FEE_ON_INPUT.contains(input)),
        };
        Ok(Some(PricedFee {
            bps: bps.min(FEE_MOST_BPS),
            on_input,
        }))
    }

    /// The fee's measure as the program takes it: at most
    /// [`FEE_MOST_BPS`], whatever a caller wrote.
    pub fn taken_bps(&self) -> u16 {
        self.bps.min(FEE_MOST_BPS)
    }

    /// `⌊gross · bps / 10⁴⌋`: what the program takes of `gross`.
    pub fn of(&self, gross: u64) -> u64 {
        // Never above `gross`: it fits.
        (u128::from(gross) * u128::from(self.taken_bps()) / BPS) as u64
    }

    /// Exact-in: what the steps swap of a deposit `amount_in`.
    pub fn steps_in(&self, amount_in: u64) -> u64 {
        if self.on_input {
            amount_in - self.of(amount_in)
        } else {
            amount_in
        }
    }

    /// Exact-in: what reaches the wallet where the last step pays `out`.
    pub fn net_out(&self, out: u64) -> u64 {
        if self.on_input {
            out
        } else {
            out - self.of(out)
        }
    }

    /// **The least deposit that leaves the first step `first`** once the
    /// fee is taken from it: the smallest `G` with `G − ⌊G·bps/10⁴⌋ ≥
    /// first`, which leaves exactly `first`.
    pub fn gross_in(&self, first: u64) -> u64 {
        if first == 0 {
            return 0;
        }
        // G − ⌊G·b/10⁴⌋ = ⌈G·(10⁴ − b)/10⁴⌉ ≥ I  ⇔  G > (I − 1)·10⁴/(10⁴ − b).
        let keep = BPS - u128::from(self.taken_bps());
        let gross = (u128::from(first) - 1) * BPS / keep + 1;
        u64::try_from(gross).unwrap_or(u64::MAX)
    }
}

// ------------------------------------------------------------- the ask

/// **What a quote request asks**: the search's ask, and what the answer
/// is written with beside it.
///
/// The ask's `reserve_keys` are the client's own (`reserveKeys`): the keys
/// the fee and a tip add are counted by the build's shape of the route,
/// which is asked with [`QuoteAsk::fee`] and [`QuoteAsk::tip`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuoteAsk {
    /// What the search is asked: exact-in with a fee on the input, the
    /// amount the steps swap.
    pub ask: Ask,
    /// The integrator's fee the quote prices into its amounts.
    pub fee: Option<PricedFee>,
    /// The amount the request named.
    pub requested: u64,
    /// Minimum profit an exact-in cycle must pay, in atoms.
    pub min_profit: Option<u64>,
    /// The top of the range an exact-in cycle's input is picked in, from
    /// `requested`: the router quotes the input that pays most
    /// ([`most_paying`]).
    pub most: Option<u64>,
    /// The route will be sent in a bundle, with a tip.
    pub tip: bool,
}

/// **A quote request, read**: what the search is asked, or the 400 it is
/// refused with. `work` is the most pool quotes the search may spend. A
/// limit the request does not name is the default ([`Limits::DEFAULT`]).
pub fn read(req: &QuoteRequest, venues: &Venues<'_>, work: u32) -> Result<QuoteAsk, Refused> {
    read_with(req, venues, work, Limits::DEFAULT)
}

/// **A quote request, read**, a limit it does not name being the one of
/// `defaults` (the router's `guard` settings).
pub fn read_with(
    req: &QuoteRequest,
    venues: &Venues<'_>,
    work: u32,
    defaults: Limits,
) -> Result<QuoteAsk, Refused> {
    let input = parse::address(&req.input_mint, "inputMint")?;
    let output = parse::address(&req.output_mint, "outputMint")?;
    let mode = parse::mode(req.swap_mode.as_deref())?;
    let slippage_bps = parse::slippage(req.slippage_bps)?;
    check_min_profit(input, output, mode, req.min_profit.is_some())?;
    check_size(input, output, mode, req.amount, req.max_amount)?;
    middles(req)?;
    parse::not_legacy(req.as_legacy_transaction)?;
    let fee = PricedFee::resolve(
        mode,
        &input,
        req.platform_fee_bps.unwrap_or(0),
        req.fee_on_input,
    )?;
    let tip = req.for_jito_bundle == Some(true);
    let set = venue_set(venues, &req.include_dex, &req.exclude_dex, tip)?;
    Ok(QuoteAsk {
        ask: Ask {
            input,
            output,
            amount: searched(mode, req.amount, fee),
            mode,
            slippage_bps,
            max_steps: parse::steps(req.max_hops, req.only_direct_routes),
            venues: set,
            // A bundle's swaps take one route.
            split: req.allow_split != Some(false) && req.next.is_empty(),
            deposit: deposit(mode, req.amount, fee),
            reserve_keys: req.reserve_keys.unwrap_or(0),
            limits: parse::limits(
                req.max_fee_bps,
                req.max_impact_bps,
                req.accept_unknown_impact,
                defaults,
            ),
            work,
            until: None,
            sample_deep: false,
        },
        fee,
        requested: req.amount,
        min_profit: req.min_profit,
        most: req.max_amount,
        tip,
    })
}

/// The venues a request lets a route cross: those `includeDex` keeps, less
/// those `excludeDex` names, and with a bundle only those safe in one.
pub fn venue_set(
    venues: &Venues<'_>,
    include: &[String],
    exclude: &[String],
    bundle: bool,
) -> Result<dad_search::route::VenueSet, Refused> {
    let mut set = venues.exclude(venues.include(include)?, exclude);
    if bundle {
        let safe = venues.bundle();
        for place in 0..dad_search::route::VenueSet::PLACES {
            let at = dad_search::market::VenueIx(place);
            if !safe.has(at) {
                set = set.without(at);
            }
        }
    }
    Ok(set)
}

/// **The deposit the program takes a fee from**, as the search is told it
/// ([`Ask::deposit`](dad_search::route::Ask::deposit)): exact-in with a fee
/// on the input, the amount named; else none.
pub fn deposit(mode: Mode, amount: u64, fee: Option<PricedFee>) -> Option<Deposit> {
    match (mode, fee) {
        (Mode::ExactIn, Some(fee)) if fee.on_input => Some(Deposit {
            amount,
            fee_bps: fee.taken_bps(),
        }),
        _ => None,
    }
}

/// **What the search is asked to price**: exact-in with a fee on the
/// input, what the steps swap of the deposit; else the amount named.
pub fn searched(mode: Mode, amount: u64, fee: Option<PricedFee>) -> u64 {
    match (mode, fee) {
        (Mode::ExactIn, Some(fee)) => fee.steps_in(amount),
        _ => amount,
    }
}

// ---------------------------------------------------------- the answer

/// **What the wallet gives, receives and pays the integrator** for a
/// route served, the fee in the amounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Served {
    /// What leaves the wallet (`inAmount`).
    pub amount_in: u64,
    /// What reaches it (`outAmount`).
    pub amount_out: u64,
    /// The fee, in the mint of its side (`platformFee.amount`).
    pub fee: u64,
}

/// [`Served`] of an answer to `asked`.
///
/// - exact-in: the deposit is the amount named; the output is the last
///   step's less a fee on it;
/// - exact-in where a curve is bought to its end and takes less
///   ([`Answer::partial`]): the deposit is the one that leaves the steps
///   what they take, the fee charged on that and not on what was asked;
/// - exact-out: the deposit leaves the first step its input; the output
///   is what was named.
///
/// A split takes the fee route by route, as the program does, each
/// rounded down: on the input, each route's deposit is the least that
/// leaves its first step what it takes; on the output, each route's
/// output pays its own.
pub fn served(found: &Answer, asked: &QuoteAsk) -> Served {
    let fee = asked.fee;
    if found.routes.len() > 1 {
        return split_served(found, fee);
    }
    match asked.ask.mode {
        Mode::ExactIn if found.partial.is_some() => match fee {
            Some(f) if f.on_input => {
                let amount_in = f.gross_in(found.amount_in);
                Served {
                    amount_in,
                    amount_out: found.amount_out,
                    fee: amount_in - found.amount_in,
                }
            }
            _ => exact_in(fee, found.amount_in, found.amount_out),
        },
        Mode::ExactIn => exact_in(fee, asked.requested, found.amount_out),
        Mode::ExactOut => {
            let amount_in = fee.map_or(found.amount_in, |f| f.gross_in(found.amount_in));
            Served {
                amount_in,
                amount_out: found.amount_out,
                fee: amount_in - found.amount_in,
            }
        }
    }
}

/// [`Served`] of a split: see [`served`].
fn split_served(found: &Answer, fee: Option<PricedFee>) -> Served {
    let firsts = found
        .routes
        .iter()
        .filter_map(|route| route.steps.first().map(|step| step.amount_in));
    let lasts = found
        .routes
        .iter()
        .filter_map(|route| route.steps.last().map(|step| step.amount_out));
    match fee {
        None => Served {
            amount_in: found.amount_in,
            amount_out: found.amount_out,
            fee: 0,
        },
        Some(f) if f.on_input => {
            let amount_in = firsts.fold(0u64, |sum, first| sum.saturating_add(f.gross_in(first)));
            Served {
                amount_in,
                amount_out: found.amount_out,
                fee: amount_in.saturating_sub(found.amount_in),
            }
        }
        Some(f) => Served {
            amount_in: found.amount_in,
            amount_out: lasts
                .clone()
                .fold(0u64, |sum, out| sum.saturating_add(f.net_out(out))),
            fee: lasts.fold(0u64, |sum, out| sum.saturating_add(f.of(out))),
        },
    }
}

fn exact_in(fee: Option<PricedFee>, amount_in: u64, steps_out: u64) -> Served {
    match fee {
        None => Served {
            amount_in,
            amount_out: steps_out,
            fee: 0,
        },
        Some(f) if f.on_input => Served {
            amount_in,
            amount_out: steps_out,
            fee: f.of(amount_in),
        },
        Some(f) => Served {
            amount_in,
            amount_out: f.net_out(steps_out),
            fee: f.of(steps_out),
        },
    }
}

/// **What an answer is written with beside the route**: the quote's id,
/// its ticket where one was issued, and the seconds it took.
#[derive(Debug, Clone, PartialEq)]
pub struct Stamp {
    pub quote_id: u64,
    pub ticket: Option<String>,
    pub time_taken: f64,
}

/// `minProfit` is an output floor, expressed in the input mint's atoms.
pub(crate) fn check_min_profit(
    input: Address,
    output: Address,
    mode: Mode,
    given: bool,
) -> Result<(), Refused> {
    if given && (input != output || mode != Mode::ExactIn) {
        return Err(Refused::bad("minProfit requires an ExactIn cycle"));
    }
    Ok(())
}

/// `maxAmount` is the top of an exact-in cycle's size range, from
/// `amount`.
pub(crate) fn check_size(
    input: Address,
    output: Address,
    mode: Mode,
    amount: u64,
    most: Option<u64>,
) -> Result<(), Refused> {
    let Some(most) = most else {
        return Ok(());
    };
    if input != output || mode != Mode::ExactIn {
        return Err(Refused::bad("maxAmount requires an ExactIn cycle"));
    }
    if most < amount {
        return Err(Refused::bad("maxAmount is less than amount"));
    }
    Ok(())
}

/// The most swaps a quote's `next` names.
pub const NEXT_MOST: usize = 31;

/// **The amounts of the swaps that follow** ([`QuoteRequest::next`]), as
/// the request names them; none where it names none. A 400 where `next`
/// names more than [`NEXT_MOST`] or a zero, or follows an exact-out swap,
/// a cycle or a range.
pub fn next(req: &QuoteRequest) -> Result<&[u64], Refused> {
    let next = req.next.as_slice();
    if next.is_empty() {
        return Ok(next);
    }
    if next.len() > NEXT_MOST {
        return Err(Refused::bad(format!(
            "next: at most {NEXT_MOST} swaps follow a quote"
        )));
    }
    if next.contains(&0) {
        return Err(Refused::bad("next: an amount of zero"));
    }
    if parse::mode(req.swap_mode.as_deref())? != Mode::ExactIn {
        return Err(Refused::bad("next: the swaps that follow are exact in"));
    }
    if req.input_mint == req.output_mint || req.max_amount.is_some() {
        return Err(Refused::bad("next: a cycle is quoted alone"));
    }
    Ok(next)
}

/// The most middle mints a cycle's stream names.
pub const MIDDLES_MOST: usize = 8;

/// **A cycle's middle mints** (`middleMints`), read: on a cycle only, at
/// most [`MIDDLES_MOST`], each an address.
pub fn middles(req: &QuoteRequest) -> Result<Vec<Address>, Refused> {
    if req.middle_mints.is_empty() {
        return Ok(Vec::new());
    }
    if req.input_mint != req.output_mint {
        return Err(Refused::bad("middleMints requires a cycle"));
    }
    if req.middle_mints.len() > MIDDLES_MOST {
        return Err(Refused::bad(format!(
            "middleMints names {MIDDLES_MOST} mints at most"
        )));
    }
    req.middle_mints
        .iter()
        .map(|text| parse::address(text, "middleMints"))
        .collect()
}

/// The most sizes a cycle's range is quoted at ([`most_paying`]): two
/// ends and a golden section of what is left, to a ten-thousandth of the
/// size.
pub const SIZE_QUOTES: u32 = 32;

/// **The size in `[least, most]` that pays most**, where `profit` is what
/// a size pays (`None`: no answer there, worst of all): profit is concave
/// in the size of a cycle (each pool's output is concave in its input, so
/// a chain of them is too, and the input is linear), so a golden section
/// of the range finds its top. At most [`SIZE_QUOTES`] sizes are asked,
/// each once; the search stops where the range left is within a
/// ten-thousandth of its lower end, or two atoms. Of every size asked, the
/// one that paid most is answered, the least of equals.
pub fn most_paying(least: u64, most: u64, mut profit: impl FnMut(u64) -> Option<i128>) -> u64 {
    let asked = std::cell::Cell::new(0u32);
    let mut best = (i128::MIN, least);
    let mut at = |size: u64, best: &mut (i128, u64)| {
        asked.set(asked.get() + 1);
        let paid = profit(size).unwrap_or(i128::MIN);
        if paid > best.0 || (paid == best.0 && size < best.1) {
            *best = (paid, size);
        }
        paid
    };
    at(least, &mut best);
    if most <= least {
        return best.1;
    }
    at(most, &mut best);
    // 0.382 of the width in from each end.
    let inner = |a: u64, b: u64| (u128::from(b - a) * 382 / 1_000) as u64;
    let (mut a, mut b) = (least, most);
    let (mut c, mut d) = (a + inner(a, b), b - inner(a, b));
    let mut fc = at(c, &mut best);
    let mut fd = at(d, &mut best);
    while asked.get() < SIZE_QUOTES && c < d && b - a > (a / 10_000).max(2) {
        if fc >= fd {
            b = d;
            d = c;
            fd = fc;
            c = a + inner(a, b);
            if c >= d {
                break;
            }
            fc = at(c, &mut best);
        } else {
            a = c;
            c = d;
            fc = fd;
            d = b - inner(a, b);
            if c >= d {
                break;
            }
            fd = at(d, &mut best);
        }
    }
    best.1
}

impl QuoteAsk {
    /// **This ask at another size** of its range: the amount the request
    /// names, and the search's, with no range left to pick in.
    pub fn sized(&self, amount: u64) -> QuoteAsk {
        let mut at = *self;
        at.requested = amount;
        at.ask.amount = searched(self.ask.mode, amount, self.fee);
        at.ask.deposit = deposit(self.ask.mode, amount, self.fee);
        at.most = None;
        at
    }

    /// The quote's threshold on wallet amounts, or `no_cycle` if the
    /// cycle would not pay after the fee or falls short of its profit.
    pub fn threshold(&self, paid: Served) -> Result<u64, Code> {
        let ask = &self.ask;
        let threshold =
            dad_tx::quote::threshold(ask.mode, paid.amount_in, paid.amount_out, ask.slippage_bps);
        if ask.input != ask.output {
            return Ok(threshold);
        }
        if self.fee.is_some() && paid.amount_out <= paid.amount_in {
            return Err(Code::NoCycle);
        }
        match self.min_profit {
            Some(profit) if ask.mode == Mode::ExactIn => {
                let floor = dad_assembler::cycle_floor(paid.amount_in, paid.amount_out, profit)
                    .ok_or(Code::NoCycle)?;
                Ok(threshold.max(floor))
            }
            _ => Ok(threshold),
        }
    }
}

/// **A route served, written as `/quote` answers it**, or `no_cycle`.
pub fn answer(
    found: &Answer,
    asked: &QuoteAsk,
    venues: &Venues<'_>,
    stamp: &Stamp,
) -> Result<QuoteResponse, Refused> {
    let ask = &asked.ask;
    let served = served(found, asked);
    let threshold = asked
        .threshold(served)
        .map_err(|code| Refused::new(code, ""))?;
    let partial = ask.mode == Mode::ExactIn && found.partial.is_some();
    let measured = found.measured;
    Ok(QuoteResponse {
        input_mint: ask.input.to_string(),
        in_amount: served.amount_in.to_string(),
        output_mint: ask.output.to_string(),
        out_amount: served.amount_out.to_string(),
        other_amount_threshold: threshold.to_string(),
        min_profit: asked.min_profit.map(|profit| profit.to_string()),
        swap_mode: parse::mode_word(ask.mode).to_string(),
        slippage_bps: ask.slippage_bps,
        price_impact_pct: impact_pct(measured.impact.map(|i| i.bps)),
        route_plan: route_plan(&found.routes, venues),
        context_slot: Some(found.context_slot),
        time_taken: stamp.time_taken,
        platform_fee: asked.fee.map(|fee| PlatformFee {
            amount: served.fee.to_string(),
            fee_bps: fee.bps,
            fee_mint: Some(if fee.on_input { ask.input } else { ask.output }.to_string()),
        }),
        quote_id: Some(parse::quote_id(stamp.quote_id)),
        route_ticket: stamp.ticket.clone(),
        partial_fill: partial.then_some(true),
        requested_amount: partial.then(|| asked.requested.to_string()),
        spends_threshold: (ask.mode == Mode::ExactOut && found.spends_threshold).then_some(true),
        fee_bps: Some(measured.fee_bps),
        price_impact: measured.impact.map(|impact| PriceImpact {
            bps: impact.bps,
            against: impact.against.label().to_string(),
        }),
        flags: (!found.flags.is_empty())
            .then(|| found.flags.labels().map(str::to_string).collect()),
        migrating: found.migrating.then_some(true),
        refusals: (!found.refusals.is_empty()).then(|| {
            found
                .refusals
                .iter()
                .map(|refused| RefusedPool {
                    amm_key: refused.pool.to_string(),
                    label: venues.label(refused.venue).unwrap_or_default().to_string(),
                    code: Code::of_unpriced(&refused.why).code().to_string(),
                    detail: match &refused.why {
                        dad_search::route::Unpriced::Refused(why) => Some(why.detail()),
                        dad_search::route::Unpriced::Gated => None,
                    },
                })
                .collect()
        }),
        declined_routes: (!found.declined.is_empty()).then(|| {
            found
                .declined
                .iter()
                .map(|declined| {
                    let over = Over::of(&declined.why);
                    DeclinedRoute {
                        route_plan: route_plan(&declined.routes, venues),
                        in_amount: declined.amount_in.to_string(),
                        out_amount: declined.amount_out.to_string(),
                        fee_bps: declined.fee_bps,
                        code: Code::of_guard(&declined.why).code().to_string(),
                        measure: over.map(|o| o.measure),
                        limit: over.map(|o| o.limit),
                        against: over.and_then(|o| o.against).map(|a| a.label().to_string()),
                    }
                })
                .collect()
        }),
        fetching: None,
        next: None,
        build: None,
    })
}

/// **An impact as `priceImpactPct` writes it**: the fraction of the
/// basis points as exact decimal text, `"0"` where nothing measured it or
/// it is nothing.
pub fn impact_pct(bps: Option<u16>) -> String {
    let bps = bps.unwrap_or(0);
    if bps == 0 {
        return "0".to_string();
    }
    let whole = bps / 10_000;
    let part = bps % 10_000;
    let mut text = whole.to_string();
    if part != 0 {
        // The part's four digits, its zeros at the end left out.
        let digits = [part / 1_000, part / 100 % 10, part / 10 % 10, part % 10];
        let last = digits.iter().rposition(|digit| *digit != 0).unwrap_or(0);
        text.push('.');
        text.extend(
            digits[..=last]
                .iter()
                .map(|digit| char::from(b'0' + *digit as u8)),
        );
    }
    text
}

/// **The shares of routes that take `amounts`, in bps**: each but the
/// last rounded to the nearest, and the last the rest of 10,000. One
/// route, or none taking anything: 10,000 each.
pub fn shares_bps(amounts: &[u64]) -> Vec<u16> {
    let total: u128 = amounts.iter().map(|a| u128::from(*a)).sum();
    if amounts.len() < 2 || total == 0 {
        return vec![10_000; amounts.len()];
    }
    let mut left = 10_000u16;
    let mut bps: Vec<u16> = Vec::with_capacity(amounts.len());
    for (at, amount) in amounts.iter().enumerate() {
        let share = if at + 1 == amounts.len() {
            left
        } else {
            (((u128::from(*amount) * BPS + total / 2) / total) as u16).min(left)
        };
        left -= share;
        bps.push(share);
    }
    bps
}

/// **The shares of a split as `percent` writes them**: each share's
/// whole percents, the percents rounding left over to the largest
/// remainders (the first on a tie), and no route at 0: one taken from the
/// largest for it. They add up to 100. The exact share is in `bps`.
pub fn split_percent(bps: &[u16]) -> Vec<u8> {
    let mut percent: Vec<u8> = bps.iter().map(|b| (b / 100).min(100) as u8).collect();
    let given: u32 = percent.iter().map(|p| u32::from(*p)).sum();
    let mut order: Vec<usize> = (0..bps.len()).collect();
    order.sort_by_key(|at| (std::cmp::Reverse(bps[*at] % 100), *at));
    for at in order
        .into_iter()
        .take(100usize.saturating_sub(given as usize))
    {
        percent[at] += 1;
    }
    for at in 0..percent.len() {
        if percent[at] == 0 {
            if let Some(largest) =
                (0..percent.len()).max_by_key(|i| (percent[*i], std::cmp::Reverse(*i)))
            {
                percent[largest] -= 1;
                percent[at] = 1;
            }
        }
    }
    percent
}

/// **A route, or the routes of a split, as `routePlan` lists them**: every
/// step of the first route, then the next's; the first step of each
/// route of a split carries its share, every other step the whole.
pub fn route_plan(routes: &[Route], venues: &Venues<'_>) -> Vec<RoutePlanStep> {
    let mut shares = [(100u8, 10_000u16); dad_search::route::ROUTES_MOST];
    if routes.len() > 1 {
        let bps: Vec<u16> = routes.iter().map(|route| route.share_bps).collect();
        for (share, (percent, bps)) in shares
            .iter_mut()
            .zip(split_percent(&bps).into_iter().zip(bps))
        {
            *share = (percent, bps);
        }
    }
    routes
        .iter()
        .zip(shares)
        .flat_map(|(route, (percent, bps))| {
            route.steps.iter().enumerate().map(move |(at, step)| {
                let (percent, bps) = if at == 0 {
                    (percent, bps)
                } else {
                    (100, 10_000)
                };
                RoutePlanStep {
                    swap_info: SwapInfo {
                        amm_key: step.pool.to_string(),
                        label: venues.label(step.venue).map(str::to_string),
                        input_mint: step.input.to_string(),
                        output_mint: step.output.to_string(),
                        in_amount: step.amount_in.to_string(),
                        out_amount: step.amount_out.to_string(),
                        walk_steps: step.walk_steps.filter(|turns| *turns > 0),
                        fee_amount: Some(step.fee_amount.to_string()),
                        fee_mint: Some(step.fee_mint.to_string()),
                        state_slot: Some(step.state_slot),
                        unverified: step.unverified.then_some(true),
                    },
                    percent: Some(percent),
                    bps: Some(bps),
                }
            })
        })
        .collect()
}

// --------------------------------------------------------- no answer

/// **Why the search has no route, as the wire says it**: the code of the
/// answer ([`Code::of_answer`]), and what it names: the account a pool
/// misses, the accounts being read, a dust pool's number, a measure over
/// its limit.
pub fn refused(none: &NoAnswer, venues: &Venues<'_>) -> Refused {
    let mut refused = Refused::new(Code::of_answer(none), "");
    match none {
        NoAnswer::Refused(pool) => {
            if let dad_search::route::Unpriced::Refused(why) = &pool.why {
                refused.detail = why.detail();
                if let dad_venue::Refusal::NotHeld(account) | dad_venue::Refusal::Absent(account) =
                    why
                {
                    refused.names().account = Some(*account);
                }
            }
        }
        NoAnswer::Fetching(fetching) => refused.names().accounts = fetching.accounts.to_vec(),
        NoAnswer::LowLiquidity(dust) => {
            refused.names().liquidity = Some(Liquidity {
                venue: venues.label(dust.venue).unwrap_or_default().to_string(),
                hub_mint: dust.hub_mint.to_string(),
                hub_amount: dust.hub_amount.to_string(),
            });
        }
        NoAnswer::Declined(why, _) => refused.names().over = Over::of(why),
        NoAnswer::TransferGuard(mint) => refused.detail = mint.to_string(),
        NoAnswer::TokenProgramUnverified(program) => refused.detail = program.to_string(),
        NoAnswer::Unbuildable(word) => refused.detail = (*word).to_string(),
        // The counts, as a measure over its limit: the pools still behind
        // and the pools this request read.
        NoAnswer::GatedPast { behind, read } => {
            let count = |n: u32| u16::try_from(n).unwrap_or(u16::MAX);
            refused.detail = format!(
                "{behind} pools of the pair are not followed by the feed and still older than \
                 8 slots after the {read} this request read: what it read is held, so a \
                 request within 8 slots reads the next ones"
            );
            refused.names().over = Some(Over {
                measure: count(*behind),
                limit: count(*read),
                against: None,
            });
        }
        NoAnswer::ZeroAmount
        | NoAnswer::NothingToSell { .. }
        | NoAnswer::NoRoute
        | NoAnswer::NoCycle
        | NoAnswer::NoDepth
        | NoAnswer::Gated
        | NoAnswer::RereadBusy
        | NoAnswer::RereadUnanswered
        | NoAnswer::FilteredOut
        | NoAnswer::WorkSpent => {}
    }
    refused
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fee(bps: u16, on_input: bool) -> PricedFee {
        PricedFee { bps, on_input }
    }

    /// The program's arithmetic, at the boundaries: the least deposit
    /// leaves exactly the first step's input, and one atom less does not.
    #[test]
    fn the_fee_is_taken_as_the_program_takes_it() {
        for bps in [1, 30, 50, 999, 1_000] {
            let f = fee(bps, true);
            for first in [1u64, 2, 9_999, 10_000, 995_000_000, u64::MAX / 2] {
                let g = f.gross_in(first);
                assert_eq!(g - f.of(g), first, "{bps} {first}");
                assert!(g - 1 - f.of(g - 1) < first, "{bps} {first}");
            }
        }
        assert_eq!(fee(50, true).steps_in(1_000_000_000), 995_000_000);
        assert_eq!(fee(50, false).net_out(1_000_000), 995_000);
        assert_eq!(fee(50, true).gross_in(0), 0);
        let sol = FEE_ON_INPUT[0];
        let coin = Address::new_from_array([9; 32]);
        assert_eq!(
            PricedFee::resolve(Mode::ExactIn, &sol, 50, None).unwrap(),
            Some(fee(50, true))
        );
        assert_eq!(
            PricedFee::resolve(Mode::ExactIn, &coin, 50, None).unwrap(),
            Some(fee(50, false))
        );
        assert_eq!(
            PricedFee::resolve(Mode::ExactIn, &coin, 1_500, Some(true)).unwrap(),
            Some(fee(1_000, true))
        );
        assert_eq!(
            PricedFee::resolve(Mode::ExactIn, &coin, 0, Some(true)).unwrap(),
            None
        );
        assert_eq!(
            PricedFee::resolve(Mode::ExactOut, &coin, 50, None).unwrap(),
            Some(fee(50, true))
        );
        assert_eq!(
            PricedFee::resolve(Mode::ExactOut, &coin, 50, Some(false))
                .unwrap_err()
                .detail,
            "an exact-out platform fee is charged on the input"
        );
    }

    #[test]
    fn an_impact_is_written_as_its_fraction() {
        for (bps, text) in [
            (None, "0"),
            (Some(0), "0"),
            (Some(1), "0.0001"),
            (Some(12), "0.0012"),
            (Some(1_230), "0.123"),
            (Some(9_999), "0.9999"),
            (Some(10_000), "1"),
            (Some(u16::MAX), "6.5535"),
        ] {
            assert_eq!(impact_pct(bps), text, "{bps:?}");
        }
        // Every one as the formatting it replaced wrote it.
        for bps in 1..=u16::MAX {
            let (whole, part) = (bps / 10_000, bps % 10_000);
            let written = if part == 0 {
                whole.to_string()
            } else {
                format!("{whole}.{}", format!("{part:04}").trim_end_matches('0'))
            };
            assert_eq!(impact_pct(Some(bps)), written);
        }
        assert_eq!(split_percent(&[6_000, 4_000]), [60, 40]);
        assert_eq!(split_percent(&[10, 9_990]), [1, 99]);
        assert_eq!(split_percent(&[9_990, 10]), [99, 1]);
        assert_eq!(split_percent(&[3_349, 6_651]), [33, 67]);
        assert_eq!(split_percent(&[3_350, 6_650]), [34, 66]);
        assert_eq!(split_percent(&[3_334, 3_333, 3_333]), [34, 33, 33]);
        assert_eq!(
            split_percent(&[2_550, 2_550, 2_450, 2_450]),
            [26, 26, 24, 24]
        );
        assert_eq!(split_percent(&[9_970, 10, 10, 10]), [97, 1, 1, 1]);
    }
}
