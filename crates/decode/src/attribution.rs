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
//!    move of a swap's own call, or of a call that one made (a pool whose
//!    tokens another program's vaults hold), is that swap's side, not a
//!    hand-off: a trader that sells on one venue what it bought on another
//!    handed it to no one. Nor is the owner of a pool's vaults a wallet: one
//!    from whose accounts a swap's own call paid its output, that neither
//!    signed nor is that swap's trader. A router that has one venue pay the
//!    next pool's vault directly handed that pool's authority nothing.
//!
//!    **A route is one wallet's.** The legs a trader that did not sign ran
//!    in one instruction, each spending what another paid out or a branch
//!    beside it, are all of the one owner the route's output was handed to,
//!    else of the one that handed in what it sold. Not where a leg between
//!    handed its output to someone, or was handed its input: an account that
//!    fills the orders of several runs no route of theirs.
//!
//!    **Less a cut.** Where neither side names one owner (a router took its
//!    commission on the way and handed on the rest, or the side to follow
//!    is SOL), the one signer that handed the trader most of what its legs
//!    in that instruction sold, and was handed most of what they bought.
//! 3. **The trader** ([`Attribution::Named`]), whatever its balances did:
//!    a position that compounds its fees swaps and deposits in one
//!    instruction and ends where it started, and the swap is still its
//!    own, not the fee payer's.
//!
//! The native mint's side is never followed alone: lamports move for rent
//! and fees beside every swap, and a wallet's are its own account's. It
//! counts for a signer, beside the other side of the same route.

use solana_address::Address;

use crate::layer;
use crate::record::Leg;
use crate::trade::{routes, Attribution, In, Role, TradeLeg};
use crate::transfer::{Move, Transfer};
use crate::tx::CallAt;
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
    routes_of_accounts(x, legs);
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
    holds_a_vault(x, legs, key)
        || x.decoders.reads(key)
        || x.decoders.never_trades(key)
        || legs.iter().any(|l| l.leg.pool.as_ref() == Some(key))
        || x.records.liquidities().iter().any(|l| l.pool == *key)
}

/// **Whether `key` owns a pool's vaults**: a swap's own call, or a call it
/// made, paid out of an account of `key`'s, which did not sign and is not
/// the swap's trader. A route that pays one venue's output straight into the
/// next pool's vault hands it to no wallet.
fn holds_a_vault(x: &In<'_>, legs: &[TradeLeg], key: &Address) -> bool {
    let signers = x.tx.header.signers as usize;
    !x.tx.keys.iter().take(signers).any(|k| k == key)
        && legs.iter().any(|l| {
            matches!(l.role, Role::Trade | Role::Hop { .. })
                && l.leg.trader != *key
                && x.transfers.iter().any(|t| {
                    t.source_owner == Some(*key)
                        && t.mint == Some(l.leg.output.mint)
                        && (t.by == Some(l.leg.at)
                            || t.by.is_some_and(|by| layer::under(x.walk, l.leg.at, by)))
                })
        })
}

/// Whether `t` is a move of a swap's own call, or of a call that one made
/// (a pool that keeps its tokens in vaults of another program).
fn swap_side(x: &In<'_>, legs: &[TradeLeg], t: &Transfer) -> bool {
    t.by.is_some_and(|by| {
        legs.iter().any(|l| {
            matches!(l.role, Role::Trade | Role::Hop { .. })
                && (l.leg.at == by || layer::under(x.walk, l.leg.at, by))
        })
    })
}

fn passed_on(x: &In<'_>, leg: &Leg, legs: &[TradeLeg]) -> Option<Address> {
    let (to, from) = hands(x, leg, legs)?;
    let whole = match (to, from) {
        (Some(a), Some(b)) if a != b => None,
        (a, b) => a.or(b),
    };
    whole.or_else(|| less_a_cut(x, leg, legs))
}

/// The one owner the trader handed what it bought on to, and the one that
/// handed it what it sold, where it kept none of it; `None` for a trader
/// that signed. A move of a swap's own call is that swap's side, not a
/// hand-off: a trader that buys a token on one venue and sells it on
/// another hands it to no one.
fn hands(x: &In<'_>, leg: &Leg, legs: &[TradeLeg]) -> Option<(Option<Address>, Option<Address>)> {
    let trader = leg.trader;
    // A trader that signed traded for itself, whatever it did with what
    // it bought: only a program's account, which signs nothing, passes a
    // trade on.
    let signers = x.tx.header.signers as usize;
    if x.tx.keys.iter().take(signers).any(|k| *k == trader) {
        return None;
    }
    // The one owner of `owners`, if they are all one, and a wallet.
    let one = |mut owners: std::slice::Iter<'_, Transfer>,
               pick: &dyn Fn(&Transfer) -> Option<Option<Address>>| {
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
                && !swap_side(x, legs, t))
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
                && !swap_side(x, legs, t))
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
    // Not where that call paid the trader itself: the other owner is then
    // the venue's own, on the way between its vault and the trader.
    let paid_itself = || {
        x.transfers.iter().any(|t| {
            t.by == Some(leg.at)
                && t.mint == Some(bought)
                && t.source_owner != Some(trader)
                && t.destination_owner == Some(trader)
        })
    };
    let delivered = || {
        (bought != NATIVE_MINT && x.net(&trader, &bought) == 0 && !paid_itself())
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
    Some((to.or_else(delivered), from))
}

