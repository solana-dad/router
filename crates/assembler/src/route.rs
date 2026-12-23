//! **One route as one transaction**: [`build`].
//!
//! 1. **The legs**: each step's [`Pool::leg`](dad_venue::Pool::leg) on the
//!    pool as the search priced it, for the trader, the last one for the
//!    recipient; an exact-out route's head decided before
//!    ([`crate::exact_out`]).
//! 2. **The form**: the `swap` program for every route, and for a single
//!    step whose venue has a live row in the deploy's config; a single
//!    step whose venue has none, whose exact-in leg names no place for
//!    its input, or that takes lamports out of a System account
//!    ([`Pool::debits_a_system_account`](dad_venue::Pool::debits_a_system_account)),
//!    is sent as its own instruction alone ([`crate::direct`]). A route of
//!    several steps through a venue with no row is declined
//!    (`venue_not_allowed`), through such a step `unbuildable`.
//! 3. **The tip** first ([`crate::tip`]), **before** ([`crate::before`]),
//!    **the swap** ([`crate::swap_ix`], [`crate::claims`]), **after**
//!    ([`crate::after`]).
//! 4. **The budgets and the message** ([`crate::budget`]): the compute
//!    limit from what each leg declares, the `swap` instruction's own
//!    compute and every creation of a token account it carries; the bytes
//!    the accounts load; in a version 1 message both in its header, in
//!    version 0 as the compute budget program's instructions first. No
//!    lookup table: a version 1 message carries 64 keys, 64 instructions
//!    and 4,096 bytes inline, and a route past them is declined
//!    (`wire_limit`). The rent ([`crate::rent`]).
//!
//! Two routes are a split ([`crate::split`]): each route's parts are made
//! here ([`parts`]), and the split puts them in one transaction.

use std::borrow::Cow;

use dad_search::route::Fixed;
use dad_token::address::{TOKEN_2022_PROGRAM, WRAPPED_SOL_MINT};
use dad_tx::budget::Source;
use dad_tx::budget::{Creation, LegUnits};
use dad_tx::wire::{self as tx_wire, Version};
use dad_tx::{cost, ix};
use dad_venue::{
    Address, Clock, Decline, Held, Image, Instruction, Kept, Leg, LegReq, Mode, Query, TokenAccount,
};

use crate::before::Prelude;
use crate::budget::{Buffers, Counted};
use crate::claims::Boundary;
use crate::exact_out::{self, Head};
use crate::fee::{self, Amounts, Charge};
use crate::swap_ix::{self, Intermediate, SwapConfig, SwapLeg, Wire};
use crate::{
    after, budget, direct, recipient, rent, split, tip, BuildScratch, BuildShape, Built, Declined,
    Fact, Form, Planned, PlannedStep, Priority, Request, ROUTES,
};
use dad_token::pda::Atas;

/// The most steps the `swap` program runs in a route.
pub const MAX_STEPS: usize = 4;

/// The most lamports the payer may lose inside the `swap` instruction to
/// the rent its venues take: 0.1 SOL.
pub const PAYER_RENT_CAP: u64 = 100_000_000;

/// **A leg of the route, built**: the step it was built from, what it was
/// asked, and what its module answered.
pub(crate) struct Made<'a> {
    pub planned: &'a PlannedStep<'a>,
    pub req: LegReq,
    pub leg: Cow<'a, Leg>,
}

impl Made<'_> {
    /// What the leg may leave of its input in its source.
    pub fn keeps(&self, clock: &Clock) -> Kept {
        self.planned.pool.keeps_input(&Query {
            accounts: self.planned.accounts,
            clock,
            input: self.req.input,
            amount: self.req.amount_in,
            mode: self.req.mode,
            walk: self.req.walk,
        })
    }

    /// The leg takes the trader's own lamports: its input side is native.
    pub fn native_in(&self) -> bool {
        self.leg.source == self.req.trader
    }

    /// The leg pays the trader's own lamports: its output side is native.
    pub fn native_out(&self) -> bool {
        self.leg.destination == self.req.trader
    }

    /// What the leg brings to the compute limit.
    pub fn units(&self) -> LegUnits {
        let units = LegUnits::of(self.planned.pool.info(), &self.req, &self.leg);
        // Its program was upgraded since its model was measured.
        match self.planned.step.unverified {
            true => units.unlisted(),
            false => units,
        }
    }
}

/// **An account in the middle of a route**: the trader's token account of
/// a mint one leg delivers and the next spends, neither the route's input
/// nor its output; and the step whose pool holds that mint.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Middle {
    pub account: Address,
    pub mint: Address,
    pub token_program: Address,
    pub step: usize,
    /// What the legs that take from it may leave there.
    pub keeps: Kept,
}

