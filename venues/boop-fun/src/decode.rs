//! **Boop.fun's calls, read back from a transaction** ([`DECODER`], the
//! module's face for `dad-decode`).
//!
//! The decoder reads:
//!
//! - a trade (`buy_token`, `sell_token`): a [`Leg`] of the trader on the
//!   curve and a [`Launch::Trade`] beside it, from the event the program
//!   logs as a line of its own (`Program data:`, [`TradeEvent`]);
//! - a coin created (`create_token`, `create_token_fallback`): a
//!   [`Launch::Create`], its texts from the instruction, its curve and its
//!   creator from the call of the same transaction that deploys the coin's
//!   curve (`deploy_bonding_curve`, `deploy_bonding_curve_fallback`), and
//!   none where there is none;
//! - a curve graduated (`graduate`): a [`Launch::Complete`]. The calls that
//!   move its funds into a pool afterwards are other instructions of the
//!   program's operators, and are not read.
//!
//! An event names its coin and its trader, which are held to the
//! instruction's accounts: one that names others, a trade that logged none
//! of its event or two, and one whose bytes do not read, are
//! [`Undecoded::Layout`], with nothing of the call kept. Where the lines of
//! a call are not all there (a transaction without logs, or whose logs were
//! cut short) the trade is read from what moved under its call, the same
//! leg as its event's: the program moves a sale's lamports as it does a
//! buy's, by transfers out of an account it signs for.
//!
//! **A trade's two sides** are what left the trader and what reached the
//! wallet it paid: a buy's lamports, those the curve took and the fee on
//! top; a sale's, those the curve paid out less the fee. The fee is in SOL,
//! paid to the curve's fee vault. A curve prices its coin: a leg names the
//! coin as its base. The event states no reserves: a leg says none after it.

use dad_decode::walk::{NATIVE_DECIMALS, NATIVE_MINT};
use dad_decode::{
    Address, CallAt, Complete, Create, CurveTrade, Cx, Decode, Fee, FeeKind, FeeList, Identity,
    Kind, Launch, Leg, Move, Needs, Records, Side, Span, Undecoded,
};

use crate::program::{instruction, PROGRAM};

/// **The decoder of Boop.fun's curves**: what a registry is handed.
pub struct BoopDecoder;

/// The decoder's one value.
pub static DECODER: BoopDecoder = BoopDecoder;

static IDENTITY: Identity = Identity {
    name: crate::INFO.name,
    label: crate::INFO.label,
    aliases: crate::INFO.aliases,
    programs: &[PROGRAM],
    kind: Kind::Launch,
    never_traders: &[],
};

/// **The discriminators the decoder reads** that [`crate::program`] does
/// not hold: the first eight bytes of an instruction's data
/// (`sha256("global:<name>")`), and of an event's line
/// (`sha256("event:<Name>")`).
pub mod discriminator {
    pub const CREATE_TOKEN: [u8; 8] = [84, 52, 204, 228, 24, 140, 234, 75];
    pub const CREATE_TOKEN_FALLBACK: [u8; 8] = [253, 184, 126, 199, 235, 232, 172, 162];
    pub const DEPLOY_BONDING_CURVE: [u8; 8] = [180, 89, 199, 76, 168, 236, 217, 138];
    pub const DEPLOY_BONDING_CURVE_FALLBACK: [u8; 8] = [53, 230, 172, 84, 77, 174, 22, 61];
    pub const GRADUATE: [u8; 8] = [45, 235, 225, 181, 17, 218, 64, 130];
    /// `TokenBoughtEvent`, which `buy_token` logs.
    pub const TOKEN_BOUGHT: [u8; 8] = [71, 89, 222, 124, 215, 192, 230, 138];
    /// `TokenSoldEvent`, which `sell_token` logs.
    pub const TOKEN_SOLD: [u8; 8] = [204, 239, 182, 77, 241, 51, 77, 66];
}

use discriminator as d;

/// **What an instruction is, and where it names its accounts.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// `[the coin, the curve, the fee vault, the token vault, the SOL
    /// vault, the token account paid or taken from, the trader, …]`; a
    /// sale's next account is the wallet its lamports go to.
    Trade { buy: bool },
    /// `[…, …, the coin, the payer, …]`; in its data a salt, then the name,
    /// the symbol and the URI as text.
    Create,
    /// `[the coin, …, the curve, …]`; in its data the creator.
    Deploy,
    /// `[the coin, …]`, the curve its eighth.
    Graduate,
}

