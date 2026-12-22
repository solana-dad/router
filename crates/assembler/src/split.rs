//! **Several routes in one transaction**: a split, each route its own
//! `swap` instruction, fed its share.
//!
//! A search serves a split where its routes pay more than one (its
//! `split`): exact in, no cycle, at most [`ROUTES`] routes, each priced on
//! its share and on the state before the transaction. The build takes
//! them so:
//!
//! - **exact in only** (`exact_out_shape`): the program holds each
//!   instruction to its own boxes, and an exact output has one;
//! - **the integrator's fee route by route** (`platform_fee`): the program
//!   takes a fee for each instruction, on its deposit or its output,
//!   rounded down, into the one fee account. A quote that priced the fee
//!   on the input gave each route the least deposit that leaves its first
//!   step its input, and said their sum: the routes' deposits must add up
//!   to it;
//! - **the same two ends** (`wire`): every route starts from the input and
//!   ends on the output;
//! - **no leg on native SOL** (`wire`): such a leg moves the payer's own
//!   lamports, which the instructions would all measure;
//! - **no account written by one route that another names**, but the
//!   wallet's own and the fee's (`shared_account`, with the account): each
//!   route was priced on the state before the transaction, and the next
//!   runs after the one before. A pool, a vault, an array, a venue's
//!   global state or its accumulator written by one would leave a later
//!   one paying other than its quote. The wallet's own are the payer and
//!   the token accounts its legs take from and pay into, which the
//!   program measures again for each instruction; the account another
//!   recipient is paid into is not. The fee account only receives what
//!   each instruction pays it.
//!
//! The transaction: the token accounts the routes need, each created
//! once, the first route's first, and what each venue asks run first;
//! one wrap of native SOL for all deposits; the `swap` instructions, the
//! first route's first; the closes of all, each once; the tip first. The
//! compute limit counts the legs of all, each `swap` instruction's own
//! compute and every creation once; the least delivered is the sum of the
//! floors, each held by its own instruction.

use dad_search::route::Fixed;
use dad_tx::budget::LegUnits;
use dad_venue::{Address, Decline, Instruction, Mode};

use crate::before::Prelude;
use crate::fee::Charge;
use crate::route::{self, Assembly, Legs, Made, Outcome, Parts};
use crate::swap_ix::SwapConfig;
use crate::{after, recipient, BuildShape, Declined, Form, Planned, PlannedStep, Request, ROUTES};
use dad_token::pda::Atas;

