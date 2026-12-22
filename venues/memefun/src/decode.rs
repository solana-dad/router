//! **MemeFun's calls, read back from a transaction** ([`DECODER`], the
//! module's face for `dad-decode`).
//!
//! The decoder reads:
//!
//! - a trade (`swap`, `buy`, `sell`): a [`Leg`] of the wallet that signs for
//!   the input on the curve, and a [`Launch::Trade`] beside it;
//! - a coin created (`create_token`): a [`Launch::Create`], its texts from
//!   the instruction.
//!
//! **A trade is read from what moved under its call**, which is its two
//! transfers and no other: the input into one of the curve's vaults, the
//! output out of the other. So a transaction whose log lines are not there
//! reads the same. The fees stay in the curve's SOL vault, so no transfer
//! states them: a leg lists none. A sale's output is what the wallet was
//! paid, the fees taken; the program's event states a sale's lamports before
//! them, and is not read for that.
//!
//! The program logs an event of each trade as a line of its own
//! (`Program data:`, [`TradeEvent`]) with the curve's reserves after it,
//! which the curve's trade states where the call's lines are all there. An
//! event that is another coin's, a second one, and one whose bytes do not
//! read, are [`Undecoded::Layout`], with nothing of the call kept.
//!
//! A curve prices its coin: a leg names the coin as its base.

use dad_decode::walk::NATIVE_MINT;
use dad_decode::{
    Address, CallAt, Create, CurveTrade, Cx, Decode, FeeList, Identity, Kind, Launch, Leg, Move,
    Needs, Records, Reserves, Side, Span, Undecoded,
};

use crate::program::{instruction, PROGRAM};

/// **The decoder of MemeFun's curves**: what a registry is handed.
pub struct MemefunDecoder;

/// The decoder's one value.
pub static DECODER: MemefunDecoder = MemefunDecoder;

static IDENTITY: Identity = Identity {
    name: crate::INFO.name,
    label: crate::INFO.label,
    aliases: crate::INFO.aliases,
    programs: &[PROGRAM],
    kind: Kind::Launch,
    never_traders: &[],
};

/// **The discriminators the decoder reads** that [`crate::program`] does
/// not hold: `sha256("global:<name>")` of an instruction, and
/// `sha256("event:<Name>")` of an event's line.
pub mod discriminator {
    pub const CREATE_TOKEN: [u8; 8] = [84, 52, 204, 228, 24, 140, 234, 75];
    pub const TRADE_EVENT: [u8; 8] = [189, 219, 127, 211, 78, 230, 97, 238];
}

use discriminator as d;

/// **What an instruction is.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// `[the curve, its token vault, its SOL vault, the source, the
    /// destination, the signer, the coin, …]`, the way in the data's last
    /// byte.
    Swap { buy: bool },
    /// `[the curve, its token vault, its SOL vault, the trader's account of
    /// the coin, its wrapped SOL, the coin, …, the trader, …]`.
    Own { buy: bool },
    /// `[the coin, its curve, …, …, …, …, the creator, …]`; in its data the
    /// name, the symbol and the URI as text.
    Create,
}

impl Layout {
    /// The layout of an instruction by its data; `Layout` for a swap whose
    /// way is not there or is no boolean.
    pub fn of(data: &[u8]) -> Result<Option<Layout>, Undecoded> {
        let Some(disc) = data.get(..8) else {
            return Ok(None);
        };
        let disc: [u8; 8] = disc.try_into().map_err(|_| Undecoded::Layout)?;
        Ok(Some(match disc {
            instruction::SWAP => Layout::Swap {
                buy: match data.get(24) {
                    Some(0) => false,
                    Some(1) => true,
                    _ => return Err(Undecoded::Layout),
                },
            },
            instruction::BUY => Layout::Own { buy: true },
            instruction::SELL => Layout::Own { buy: false },
            d::CREATE_TOKEN => Layout::Create,
            _ => return Ok(None),
        }))
    }
}

impl Decode for MemefunDecoder {
    fn identity(&self) -> &'static Identity {
        &IDENTITY
    }

    fn needs(&self) -> Needs {
        Needs::CALLS
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        let Some(data) = cx.data(call) else {
            return Ok(());
        };
        let at = |i: usize| need(cx, call, i);
        let (buy, places) = match Layout::of(data)? {
            None => return Ok(()),
            Some(Layout::Create) => return create(call, cx, data, out),
            Some(Layout::Swap { buy }) => (buy, [at(3)?, at(4)?, at(5)?, at(6)?]),
            Some(Layout::Own { buy: true }) => (true, [at(4)?, at(3)?, at(7)?, at(5)?]),
            Some(Layout::Own { buy: false }) => (false, [at(3)?, at(4)?, at(7)?, at(5)?]),
        };
        trade(call, cx, buy, places, out)
    }
}

/// **A `TradeEvent`**, as far as the decoder reads it: the coin and the
/// curve's reserves after the trade.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TradeEvent {
    pub mint: Address,
    pub reserves: Reserves,
}

impl TradeEvent {
    /// The length of the event past its discriminator.
    const LEN: usize = 32 + 2 * 8 + 1 + 32 + 4 * 8 + 2 * 8;

