//! **Whose trade a leg is**, read from the instructions.
//!
//! A leg names its trader: the account its instruction moves the swap
//! for (the signer of a direct swap, the wallet a relayer or a bundler
//! signed for, a router's account, an order's escrow, a position). The
//! wallet is:
//!
//! 1. **An agent's owner.** Where a decoder's [`crate::Agent`] record of
//!    the leg's own call, or of a call the leg ran under, names the
//!    trader as an agent, its owner ([`Attribution::Agent`]): the limit
//!    order's owner its program names, a position's holder. A record of
//!    another call names nothing for this leg: one escrow authority may
//!    fill two owners' orders in two calls.
//! 2. **Whom the trader handed it on to.** Where the trader did not sign
//!    the transaction, and kept none of the token it bought and handed it,
//!    after the leg, to one owner, or kept none of the token it sold and
//!    was handed it, before the leg, by one owner, that owner
//!    ([`Attribution::PassedOn`]): the trader was a router's account
//!    between the wallet and the venue. A signer's trade is its own,
//!    whatever it does with what it bought. So is the one owner the
//!    venue paid what the trader bought straight into, by the leg's own
//!    call, where the trader's account never held it. Not where that
//!    owner is a pool a record names, an account a decoder says never
//!    trades, or a program a decoder reads: tokens put back into a pool
//!    are a deposit, and the trader is the position that made it. And a
//!    move of a swap's own call is that swap's side, not a hand-off: a
//!    trader that sells on one venue what it bought on another handed it
//!    to no one.
//! 3. **The trader** ([`Attribution::Named`]), whatever its balances did:
//!    a position that compounds its fees swaps and deposits in one
//!    instruction and ends where it started, and the swap is still its
//!    own, not the fee payer's.
//!
//! The native mint's side is never followed: lamports move for rent and
//! fees beside every swap, and a wallet's are its own account's.

use solana_address::Address;

use crate::layer;
use crate::record::Leg;
use crate::trade::{Attribution, In, Role, TradeLeg};
use crate::walk::NATIVE_MINT;

/// **The wallet of each leg of the trades.**
pub(crate) fn attribute(x: &In<'_>, legs: &mut [TradeLeg]) {
    for j in 0..legs.len() {
        if legs[j].role != Role::Trade {
            continue;
        }
        let (wallet, by) = wallet(x, &legs[j].leg, legs);
        legs[j].wallet = wallet;
        legs[j].by = by;
    }
}

fn wallet(x: &In<'_>, leg: &Leg, legs: &[TradeLeg]) -> (Address, Attribution) {
    // An agent of the leg's own call, or of a call it ran under: the
    // same authority may act for another owner in another call.
    let names = |a: &&crate::Agent| {
        a.agent == leg.trader && (a.at == leg.at || layer::under(x.walk, a.at, leg.at))
    };
    if let Some(a) = x.records.agents().iter().find(names) {
        return (a.owner, Attribution::Agent);
    }
    match passed_on(x, leg, legs) {
        Some(w) => (w, Attribution::PassedOn),
        None => (leg.trader, Attribution::Named),
    }
}

/// Whether `key` cannot be a wallet the trader handed tokens to.
fn no_wallet(x: &In<'_>, legs: &[TradeLeg], key: &Address) -> bool {
    x.decoders.reads(key)
        || x.decoders.never_trades(key)
        || legs.iter().any(|l| l.leg.pool.as_ref() == Some(key))
        || x.records.liquidities().iter().any(|l| l.pool == *key)
}

/// The one owner the trader handed what it bought on to, or that handed
/// it what it sold, where it kept none of it. A move of a swap's own call
/// is that swap's side, not a hand-off: a trader that buys a token on one
/// venue and sells it on another hands it to no one.
fn passed_on(x: &In<'_>, leg: &Leg, legs: &[TradeLeg]) -> Option<Address> {
    let trader = leg.trader;
    // A trader that signed traded for itself, whatever it did with what
    // it bought: only a program's account, which signs nothing, passes a
    // trade on.
    let signers = x.tx.header.signers as usize;
    if x.tx.keys.iter().take(signers).any(|k| *k == trader) {
        return None;
    }
    let swap_side = |t: &crate::Transfer| {
        legs.iter()
            .any(|l| matches!(l.role, Role::Trade | Role::Hop { .. }) && t.by == Some(l.leg.at))
    };
    // The one owner of `owners`, if they are all one, and a wallet.
    let one = |mut owners: std::slice::Iter<'_, crate::Transfer>,
               pick: &dyn Fn(&crate::Transfer) -> Option<Option<Address>>| {
        let first = owners.find_map(pick)??;
        let all_one = owners.filter_map(pick).all(|o| o == Some(first));
        (all_one && first != trader && !no_wallet(x, legs, &first)).then_some(first)
    };
    let bought = leg.output.mint;
    let to = if bought != NATIVE_MINT && x.net(&trader, &bought) == 0 {
        one(x.transfers.iter(), &|t| {
            (t.at > leg.at
                && t.mint == Some(bought)
                && t.source_owner == Some(trader)
                && !swap_side(t))
            .then_some(t.destination_owner)
        })
    } else {
        None
    };
    let sold = leg.input.mint;
    let from = if sold != NATIVE_MINT && x.net(&trader, &sold) == 0 {
        one(x.transfers.iter(), &|t| {
            (t.at < leg.at
                && t.mint == Some(sold)
                && t.destination_owner == Some(trader)
                && !swap_side(t))
            .then_some(t.source_owner)
        })
    } else {
        None
    };
    // What the venue paid out straight into another owner's account, by
    // the leg's own call, all of it (not a fee the pool paid out beside
    // it: `5kKVWu7E…`, 11 atoms of TTWofw to 5YxQFd…), or more, where a
    // Token-2022 mint withheld some on the way and the owner netted all of
    // the output (`KtzCPBpF…`: 16,671.107865 3Xiwhh sent, 16,170.974629
    // received): the trader's account never held it, and the
    // owner it landed with is the wallet (`KtzCPBpF…`: OKX's ARu4n5…
    // swaps NVDAVu on a constant-product pool, which pays 16,170.974629 3Xiwhh into
    // AcTPXee6…'s account; ARu4n5… nets nothing).
    let delivered = || {
        (bought != NATIVE_MINT && x.net(&trader, &bought) == 0)
            .then(|| {
                one(x.transfers.iter(), &|t| {
                    (t.by == Some(leg.at)
                        && t.mint == Some(bought)
                        && (t.atoms == leg.output.atoms
                            || (t.atoms > leg.output.atoms
                                && t.destination_owner.is_some_and(|o| {
                                    x.net(&o, &bought) == i128::from(leg.output.atoms)
                                })))
                        && t.destination_owner.is_some_and(|o| o != trader))
                    .then_some(t.destination_owner)
                })
            })
            .flatten()
    };
    let to = to.or_else(delivered);
    match (to, from) {
        (Some(a), Some(b)) if a != b => None,
        (a, b) => a.or(b),
    }
}