/// **The routes of a split, in one transaction.** See the
/// [module](self).
pub(crate) fn assemble(
    routes: &[Planned<'_>],
    req: &Request<'_>,
    legs: &dyn Legs,
    addresses: &mut Atas,
    shaping: bool,
) -> Result<(Assembly, Outcome), Declined> {
    if req.mode != Mode::ExactIn {
        return Err(Declined::Leg {
            route: 0,
            step: 0,
            why: Decline::ExactOutShape("a split is exact-in only"),
        });
    }
    if routes.len() < 2 || routes.len() > ROUTES {
        return Err(Declined::Unbuildable(
            "a split is of two routes or more, and at most four",
        ));
    }
    for planned in routes {
        route::check(planned.steps)?;
    }
    let first_ends = ends(routes[0].steps);
    if routes
        .iter()
        .any(|planned| ends(planned.steps) != first_ends)
    {
        return Err(Declined::Wire(
            "split routes do not share their boundary mints",
        ));
    }
    for planned in routes {
        route::guards(planned.steps)?;
        recipient::check(planned.steps, req)?;
    }
    let charge = deposits(routes, req)?;
    let config = SwapConfig::read(req.deploy)?;
    let mut all: Vec<Parts<'_>> = Vec::with_capacity(routes.len());
    for (at, planned) in routes.iter().enumerate() {
        let place = u8::try_from(at).unwrap_or(u8::MAX);
        let each = route_request(planned, req, charge.as_ref());
        all.push(route::parts(
            planned.steps,
            &each,
            config,
            place,
            legs,
            addresses,
        )?);
    }
    if all
        .iter()
        .flat_map(|parts| parts.legs.iter())
        .any(|made| made.native_in() || made.native_out())
    {
        return Err(Declined::Wire("a split route has a native leg"));
    }
    if let Some(account) = shared(&req.payer, &all) {
        return Err(Declined::SharedAccount(account));
    }

    let mut prelude = Prelude::new(shaping);
    for parts in &all {
        prelude.route(
            &parts.legs,
            &req.payer,
            &req.recipient,
            parts.fee_account.as_ref(),
            req.wallet,
            addresses,
        )?;
        prelude.sync(&parts.legs, req.wallet);
    }
    let seeds = all
        .iter()
        .fold(0u64, |sum, parts| sum.saturating_add(parts.amounts.seed));
    if all[0].wraps(req) {
        prelude.wrap(
            &req.trader,
            &all[0].source_account,
            &all[0].source.token_program,
            seeds,
        );
    }
    let guarded = crate::swap_ix::guarded(&config);
    let mut closes: Vec<Instruction> = Vec::new();
    for parts in &all {
        for close in after::closes(
            &parts.legs,
            &parts.middles,
            &prelude,
            req.wrap_sol,
            &req.payer,
        ) {
            if !closes.contains(&close) {
                closes.push(close);
            }
        }
    }
    if guarded {
        closes.retain(|close| all.iter().all(|parts| measures(&parts.swap, close)));
    }
    let legs_count: usize = all.iter().map(|parts| parts.legs.len()).sum();
    let mut units: Vec<LegUnits> = Vec::with_capacity(legs_count + all.len());
    // A guarded instruction reads every one after it: the later `swap`
    // instructions and the closes. Counted at the most closes the routes
    // may have, as a shape counts them.
    let most = all
        .iter()
        .fold(0usize, |sum, parts| sum + after::most(&parts.legs));
    let count = all.len();
    for (at, parts) in all.iter().enumerate() {
        units.extend(parts.legs.iter().map(Made::units));
        let scan = crate::swap_ix::scan_units(guarded, most + (count - 1 - at));
        units.push(LegUnits::Model(parts.envelope.saturating_add(scan)));
    }
    let sum = |each: fn(&Parts<'_>) -> u64| {
        all.iter()
            .fold(0u64, |total, parts| total.saturating_add(each(parts)))
    };
    let outcome = Outcome {
        form: Form::Route,
        shape: BuildShape::TokenExactInSplit,
        amount_in: sum(|parts| parts.amounts.deposit),
        amount_out: sum(|parts| parts.amounts.amount_out),
        min_return: sum(|parts| parts.amounts.min_return),
        max_amount_in: seeds,
        spends_threshold: false,
    };
    let payer_rent = sum(|parts| parts.payer_rent);
    let mut instructions = std::mem::take(&mut prelude.instructions);
    let mut swaps = Fixed::new();
    for parts in all {
        let _ = swaps.push(instructions.len());
        instructions.push(parts.swap);
    }
    instructions.extend(closes);
    Ok((
        Assembly {
            instructions,
            swaps,
            creations: prelude.creations,
            units,
            known: prelude.known,
            payer_rent,
        },
        outcome,
    ))
}

/// **Whether a close may follow a swap of a guarded split**: the guard of
/// each `swap` lets a close after it only of an account the swap itself
/// measures, written (SPEC §9); a close of another, the lamports going to
/// the payer, is a write to the payer (`SiblingTouchesUserAccount`). A
/// split keeps a close only where every one of its swaps measures the
/// account: one a route alone passes through (a middle) is left open, its
/// rent the trader's, rather than the transaction refused.
fn measures(swap: &Instruction, close: &Instruction) -> bool {
    close.accounts.first().is_some_and(|account| {
        swap.accounts
            .iter()
            .any(|meta| meta.pubkey == account.pubkey && meta.is_writable)
    })
}

/// **The fee of a split, its deposits checked**: where a quote priced the
/// fee, the routes' deposits ([`route_request`]) must add up to the
/// input it said.
fn deposits(routes: &[Planned<'_>], req: &Request<'_>) -> Result<Option<Charge>, Declined> {
    let Some(charge) = Charge::of(req)? else {
        return Ok(None);
    };
    if let Some(priced) = charge.priced {
        let sum = routes.iter().fold(0u64, |sum, planned| {
            sum.saturating_add(deposit(planned, &charge))
        });
        if sum != priced {
            return Err(Declined::PlatformFee(
                "the quote's input is not what the routes' deposits add up to",
            ));
        }
    }
    Ok(Some(charge))
}

/// What a route of a split is given with the fee in it: on the input, the
/// least deposit that leaves its first step its input; on the output, its
/// first step's input.
fn deposit(planned: &Planned<'_>, charge: &Charge) -> u64 {
    let first = planned
        .steps
        .first()
        .map_or(0, |planned| planned.step.amount_in);
    if charge.on_input {
        charge.gross_in(first)
    } else {
        first
    }
}

/// **A route's request**: the build's, but where a quote priced the fee,
/// with the deposit it priced for that route ([`deposit`]).
fn route_request<'r>(
    planned: &Planned<'_>,
    req: &Request<'r>,
    charge: Option<&Charge>,
) -> Request<'r> {
    let mut each = *req;
    if let (Some(fee), Some(charge)) = (req.fee, charge) {
        each.fee = Some(crate::Fee {
            priced: fee.priced.map(|_| deposit(planned, charge)),
            ..fee
        });
    }
    each
}