/// **A priced route as one unsigned transaction**, or why it is not
/// built: one route, or the two of a split.
///
/// Nothing here reads the chain, signs or sends: what is known of the
/// wallet comes from the request ([`crate::WalletFacts`]), of the pools
/// from what each step hands with it ([`PlannedStep::accounts`]).
pub fn build(
    routes: &[Planned<'_>],
    req: &Request<'_>,
    scratch: &mut BuildScratch,
) -> Result<Built, Declined> {
    let (assembly, outcome) = assemble(routes, req, &Modules, &mut scratch.addresses, false)?;
    finish(assembly, outcome, &steps_of(routes), req, scratch)
}

/// **Where a build's legs come from**: each step's module
/// ([`Modules`]), or for what a route costs a leg kept for the made-up
/// wallet ([`crate::LegShape`]).
pub(crate) trait Legs {
    fn leg(
        &self,
        planned: &PlannedStep<'_>,
        req: &LegReq,
        clock: &Clock,
    ) -> Result<Cow<'_, Leg>, Decline>;
}

/// Each leg as its step's module builds it ([`dad_venue::Pool::leg`]).
pub(crate) struct Modules;

impl Legs for Modules {
    fn leg(
        &self,
        planned: &PlannedStep<'_>,
        req: &LegReq,
        clock: &Clock,
    ) -> Result<Cow<'_, Leg>, Decline> {
        planned
            .pool
            .leg(req, planned.accounts, clock)
            .map(Cow::Owned)
    }
}

/// The steps of each route, the first route's first.
pub(crate) fn steps_of<'r, 'a>(routes: &'r [Planned<'a>]) -> Fixed<&'r [PlannedStep<'a>], ROUTES> {
    let mut out = Fixed::new();
    for route in routes {
        let _ = out.push(route.steps);
    }
    out
}

