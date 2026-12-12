//! **Moonit's calls, read back from a transaction** ([`DECODER`], the
//! module's face for `dad-decode`).
//!
//! The program states what a trade did in an event it logs as a line of
//! its own (`Program data:`, [`TradeEvent`]): the coins the curve moved,
//! the lamports that entered or left it, the two fees, the curve, the
//! quote's mint and the trader. The decoder reads:
//!
//! - a trade (`buy`, `sell`): a [`Leg`] of the trader on the curve, from
//!   its event, and a [`Launch::Trade`] beside it;
//! - a coin created (`token_mint`): a [`Launch::Create`], its texts, its
//!   places and its supply read from the instruction, which logs no event;
//! - a curve's funds moved out once complete (`migrate_funds`): a
//!   [`Launch::Migrate`] of the curve's coin, from its accounts.
//!
//! A trade's event names its curve, its trader and its way: each is held
//! to the instruction's accounts and discriminator, and its quote to the
//! native mint (the program trades nothing else). An event that names
//! otherwise, a trade that logged none of its event or two, and an event
//! whose bytes do not read, are [`Undecoded::Layout`], with nothing of the
//! call kept. Where the lines of a call are not all there (a transaction
//! without logs, or whose logs were cut short) a buy is read from what
//! moved under its call: the lamports the trader sent the curve and the
//! two fee wallets, the coins the curve sent the trader, the same leg as
//! its event's. A sale is then [`Undecoded::Needs`] of the logs: the
//! curve pays its lamports out of its own account, which no transfer
//! says.
//!
//! **A trade's two sides** are what left the trader and what reached it:
//! the curve's lamports and the two fees on top of a buy, the coins the
//! curve sent; the coins the curve took, and its lamports less the two
//! fees on a sale. The fees are the platform's (the config's dex wallet)
//! and the protocol's (its helio wallet), in SOL, each paid to its wallet.
//! A curve prices its coin: a leg names the coin as its base. The event
//! states no reserves: a leg says none after it.
//!
//! The bytes are read as the program writes them, little-endian, field by
//! field; an event the program has since made longer reads the same.

use dad_decode::walk::{NATIVE_DECIMALS, NATIVE_MINT};
use dad_decode::{
    Address, CallAt, Create, CurveTrade, Cx, Decode, Fee, FeeKind, FeeList, Identity, Kind, Launch,
    Leg, Migrate, Move, Needs, Records, Side, Span, Undecoded,
};

use crate::program::{instruction, PROGRAM};

/// **The decoder of Moonit's curves**: what a registry is handed.
pub struct MoonitDecoder;

/// The decoder's one value.
pub static DECODER: MoonitDecoder = MoonitDecoder;

/// The module's own names and program ([`crate::INFO`]). A curve is an
/// account of its own coin: no address of the program never trades.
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
    /// `token_mint`: a coin and its curve created.
    pub const TOKEN_MINT: [u8; 8] = [3, 44, 164, 184, 123, 13, 245, 179];
    /// `migrate_funds`: a complete curve's funds moved out.
    pub const MIGRATE_FUNDS: [u8; 8] = [42, 229, 10, 231, 189, 62, 193, 174];
    /// `TradeEvent`, which `buy` and `sell` log.
    pub const TRADE_EVENT: [u8; 8] = [189, 219, 127, 211, 78, 230, 97, 238];
}

use discriminator as d;

/// **Where an instruction names what its event does not.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// `buy` and `sell` (`buy` for a buy): `[trader, the trader's account
    /// of the coin, the curve, the curve's account of the coin, the dex
    /// fee wallet, the helio fee wallet, the coin, the config, …]`.
    Trade { buy: bool },
    /// `token_mint`: `[creator, the backend's signer, the curve, the coin,
    /// …]`; then in its data the name, the symbol and the URI as text, the
    /// places, a byte, and the supply.
    Create,
    /// `migrate_funds`: `[…, …, the curve, …, …, the coin, …]`.
    Migrate,
}

