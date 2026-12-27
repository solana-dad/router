//! **A step sent alone**: the venue's own instruction, with no `swap`
//! program around it.
//!
//! A deploy's config has a row for a venue only once its admin wrote one,
//! and until then the `swap` program does not invoke it. A route of
//! several steps through such a venue is declined; a single step on it is
//! still a swap a wallet can make, and is sent as the venue's instruction
//! alone, with what a route has around it: the token accounts created,
//! what the venue asks run first, the wrap and the unwrap, the tip.
//!
//! What the program would hold, the venue holds here, or nobody does:
//!
//! - the floor is the leg's own minimum ([`dad_venue::LegReq::min_out`])
//!   and the ceiling of an exact-out the leg's own maximum, in the venue's
//!   instruction;
//! - an exact-out on a venue that does not pin its output is the exact-in
//!   leg fed the most the wallet accepted, its minimum the output asked
//!   (no slippage under it): the wallet spends that most, and says so
//!   (`spendsThreshold`);
//! - no integrator's fee: only the program takes one, and a fee asked is
//!   declined (`platform_fee`) rather than left out;
//! - the trader and the payer may be two wallets, and both sign.

use dad_token::address::WRAPPED_SOL_MINT;
use dad_venue::{max_in, LegReq, Mode};

use std::borrow::Cow;

use dad_search::route::Fixed;

use crate::before::Prelude;
use crate::route::{Assembly, Legs, Made, Outcome};
use crate::{after, BuildShape, Declined, Form, PlannedStep, Request};
use dad_token::pda::Atas;

/// Whether the step pins its output in its venue's own instruction.
fn pins(planned: &PlannedStep<'_>, req: &Request<'_>) -> bool {
    let pool = planned.pool;
    req.mode == Mode::ExactOut && pool.info().pins(&pool.pair(), &planned.step.input)
}

/// Whether the step may not be sent alone: its venue's instruction does not
/// hold the output asked ([`dad_venue::Pool::requires_swap_program`]).
pub(crate) fn needs_the_program(planned: &PlannedStep<'_>, req: &Request<'_>) -> bool {
    let mode = match pins(planned, req) {
        true => Mode::ExactOut,
        false => Mode::ExactIn,
    };
    (planned.pool).requires_swap_program(&planned.step.input, mode)
}

/// **One step as its venue's instruction alone.**
pub(crate) fn assemble(
    planned: &PlannedStep<'_>,
    req: &Request<'_>,
    legs: &dyn Legs,
    addresses: &mut Atas,
    shaping: bool,
) -> Result<(Assembly, Outcome), Declined> {
    if needs_the_program(planned, req) {
        return Err(Declined::Unbuildable(
            "the venue's own instruction cannot enforce the minimum output",
        ));
    }
    if req.fee.is_some_and(|fee| fee.bps > 0) {
        return Err(Declined::PlatformFee(
            "a step sent alone has no program to take a fee",
        ));
    }
    let step = planned.step;
    let pins = pins(planned, req);
    let cap = max_in(step.amount_in, req.slippage_bps);
    let (mode, amount_in, slippage_bps) = match (req.mode, pins) {
        (Mode::ExactIn, _) => (Mode::ExactIn, step.amount_in, req.slippage_bps),
        (Mode::ExactOut, true) => (Mode::ExactOut, step.amount_in, req.slippage_bps),
        (Mode::ExactOut, false) => (Mode::ExactIn, cap, 0),
    };
    let leg_req = LegReq {
        trader: req.trader,
        recipient: req.recipient,
        payer: req.payer,
        input: step.input,
        output: step.output,
        amount_in,
        amount_out: step.amount_out,
        slippage_bps,
        mode,
        walk_steps: step.walk_steps,
        walk: step.walk,
    };
    // Its wallet's accounts, remembered as a route's are.
    let leg = addresses
        .lent(|| legs.leg(planned, &leg_req, req.clock))
        .map_err(|why| Declined::Leg {
            route: 0,
            step: 0,
            why,
        })?;
    let made = [Made {
        planned,
        req: leg_req,
        leg,
    }];
    let made_leg = &made[0];
    let (min_return, most) = match (req.mode, pins) {
        (Mode::ExactIn, _) => (leg_req.min_out(), step.amount_in),
        (Mode::ExactOut, true) => (step.amount_out, leg_req.max_in()),
        (Mode::ExactOut, false) => (step.amount_out, cap),
    };
    let mut prelude = Prelude::new(shaping);
    prelude.route(
        &made,
        &req.payer,
        &req.recipient,
        None,
        req.wallet,
        addresses,
    )?;
    if step.input == WRAPPED_SOL_MINT && !made_leg.native_in() && req.wrap_sol {
        prelude.wrap(
            &req.trader,
            &made_leg.leg.source,
            &made_leg.leg.input_token_program,
            most,
        );
    }
    let closes = after::closes(&made, &[], &prelude, req.wrap_sol, &req.payer);
    let units = vec![made_leg.units()];
    let mut instructions = std::mem::take(&mut prelude.instructions);
    let mut swaps = Fixed::new();
    let _ = swaps.push(instructions.len());
    let [Made { leg, .. }] = made;
    let native = leg.source == req.trader || leg.destination == req.trader;
    let payer_rent = leg.payer_rent;
    instructions.push(match leg {
        Cow::Owned(leg) => leg.swap,
        Cow::Borrowed(leg) => leg.swap.clone(),
    });
    instructions.extend(closes);
    let shape = if pins {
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
            payer_rent,
        },
        Outcome {
            form: Form::Direct,
            shape,
            amount_in: step.amount_in,
            amount_out: step.amount_out,
            min_return,
            max_amount_in: most,
            spends_threshold: req.mode == Mode::ExactOut && !pins,
        },
    ))
}
