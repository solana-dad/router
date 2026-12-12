//! **Raydium LaunchLab's calls, read back from a transaction** ([`DECODER`],
//! the module's face for `dad-decode`).
//!
//! The program states what a swap did in an event it logs by calling
//! itself ([`TradeEvent`]), and what a curve made was given in another
//! ([`PoolCreateEvent`]). The decoder reads, under the call that logged
//! them:
//!
//! - a swap (`buy_exact_in`, `buy_exact_out`, `sell_exact_in`,
//!   `sell_exact_out`): a [`Leg`] of the instruction's payer on its curve,
//!   from its event, and a [`Launch::Trade`] beside it; the swap whose
//!   event says the curve has sold all it sells (its status past 0) a
//!   [`Launch::Complete`] too;
//! - a curve made (`initialize`, `initialize_v2`,
//!   `initialize_with_token_2022`): a [`Launch::Create`], its texts,
//!   places and supply read from its event.
//!
//! An event names its curve, never the coin, the quote or the trader:
//! those are read from the instruction's accounts at the places its
//! layout gives them ([`Layout`]), and the event is held to them. An event
//! that names another curve, another way or another pin than its
//! instruction, a create's that names another creator, a swap or a create
//! that logged none of its event or two, and an event whose bytes do not
//! read, are [`Undecoded::Layout`], and nothing of its call is kept. The
//! events are calls of the program, so a transaction without logs carries
//! them too.
//!
//! **A swap's two sides** are what left the trader and what reached it:
//! what the trader's account sent into the curve's vault, which is the
//! event's input where the input's mint withholds nothing on the way in,
//! and that input and what a Token-2022 mint withheld of it in the vault
//! otherwise; and the event's output, which the curve's vault sent, less
//! what the output's mint withheld of it in the trader's account, as the
//! token balances say (what the program moved into the account over the
//! transaction, less what out, less what its balance gained). A swap
//! whose input or output moved otherwise than in one transfer between the
//! trader's account the instruction names and the curve's vault, of what
//! the event says, is [`Undecoded::Unbalanced`]. The fees are the program's four
//! parts, all in the quote: the protocol's, kept in the curve's quote
//! vault; the platform's and the creator's, paid into a vault of each; and
//! a sharer's, paid to the account named after the instruction's own; a
//! part of nothing is not listed. A curve prices its coin: a leg names the
//! coin as its base.
//!
//! **The curve after a swap** is the event's: the constant product prices
//! on the coin it was made with less what it sold, and the quote it was
//! made with plus what it raised ([`Reserves`]'s virtual pair); it holds
//! what it has left to sell of the coin and what it raised of the quote,
//! the reserves a leg says after it.
//!
//! Not read: the migrations of a complete curve into a pool, which the
//! recorded transactions have none of, and the program's collections of
//! fees and vested coins: no record.
//!
//! The bytes are read as the program writes them, little-endian, field by
//! field; an event the program has since made longer reads the same.

use dad_decode::walk::{NATIVE_DECIMALS, NATIVE_MINT, TOKEN_2022_PROGRAM};
use dad_decode::{
    Address, CallAt, Complete, Create, CurveTrade, Cx, Decode, Fee, FeeKind, FeeList, Identity,
    Kind, Launch, Leg, Move, Needs, Records, Reserves, Side, Span, Transfer, Undecoded,
};

use crate::program::{instruction, AUTHORITY, PROGRAM};

/// **The decoder of LaunchLab's curves**: what a registry is handed.
pub struct LaunchLabDecoder;

/// The decoder's one value.
pub static DECODER: LaunchLabDecoder = LaunchLabDecoder;

/// The module's own names and program ([`crate::INFO`]); the authority of
/// every curve's vaults never trades.
static IDENTITY: Identity = Identity {
    name: crate::INFO.name,
    label: crate::INFO.label,
    aliases: crate::INFO.aliases,
    programs: &[PROGRAM],
    kind: Kind::Launch,
    never_traders: &[AUTHORITY],
};