impl Layout {
    /// The layout of an instruction, by its first eight bytes.
    pub fn of(data: &[u8]) -> Option<Layout> {
        let disc: [u8; 8] = data.get(..8)?.try_into().ok()?;
        Some(match disc {
            instruction::BUY => Layout::Trade { buy: true },
            instruction::SELL => Layout::Trade { buy: false },
            d::TOKEN_MINT => Layout::Create,
            d::MIGRATE_FUNDS => Layout::Migrate,
            _ => return None,
        })
    }
}

impl Decode for MoonitDecoder {
    fn identity(&self) -> &'static Identity {
        &IDENTITY
    }

    /// The calls: a trade whose lines are not all there is
    /// [`Undecoded::Needs`] of the logs, and a create and a migration need
    /// none.
    fn needs(&self) -> Needs {
        Needs::CALLS
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        match cx.data(call).and_then(Layout::of) {
            None => Ok(()),
            Some(Layout::Trade { buy }) => trade(call, cx, buy, out),
            Some(Layout::Create) => create(call, cx, out),
            Some(Layout::Migrate) => migrate(call, cx, out),
        }
    }
}

/// **The fields of a payload, read in turn**: `None` past its end.
struct Fields<'a> {
    p: &'a [u8],
    at: usize,
}

impl<'a> Fields<'a> {
    fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let b = self.p.get(self.at..end)?;
        self.at = end;
        Some(b)
    }

    fn u8(&mut self) -> Option<u8> {
        self.bytes(1).map(|b| b[0])
    }

    fn u32(&mut self) -> Option<u32> {
        self.bytes(4)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> Option<u64> {
        self.bytes(8)
            .and_then(|b| b.try_into().ok())
            .map(u64::from_le_bytes)
    }

    fn key(&mut self) -> Option<Address> {
        self.bytes(32).and_then(|b| Address::try_from(b).ok())
    }

    /// A text as the program writes one, its length first: where its bytes
    /// are, from `base` on.
    fn text(&mut self, base: usize) -> Option<(u32, u32)> {
        let n = self.u32()? as usize;
        let start = base.checked_add(self.at)?;
        self.bytes(n)?;
        Some((u32::try_from(start).ok()?, u32::try_from(start + n).ok()?))
    }
}

/// **A `TradeEvent`**: the coins the curve moved, the lamports that entered
/// it (a buy) or left it (a sale), the two fees, the allocation, the
/// curve, the quote's mint, the trader and the way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TradeEvent {
    pub amount: u64,
    pub collateral_amount: u64,
    pub dex_fee: u64,
    pub helio_fee: u64,
    pub allocation: u64,
    pub curve: Address,
    pub cost_token: Address,
    pub sender: Address,
    /// `true` for a buy (0), `false` for a sale (1).
    pub buy: bool,
}

impl TradeEvent {
    /// A `Program data:` payload, its discriminator first: `None` for one
    /// of another discriminator, [`Undecoded::Layout`] for one whose bytes
    /// do not read or whose way is neither 0 nor 1.
    pub fn read(payload: &[u8]) -> Option<Result<TradeEvent, Undecoded>> {
        if payload.get(..8)? != d::TRADE_EVENT {
            return None;
        }
        let mut f = Fields {
            p: &payload[8..],
            at: 0,
        };
        let mut read = || -> Option<TradeEvent> {
            Some(TradeEvent {
                amount: f.u64()?,
                collateral_amount: f.u64()?,
                dex_fee: f.u64()?,
                helio_fee: f.u64()?,
                allocation: f.u64()?,
                curve: f.key()?,
                cost_token: f.key()?,
                sender: f.key()?,
                buy: match f.u8()? {
                    0 => true,
                    1 => false,
                    _ => return None,
                },
            })
        };
        Some(read().ok_or(Undecoded::Layout))
    }

    /// The SOL that left the trader (a buy: the curve's lamports and the
    /// two fees) or reached it (a sale: the curve's less the two fees).
    pub fn lamports(&self) -> Option<u64> {
        let fees = self.dex_fee.checked_add(self.helio_fee)?;
        if self.buy {
            self.collateral_amount.checked_add(fees)
        } else {
            self.collateral_amount.checked_sub(fees)
        }
    }
}

