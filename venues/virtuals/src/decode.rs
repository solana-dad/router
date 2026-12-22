//! **Virtuals' trades, read back from a transaction** ([`DECODER`], the
//! module's face for `dad-decode`).
//!
//! The decoder reads a `buy` and a `sell`: a [`Leg`] of the trader on the
//! curve and a [`Launch::Trade`] beside it, from the three transfers under
//! the call and nothing else, so with the transaction's lines or without
//! them. The program's event states the trade's two amounts alone.
//!
//! **A trade's two sides** are what the trader gave and kept. A buy's input
//! is what went into the curve and the fee beside it. A sale takes the whole
//! of its VIRTUAL out of the curve to the trader, who pays the fee from it:
//! the output is what is left. The fee is the program's.
//!
//! A trade whose three transfers are not there, or that holds another, is
//! [`Undecoded::Unbalanced`], with nothing of the call kept.
//!
//! A curve prices its coin: a leg names the coin as its base. A coin's
//! creation and a complete curve's move into its pool are not read.

use dad_decode::{
    Address, CallAt, CurveTrade, Cx, Decode, Fee, FeeKind, FeeList, Identity, Kind, Launch, Leg,
    Move, Needs, Records, Side, Undecoded,
};

use crate::program::{instruction, PROGRAM, VIRTUAL_MINT};

/// **The decoder of Virtuals' curves**: what a registry is handed.
pub struct VirtualsDecoder;

/// The decoder's one value.
pub static DECODER: VirtualsDecoder = VirtualsDecoder;

static IDENTITY: Identity = Identity {
    name: crate::INFO.name,
    label: crate::INFO.label,
    aliases: crate::INFO.aliases,
    programs: &[PROGRAM],
    kind: Kind::Launch,
    never_traders: &[],
};

/// Whether an instruction buys or sells, by its first eight bytes; `None`
/// for one that is no trade.
pub fn way(data: &[u8]) -> Option<bool> {
    let disc: [u8; 8] = data.get(..8)?.try_into().ok()?;
    match disc {
        instruction::BUY => Some(true),
        instruction::SELL => Some(false),
        _ => None,
    }
}

impl Decode for VirtualsDecoder {
    fn identity(&self) -> &'static Identity {
        &IDENTITY
    }

    fn needs(&self) -> Needs {
        Needs::CALLS
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        match cx.data(call).and_then(way) {
            None => Ok(()),
            Some(buy) => trade(call, cx, buy, out),
        }
    }
}

/// **A trade**, from its three transfers. Its accounts, both ways: the
/// trader, the curve, the coin, the trader's VIRTUAL and its coins, the
/// curve's coins, the fee's owner, the fee's account, the curve's VIRTUAL.
fn trade(call: CallAt, cx: &Cx<'_>, buy: bool, out: &mut Records) -> Result<(), Undecoded> {
    let at = |i: usize| cx.account(call, i).copied().ok_or(Undecoded::Layout);
    let (trader, curve, mint) = (at(0)?, at(1)?, at(2)?);
    let (own_quote, own_coins) = (at(3)?, at(4)?);
    let (coin_vault, platform, quote_vault) = (at(5)?, at(7)?, at(8)?);
    let fee = moved(cx, call, (own_quote, platform), &VIRTUAL_MINT)?;
    let (quote, coins) = if buy {
        let cost = moved(cx, call, (own_quote, quote_vault), &VIRTUAL_MINT)?;
        (
            cost.checked_add(fee),
            moved(cx, call, (coin_vault, own_coins), &mint)?,
        )
    } else {
        let gross = moved(cx, call, (quote_vault, own_quote), &VIRTUAL_MINT)?;
        (
            gross.checked_sub(fee),
            moved(cx, call, (own_coins, coin_vault), &mint)?,
        )
    };
    let quote = quote.ok_or(Undecoded::Unbalanced)?;
    if cx.transfers(call).count() != 3 {
        return Err(Undecoded::Unbalanced);
    }
    let side = |mint: Address, atoms: u64, account: Address| Side {
        mint,
        atoms,
        decimals: decimals(cx, &mint),
        account: Some(account),
    };
    let (quote, coins) = (
        side(VIRTUAL_MINT, quote, own_quote),
        side(mint, coins, own_coins),
    );
    let (input, output) = if buy { (quote, coins) } else { (coins, quote) };
    let mut fees = FeeList::new();
    if fee > 0 {
        // One fits: a list holds four.
        let _ = fees.push(Fee {
            kind: FeeKind::Protocol,
            mint: VIRTUAL_MINT,
            atoms: fee,
            recipient: Some(platform),
        });
    }
    out.leg(Leg {
        at: call,
        program: PROGRAM,
        pool: Some(curve),
        base: Some(mint),
        trader,
        input,
        output,
        fees,
        reserves_after: None,
    });
    out.launch(Launch::Trade(CurveTrade {
        at: call,
        program: PROGRAM,
        mint,
        curve: Some(curve),
        reserves: None,
    }));
    Ok(())
}

/// The one transfer of `mint` under `call` that goes `way`: none, or two,
/// is `Unbalanced`.
fn moved(
    cx: &Cx<'_>,
    call: CallAt,
    way: (Address, Address),
    mint: &Address,
) -> Result<u64, Undecoded> {
    let key = |k: Option<u8>| k.and_then(|k| cx.tx().key(k)).copied();
    let mut found = None;
    for t in cx.transfers(call) {
        if !matches!(t.kind, Move::Transfer | Move::TransferChecked)
            || (key(t.source), key(t.destination)) != (Some(way.0), Some(way.1))
            || t.mint.is_some_and(|m| m != *mint)
        {
            continue;
        }
        if found.replace(t.atoms).is_some() {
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