/// **The discriminators the decoder reads** that [`crate::program`] does
/// not hold: the first eight bytes of an instruction's data
/// (`sha256("global:<name>")`), and of an event's past
/// [`dad_decode::EVENT_TAG`] (`sha256("event:<Name>")`).
pub mod discriminator {
    /// `initialize`, `initialize_v2`, `initialize_with_token_2022`: a
    /// curve made.
    pub const INITIALIZE: [u8; 8] = [175, 175, 109, 31, 13, 152, 155, 237];
    pub const INITIALIZE_V2: [u8; 8] = [67, 153, 175, 39, 218, 16, 38, 32];
    pub const INITIALIZE_WITH_TOKEN_2022: [u8; 8] = [37, 190, 126, 222, 44, 154, 171, 17];
    /// `TradeEvent`, which every swap logs.
    pub const TRADE_EVENT: [u8; 8] = [189, 219, 127, 211, 78, 230, 97, 238];
    /// `PoolCreateEvent`, which every create logs.
    pub const POOL_CREATE_EVENT: [u8; 8] = [151, 215, 226, 9, 118, 161, 115, 174];
}

use discriminator as d;

/// **Where an instruction names what its events do not.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// The four swaps: `[payer, authority, global config, platform
    /// config, curve, the trader's account of the coin, of the quote, the
    /// curve's vault of the coin, of the quote, the coin, the quote, …]`,
    /// then past the program's own accounts a sharer's account where the
    /// swap pays one.
    Swap { buy: bool, exact_in: bool },
    /// The creates: `[payer, creator, global config, platform config,
    /// authority, curve, the coin, the quote, …]`.
    Create,
}

impl Layout {
    /// The layout of an instruction, by its first eight bytes.
    pub fn of(data: &[u8]) -> Option<Layout> {
        let disc: [u8; 8] = data.get(..8)?.try_into().ok()?;
        Some(match disc {
            instruction::BUY_EXACT_IN => Layout::Swap {
                buy: true,
                exact_in: true,
            },
            instruction::BUY_EXACT_OUT => Layout::Swap {
                buy: true,
                exact_in: false,
            },
            instruction::SELL_EXACT_IN => Layout::Swap {
                buy: false,
                exact_in: true,
            },
            instruction::SELL_EXACT_OUT => Layout::Swap {
                buy: false,
                exact_in: false,
            },
            d::INITIALIZE | d::INITIALIZE_V2 | d::INITIALIZE_WITH_TOKEN_2022 => Layout::Create,
            _ => return None,
        })
    }
}

/// Where a swap names its accounts.
mod swap_at {
    pub const TRADER: usize = 0;
    pub const CURVE: usize = 4;
    pub const BASE_ACCOUNT: usize = 5;
    pub const QUOTE_ACCOUNT: usize = 6;
    pub const BASE_VAULT: usize = 7;
    pub const QUOTE_VAULT: usize = 8;
    pub const BASE_MINT: usize = 9;
    pub const QUOTE_MINT: usize = 10;
    /// The first account past the program's own and its two fee vaults:
    /// a sharer's, where the swap pays one.
    pub const SHARER: usize = 18;
}

/// Where a create names its accounts.
mod create_at {
    pub const CREATOR: usize = 1;
    pub const CURVE: usize = 5;
    pub const BASE_MINT: usize = 6;
    pub const QUOTE_MINT: usize = 7;
}

