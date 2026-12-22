//! **What runs after the swap**: the wrapped SOL made native again, and the
//! accounts in the middle of a route that the transaction made and the
//! route emptied, closed.
//!
//! - **The output, unwrapped**, where it is wrapped SOL the trader
//!   receives and the request asks for the wrap: the account is closed to
//!   the trader. An account is closed only by its owner's signature, so a
//!   recipient's wrapped SOL stays wrapped: closing it to the payer would
//!   hand the payer what is the recipient's.
//! - **The input's wrapped account**, closed the same way: the wrap filled
//!   it and the route emptied it, and wrapped SOL the wallet kept there
//!   comes back as SOL. Not twice where it is the output's account too.
//! - **An account in the middle**, closed to the payer who paid its rent,
//!   only where this request read its address empty
//!   ([`crate::Fact::Absent`]): the transaction creates it, the route
//!   leaves it at zero, and its rent comes back. An account that was there
//!   may hold a balance, and closing it would revert the whole
//!   transaction; one not known is left as it is. One a leg
//!   may leave a remainder in (`Pool::keeps_input`) is left too, but for
//!   wrapped SOL under dust: its close gives the dust back with the rent.
//!   Only on a mint that
//!   cannot keep a fee withheld in the account, which a close would then
//!   refuse ([`closable`]): one of the token program, or one of
//!   Token-2022 whose bytes are held and carry no transfer fee at all. A
//!   Token-2022 mint with a fee of nothing on both schedules, or whose
//!   bytes are not held, keeps its account open.

use dad_token::address::{TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_tx::ix;
use dad_venue::{Address, Held, Instruction, Kept};

use crate::before::Prelude;
use crate::route::{Made, Middle};
use crate::PlannedStep;

/// **Whether an account of `mint` in the middle of a route can be closed
/// once the route emptied it**: where the mint is the token program's,
/// which carries no extension and so withholds nothing (the pool's own
/// side says which program, also where the mint's bytes are not held);
/// or where the mint's bytes are held and carry no transfer fee config.
///
/// A mint of the token program whose bytes are not held is closed: the
/// pool's side names its program, and the rent comes back.
pub(crate) fn closable(planned: &PlannedStep<'_>, mint: &Address) -> bool {
    let side = planned
        .pool
        .pair()
        .side(mint)
        .map(|side| side.token_program);
    if side == Some(TOKEN_PROGRAM) {
        return true;
    }
    match planned.accounts.get(mint) {
        Held::Present(account) if account.owner == TOKEN_PROGRAM => true,
        Held::Present(account) => {
            matches!(
                dad_token::mint::transfer_fee_config(&account.data),
                Ok(None)
            )
        }
        Held::Absent | Held::NotHeld => false,
    }
}

/// **The closes after a route**, each once, in the order a route has
/// always sent them: the output's, the input's, then the middle's.
/// **The most closes a route's build puts after its `swap`**: the
/// output's and the input's wrapped SOL, and each account in the middle.
/// A guarded `swap` reads each instruction after it, and the compute it is
/// declared at counts them at this most, whatever the wallet's accounts:
/// as a shape counts them ([`crate::shape`]), so a wallet's build declares
/// what its shape declares.
pub(crate) fn most(legs: &[Made<'_>]) -> usize {
    legs.len() + 1
}

pub(crate) fn closes(
    legs: &[Made<'_>],
    middles: &[Middle],
    prelude: &Prelude,
    wrap_sol: bool,
    payer: &Address,
) -> Vec<Instruction> {
    let mut out: Vec<Instruction> = Vec::new();
    let (Some(first), Some(last)) = (legs.first(), legs.last()) else {
        return out;
    };
    let trader = first.req.trader;
    let unwraps_output = wrap_sol
        && last.req.output == WRAPPED_SOL_MINT
        && !last.native_out()
        && last.req.recipient == trader;
    if unwraps_output {
        out.push(ix::close_account(
            &last.leg.output_token_program,
            &last.leg.destination,
            &trader,
            &trader,
        ));
    }
    let closes_input = wrap_sol
        && first.req.input == WRAPPED_SOL_MINT
        && !first.native_in()
        && !(unwraps_output && last.leg.destination == first.leg.source);
    if closes_input {
        out.push(ix::close_account(
            &first.leg.input_token_program,
            &first.leg.source,
            &trader,
            &trader,
        ));
    }
    for middle in middles {
        if !prelude.makes_from_nothing(&middle.account) {
            continue;
        }
        let Some(made) = legs.get(middle.step) else {
            continue;
        };
        if !closable(made.planned, &middle.mint) {
            continue;
        }
        // A leg that takes from it may leave a remainder there, which only
        // a wrapped SOL account closes over.
        let empties = match middle.keeps {
            Kept::Nothing => true,
            Kept::Dust => middle.mint == WRAPPED_SOL_MINT,
            Kept::Lots => false,
        };
        if !empties {
            continue;
        }
        let close = ix::close_account(&middle.token_program, &middle.account, payer, &trader);
        if !out.contains(&close) {
            out.push(close);
        }
    }
    out
}