impl Layout {
    /// The layout of an instruction, by its first eight bytes.
    pub fn of(data: &[u8]) -> Option<Layout> {
        let disc: [u8; 8] = data.get(..8)?.try_into().ok()?;
        Some(match disc {
            instruction::BUY => Layout::Trade { buy: true },
            instruction::SELL => Layout::Trade { buy: false },
            d::CREATE_TOKEN | d::CREATE_TOKEN_FALLBACK => Layout::Create,
            d::DEPLOY_BONDING_CURVE | d::DEPLOY_BONDING_CURVE_FALLBACK => Layout::Deploy,
            d::GRADUATE => Layout::Graduate,
            _ => return None,
        })
    }
}

impl Decode for BoopDecoder {
    fn identity(&self) -> &'static Identity {
        &IDENTITY
    }

    fn needs(&self) -> Needs {
        Needs::CALLS
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        match cx.data(call).and_then(Layout::of) {
            None | Some(Layout::Deploy) => Ok(()),
            Some(Layout::Trade { buy }) => trade(call, cx, buy, out),
            Some(Layout::Create) => create(call, cx, out),
            Some(Layout::Graduate) => graduate(call, cx, out),
        }
    }
}

/// **The numbers of a trade**, as its event or its transfers say them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Traded {
    coins: u64,
    /// What the curve took of a buy, or what reached the wallet of a sale.
    lamports: u64,
    fee: u64,
}

/// **A `TokenBoughtEvent` or a `TokenSoldEvent`**: the coin, what went in,
/// what came out, the fee, the trader and the wallet paid. A buy's amount
/// in is what the curve took, the fee on top of it; a sale's amount out is
/// what was paid, the fee taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TradeEvent {
    pub mint: Address,
    pub amount_in: u64,
    pub amount_out: u64,
    pub swap_fee: u64,
    pub trader: Address,
    pub recipient: Address,
}

impl TradeEvent {
    /// The length of the event past its discriminator.
    const LEN: usize = 32 + 3 * 8 + 2 * 32;

    /// A `Program data:` payload, its discriminator first: `None` for one
    /// of another event, [`Undecoded::Layout`] for one cut short.
    pub fn read(payload: &[u8], buy: bool) -> Option<Result<TradeEvent, Undecoded>> {
        let disc = if buy { d::TOKEN_BOUGHT } else { d::TOKEN_SOLD };
        if payload.get(..8)? != disc {
            return None;
        }
        let Some(p) = payload.get(8..8 + TradeEvent::LEN) else {
            return Some(Err(Undecoded::Layout));
        };
        let key = |at: usize| {
            let mut k = [0u8; 32];
            k.copy_from_slice(&p[at..at + 32]);
            Address::from(k)
        };
        let word = |at: usize| {
            let mut w = [0u8; 8];
            w.copy_from_slice(&p[at..at + 8]);
            u64::from_le_bytes(w)
        };
        Some(Ok(TradeEvent {
            mint: key(0),
            amount_in: word(32),
            amount_out: word(40),
            swap_fee: word(48),
            trader: key(56),
            recipient: key(88),
        }))
    }
}

/// The address the `i`-th account of `call` names, or `Layout`.
fn need(cx: &Cx<'_>, call: CallAt, i: usize) -> Result<Address, Undecoded> {
    cx.account(call, i).copied().ok_or(Undecoded::Layout)
}