/// **A transaction's instructions before its budget**, and what is said
/// of it: one route, or the two of a split.
pub(crate) fn assemble(
    routes: &[Planned<'_>],
    req: &Request<'_>,
    legs: &dyn Legs,
    addresses: &mut Atas,
    shaping: bool,
) -> Result<(Assembly, Outcome), Declined> {
    match routes {
        [route] => one(route.steps, req, legs, addresses, shaping),
        [] => Err(Declined::Unbuildable("no route to build")),
        many if many.len() <= ROUTES => split::assemble(many, req, legs, addresses, shaping),
        _ => Err(Declined::Unbuildable(
            "more than four routes in one transaction",
        )),
    }
}

/// Why an exact-in leg cannot go inside a route: it names no place for
/// what the step before delivers.
const NO_PLACE_FOR_INPUT: &str = "an exact-in leg names no place for its input";

/// **One route**: through the `swap` program, or a single step on a venue
/// the deploy's config has no live row for, or whose leg names no place
/// for its input, as its own instruction.
fn one(
    steps: &[PlannedStep<'_>],
    req: &Request<'_>,
    legs: &dyn Legs,
    addresses: &mut Atas,
    shaping: bool,
) -> Result<(Assembly, Outcome), Declined> {
    check(steps)?;
    guards(steps)?;
    recipient::check(steps, req)?;
    let config = SwapConfig::read(req.deploy)?;
    if let [alone] = steps {
        let info = alone.pool.info();
        if req.min_profit.is_none()
            && (swap_ix::row_of(&config, &info.program, info.id).is_none()
                || alone.pool.debits_a_system_account(&alone.step.input))
        {
            if alone.pool.requires_swap_program() {
                return Err(Declined::VenueNotAllowed(info.id));
            }
            return direct::assemble(alone, req, legs, addresses, shaping);
        }
    }
    let parts = match parts(steps, req, config, 0, legs, addresses) {
        // A single step whose leg names no place for its input (its
        // program counts the input in units a route's atoms are not) is
        // sent alone, as a step of a venue with no row is.
        Err(Declined::Leg {
            why: Decline::Layout(NO_PLACE_FOR_INPUT),
            ..
        }) if steps.len() == 1 && req.min_profit.is_none() => {
            return direct::assemble(&steps[0], req, legs, addresses, shaping);
        }
        parts => parts?,
    };
    let mut prelude = Prelude::new(shaping);
    prelude.route(
        &parts.legs,
        &req.payer,
        &req.recipient,
        parts.fee_account.as_ref(),
        req.wallet,
        addresses,
    )?;
    prelude.sync(&parts.legs, req.wallet);
    if parts.wraps(req) {
        prelude.wrap(
            &req.trader,
            &parts.source_account,
            &parts.source.token_program,
            parts.amounts.seed,
        );
    }
    let closes = after::closes(
        &parts.legs,
        &parts.middles,
        &prelude,
        req.wrap_sol,
        &req.payer,
    );
    let mut instructions = std::mem::take(&mut prelude.instructions);
    let mut swaps = Fixed::new();
    let _ = swaps.push(instructions.len());
    instructions.push(parts.swap);
    let scan = swap_ix::scan_units(swap_ix::guarded(&config), after::most(&parts.legs));
    instructions.extend(closes);
    let mut units: Vec<LegUnits> = Vec::with_capacity(parts.legs.len() + 1);
    units.extend(parts.legs.iter().map(Made::units));
    units.push(LegUnits::Model(parts.envelope.saturating_add(scan)));
    let native = parts.legs.len() == 1
        && parts
            .legs
            .first()
            .is_some_and(|made| made.native_in() || made.native_out());
    let shape = if parts.head != Head::Chain {
        BuildShape::ExactOut
    } else if native {
        BuildShape::NativeExactIn
    } else {
        BuildShape::TokenExactIn
    };
    Ok((
        Assembly {
            instructions,
            swaps,
            creations: prelude.creations,
            units,
            known: prelude.known,
            payer_rent: parts.payer_rent,
        },
        Outcome {
            form: Form::Route,
            shape,
            amount_in: parts.amounts.deposit,
            amount_out: parts.amounts.amount_out,
            min_return: parts.amounts.min_return,
            max_amount_in: parts.amounts.seed,
            spends_threshold: exact_out::spends_cap(parts.head, req.mode),
        },
    ))
}

/// What a route must be before anything is built on it: one step at least
/// and no more than the program runs, each of something, each starting
/// from the mint the step before delivered.
pub(crate) fn check(steps: &[PlannedStep<'_>]) -> Result<(), Declined> {
    if steps.is_empty() {
        return Err(Declined::Unbuildable("a route of no step"));
    }
    if steps.len() > MAX_STEPS {
        return Err(Declined::ProgramHopLimit);
    }
    if steps
        .iter()
        .any(|planned| planned.step.amount_in == 0 || planned.step.amount_out == 0)
    {
        return Err(Declined::Unbuildable("a step of nothing"));
    }
    if steps
        .windows(2)
        .any(|pair| pair[0].step.output != pair[1].step.input)
    {
        return Err(Declined::Unbuildable("the steps do not chain"));
    }
    Ok(())
}

/// **A mint whose transfers are stopped** stops the route
/// (`transfer_guard`): paused by its issuer, calling a program on every
/// transfer, or not transferable at all. Only a Token-2022 mint carries
/// such a guard; one whose bytes are not held is let through, as a quote
/// lets it, and one whose bytes do not read is stopped.
pub(crate) fn guards(steps: &[PlannedStep<'_>]) -> Result<(), Declined> {
    for planned in steps {
        for mint in [planned.step.input, planned.step.output] {
            let Held::Present(account) = planned.accounts.get(&mint) else {
                continue;
            };
            if account.owner != TOKEN_2022_PROGRAM {
                continue;
            }
            match dad_token::mint::transfer_guards(&account.data) {
                Ok(guards) if !guards.blocks_transfer() => {}
                _ => return Err(Declined::TransferGuard(mint)),
            }
        }
    }
    Ok(())
}

/// **The legs of a route**, each built by its module.
fn legs<'a>(
    steps: &'a [PlannedStep<'a>],
    req: &Request<'_>,
    head: Head,
    seed: u64,
    route: u8,
    source: &'a dyn Legs,
    addresses: &mut Atas,
) -> Result<Vec<Made<'a>>, Declined> {
    let mut legs = Vec::with_capacity(steps.len());
    let fed = turns_fed(steps, req, head, seed)?;
    for (at, planned) in steps.iter().enumerate() {
        let step = planned.step;
        let place = u8::try_from(at).unwrap_or(u8::MAX);
        let pins = head.pins(at);
        let amount_out = match head {
            Head::Pinned(out) if at == 0 => out,
            _ => step.amount_out,
        };
        let leg_req = LegReq {
            trader: req.trader,
            recipient: if at + 1 == steps.len() {
                req.recipient
            } else {
                req.trader
            },
            payer: req.payer,
            input: step.input,
            output: step.output,
            amount_in: step.amount_in,
            amount_out,
            slippage_bps: req.slippage_bps,
            mode: if pins { Mode::ExactOut } else { Mode::ExactIn },
            walk_steps: match (step.walk_steps, fed.get(at).copied().flatten()) {
                (Some(quoted), Some(fed)) => Some(quoted.max(fed)),
                (quoted, _) => quoted,
            },
            walk: step.walk,
        };
        // Its wallets' accounts, remembered as the build's own are.
        let leg = addresses
            .lent(|| source.leg(planned, &leg_req, req.clock))
            .map_err(|why| Declined::Leg {
                route,
                step: place,
                why,
            })?;
        // A pinned leg goes as its venue wrote it; any other is fed what
        // the step before delivered, at the place its module names.
        match (pins, leg.amount_in_at) {
            (true, Some(_)) => {
                return Err(Declined::Wire(
                    "a leg that pins its output names a place for its input",
                ))
            }
            (false, None) => {
                return Err(Declined::Leg {
                    route,
                    step: place,
                    why: Decline::Layout(NO_PLACE_FOR_INPUT),
                })
            }
            _ => {}
        }
        legs.push(Made {
            planned,
            req: leg_req,
            leg,
        });
    }
    // A leg that pays the trader's own lamports and takes rent from them
    // in its call delivers the leg after it less than its step, by up to
    // that rent: the steps after it were priced on the whole, and the
    // route would end under its floor. Last in a route, its rent lowers
    // the floor instead; paid ahead, in its `before`, it is no part of
    // what it delivers.
    if swap_ix::rent_before_another(
        legs.iter()
            .map(|made| (made.native_out(), made.leg.rent_in_swap())),
    ) {
        return Err(Declined::Unbuildable(swap_ix::RENT_BEFORE_ANOTHER));
    }
    Ok(legs)
}

/// **The turns each walking leg of an exact-out chain walks at the most it
/// is fed**, where its quote's may be fewer. The chain is fed the most the
/// wallet accepted, `seed`, up to twice its quote, and each leg after the
/// first what the one before pays for that: each is asked of its pool
/// again, exact in at the walk its step was priced with. A leg that walks
/// is declared from its turns ([`dad_tx::budget::LegUnits::Walked`]), and
/// fed past its quote's it walks more: measured on a recorded pool of bins
/// of SOL against USDC (`conformance/tests/route.rs`), a leg declared from
/// one turn runs fed up to seven, and out of compute at eight.
///
/// After a pinned head, the steps are fed the pin, the margin over their
/// quote, at most 25 basis points: within what the limit's margin covers
/// there, and they keep their quotes' turns, as does every leg of an
/// exact-in route.
///
/// A leg its pool does not price at what the chain feeds it, where it or
/// a leg after it walks, is declined (`unbuildable`): its turns there are
/// not known, and a guess is not declared.
fn turns_fed(
    steps: &[PlannedStep<'_>],
    req: &Request<'_>,
    head: Head,
    seed: u64,
) -> Result<[Option<u16>; MAX_STEPS], Declined> {
    let mut out = [None; MAX_STEPS];
    if req.mode != Mode::ExactOut || head != Head::Chain {
        return Ok(out);
    }
    let mut fed = seed;
    for (at, (place, planned)) in out.iter_mut().zip(steps).enumerate() {
        let quoted = planned.pool.quote(&dad_venue::Query {
            accounts: planned.accounts,
            clock: req.clock,
            input: planned.step.input,
            amount: fed,
            mode: Mode::ExactIn,
            walk: planned.step.walk,
        });
        let Ok(quoted) = quoted else {
            let walks = steps
                .get(at..)
                .is_some_and(|rest| rest.iter().any(|later| later.step.walk_steps.is_some()));
            if walks {
                return Err(Declined::Unbuildable(
                    "a walking leg of an exact-out chain does not price at what the chain feeds it",
                ));
            }
            break;
        };
        *place = quoted.walk_steps;
        fed = quoted.amount;
    }
    Ok(out)
}

/// The accounts in the middle of a route, each once, in the order the
/// legs reach them.
fn middles(legs: &[Made<'_>], clock: &Clock) -> Fixed<Middle, { MAX_STEPS - 1 }> {
    let mut out: Fixed<Middle, { MAX_STEPS - 1 }> = Fixed::new();
    let (Some(first), Some(last)) = (legs.first(), legs.last()) else {
        return out;
    };
    for (at, pair) in legs.windows(2).enumerate() {
        let (made, next) = (&pair[0], &pair[1]);
        let mint = made.req.output;
        if mint == first.req.input || mint == last.req.output {
            continue;
        }
        let (account, token_program) = if !made.native_out() {
            (made.leg.destination, made.leg.output_token_program)
        } else if !next.native_in() {
            (next.leg.source, next.leg.input_token_program)
        } else {
            // Native on both sides: the lamports stay the trader's, and
            // there is no account.
            continue;
        };
        if out.iter().any(|middle| middle.account == account) {
            continue;
        }
        let _ = out.push(Middle {
            account,
            mint,
            token_program,
            step: at,
            keeps: legs[at + 1..]
                .iter()
                .filter(|made| made.leg.source == account)
                .map(|made| made.keeps(clock))
                .max()
                .unwrap_or(Kept::Nothing),
        });
    }
    out
}

/// Why a route is not built through an account in the middle that would
/// be made for it and stay open.
const DUST_IN_A_NEW_ACCOUNT: &str =
    "a step may leave dust in an account the route would have to create";

/// **An account in the middle that a leg may leave dust in** is one the
/// wallet has: one the transaction makes could not be closed over the
/// dust, and its rent (0.002 SOL) is more than a route is worth taking for.
/// Wrapped SOL alone closes with a balance ([`after::closes`]). A shape
/// knows of no account, so a search is never served such a place.
fn dust_has_a_home(middles: &[Middle], req: &Request<'_>) -> Result<(), Declined> {
    let homeless = middles.iter().any(|middle| {
        middle.keeps == Kept::Dust
            && middle.mint != WRAPPED_SOL_MINT
            && req.wallet.fact(&middle.account) != Fact::Exists
    });
    if homeless {
        return Err(Declined::Unbuildable(DUST_IN_A_NEW_ACCOUNT));
    }
    Ok(())
}

/// **A Token-2022 mint at an end of the route that the deploy's config
/// denies** (`MintExtensionDenied` on chain): an extension of the config's
/// mask, a transfer hook only where a program is set, a default state only
/// where it is frozen. A mint whose extensions do not read is denied, as
/// the program denies it; one whose bytes are not held is let through.
fn denied(
    steps: &[PlannedStep<'_>],
    ends: [(&Boundary, usize); 2],
    mask: u64,
) -> Result<(), Declined> {
    for (end, step) in ends {
        if end.native || end.token_program != TOKEN_2022_PROGRAM {
            continue;
        }
        let Some(Held::Present(account)) = steps.get(step).map(|p| p.accounts.get(&end.mint))
        else {
            continue;
        };
        if swap_ix::denies(&account.data, mask) {
            return Err(Declined::Wire("MintExtensionDenied"));
        }
    }
    Ok(())
}

/// **A route's parts, through the `swap` program**: its legs, its `swap`
/// instruction, and what goes around it; one route of a transaction, or
/// one of the two of a split.
pub(crate) struct Parts<'a> {
    pub legs: Vec<Made<'a>>,
    pub swap: Instruction,
    pub middles: Fixed<Middle, { MAX_STEPS - 1 }>,
    pub amounts: Amounts,
    pub head: Head,
    pub source: Boundary,
    /// The account the first leg takes from.
    pub source_account: Address,
    /// The fee's token account, where the fee is paid in a token.
    pub fee_account: Option<TokenAccount>,
    /// The rent the legs' own instructions take: in their `before` and in
    /// the `swap` instruction.
    pub payer_rent: u64,
    /// The `swap` instruction's own compute ([`swap_ix::envelope_units`]),
    /// but the guard's reading of the instructions after it, which the
    /// transaction's assembly adds at the most ([`swap_ix::scan_units`],
    /// [`after::most`]).
    pub envelope: u32,
}

impl Parts<'_> {
    /// Native SOL is wrapped into the source before the route: it starts
    /// from wrapped SOL in a token account, and the request asks for it.
    pub fn wraps(&self, req: &Request<'_>) -> bool {
        self.source.mint == WRAPPED_SOL_MINT && !self.source.native && req.wrap_sol
    }
}

/// **A route's parts**: its legs, its `swap` instruction and what each
/// end, the fee and the program's own compute need. `route` is its place
/// in the transaction, which a leg's decline names.
pub(crate) fn parts<'a>(
    steps: &'a [PlannedStep<'a>],
    req: &Request<'_>,
    config: SwapConfig<'_>,
    route: u8,
    source: &'a dyn Legs,
    addresses: &mut Atas,
) -> Result<Parts<'a>, Declined> {
    if req.trader != req.payer {
        return Err(Declined::Wire(
            "a route through the swap program has one signer, who pays",
        ));
    }
    if config.view.paused() {
        return Err(Declined::RouterConfig("the swap program is paused"));
    }
    for planned in steps {
        let info = planned.pool.info();
        if swap_ix::row_of(&config, &info.program, info.id).is_none() {
            return Err(Declined::VenueNotAllowed(info.id));
        }
        if planned.pool.debits_a_system_account(&planned.step.input) {
            return Err(Declined::Unbuildable(
                "a step that takes lamports out of a System account is sent alone",
            ));
        }
    }
    let (first, last) = match (steps.first(), steps.last()) {
        (Some(first), Some(last)) => (first.step, last.step),
        _ => return Err(Declined::Unbuildable("a route of no step")),
    };
    let charge = Charge::of(req)?;
    let mut amounts = Amounts::of(
        req.mode,
        req.slippage_bps,
        charge.as_ref(),
        first.amount_in,
        last.amount_out,
    )?;
    if let Some(profit) = req.min_profit {
        if req.mode != Mode::ExactIn || first.input != last.output {
            return Err(Declined::Unbuildable(
                "a profit floor requires an exact-in cycle",
            ));
        }
        let floor = crate::cycle_floor(amounts.deposit, amounts.amount_out, profit)
            .ok_or(Declined::NoCycle)?;
        amounts.min_return = amounts.min_return.max(floor);
    }
    let head = exact_out::head(req.mode, steps, req.slippage_bps, amounts.deposit);
    let mut legs = legs(steps, req, head, amounts.seed, route, source, addresses)?;
    let (first_leg, last_leg) = match (legs.first(), legs.last()) {
        (Some(first), Some(last)) => (first, last),
        _ => return Err(Declined::Unbuildable("a route of no step")),
    };
    let source = Boundary {
        mint: first.input,
        token_program: first_leg.leg.input_token_program,
        native: first_leg.native_in(),
    };
    let destination = Boundary {
        mint: last.output,
        token_program: last_leg.leg.output_token_program,
        native: last_leg.native_out(),
    };
    let source_account = first_leg.leg.source;
    denied(
        steps,
        [(&source, 0), (&destination, steps.len() - 1)],
        config.view.t22_denied_ext(),
    )?;

    let mut fee_wire = None;
    let mut fee_account = None;
    if let Some(charge) = &charge {
        swap_ix::fee_authority(&config, &charge.wallet)?;
        let side = if charge.on_input { source } else { destination };
        let least = fee::least(charge, amounts.deposit, amounts.min_return);
        let account = fee::account(
            charge,
            fee::Side {
                mint: side.mint,
                token_program: side.token_program,
                native: side.native,
            },
            least,
            req.wallet,
            req.rent,
            addresses,
        )?;
        fee_wire = Some((account, charge.bps, charge.on_input));
        if !side.native {
            fee_account = Some(TokenAccount {
                address: account,
                owner: charge.wallet,
                mint: side.mint,
                token_program: side.token_program,
            });
        }
    }

    let seed = i64::try_from(amounts.seed)
        .map_err(|_| Declined::Wire("the deposit does not fit a claim's box"))?;
    // A first leg that may leave part of its input spends at most the
    // seed, as an exact-out route does; the floor holds the trader.
    let keeps = legs
        .first()
        .is_some_and(|made| made.keeps(req.clock) != Kept::Nothing);
    let source_box = match req.mode {
        Mode::ExactIn if !keeps => (-seed, -seed),
        Mode::ExactIn | Mode::ExactOut => (-seed, 0),
    };
    let payer_rent = legs
        .iter()
        .fold(0u64, |sum, made| sum.saturating_add(made.leg.payer_rent));
    // The program measures the payer across the `swap` instruction alone:
    // what a leg's `before` pays ahead never reaches it, and is no room.
    let in_swap = legs.iter().fold(0u64, |sum, made| {
        sum.saturating_add(made.leg.rent_in_swap())
    });
    let middles = middles(&legs, req.clock);
    dust_has_a_home(&middles, req)?;
    let routes = [steps];
    // Each leg as the program runs it: its bytes moved out of a leg its
    // module built, borrowed from one kept for a shape.
    let mut data: [Cow<'_, [u8]>; MAX_STEPS] = Default::default();
    for (bytes, made) in data.iter_mut().zip(legs.iter_mut()) {
        *bytes = match &mut made.leg {
            Cow::Owned(leg) => Cow::Owned(std::mem::take(&mut leg.swap.data)),
            Cow::Borrowed(leg) => {
                let leg: &Leg = leg;
                Cow::Borrowed(&leg.swap.data[..])
            }
        };
    }
    let mut wire_legs: [SwapLeg<'_>; MAX_STEPS] = std::array::from_fn(|_| SwapLeg::empty());
    for ((place, made), bytes) in wire_legs.iter_mut().zip(&legs).zip(&mut data) {
        *place = SwapLeg {
            venue: made.planned.pool.info().id,
            program: made.leg.swap.program_id,
            accounts: &made.leg.swap.accounts,
            data: std::mem::take(bytes),
            amount_in_at: made.leg.amount_in_at,
            amount_in_mask: made.leg.amount_in_mask,
            amount_in_divisor: made.planned.pool.amount_in_divisor(&made.req.input),
            source: made.leg.source,
            destination: made.leg.destination,
            amount_in: made.planned.step.amount_in,
            amount_out: made.planned.step.amount_out,
            rent_in_swap: made.leg.rent_in_swap(),
        };
    }
    let mut intermediates = [Intermediate::default(); MAX_STEPS - 1];
    for (place, middle) in intermediates.iter_mut().zip(middles.iter()) {
        *place = Intermediate {
            account: middle.account,
            fresh: req.wallet.fact(&middle.account) == Fact::Absent,
        };
    }
    let (swap, envelope) = swap_ix::encode(
        &mut Wire {
            config,
            payer: req.payer,
            recipient: req.recipient,
            legs: &mut wire_legs[..legs.len()],
            seed: amounts.seed,
            source_box,
            min_return: amounts.min_return,
            strict_return: req.min_profit.is_some(),
            source,
            destination,
            fee: fee_wire,
            intermediates: &intermediates[..middles.len()],
            allowance: in_swap.min(PAYER_RENT_CAP),
            slippage_bps: req.slippage_bps,
        },
        addresses,
        &|key| account_len(&routes, req, key),
        &|mint| mint_of(&routes, mint),
    )?;
    Ok(Parts {
        legs,
        swap,
        middles,
        amounts,
        head,
        source,
        source_account,
        fee_account,
        payer_rent,
        envelope,
    })
}

/// **A transaction's instructions before its budget**, and what the
/// budget is counted from.
pub(crate) struct Assembly {
    /// Every instruction but the compute budget's and the tip.
    pub instructions: Vec<Instruction>,
    /// Where the swaps are among them: one, or those of a split.
    pub swaps: Fixed<usize, ROUTES>,
    /// Every creation of a token account the instructions carry.
    pub creations: Vec<Creation>,
    /// What each leg declares, and the `swap` instruction's own compute.
    pub units: Vec<LegUnits>,
    /// Every creation's state was read in this request.
    pub known: bool,
    /// The rent the legs' own instructions take.
    pub payer_rent: u64,
}

/// **What a build says of the route it built.**
pub(crate) struct Outcome {
    pub form: Form,
    pub shape: BuildShape,
    pub amount_in: u64,
    pub amount_out: u64,
    pub min_return: u64,
    pub max_amount_in: u64,
    pub spends_threshold: bool,
}

/// Every step of `routes`, the first route's first.
pub(crate) fn every<'r, 'a>(
    routes: &'r [&'r [PlannedStep<'a>]],
) -> impl Iterator<Item = &'r PlannedStep<'a>> + 'r {
    routes.iter().flat_map(|steps| steps.iter())
}

/// The length of an account a step's caller holds, and the config's own.
pub(crate) fn account_len(
    routes: &[&[PlannedStep<'_>]],
    req: &Request<'_>,
    key: &Address,
) -> Option<usize> {
    if *key == req.deploy.config {
        return Some(req.deploy.config_data.len());
    }
    every(routes).find_map(|planned| match planned.accounts.get(key) {
        Held::Present(account) => Some(account.data.len()),
        Held::Absent | Held::NotHeld => None,
    })
}

/// A mint a step's caller holds: its owner, and the extensions its bytes
/// carry as the program's gate counts them.
fn mint_of(routes: &[&[PlannedStep<'_>]], mint: &Address) -> Option<(Address, u64)> {
    every(routes).find_map(|planned| match planned.accounts.get(mint) {
        Held::Present(account) => {
            Some((account.owner, dad_wire::budget::tlv_entries(&account.data)))
        }
        Held::Absent | Held::NotHeld => None,
    })
}

/// The image of a program the transaction names: the `swap` program's at
/// its deploy's length; each venue's and what its instruction names, as
/// its module declares them, and the programs `dad-tx` writes
/// instructions for as it declares them; each of those at no less than
/// the length the caller read of the account its code is in
/// ([`Request::images`]).
pub(crate) fn image_of(
    routes: &[&[PlannedStep<'_>]],
    req: &Request<'_>,
    program: &Address,
) -> Option<Image> {
    if *program == req.deploy.program {
        return Some(Image::Upgradeable(req.deploy.program_bytes));
    }
    let declared = every(routes)
        .find_map(|planned| {
            let info = planned.pool.info();
            if info.program == *program {
                return Some(info.image);
            }
            info.also_loads
                .iter()
                .find(|(also, _)| also == program)
                .map(|(_, image)| *image)
        })
        .or_else(|| dad_tx::budget::image(program))?;
    let read = req
        .images
        .iter()
        .find(|(p, _)| p == program)
        .map(|(_, len)| *len);
    Some(match (declared, read) {
        (Image::Upgradeable(n), Some(len)) => Image::Upgradeable(n.max(len)),
        (Image::Account(n), Some(len)) => Image::Account(n.max(len)),
        (declared, None) => declared,
    })
}

/// The priority fee in lamports on a limit of `units`: a total as the
/// client wrote it, or a price a unit on the limit, rounded up, at least a
/// lamport and at most what the client allowed.
fn priority(priority: Priority, units: u32) -> u64 {
    match priority {
        Priority::None => 0,
        Priority::Total(lamports) => lamports,
        Priority::PerUnit {
            micro_lamports: 0, ..
        } => 0,
        Priority::PerUnit {
            micro_lamports,
            most,
        } => tx_wire::priority_fee(micro_lamports, units)
            .max(1)
            .min(most),
    }
}

/// **A transaction closed**: its instructions in their order, the tip
/// first, its budgets, and what its message names.
pub(crate) struct Closed {
    pub instructions: Vec<Instruction>,
    /// Where the swaps are among them.
    pub swaps: Fixed<u16, ROUTES>,
    pub compute_units: u32,
    pub compute_source: Source,
    pub counted: Counted,
    /// The header of a version 1 message.
    pub config: tx_wire::Config,
    pub priority_lamports: u64,
    pub priority_micro_lamports: u64,
    pub tip_lamports: u64,
}

/// **The budgets, the tip and the message's limits**, around instructions
/// written: a route past what a message carries is declined here
/// (`wire_limit`), and one past the compute a transaction has
/// (`compute_budget`). `routes` are the steps of the route, or of the two
/// of a split.
pub(crate) fn close(
    assembly: &mut Assembly,
    routes: &[&[PlannedStep<'_>]],
    req: &Request<'_>,
    buffers: &mut Buffers,
) -> Result<Closed, Declined> {
    let (units, source) = budget::compute(&assembly.units, &assembly.creations)?;
    let mut body = std::mem::take(&mut assembly.instructions);
    // The tip goes first: a guarded `swap` holds the payer's lamports to
    // the end of the transaction ([`swap_ix::guarded`]).
    let tip = tip::tip(&req.payer, req.tip);
    let tip_lamports = tip
        .as_ref()
        .map_or(0, |_| req.tip.map_or(0, |t| t.lamports));
    let tipped = usize::from(tip.is_some());
    if let Some(tip) = tip {
        body.insert(0, tip);
    }
    let priority_lamports = priority(req.priority, units);
    let priority_micro_lamports = match req.priority {
        Priority::PerUnit { micro_lamports, .. } => micro_lamports,
        Priority::None | Priority::Total(_) => 0,
    };
    let (instructions, before) = match req.version {
        Version::V0 => {
            let mut out = ix::compute_budget(units, priority_lamports);
            let before = out.len() + tipped;
            out.extend(body);
            (out, before)
        }
        Version::V1 => (body, tipped),
    };
    let counted = budget::count(&req.payer, &instructions, routes, req, buffers);
    let config = match req.version {
        Version::V0 => tx_wire::Config::default(),
        Version::V1 => tx_wire::Config::budget(units, counted.loaded_bytes, priority_lamports),
    };
    // A version 1 message is held to its bytes always, as one is always
    // written; a version 0 one where it is written.
    let bytes = req.version == Version::V1 || req.blockhash.is_some();
    budget::within(&counted, req.version, &config, 0, bytes)?;
    let mut swaps: Fixed<u16, ROUTES> = Fixed::new();
    for at in assembly.swaps.iter() {
        let _ = swaps.push(u16::try_from(before + at).unwrap_or(u16::MAX));
    }
    Ok(Closed {
        instructions,
        swaps,
        compute_units: units,
        compute_source: source,
        counted,
        config,
        priority_lamports,
        priority_micro_lamports,
        tip_lamports,
    })
}

/// **The budgets, the tip and the message**, around instructions written,
/// and the transaction's bytes where a blockhash is given.
pub(crate) fn finish(
    mut assembly: Assembly,
    outcome: Outcome,
    routes: &[&[PlannedStep<'_>]],
    req: &Request<'_>,
    scratch: &mut BuildScratch,
) -> Result<Built, Declined> {
    let closed = close(&mut assembly, routes, req, &mut scratch.buffers)?;
    let compiler = &mut scratch.compiler;
    let transaction = match (req.blockhash, req.version) {
        (Some(blockhash), Version::V1) => Some(
            tx_wire::v1_with(
                compiler,
                &req.payer,
                &closed.instructions,
                &blockhash,
                &closed.config,
            )
            .and_then(tx_wire::Unsigned::within_limit)
            .map_err(|_| Declined::WireLimit)?,
        ),
        (Some(blockhash), Version::V0) => Some(
            tx_wire::v0_with(compiler, &req.payer, &closed.instructions, &blockhash)
                .and_then(tx_wire::Unsigned::within_limit)
                .map_err(|_| Declined::WireLimit)?,
        ),
        (None, _) => None,
    };
    let rent = rent::rent(
        routes,
        &closed.instructions,
        req.rent,
        assembly.payer_rent,
        assembly.known,
    );
    Ok(Built {
        base_fee: cost::BASE_FEE_LAMPORTS_PER_SIGNATURE
            .saturating_mul(closed.counted.signers as u64),
        instructions: closed.instructions,
        swaps: closed.swaps,
        form: outcome.form,
        shape: outcome.shape,
        amount_in: outcome.amount_in,
        amount_out: outcome.amount_out,
        min_return: outcome.min_return,
        max_amount_in: outcome.max_amount_in,
        spends_threshold: outcome.spends_threshold,
        compute_units: closed.compute_units,
        compute_source: closed.compute_source,
        loaded_bytes: closed.counted.loaded_bytes,
        config: closed.config,
        priority_lamports: closed.priority_lamports,
        priority_micro_lamports: closed.priority_micro_lamports,
        tip_lamports: closed.tip_lamports,
        rent,
        transaction: transaction.map(tx_wire::Unsigned::into_bytes),
    })
}