    /// A `Program data:` payload, its discriminator first: `None` for one
    /// of another event, [`Undecoded::Layout`] for one cut short.
    pub fn read(payload: &[u8]) -> Option<Result<TradeEvent, Undecoded>> {
        if payload.get(..8)? != d::TRADE_EVENT {
            return None;
        }
        let Some(p) = payload.get(8..8 + TradeEvent::LEN) else {
            return Some(Err(Undecoded::Layout));
        };
        let word = |at: usize| {
            let mut w = [0u8; 8];
            w.copy_from_slice(&p[at..at + 8]);
            u64::from_le_bytes(w)
        };
        let mut mint = [0u8; 32];
        mint.copy_from_slice(&p[..32]);
        Some(Ok(TradeEvent {
            mint: Address::from(mint),
            reserves: Reserves {
                virtual_quote: word(81),
                virtual_base: word(89),
                real_quote: Some(word(97)),
                real_base: Some(word(105)),
            },
        }))
    }
}

/// The address the `i`-th account of `call` names, or `Layout`.
fn need(cx: &Cx<'_>, call: CallAt, i: usize) -> Result<Address, Undecoded> {
    cx.account(call, i).copied().ok_or(Undecoded::Layout)
}

/// **A trade**, `places` the account its input is taken from, the one its
/// output is paid into, the wallet that signs and the coin.
fn trade(
    call: CallAt,
    cx: &Cx<'_>,
    buy: bool,
    places: [Address; 4],
    out: &mut Records,
) -> Result<(), Undecoded> {
    let [source, destination, trader, mint] = places;
    let curve = need(cx, call, 0)?;
    let (tokens, sol) = (need(cx, call, 1)?, need(cx, call, 2)?);
    let (into, from, gives, receives) = if buy {
        (sol, tokens, NATIVE_MINT, mint)
    } else {
        (tokens, sol, mint, NATIVE_MINT)
    };
    let reserves = reserves_of(cx, call, &mint)?;
    let taken = moved(cx, call, (source, into), &gives)?;
    let paid = moved(cx, call, (from, destination), &receives)?;
    if cx.transfers(call).count() != 2 {
        return Err(Undecoded::Unbalanced);
    }
    let side = |mint: Address, atoms: u64, account: Address| Side {
        mint,
        atoms,
        decimals: decimals(cx, &mint),
        account: Some(account),
    };
    out.leg(Leg {
        at: call,
        program: PROGRAM,
        pool: Some(curve),
        base: Some(mint),
        trader,
        input: side(gives, taken, source),
        output: side(receives, paid, destination),
        fees: FeeList::new(),
        reserves_after: None,
    });
    out.launch(Launch::Trade(CurveTrade {
        at: call,
        program: PROGRAM,
        mint,
        curve: Some(curve),
        reserves,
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

/// **The curve's reserves after the trade `call`**, from its one event:
/// `None` where the call's lines are not all there, `Layout` where none or
/// two of them are there, or one is another coin's or does not read.
fn reserves_of(cx: &Cx<'_>, call: CallAt, mint: &Address) -> Result<Option<Reserves>, Undecoded> {
    let Some(payloads) = cx.log_data(call) else {
        // The lines are the call's, and a payload among them does not read.
        if cx.logs(call).is_some() {
            return Err(Undecoded::Layout);
        }
        return Ok(None);
    };
    let mut found = None;
    for p in payloads {
        match TradeEvent::read(p.bytes) {
            None => {}
            Some(Ok(e)) if e.mint == *mint && found.is_none() => found = Some(e.reserves),
            Some(_) => return Err(Undecoded::Layout),
        }
    }
    found.map(Some).ok_or(Undecoded::Layout)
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

/// A text of `data` at `at`, its length first, as the program reads one:
/// where its bytes are, and where the next field starts.
fn text(call: CallAt, data: &[u8], at: usize) -> Option<(Span, usize)> {
    let start = at.checked_add(4)?;
    let len = u32::from_le_bytes(data.get(at..start)?.try_into().ok()?);
    let end = start.checked_add(usize::try_from(len).ok()?)?;
    data.get(start..end)?;
    let span = Span::Data {
        call,
        start: u32::try_from(start).ok()?,
        end: u32::try_from(end).ok()?,
    };
    Some((span, end))
}

/// **A coin created**, from its instruction.
fn create(call: CallAt, cx: &Cx<'_>, data: &[u8], out: &mut Records) -> Result<(), Undecoded> {
    let read = || {
        let (name, at) = text(call, data, 8)?;
        let (symbol, at) = text(call, data, at)?;
        let (uri, _) = text(call, data, at)?;
        Some((name, symbol, uri))
    };
    let (name, symbol, uri) = read().ok_or(Undecoded::Layout)?;
    let mint = need(cx, call, 0)?;
    out.launch(Launch::Create(Create {
        at: call,
        program: PROGRAM,
        mint,
        curve: Some(need(cx, call, 1)?),
        creator: Some(need(cx, call, 6)?),
        quote: Some(NATIVE_MINT),
        name: Some(name),
        symbol: Some(symbol),
        uri: Some(uri),
        decimals: decimals(cx, &mint),
        supply: None,
        reserves: None,
    }));
    Ok(())
}