/// The mints a route starts from and ends on.
fn ends(steps: &[PlannedStep<'_>]) -> Option<(Address, Address)> {
    Some((steps.first()?.step.input, steps.last()?.step.output))
}

/// **An account one route writes and another names**, but the wallet's
/// own: the payer, and the token accounts its legs take from and pay into
/// for the payer; and the fee's, which each route only pays into. The
/// first such account of the first route's instruction against those
/// after it, then of the second's, and so on.
fn shared(payer: &Address, all: &[Parts<'_>]) -> Option<Address> {
    let own = |key: &Address| {
        *key == *payer
            || all.iter().any(|parts| {
                parts
                    .fee_account
                    .as_ref()
                    .is_some_and(|fee| fee.address == *key)
            })
            || all.iter().flat_map(|parts| parts.legs.iter()).any(|made| {
                made.leg.source == *key
                    || (made.req.recipient == *payer && made.leg.destination == *key)
            })
    };
    let touches = |writes: &Instruction, names: &Instruction| {
        writes
            .accounts
            .iter()
            .filter(|meta| meta.is_writable && !own(&meta.pubkey))
            .find(|meta| {
                names
                    .accounts
                    .iter()
                    .any(|other| other.pubkey == meta.pubkey)
            })
            .map(|meta| meta.pubkey)
    };
    for (at, first) in all.iter().enumerate() {
        for second in &all[at + 1..] {
            if let Some(account) =
                touches(&first.swap, &second.swap).or_else(|| touches(&second.swap, &first.swap))
            {
                return Some(account);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_venue::AccountMeta;

    fn ix(accounts: Vec<AccountMeta>) -> Instruction {
        Instruction {
            program_id: Address::new_from_array([9; 32]),
            accounts,
            data: vec![],
        }
    }

    /// **A close follows a guarded split only where every swap measures
    /// the account**: the wrapped SOL both routes spend from stays closed;
    /// a middle one route alone passes through is left open (red: closed,
    /// and the other route's guard refuses the transaction,
    /// `SiblingTouchesUserAccount`).
    #[test]
    fn a_guarded_split_closes_only_what_every_swap_measures() {
        let (payer, wsol, middle_a, middle_b) = (
            Address::new_from_array([1; 32]),
            Address::new_from_array([2; 32]),
            Address::new_from_array([3; 32]),
            Address::new_from_array([4; 32]),
        );
        let a = ix(vec![
            AccountMeta::new(payer, true),
            AccountMeta::new(wsol, false),
            AccountMeta::new(middle_a, false),
        ]);
        let b = ix(vec![
            AccountMeta::new(payer, true),
            AccountMeta::new(wsol, false),
            AccountMeta::new(middle_b, false),
            AccountMeta::new_readonly(middle_a, false),
        ]);
        let close = |account| {
            ix(vec![
                AccountMeta::new(account, false),
                AccountMeta::new(payer, false),
                AccountMeta::new_readonly(payer, true),
            ])
        };
        let kept = |close: &Instruction| [&a, &b].iter().all(|swap| measures(swap, close));
        assert!(kept(&close(wsol)));
        assert!(!kept(&close(middle_b)));
        // Named by both, but read only by one: that one does not measure it.
        assert!(!kept(&close(middle_a)));
        assert!(!kept(&ix(vec![])));
    }
}