/// The address the `i`-th account of `call` names, or `Layout`.
fn need(cx: &Cx<'_>, call: CallAt, i: usize) -> Result<Address, Undecoded> {
    cx.account(call, i).copied().ok_or(Undecoded::Layout)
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

/// **The trade event of `call`**, exactly one: `Needs` of the logs where
/// its lines are not all there, `Layout` where none or two of them are
/// there or one does not read.
fn event_of(cx: &Cx<'_>, call: CallAt) -> Result<TradeEvent, Undecoded> {
    let Some(payloads) = cx.log_data(call) else {
        if cx.logs(call).is_some() {
            return Err(Undecoded::Layout);
        }
        return Err(Undecoded::Needs(Needs::LOGS));
    };
    let mut found = None;
    for p in payloads {
        match TradeEvent::read(p.bytes) {
            None => {}
            Some(Err(why)) => return Err(why),
            Some(Ok(e)) if found.is_none() => found = Some(e),
            Some(Ok(_)) => return Err(Undecoded::Layout),
        }
    }
    found.ok_or(Undecoded::Layout)
}

/// **A trade**: its leg and its curve's trade, from its event; a buy whose
/// lines are not all there from what moved under its call
/// ([`buy_moved`]).
fn trade(call: CallAt, cx: &Cx<'_>, buy: bool, out: &mut Records) -> Result<(), Undecoded> {
    let e = match event_of(cx, call) {
        Ok(e) => e,
        Err(Undecoded::Needs(n)) if buy && n.contains(Needs::LOGS) => {
            return buy_moved(call, cx, out)
        }
        Err(why) => return Err(why),
    };
    let (trader, curve) = (need(cx, call, 0)?, need(cx, call, 2)?);
    if e.sender != trader || e.curve != curve || e.buy != buy || e.cost_token != NATIVE_MINT {
        return Err(Undecoded::Layout);
    }
    let lamports = e.lamports().ok_or(Undecoded::Unbalanced)?;
    put(
        call,
        cx,
        buy,
        [lamports, e.amount, e.dex_fee, e.helio_fee],
        out,
    )
}

/// **A buy without its lines**, from what moved under its call: the
/// lamports the trader sent the curve and each of the two fee wallets
/// (`[trader, …, the curve, …, the dex fee wallet, the helio fee
/// wallet, …]`), and the coins the curve's account sent the trader's.
/// What the trader paid is the three, the fees the two; the same leg as
/// its event's. A fee no transfer moved is none; a move of another
/// account, of another coin, or a second of one, is `Unbalanced`. A sale
/// stays `Needs` of the logs: the curve pays its lamports out of its own
/// account, which no transfer says.
fn buy_moved(call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
    let at = |i: usize| need(cx, call, i);
    let (trader, own, curve, held) = (at(0)?, at(1)?, at(2)?, at(3)?);
    let (dex, helio, coin) = (at(4)?, at(5)?, at(6)?);
    let tx = cx.tx();
    let key = |k: Option<u8>| k.and_then(|k| tx.key(k)).copied();
    // The curve's lamports, the dex fee, the helio fee, the coins.
    let mut moved: [Option<u64>; 4] = [None; 4];
    for t in cx.transfers(call) {
        let place = match (t.kind, key(t.source), key(t.destination)) {
            (Move::Lamports, Some(from), Some(to)) if from == trader && to == curve => 0,
            (Move::Lamports, Some(from), Some(to)) if from == trader && to == dex => 1,
            (Move::Lamports, Some(from), Some(to)) if from == trader && to == helio => 2,
            (Move::Transfer | Move::TransferChecked, Some(from), Some(to))
                if from == held && to == own && t.mint.is_none_or(|m| m == coin) =>
            {
                3
            }
            _ => return Err(Undecoded::Unbalanced),
        };
        if moved[place].replace(t.atoms).is_some() {
            return Err(Undecoded::Unbalanced);
        }
    }
    let [Some(lamports), dex_fee, helio_fee, Some(amount)] = moved else {
        return Err(Undecoded::Unbalanced);
    };
    let (dex_fee, helio_fee) = (dex_fee.unwrap_or(0), helio_fee.unwrap_or(0));
    let paid = lamports
        .checked_add(dex_fee)
        .and_then(|l| l.checked_add(helio_fee))
        .ok_or(Undecoded::Unbalanced)?;
    put(call, cx, true, [paid, amount, dex_fee, helio_fee], out)
}

/// **A trade's leg and its curve's trade**: `lamports` what left the
/// trader (a buy) or reached it (a sale), `amount` the coins, and the dex
/// fee and the helio fee, each paid to its wallet.
fn put(
    call: CallAt,
    cx: &Cx<'_>,
    buy: bool,
    [lamports, amount, dex_fee, helio_fee]: [u64; 4],
    out: &mut Records,
) -> Result<(), Undecoded> {
    let (trader, curve, coin) = (need(cx, call, 0)?, need(cx, call, 2)?, need(cx, call, 6)?);
    let sol = Side {
        mint: NATIVE_MINT,
        atoms: lamports,
        decimals: Some(NATIVE_DECIMALS),
        account: Some(trader),
    };
    let coins = Side {
        mint: coin,
        atoms: amount,
        decimals: decimals(cx, &coin),
        account: cx.account(call, 1).copied(),
    };
    let (input, output) = if buy { (sol, coins) } else { (coins, sol) };
    let mut fees = FeeList::new();
    for (kind, atoms, wallet) in [
        (FeeKind::Platform, dex_fee, 4),
        (FeeKind::Protocol, helio_fee, 5),
    ] {
        // Two fit: a list holds four.
        let _ = fees.push(Fee {
            kind,
            mint: NATIVE_MINT,
            atoms,
            recipient: cx.account(call, wallet).copied(),
        });
    }
    out.leg(Leg {
        at: call,
        program: PROGRAM,
        pool: Some(curve),
        base: Some(coin),
        trader,
        input,
        output,
        fees,
        reserves_after: None,
    });
    out.launch(Launch::Trade(CurveTrade {
        at: call,
        program: PROGRAM,
        mint: coin,
        curve: Some(curve),
        reserves: None,
    }));
    Ok(())
}

/// **A coin created**, from its instruction: its texts where its data
/// holds them, its places and its supply.
fn create(call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
    let data = cx.data(call).ok_or(Undecoded::Layout)?;
    let mut f = Fields {
        p: data.get(8..).ok_or(Undecoded::Layout)?,
        at: 0,
    };
    let span = |(start, end): (u32, u32)| Span::Data { call, start, end };
    let mut read = || -> Option<(Span, Span, Span, u8, u64)> {
        let (name, symbol, uri) = (f.text(8)?, f.text(8)?, f.text(8)?);
        let places = f.u8()?;
        f.u8()?;
        Some((span(name), span(symbol), span(uri), places, f.u64()?))
    };
    let (name, symbol, uri, places, supply) = read().ok_or(Undecoded::Layout)?;
    out.launch(Launch::Create(Create {
        at: call,
        program: PROGRAM,
        mint: need(cx, call, 3)?,
        curve: Some(need(cx, call, 2)?),
        creator: Some(need(cx, call, 0)?),
        quote: Some(NATIVE_MINT),
        name: Some(name),
        symbol: Some(symbol),
        uri: Some(uri),
        decimals: Some(places),
        supply: Some(supply),
        reserves: None,
    }));
    Ok(())
}

/// **A complete curve's funds moved out**, from its accounts: the curve
/// and its coin; no pool is named.
fn migrate(call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
    out.launch(Launch::Migrate(Migrate {
        at: call,
        program: PROGRAM,
        mint: need(cx, call, 5)?,
        curve: Some(need(cx, call, 2)?),
        quote: Some(NATIVE_MINT),
        to: None,
        pool: None,
        base_atoms: None,
        quote_atoms: None,
    }));
    Ok(())
}