impl Decode for LaunchLabDecoder {
    fn identity(&self) -> &'static Identity {
        &IDENTITY
    }

    /// The token balances: only they say what a Token-2022 mint withheld
    /// of a swap's output, and the decimals of the two mints.
    fn needs(&self) -> Needs {
        Needs::TOKENS
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        let layout = cx.data(call).and_then(Layout::of);
        let mut trade: Option<TradeEvent> = None;
        let mut create: Option<(CallAt, PoolCreateEvent)> = None;
        for (at, data) in cx.events(call) {
            // A second of one kind is no call's.
            let twice = match Event::read(data) {
                None => false,
                Some(Err(why)) => return Err(why),
                Some(Ok(Event::Trade(e))) => trade.replace(e).is_some(),
                Some(Ok(Event::Create(e))) => create.replace((at, e)).is_some(),
            };
            if twice {
                return Err(Undecoded::Layout);
            }
        }
        match (layout, trade, create) {
            (None, None, None) => Ok(()),
            (Some(Layout::Swap { buy, exact_in }), Some(e), None) => {
                swap(call, cx, buy, exact_in, &e, out)
            }
            (Some(Layout::Create), None, Some((at, e))) => created(call, cx, at, &e, out),
            _ => Err(Undecoded::Layout),
        }
    }
}

/// **An event the program logged**, of those the decoder reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Trade(TradeEvent),
    Create(PoolCreateEvent),
}

impl Event {
    /// **An event's data past [`dad_decode::EVENT_TAG`]** (as
    /// [`Cx::events`] gives it): `None` for one of no discriminator the
    /// decoder reads, [`Undecoded::Layout`] for one whose bytes do not.
    pub fn read(data: &[u8]) -> Option<Result<Event, Undecoded>> {
        let disc: [u8; 8] = data.get(..8)?.try_into().ok()?;
        let p = &data[8..];
        let event = match disc {
            d::TRADE_EVENT => TradeEvent::read(p).map(Event::Trade),
            d::POOL_CREATE_EVENT => PoolCreateEvent::read(p).map(Event::Create),
            _ => return None,
        };
        Some(event.ok_or(Undecoded::Layout))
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

    /// A text as the program writes one, its length first: where its
    /// bytes are in the payload.
    fn text(&mut self) -> Option<(u32, u32)> {
        let n = self.u32()? as usize;
        let start = self.at;
        self.bytes(n)?;
        Some((u32::try_from(start).ok()?, u32::try_from(self.at).ok()?))
    }
}

/// **A `TradeEvent`**: the curve, what it sells, the virtual pair it was
/// made with, what it had sold and raised before the swap and after it,
/// the two amounts, the four fees, the way, the curve's status after it,
/// and the pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TradeEvent {
    pub pool: Address,
    pub total_base_sell: u64,
    pub virtual_base: u64,
    pub virtual_quote: u64,
    pub real_base_before: u64,
    pub real_quote_before: u64,
    pub real_base_after: u64,
    pub real_quote_after: u64,
    /// What reached the curve's vault: the quote of a buy, the fees in
    /// it; the coin of a sale. A Token-2022 mint's fee on the way in is
    /// not in it.
    pub amount_in: u64,
    /// What the curve's vault sent: the coin of a buy; the quote of a
    /// sale, the fees taken.
    pub amount_out: u64,
    pub protocol_fee: u64,
    pub platform_fee: u64,
    pub creator_fee: u64,
    pub share_fee: u64,
    /// `true` for a buy (0), `false` for a sale (1).
    pub buy: bool,
    /// 0 while the curve sells; past 0 once it has sold all it sells.
    pub pool_status: u8,
    /// Whether the input was pinned, where the event goes on so far.
    pub exact_in: Option<bool>,
}

