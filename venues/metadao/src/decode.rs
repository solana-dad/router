//! **MetaDAO's swaps, read back from a transaction** ([`DECODER`], the
//! module's face for `dad-decode`).
//!
//! The decoder reads a `spot_swap`: a [`Leg`] of the trader on the DAO's
//! pool, from the two transfers under the call and nothing else, so with
//! the transaction's lines or without them. The output has what a
//! proposal's markets gained in it: the program pays both at once.
//!
//! **The fee** is the program's, half a percent of the input, and stays in
//! the pool's vault beside its reserves: no transfer says it. A leg has it
//! as the program works it out ([`crate::price::net_of`]).
//!
//! A swap whose two transfers are not there, or that holds another, is
//! [`Undecoded::Unbalanced`], with nothing of the call kept.
//!
//! A pool prices its DAO's token: a leg names it as its base. A swap on a
//! proposal's own market, and what a DAO does with its liquidity, are not
//! read.

use dad_decode::{
    Address, CallAt, Cx, Decode, Fee, FeeKind, FeeList, Identity, Kind, Leg, Move, Needs, Records,
    Side, Undecoded,
};

use crate::price::net_of;
use crate::program::{instruction, PROGRAM};
use crate::trade::{BUYS, SELLS, WAY_AT};

/// **The decoder of MetaDAO's pools**: what a registry is handed.
pub struct MetaDaoDecoder;

/// The decoder's one value.
pub static DECODER: MetaDaoDecoder = MetaDaoDecoder;

static IDENTITY: Identity = Identity {
    name: crate::INFO.name,
    label: crate::INFO.label,
    aliases: crate::INFO.aliases,
    programs: &[PROGRAM],
    kind: Kind::Venue,
    never_traders: &[],
};

/// Whether an instruction buys the base or sells it, by its first eight
/// bytes and the way's; `None` for one that is no swap of the spot market.
pub fn way(data: &[u8]) -> Option<bool> {
    if data.get(..8)? != instruction::SPOT_SWAP {
        return None;
    }
    match *data.get(WAY_AT)? {
        BUYS => Some(true),
        SELLS => Some(false),
        _ => None,
    }
}

impl Decode for MetaDaoDecoder {
    fn identity(&self) -> &'static Identity {
        &IDENTITY
    }

    /// The token balances: a plain transfer names no mint, and only they
    /// say it where the transaction comes without its instructions' mints.
    fn needs(&self) -> Needs {
        Needs::TOKENS
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        match cx.data(call).and_then(way) {
            None => Ok(()),
            Some(buy) => swap(call, cx, buy, out),
        }
    }
}

/// **A swap**, from its two transfers. Its accounts, both ways: the DAO,
/// the trader's base and quote accounts, the pool's, the trader.
fn swap(call: CallAt, cx: &Cx<'_>, buy: bool, out: &mut Records) -> Result<(), Undecoded> {
    let at = |i: usize| cx.account(call, i).copied().ok_or(Undecoded::Layout);
    let (dao, own_base, own_quote) = (at(0)?, at(1)?, at(2)?);
    let (base_vault, quote_vault, trader) = (at(3)?, at(4)?, at(5)?);
    let (given, kept) = if buy {
        ((own_quote, quote_vault), (base_vault, own_base))
    } else {
        ((own_base, base_vault), (quote_vault, own_quote))
    };
    let (paid, received) = (moved(cx, call, given)?, moved(cx, call, kept)?);
    if cx.transfers(call).count() != 2 {
        return Err(Undecoded::Unbalanced);
    }
    let side = |(atoms, mint): (u64, Address), account: Address| Side {
        mint,
        atoms,
        decimals: decimals(cx, &mint),
        account: Some(account),
    };
    let mut fees = FeeList::new();
    let fee = paid.0 - net_of(paid.0);
    if fee > 0 {
        // One fits: a list holds four.
        let _ = fees.push(Fee {
            kind: FeeKind::Protocol,
            mint: paid.1,
            atoms: fee,
            recipient: None,
        });
    }
    out.leg(Leg {
        at: call,
        program: PROGRAM,
        pool: Some(dao),
        base: Some(if buy { received.1 } else { paid.1 }),
        trader,
        input: side(paid, given.0),
        output: side(received, kept.1),
        fees,
        reserves_after: None,
    });
    Ok(())
}

/// The one transfer under `call` that goes `way`, its amount and its mint:
/// none, or two, is `Unbalanced`.
fn moved(cx: &Cx<'_>, call: CallAt, way: (Address, Address)) -> Result<(u64, Address), Undecoded> {
    let key = |k: Option<u8>| k.and_then(|k| cx.tx().key(k)).copied();
    let mut found = None;
    for t in cx.transfers(call) {
        if !matches!(t.kind, Move::Transfer | Move::TransferChecked)
            || (key(t.source), key(t.destination)) != (Some(way.0), Some(way.1))
        {
            continue;
        }
        let mint = match t.mint {
            Some(mint) => mint,
            None if cx.tx().tokens.is_none_or(|t| t.is_empty()) => {
                return Err(Undecoded::Needs(Needs::TOKENS));
            }
            None => return Err(Undecoded::Layout),
        };
        if found.replace((t.atoms, mint)).is_some() {
            return Err(Undecoded::Unbalanced);
        }
    }
    found.ok_or(Undecoded::Unbalanced)
}

/// The decimals of `mint`: those a token balance of the transaction says
/// of it.
fn decimals(cx: &Cx<'_>, mint: &Address) -> Option<u8> {
    cx.tx()
        .tokens?
        .iter()
        .find(|b| b.mint == *mint)
        .map(|b| b.decimals)
}
