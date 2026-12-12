//! **Another recipient**: the wallet that receives a route's output when it
//! is not the trader.
//!
//! Every leg trades on the trader's own accounts; only the last pays
//! another wallet, into that wallet's token account
//! ([`dad_venue::LegReq::recipient`]), and the `swap` program holds that
//! account to the wallet the transaction names (a `RECIPIENT` claim). A
//! venue whose program pays only the wallet that signs, or a last step
//! whose output is native SOL, cannot do it
//! ([`dad_venue::Info::pays_another_wallet`]): the route is declined
//! before a leg is built, with the leg's own word (`recipient`), rather
//! than sent to revert or to pay the wrong wallet.

use dad_venue::Decline;

use crate::{Declined, PlannedStep, Request};

/// **Whether the route can pay `req.recipient`**: always where it is the
/// trader; otherwise where the last step's venue pays another wallet on
/// the side it trades.
pub(crate) fn check(steps: &[PlannedStep<'_>], req: &Request<'_>) -> Result<(), Declined> {
    if req.recipient == req.trader {
        return Ok(());
    }
    let Some((at, last)) = steps.iter().enumerate().next_back() else {
        return Ok(());
    };
    let pool = last.pool;
    if pool
        .info()
        .pays_another_wallet(&pool.pair(), &last.step.input)
    {
        return Ok(());
    }
    Err(Declined::Leg {
        route: 0,
        step: u8::try_from(at).unwrap_or(u8::MAX),
        why: Decline::Recipient(
            "the last venue pays only the wallet that signs, or pays native SOL",
        ),
    })
}