impl TradeEvent {
    /// The event's payload past its discriminator; `None` where it ends
    /// before the curve's status, or a way or a pin is neither 0 nor 1.
    pub fn read(p: &[u8]) -> Option<TradeEvent> {
        let mut f = Fields { p, at: 0 };
        let pool = f.key()?;
        let mut n = [0u64; 13];
        for x in &mut n {
            *x = f.u64()?;
        }
        let buy = match f.u8()? {
            0 => true,
            1 => false,
            _ => return None,
        };
        let pool_status = f.u8()?;
        let exact_in = match f.bytes(1) {
            None => None,
            Some([0]) => Some(false),
            Some([1]) => Some(true),
            Some(_) => return None,
        };
        let [total_base_sell, virtual_base, virtual_quote, real_base_before, real_quote_before, real_base_after, real_quote_after, amount_in, amount_out, protocol_fee, platform_fee, creator_fee, share_fee] =
            n;
        Some(TradeEvent {
            pool,
            total_base_sell,
            virtual_base,
            virtual_quote,
            real_base_before,
            real_quote_before,
            real_base_after,
            real_quote_after,
            amount_in,
            amount_out,
            protocol_fee,
            platform_fee,
            creator_fee,
            share_fee,
            buy,
            pool_status,
            exact_in,
        })
    }

    /// **The curve after the swap**: the pair it prices on, and what it
    /// has left to sell and has raised; `None` where it says more sold
    /// than it sells, or a pair past a `u64`.
    pub fn reserves(&self) -> Option<Reserves> {
        Some(Reserves {
            virtual_base: self.virtual_base.checked_sub(self.real_base_after)?,
            virtual_quote: self.virtual_quote.checked_add(self.real_quote_after)?,
            real_base: Some(self.total_base_sell.checked_sub(self.real_base_after)?),
            real_quote: Some(self.real_quote_after),
        })
    }
}

/// **A `PoolCreateEvent`**: the curve, its creator, its global config,
/// the coin's places and texts (where they are in the payload), and the
/// supply its curve was made with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolCreateEvent {
    pub pool: Address,
    pub creator: Address,
    pub config: Address,
    pub decimals: u8,
    /// Where the name, the symbol and the address of the metadata are in
    /// the payload past the discriminator.
    pub name: (u32, u32),
    pub symbol: (u32, u32),
    pub uri: (u32, u32),
    /// The supply, the first field of every kind of curve: `None` for a
    /// kind the program did not have.
    pub supply: Option<u64>,
}

impl PoolCreateEvent {
    /// The event's payload past its discriminator; `None` where it ends
    /// before its texts end.
    pub fn read(p: &[u8]) -> Option<PoolCreateEvent> {
        let mut f = Fields { p, at: 0 };
        let (pool, creator, config) = (f.key()?, f.key()?, f.key()?);
        let decimals = f.u8()?;
        let (name, symbol, uri) = (f.text()?, f.text()?, f.text()?);
        let supply = match f.u8() {
            Some(0..=2) => f.u64(),
            _ => None,
        };
        Some(PoolCreateEvent {
            pool,
            creator,
            config,
            decimals,
            name,
            symbol,
            uri,
            supply,
        })
    }
}

/// The address the `i`-th account of `call` names.
fn account(cx: &Cx<'_>, call: CallAt, i: usize) -> Option<Address> {
    cx.account(call, i).copied()
}

/// The address the `i`-th account of `call` names, or `Layout`.
fn need(cx: &Cx<'_>, call: CallAt, i: usize) -> Result<Address, Undecoded> {
    account(cx, call, i).ok_or(Undecoded::Layout)
}

/// The decimals of `mint`: the native mint's, or those a token balance of
/// the transaction says of it.
fn decimals(cx: &Cx<'_>, mint: &Address) -> Option<u8> {
    if *mint == NATIVE_MINT {
        return Some(NATIVE_DECIMALS);
    }
    cx.tx()
        .tokens?
        .iter()
        .find(|b| b.mint == *mint)
        .map(|b| b.decimals)
}

