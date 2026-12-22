//! **Trends' calls, read back from a transaction** ([`DECODER`], the
//! module's face for `dad-decode`).
//!
//! The decoder reads:
//!
//! - a trade (`swap`): a [`Leg`] of the trader on the curve and a
//!   [`Launch::Trade`] beside it, from the event the program logs by calling
//!   itself ([`SwapEvent`]), which a transaction holds with its lines or
//!   without them;
//! - a coin created (`initialize_pool`): a [`Launch::Create`], its texts from
//!   the instruction.
//!
//! An event names its curve, its coin and its trader, which are held to the
//! instruction's accounts: one that names others, a trade that logged none
//! of its event or two, and one whose bytes do not read, are
//! [`Undecoded::Layout`], with nothing of the call kept.
//!
//! **A trade's two sides** are what the program took of the trader's input,
//! which is less than the call's amount where a buy fills the curve, and
//! what it paid. Its fees are the creator's, the program's and, where the
//! call names an account for it, that account's share of the program's. The
//! curve's reserves after the trade are the event's.
//!
//! A curve prices its coin: a leg names the coin as its base. A complete
//! curve's move into its pool is not read.

use dad_decode::walk::{NATIVE_DECIMALS, NATIVE_MINT};
use dad_decode::{
    Address, CallAt, Create, CurveTrade, Cx, Decode, Fee, FeeKind, FeeList, Identity, Kind, Launch,
    Leg, Needs, Records, Reserves, Side, Span, Undecoded,
};

use crate::program::{instruction, PROGRAM};

/// The decimals of every coin the program makes.
const COIN_DECIMALS: u8 = 6;

/// **The decoder of Trends' curves**: what a registry is handed.
pub struct TrendsDecoder;

/// The decoder's one value.
pub static DECODER: TrendsDecoder = TrendsDecoder;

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
/// `sha256("event:<Name>")` of an event.
pub mod discriminator {
    pub const INITIALIZE_POOL: [u8; 8] = [95, 180, 10, 172, 84, 174, 232, 40];
    pub const SWAP_EVENT: [u8; 8] = [64, 198, 205, 232, 38, 8, 113, 226];
}

use discriminator as d;

/// **What an instruction is, and where it names its accounts.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// `[the config, the curve, …, the source, the destination, the coin,
    /// …, …, …, the trader, …, …, the account paid a share, …]`.
    Swap,
    /// `[the config, the curve, …, the coin, …, …, …, the creator, …]`; in
    /// its data the name, the symbol and the URI as text.
    Create,
}

impl Layout {
    /// The layout of an instruction, by its first eight bytes.
    pub fn of(data: &[u8]) -> Option<Layout> {
        let disc: [u8; 8] = data.get(..8)?.try_into().ok()?;
        Some(match disc {
            instruction::SWAP => Layout::Swap,
            d::INITIALIZE_POOL => Layout::Create,
            _ => return None,
        })
    }
}

impl Decode for TrendsDecoder {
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
        match Layout::of(data) {
            None => Ok(()),
            Some(Layout::Swap) => trade(call, cx, out),
            Some(Layout::Create) => create(call, cx, data, out),
        }
    }
}

/// **A `SwapEvent`**: the curve, its coin and the trader, the way, what was
/// taken and paid, the three fees and the curve's reserves after the trade.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwapEvent {
    pub pool: Address,
    pub base_mint: Address,
    pub trader: Address,
    pub buy: bool,
    /// What the curve took, a buy's fees already off.
    pub taken: u64,
    pub paid: u64,
    pub creator_fee: u64,
    pub protocol_fee: u64,
    pub referral_fee: u64,
    pub reserves: Reserves,
}

impl SwapEvent {
    /// The length of the event past its discriminator.
    const LEN: usize = 3 * 32 + 1 + 11 * 8;

