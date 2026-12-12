//! **What the wallet may gain and lose**: the claims of a route's `swap`
//! instruction.
//!
//! The program does not trust the venues. It reads, before the route and
//! after it, every account of the wallet the instruction writes, and holds
//! the change of each to a box `[lo, hi]` the instruction carries: the
//! intent is in the boxes, not in a mode.
//!
//! - **the source**: exact-in `[-A, -A]`, the deposit exactly; exact-out
//!   `[-M, 0]`, at most the cap. Its account is the payer's associated
//!   account of the input mint, which the program checks (the gate), or
//!   the payer itself where the first leg takes native SOL;
//! - **the destination**: at least the floor, `[R, +∞)`; the recipient's
//!   associated account of the output mint, gated, held to the recipient's
//!   wallet where it is another wallet's (a literal), or the payer itself
//!   where the last leg pays native SOL, which goes to no other wallet;
//! - **a route back to its own mint** has one account for both: one box,
//!   the net, `[R − A, +∞)`, that returns at least an atom;
//! - **the payer**, where neither end is its lamports: `[-allowance, +∞)`,
//!   the rent the venues may take in their calls and nothing else: not
//!   what a leg's `before` paid ahead, outside the instruction;
//! - **each account in the middle** of the route: `[0, +∞)`, never down;
//!   empty before the route where the request read it absent (`FRESH`).
//!
//! Where a native end is the payer's, its box also carries the allowance:
//! the payer has one change of lamports, and the rent goes through it.

use dad_venue::Address;
use dad_wire::consts::MAX_CLAIMS;
use dad_wire::encode::SwapBuilder;
use dad_wire::wire::{cycle_returns, Claim};

use crate::swap_ix::{Table, Wire};
use crate::Declined;
use dad_token::pda::Atas;

/// **One end of a route**: its mint, the mint's token program, and whether
/// the leg there takes or pays the payer's own lamports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Boundary {
    pub mint: Address,
    pub token_program: Address,
    pub native: bool,
}

fn boxed(amount: u64) -> Result<i64, Declined> {
    i64::try_from(amount).map_err(|_| Declined::Wire("an amount does not fit a claim's box"))
}

/// **The claims and the literals** of a route, into the instruction's
/// builder: the account table gains each gated mint, in the order the
/// claims name them.
pub(crate) fn claims(
    table: &mut Table,
    w: &Wire<'_, '_>,
    addresses: &mut Atas,
    builder: &mut SwapBuilder,
) -> Result<(), Declined> {
    let first = w.legs.first().ok_or(Declined::Wire("a route of no step"))?;
    let last = w.legs.last().ok_or(Declined::Wire("a route of no step"))?;
    let source_at = table.index_of(&first.source).ok_or(Declined::Wire(
        "the route's source is not among its accounts",
    ))?;
    let destination_at = table.index_of(&last.destination).ok_or(Declined::Wire(
        "the route's destination is not among its accounts",
    ))?;
    let allowance = boxed(w.allowance)?;
    let claims = &mut builder.claims;

    if source_at == destination_at {
        let mut lo = w
            .source_box
            .0
            .checked_add(boxed(w.min_return)?)
            .ok_or(Declined::Wire("the box of a cycle overflows"))?;
        if w.source.native && !w.strict_return {
            lo = lo.saturating_sub(allowance);
        }
        if !cycle_returns(lo, w.seed) {
            return Err(Declined::Wire(
                "the floor of a cycle does not return an atom of what it spends",
            ));
        }
        let mut claim = Claim::new(source_at, lo, i64::MAX).boundary();
        if !w.source.native {
            claim = gate(table, claim, &first.source, &w.payer, &w.source, addresses)?;
        }
        claims.push(claim);
    } else {
        let (mut lo, hi) = w.source_box;
        if w.source.native && !w.strict_return {
            lo = lo.saturating_sub(allowance);
        }
        if lo >= 0 {
            return Err(Declined::Wire("the source's box spends nothing"));
        }
        let mut claim = Claim::new(source_at, lo, hi).boundary();
        if !w.source.native {
            claim = gate(table, claim, &first.source, &w.payer, &w.source, addresses)?;
        }
        claims.push(claim);

        let mut floor = boxed(w.min_return)?;
        if w.destination.native && !w.strict_return {
            floor = floor.saturating_sub(allowance);
        }
        if floor <= 0 {
            return Err(Declined::Wire("the destination's floor is not above zero"));
        }
        let mut claim = Claim::new(destination_at, floor, i64::MAX).boundary();
        if w.destination.native {
            if w.recipient != w.payer {
                return Err(Declined::Wire("native SOL is paid to no other wallet"));
            }
        } else {
            claim = gate(
                table,
                claim,
                &last.destination,
                &w.recipient,
                &w.destination,
                addresses,
            )?;
            if w.recipient != w.payer {
                builder.lits.push(w.recipient.to_bytes());
                // At most one literal: it fits.
                claim = claim.recipient((builder.lits.len() - 1) as u8);
            }
        }
        claims.push(claim);
    }

    if !w.source.native && !w.destination.native {
        claims.push(Claim::new(0, -allowance, i64::MAX));
    }

    for middle in w.intermediates {
        let Some(at) = table.index_of(&middle.account) else {
            continue;
        };
        if claims.iter().any(|claim| claim.acct_ix == at) {
            continue;
        }
        let mut claim = Claim::new(at, 0, i64::MAX);
        if middle.fresh {
            claim = claim.fresh();
        }
        claims.push(claim);
    }
    if claims.len() > MAX_CLAIMS {
        return Err(Declined::Wire("more claims than the swap wire holds"));
    }
    Ok(())
}

/// The gate on an end's account: the program derives `owner`'s associated
/// account of the end's mint again, with its bump, and refuses an account
/// that is not it. A leg that names another account there is declined
/// here rather than sent to revert.
fn gate(
    table: &mut Table,
    claim: Claim,
    account: &Address,
    owner: &Address,
    end: &Boundary,
    addresses: &mut Atas,
) -> Result<Claim, Declined> {
    let (derived, bump) =
        addresses
            .ata(owner, &end.token_program, &end.mint)
            .ok_or(Declined::Wire(
                "an end of the route has no associated account",
            ))?;
    if derived != *account {
        return Err(Declined::Wire(
            "an end's account is not the associated account the program checks",
        ));
    }
    let mint = table.push(end.mint, false)?;
    Ok(claim.ata_gate(mint, bump))
}