/// **A swap's leg**, from its event, held to its instruction; its curve's
/// trade, and its complete where the event says it sold the last coin.
fn swap(
    call: CallAt,
    cx: &Cx<'_>,
    buy: bool,
    exact_in: bool,
    e: &TradeEvent,
    out: &mut Records,
) -> Result<(), Undecoded> {
    use swap_at as at;
    let curve = need(cx, call, at::CURVE)?;
    if e.pool != curve || e.buy != buy || e.exact_in.is_some_and(|x| x != exact_in) {
        return Err(Undecoded::Layout);
    }
    let trader = need(cx, call, at::TRADER)?;
    let (base, quote) = (
        need(cx, call, at::BASE_MINT)?,
        need(cx, call, at::QUOTE_MINT)?,
    );
    let (base_account, quote_account) = (
        need(cx, call, at::BASE_ACCOUNT)?,
        need(cx, call, at::QUOTE_ACCOUNT)?,
    );
    let (base_vault, quote_vault) = (
        need(cx, call, at::BASE_VAULT)?,
        need(cx, call, at::QUOTE_VAULT)?,
    );
    let (in_mint, in_account, in_vault, out_mint, out_account, out_vault) = if buy {
        (
            quote,
            quote_account,
            quote_vault,
            base,
            base_account,
            base_vault,
        )
    } else {
        (
            base,
            base_account,
            base_vault,
            quote,
            quote_account,
            quote_vault,
        )
    };
    let paid = one_move(cx, call, &in_account, &in_vault)?;
    let arrived = paid.atoms == e.amount_in
        || (paid.program == TOKEN_2022_PROGRAM && paid.atoms > e.amount_in);
    if !arrived {
        return Err(Undecoded::Unbalanced);
    }
    let sent = one_move(cx, call, &out_vault, &out_account)?;
    if sent.atoms != e.amount_out {
        return Err(Undecoded::Unbalanced);
    }
    let got = e
        .amount_out
        .checked_sub(withheld(cx, sent)?)
        .ok_or(Undecoded::Unbalanced)?;
    let reserves = e.reserves().ok_or(Undecoded::Layout)?;
    let left = reserves.real_base.ok_or(Undecoded::Layout)?;
    out.leg(Leg {
        at: call,
        program: PROGRAM,
        pool: Some(curve),
        base: Some(base),
        trader,
        input: Side {
            mint: in_mint,
            atoms: paid.atoms,
            decimals: decimals(cx, &in_mint),
            account: Some(in_account),
        },
        output: Side {
            mint: out_mint,
            atoms: got,
            decimals: decimals(cx, &out_mint),
            account: Some(out_account),
        },
        fees: fees(cx, call, e, quote),
        reserves_after: Some(if buy {
            [e.real_quote_after, left]
        } else {
            [left, e.real_quote_after]
        }),
    });
    out.launch(Launch::Trade(CurveTrade {
        at: call,
        program: PROGRAM,
        mint: base,
        curve: Some(curve),
        reserves: Some(reserves),
    }));
    if e.pool_status != 0 {
        out.launch(Launch::Complete(Complete {
            at: call,
            program: PROGRAM,
            mint: base,
            curve: Some(curve),
            quote: Some(quote),
        }));
    }
    Ok(())
}

/// **The one transfer under `call` from `from` into `to`**, of the token
/// programs' plain moves; `Unbalanced` where there is none, or two, or
/// one of another kind.
fn one_move<'a>(
    cx: &Cx<'a>,
    call: CallAt,
    from: &Address,
    to: &Address,
) -> Result<&'a Transfer, Undecoded> {
    let tx = cx.tx();
    let key = |k: Option<u8>| k.and_then(|k| tx.key(k));
    let mut found = None;
    for t in cx.transfers(call) {
        if key(t.source) == Some(from) && key(t.destination) == Some(to) {
            if found.is_some() || !matches!(t.kind, Move::Transfer | Move::TransferChecked) {
                return Err(Undecoded::Unbalanced);
            }
            found = Some(t);
        }
    }
    found.ok_or(Undecoded::Unbalanced)
}