    /// An event's data, its discriminator first: `None` for one of another
    /// event, [`Undecoded::Layout`] for one cut short or of no way.
    pub fn read(data: &[u8]) -> Option<Result<SwapEvent, Undecoded>> {
        if data.get(..8)? != d::SWAP_EVENT {
            return None;
        }
        let Some(p) = data.get(8..8 + SwapEvent::LEN) else {
            return Some(Err(Undecoded::Layout));
        };
        let key = |at: usize| {
            let mut k = [0u8; 32];
            k.copy_from_slice(&p[at..at + 32]);
            Address::from(k)
        };
        // The eleven amounts, after the three keys and the way.
        let word = |i: usize| {
            let at = 97 + 8 * i;
            let mut w = [0u8; 8];
            w.copy_from_slice(&p[at..at + 8]);
            u64::from_le_bytes(w)
        };
        let buy = match p[96] {
            0 => false,
            1 => true,
            _ => return Some(Err(Undecoded::Layout)),
        };
        // The call's amount and its minimum are the first and the third.
        Some(Ok(SwapEvent {
            pool: key(0),
            base_mint: key(32),
            trader: key(64),
            buy,
            taken: word(1),
            paid: word(3),
            creator_fee: word(4),
            protocol_fee: word(5),
            referral_fee: word(6),
            reserves: Reserves {
                real_base: Some(word(7)),
                real_quote: Some(word(8)),
                virtual_base: word(9),
                virtual_quote: word(10),
            },
        }))
    }
}

/// The address the `i`-th account of `call` names, or `Layout`.
fn need(cx: &Cx<'_>, call: CallAt, i: usize) -> Result<Address, Undecoded> {
    cx.account(call, i).copied().ok_or(Undecoded::Layout)
}

/// **A trade**, from its one event.
fn trade(call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
    let mut found = None;
    for (_, data) in cx.events(call) {
        if let Some(event) = SwapEvent::read(data) {
            if found.replace(event?).is_some() {
                return Err(Undecoded::Layout);
            }
        }
    }
    let e = found.ok_or(Undecoded::Layout)?;
    let at = |i: usize| need(cx, call, i);
    if (e.pool, e.base_mint, e.trader) != (at(1)?, at(5)?, at(9)?) {
        return Err(Undecoded::Layout);
    }
    let coins = (e.base_mint, COIN_DECIMALS);
    let sol = (NATIVE_MINT, NATIVE_DECIMALS);
    let (gives, receives) = if e.buy { (sol, coins) } else { (coins, sol) };
    let side = |(mint, decimals): (Address, u8), atoms: u64, account: Address| Side {
        mint,
        atoms,
        decimals: Some(decimals),
        account: Some(account),
    };
    // The event states a buy's lamports with its fees off.
    let taken = if e.buy {
        [e.creator_fee, e.protocol_fee, e.referral_fee]
            .into_iter()
            .try_fold(e.taken, u64::checked_add)
            .ok_or(Undecoded::Layout)?
    } else {
        e.taken
    };
    let mut fees = FeeList::new();
    for (kind, atoms, recipient) in [
        (FeeKind::Creator, e.creator_fee, None),
        (FeeKind::Protocol, e.protocol_fee, None),
        (FeeKind::Referral, e.referral_fee, Some(at(12)?)),
    ] {
        if atoms > 0 {
            // Three fit: a list holds four.
            let _ = fees.push(Fee {
                kind,
                mint: NATIVE_MINT,
                atoms,
                recipient,
            });
        }
    }
    out.leg(Leg {
        at: call,
        program: PROGRAM,
        pool: Some(e.pool),
        base: Some(e.base_mint),
        trader: e.trader,
        input: side(gives, taken, at(3)?),
        output: side(receives, e.paid, at(4)?),
        fees,
        reserves_after: None,
    });
    out.launch(Launch::Trade(CurveTrade {
        at: call,
        program: PROGRAM,
        mint: e.base_mint,
        curve: Some(e.pool),
        reserves: Some(e.reserves),
    }));
    Ok(())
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
    let mint = need(cx, call, 3)?;
    out.launch(Launch::Create(Create {
        at: call,
        program: PROGRAM,
        mint,
        curve: Some(need(cx, call, 1)?),
        creator: Some(need(cx, call, 7)?),
        quote: Some(NATIVE_MINT),
        name: Some(name),
        symbol: Some(symbol),
        uri: Some(uri),
        decimals: Some(COIN_DECIMALS),
        supply: None,
        reserves: None,
    }));
    Ok(())
}