/// **One wallet for the legs of a route a program's account ran.** Its legs
/// in one instruction that spend what another paid out, or that branch
/// beside it ([`routes`]), are one wallet's where each of its ends says so:
/// the one owner that what the route bought was handed to, else the one
/// that handed it what it sold. The legs between name no one, as what they
/// paid out went into the next pool.
///
/// Not where someone was handed what a leg before the last paid out, or
/// handed in what a leg after the first spent: an account that fills the
/// orders of several in one instruction runs no route of theirs.
fn routes_of_accounts(x: &In<'_>, legs: &mut [TradeLeg]) {
    let signers = x.tx.header.signers as usize;
    let (mut mine, mut root) = (Vec::new(), Vec::new());
    for j in 0..legs.len() {
        let (trader, outer) = (legs[j].leg.trader, legs[j].leg.at.outer);
        let of_it = |l: &TradeLeg| {
            l.role == Role::Trade
                && l.by != Attribution::Agent
                && (l.leg.trader, l.leg.at.outer) == (trader, outer)
        };
        if !of_it(&legs[j])
            || legs[..j].iter().any(of_it)
            || x.tx.keys.iter().take(signers).any(|k| *k == trader)
        {
            continue;
        }
        mine.clear();
        mine.extend(
            (j..legs.len())
                .filter(|&k| of_it(&legs[k]))
                .map(|k| k as u32),
        );
        if mine
            .iter()
            .all(|&k| legs[k as usize].wallet == legs[j].wallet)
        {
            continue;
        }
        routes(legs, &mine, &mut root);
        for first in 0..mine.len() {
            let of_route = |k: &usize| root[*k] == first as u32;
            let route: Vec<usize> = (0..mine.len())
                .filter(of_route)
                .map(|k| mine[k] as usize)
                .collect();
            if let Some(wallet) = ends(x, legs, &route) {
                for k in route {
                    (legs[k].wallet, legs[k].by) = (wallet, Attribution::PassedOn);
                }
            }
        }
    }
}

/// The wallet both ends of `route` name ([`routes_of_accounts`]).
fn ends(x: &In<'_>, legs: &[TradeLeg], route: &[usize]) -> Option<Address> {
    if route.len() < 2 {
        return None;
    }
    let (mut got, mut paid): (Vec<Address>, Vec<Address>) = (Vec::new(), Vec::new());
    for (n, &k) in route.iter().enumerate() {
        let leg = &legs[k].leg;
        let (to, from) = hands(x, leg, legs)?;
        let goes_on = route[n + 1..]
            .iter()
            .any(|&q| legs[q].leg.input.mint == leg.output.mint);
        let comes = route[..n]
            .iter()
            .any(|&q| legs[q].leg.output.mint == leg.input.mint);
        if (goes_on && to.is_some()) || (comes && from.is_some()) {
            return None;
        }
        got.extend(to);
        paid.extend(from);
    }
    let one = |of: &[Address]| {
        let first = *of.first()?;
        of.iter().all(|o| *o == first).then_some(first)
    };
    match got.is_empty() {
        true => one(&paid),
        false => one(&got),
    }
}

/// The one signer the trader's route was run for, where a cut was taken on
/// the way: it handed the trader most of a mint the route's legs sold, and
/// the trader handed it most of a mint they bought. The route is the
/// trader's legs under the leg's own instruction, so a leg in its middle is
/// that signer's too. SOL counts here, moved as lamports or wrapped, or in
/// an account closed or unwrapped, which only the signer's balance says:
/// beside the other side of the swap it is no rent and no fee. Only a
/// signer: an account no one signed for that paid one side and got the
/// other may be a pool the trader swapped with.
fn less_a_cut(x: &In<'_>, leg: &Leg, legs: &[TradeLeg]) -> Option<Address> {
    let trader = leg.trader;
    let route = || {
        legs.iter().filter(|l| {
            l.role == Role::Trade && l.leg.trader == trader && l.leg.at.outer == leg.at.outer
        })
    };
    // What moved from one to the other of `mint`, among the transfers `when`
    // takes, that is no swap's side.
    let handed = |from: Address, to: Address, mint: Address, when: &dyn Fn(CallAt) -> bool| {
        x.transfers
            .iter()
            .filter(|t| {
                (t.mint == Some(mint) || (mint == NATIVE_MINT && t.kind == Move::Lamports))
                    && t.source_owner == Some(from)
                    && t.destination_owner == Some(to)
                    && when(t.at)
                    && !swap_side(x, legs, t)
            })
            .map(|t| i128::from(t.atoms))
            .sum::<i128>()
    };
    let paid = |w: Address| {
        route().any(|s| {
            let mint = s.leg.input.mint;
            let sold: i128 = route()
                .filter(|l| l.leg.input.mint == mint)
                .map(|l| i128::from(l.leg.input.atoms))
                .sum();
            2 * handed(w, trader, mint, &|at| at < s.leg.at) > sold
                || (mint == NATIVE_MINT && -2 * x.net(&w, &mint) > sold)
        })
    };
    let got = |w: Address| {
        route().any(|b| {
            let mint = b.leg.output.mint;
            let bought: i128 = route()
                .filter(|l| l.leg.output.mint == mint)
                .map(|l| i128::from(l.leg.output.atoms))
                .sum();
            2 * handed(trader, w, mint, &|at| at > b.leg.at) > bought
                || (mint == NATIVE_MINT && 2 * x.net(&w, &mint) > bought)
        })
    };
    let signers = x.tx.header.signers as usize;
    let mut run_for =
        x.tx.keys
            .iter()
            .take(signers)
            .copied()
            .filter(|w| !no_wallet(x, legs, w) && paid(*w) && got(*w));
    let first = run_for.next()?;
    run_for.next().is_none().then_some(first)
}