/// **What the mint withheld of the transfer `t` in the account it
/// reached**: none of the token program's. Of Token-2022's, what it
/// withheld there over the transaction is what it moved into the account,
/// less what it moved out and less what the account's balance gained (an
/// account no balance names held nothing before or after): none there is
/// none of `t`, and where some, all of it is `t`'s where `t` is the one
/// move into the account. `Needs` of the balances where some was withheld
/// in an account no balance names, of the logs where another move reached
/// it too; `Unbalanced` where it is more than `t` moved, or less than
/// nothing.
fn withheld(cx: &Cx<'_>, t: &Transfer) -> Result<u64, Undecoded> {
    if t.program != TOKEN_2022_PROGRAM {
        return Ok(0);
    }
    let account = t.destination.ok_or(Undecoded::Layout)?;
    let (mut net, mut into) = (0i128, 0);
    for x in cx.all_transfers() {
        if x.program != TOKEN_2022_PROGRAM {
            continue;
        }
        if x.destination == Some(account) {
            net += i128::from(x.atoms);
            into += 1;
        }
        if x.source == Some(account) {
            net -= i128::from(x.atoms);
        }
    }
    let b = cx.balance(account);
    let gained = b.map_or(0, |b| {
        i128::from(b.after.unwrap_or(0)) - i128::from(b.before.unwrap_or(0))
    });
    let all = u64::try_from(net - gained).map_err(|_| Undecoded::Unbalanced)?;
    if all == 0 {
        return Ok(0);
    }
    if b.is_none() {
        return Err(Undecoded::Needs(Needs::TOKENS));
    }
    if into > 1 {
        return Err(Undecoded::Needs(Needs::LOGS));
    }
    if all > t.atoms {
        return Err(Undecoded::Unbalanced);
    }
    Ok(all)
}

/// A swap's fees, in the quote: the protocol's, the platform's, the
/// creator's, and a sharer's, paid to the owner of the account the
/// instruction names for it where a balance says it; each where it is
/// more than nothing.
fn fees(cx: &Cx<'_>, call: CallAt, e: &TradeEvent, quote: Address) -> FeeList {
    let sharer = cx
        .call(call)
        .and_then(|c| c.accounts.get(swap_at::SHARER).copied())
        .and_then(|k| cx.balance(k))
        .and_then(|b| b.owner);
    let mut list = FeeList::new();
    for (kind, atoms, recipient) in [
        (FeeKind::Protocol, e.protocol_fee, None),
        (FeeKind::Platform, e.platform_fee, None),
        (FeeKind::Creator, e.creator_fee, None),
        (FeeKind::Referral, e.share_fee, sharer),
    ] {
        if atoms > 0 {
            // Four fit: a list holds four.
            let _ = list.push(Fee {
                kind,
                mint: quote,
                atoms,
                recipient,
            });
        }
    }
    list
}

/// **A curve made**: its coin, curve, creator and quote from the
/// instruction, held to the event; its texts, places and supply from the
/// event logged at `at`.
fn created(
    call: CallAt,
    cx: &Cx<'_>,
    at: CallAt,
    e: &PoolCreateEvent,
    out: &mut Records,
) -> Result<(), Undecoded> {
    use create_at as c;
    if account(cx, call, c::CURVE) != Some(e.pool)
        || account(cx, call, c::CREATOR) != Some(e.creator)
    {
        return Err(Undecoded::Layout);
    }
    // The payload starts past the tag and the discriminator.
    const PAST: u32 = 16;
    let span = |(start, end): (u32, u32)| Span::Data {
        call: at,
        start: start + PAST,
        end: end + PAST,
    };
    out.launch(Launch::Create(Create {
        at: call,
        program: PROGRAM,
        mint: need(cx, call, c::BASE_MINT)?,
        curve: Some(e.pool),
        creator: Some(e.creator),
        quote: Some(need(cx, call, c::QUOTE_MINT)?),
        name: Some(span(e.name)),
        symbol: Some(span(e.symbol)),
        uri: Some(span(e.uri)),
        decimals: Some(e.decimals),
        supply: e.supply,
        reserves: None,
    }));
    Ok(())
}