/// **A trade**: its numbers from its event, or from what moved under its
/// call where its lines are not all there.
fn trade(call: CallAt, cx: &Cx<'_>, buy: bool, out: &mut Records) -> Result<(), Undecoded> {
    let (mint, curve) = (need(cx, call, 0)?, need(cx, call, 1)?);
    let (own, trader) = (need(cx, call, 5)?, need(cx, call, 6)?);
    let wallet = if buy { trader } else { need(cx, call, 7)? };
    let t = match event_of(cx, call, buy)? {
        Some(e) if e.mint != mint || e.trader != trader => return Err(Undecoded::Layout),
        Some(e) => {
            let (coins, lamports) = if buy {
                (e.amount_out, e.amount_in)
            } else {
                (e.amount_in, e.amount_out)
            };
            Traded {
                coins,
                lamports,
                fee: e.swap_fee,
            }
        }
        None => moved(call, cx, buy, wallet)?,
    };
    let paid = if buy {
        t.lamports.checked_add(t.fee).ok_or(Undecoded::Unbalanced)?
    } else {
        t.lamports
    };
    let sol = Side {
        mint: NATIVE_MINT,
        atoms: paid,
        decimals: Some(NATIVE_DECIMALS),
        account: Some(wallet),
    };
    let coins = Side {
        mint,
        atoms: t.coins,
        decimals: decimals(cx, &mint),
        account: Some(own),
    };
    let (input, output) = if buy { (sol, coins) } else { (coins, sol) };
    let mut fees = FeeList::new();
    // One fits: a list holds four.
    let _ = fees.push(Fee {
        kind: FeeKind::Protocol,
        mint: NATIVE_MINT,
        atoms: t.fee,
        recipient: cx.account(call, 2).copied(),
    });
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

/// **The event of the trade `call`**, exactly one: `None` where its lines
/// are not all there, `Layout` where none or two of them are there or one
/// does not read.
fn event_of(cx: &Cx<'_>, call: CallAt, buy: bool) -> Result<Option<TradeEvent>, Undecoded> {
    let Some(payloads) = cx.log_data(call) else {
        // The lines are the call's, and a payload among them does not read.
        if cx.logs(call).is_some() {
            return Err(Undecoded::Layout);
        }
        return Ok(None);
    };
    let mut found = None;
    for p in payloads {
        match TradeEvent::read(p.bytes, buy) {
            None => {}
            Some(Err(why)) => return Err(why),
            Some(Ok(e)) if found.is_none() => found = Some(e),
            Some(Ok(_)) => return Err(Undecoded::Layout),
        }
    }
    found.map(Some).ok_or(Undecoded::Layout)
}

/// **A trade's numbers from what moved under its call**: the coins between
/// the curve's vault and the token account, the lamports between the curve's
/// SOL vault and the wallet, and the fee, which a buy's trader and a sale's
/// curve pay the fee vault. A fee no transfer moved is none; any other move,
/// or a second of one, is `Unbalanced`.
fn moved(call: CallAt, cx: &Cx<'_>, buy: bool, wallet: Address) -> Result<Traded, Undecoded> {
    let at = |i: usize| need(cx, call, i);
    let (mint, fees, held, sol, own) = (at(0)?, at(2)?, at(3)?, at(4)?, at(5)?);
    let coin_way = if buy { (held, own) } else { (own, held) };
    let (sol_way, fee_way) = if buy {
        ((wallet, sol), (wallet, fees))
    } else {
        ((sol, wallet), (sol, fees))
    };
    let key = |k: Option<u8>| k.and_then(|k| cx.tx().key(k)).copied();
    let mut seen: [Option<u64>; 3] = [None; 3];
    for t in cx.transfers(call) {
        let (Some(from), Some(to)) = (key(t.source), key(t.destination)) else {
            return Err(Undecoded::Unbalanced);
        };
        let way = (from, to);
        let place = match t.kind {
            Move::Lamports if way == sol_way => 0,
            Move::Lamports if way == fee_way => 1,
            Move::Transfer | Move::TransferChecked
                if way == coin_way && t.mint.is_none_or(|m| m == mint) =>
            {
                2
            }
            _ => return Err(Undecoded::Unbalanced),
        };
        if seen[place].replace(t.atoms).is_some() {
            return Err(Undecoded::Unbalanced);
        }
    }
    let [Some(lamports), fee, Some(coins)] = seen else {
        return Err(Undecoded::Unbalanced);
    };
    Ok(Traded {
        coins,
        lamports,
        fee: fee.unwrap_or(0),
    })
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

/// A text of `data` at `at`, its length first, as the program writes one:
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

/// **A coin created**: its texts from its instruction, its curve and its
/// creator from the call of the transaction that deploys its curve.
fn create(call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
    let mint = need(cx, call, 2)?;
    let data = cx.data(call).ok_or(Undecoded::Layout)?;
    // The name of the instruction and a salt come first.
    let read = || {
        let (name, at) = text(call, data, 16)?;
        let (symbol, at) = text(call, data, at)?;
        let (uri, _) = text(call, data, at)?;
        Some((name, symbol, uri))
    };
    let (name, symbol, uri) = read().ok_or(Undecoded::Layout)?;
    let deployed = cx.tx().calls.iter().find_map(|c| {
        let at = c.at();
        let data = cx.data(at)?;
        if cx.program(at) != Some(&PROGRAM)
            || Layout::of(data) != Some(Layout::Deploy)
            || cx.account(at, 0) != Some(&mint)
        {
            return None;
        }
        let creator = Address::try_from(data.get(8..40)?).ok()?;
        Some((*cx.account(at, 2)?, creator))
    });
    out.launch(Launch::Create(Create {
        at: call,
        program: PROGRAM,
        mint,
        curve: deployed.map(|(curve, _)| curve),
        creator: deployed.map(|(_, creator)| creator),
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

/// **A curve graduated**, from its instruction's accounts.
fn graduate(call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
    out.launch(Launch::Complete(Complete {
        at: call,
        program: PROGRAM,
        mint: need(cx, call, 0)?,
        curve: Some(need(cx, call, 7)?),
        quote: Some(NATIVE_MINT),
    }));
    Ok(())
}
