//! **Heaven's calls, read back from a transaction** ([`DECODER`], the
//! module's face for `dad-decode`).
//!
//! The program states what a trade did in an event it logs as a line of
//! its own (`Program data:`, [`TradeEvent`]): the pool's reserves after
//! it, the fee, and what went in and out of each side; it names no pool,
//! mint or trader. The decoder reads:
//!
//! - a trade (`buy`, `sell`, and a Pro pool's `pro_buy`, `pro_sell`, the
//!   same accounts): a [`Leg`] of the trader the instruction names on its
//!   pool, from the two transfers under its call, one from the trader's
//!   account into a vault of the pool and one out of the other vault into
//!   the trader's other account, and a [`Launch::Trade`] beside it;
//! - a standard pool created (`create_standard_liquidity_pool`): a
//!   [`Launch::Create`] of its coin, from the instruction's accounts, and
//!   where its creator buys in it, the leg of that buy: the lamports it
//!   sent into the pool's vault of SOL, and what the coin's vault sent the
//!   account the instruction names for it.
//!
//! What reached the trader is what the vault sent, less what the coin's
//! mint withheld of it in the trader's account, as the token balances say
//! (a standard pool takes back what was withheld into the account it was
//! withheld in, under the same call: none is). The pool prices its coin:
//! a leg names the coin as its base.
//!
//! Where the call's lines are all there, its event is held to what moved:
//! a buy's SOL in and coin out, a sale's coin in and SOL out less the fee,
//! and nothing in the other way; otherwise the call is
//! [`Undecoded::Unbalanced`], and a trade that logged none of its event
//! or two is [`Undecoded::Layout`]. The event gives the fee, in SOL, which
//! the pool keeps, and the pool's two reserves after the trade, those the
//! program counts and prices the next trade on. Where the lines are not
//! all there (a transaction without logs, or whose logs were cut short)
//! the same leg, with no fee and no reserves.
//!
//! Not read: a Pro pool's creation, which buys nothing, and the
//! program's other instructions: no record.
//!
//! The bytes are read as the program writes them, little-endian, field by
//! field; an event the program has since made longer reads the same.

use dad_decode::walk::{NATIVE_DECIMALS, NATIVE_MINT, TOKEN_2022_PROGRAM};
use dad_decode::{
    Address, CallAt, Create, CurveTrade, Cx, Decode, Fee, FeeKind, FeeList, Identity, Kind, Launch,
    Leg, Move, Needs, Records, Reserves, Side, Transfer, Undecoded,
};

use crate::program::{instruction, PROGRAM, TRADE_EVENT};

/// **The decoder of Heaven's pools**: what a registry is handed.
pub struct HeavenDecoder;

/// The decoder's one value.
pub static DECODER: HeavenDecoder = HeavenDecoder;

/// The module's own names and program ([`crate::INFO`]). A pool's vaults
/// are its config's, an account of the program that never signs a trade
/// and differs from config to config: none is listed.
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
/// (`sha256("global:<name>")`).
pub mod discriminator {
    /// `create_standard_liquidity_pool`: a coin's pool made, and its
    /// creator's buy.
    pub const CREATE_STANDARD_LIQUIDITY_POOL: [u8; 8] = [42, 43, 126, 56, 231, 10, 208, 53];
}

use discriminator as d;

/// **Where an instruction names what its event does not.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// `buy`, `sell`, `pro_buy`, `pro_sell` (`buy` for a buy): `[the
    /// coin's token program, SOL's, the associated token program, the
    /// System program, the pool, the trader, the coin, SOL, the trader's
    /// account of the coin, of SOL, the pool's vault of the coin, of SOL,
    /// the config, …]`.
    Trade { buy: bool },
    /// `create_standard_liquidity_pool`: `[the coin's token program,
    /// SOL's, the associated token program, the System program, the
    /// payer, the creator, the coin, SOL, the creator's account of the
    /// coin, the pool's vault of the coin, of SOL, the pool, the config,
    /// …]`.
    Create,
}

impl Layout {
    /// The layout of an instruction, by its first eight bytes.
    pub fn of(data: &[u8]) -> Option<Layout> {
        let disc: [u8; 8] = data.get(..8)?.try_into().ok()?;
        Some(match disc {
            instruction::BUY | instruction::PRO_BUY => Layout::Trade { buy: true },
            instruction::SELL | instruction::PRO_SELL => Layout::Trade { buy: false },
            d::CREATE_STANDARD_LIQUIDITY_POOL => Layout::Create,
            _ => return None,
        })
    }
}

/// Where a trade names its accounts.
mod trade_at {
    pub const POOL: usize = 4;
    pub const TRADER: usize = 5;
    pub const BASE_MINT: usize = 6;
    pub const QUOTE_MINT: usize = 7;
    pub const BASE_ACCOUNT: usize = 8;
    pub const QUOTE_ACCOUNT: usize = 9;
    pub const BASE_VAULT: usize = 10;
    pub const QUOTE_VAULT: usize = 11;
}

/// Where a create names its accounts.
mod create_at {
    pub const CREATOR: usize = 4;
    pub const BASE_MINT: usize = 5;
    pub const QUOTE_MINT: usize = 6;
    pub const BASE_ACCOUNT: usize = 7;
    pub const BASE_VAULT: usize = 8;
    pub const QUOTE_VAULT: usize = 9;
    pub const POOL: usize = 10;
}

impl Decode for HeavenDecoder {
    fn identity(&self) -> &'static Identity {
        &IDENTITY
    }

    /// The token balances: only they say what a Token-2022 coin withheld
    /// of what reached the trader.
    fn needs(&self) -> Needs {
        Needs::TOKENS
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        match cx.data(call).and_then(Layout::of) {
            None => Ok(()),
            Some(Layout::Trade { buy }) => trade(call, cx, buy, out),
            Some(Layout::Create) => create(call, cx, out),
        }
    }
}

/// **A `TradeEvent`**: the pool's two reserves after the trade, the fee
/// in lamports, and what went in and out of each side.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TradeEvent {
    pub base_reserve: u64,
    pub quote_reserve: u64,
    /// The fee, in lamports: a buy's out of what it paid, a sale's out of
    /// what its curve gave ([`TradeEvent::quote_out`]).
    pub fee: u64,
    /// The price of SOL in dollars the program read from its feed.
    pub sol_price: f64,
    pub base_in: u64,
    pub base_out: u64,
    pub quote_in: u64,
    /// What the curve gave a sale, before its fee.
    pub quote_out: u64,
}

impl TradeEvent {
    /// A `Program data:` payload, its discriminator first: `None` for one
    /// of another discriminator, [`Undecoded::Layout`] for one that ends
    /// before its last field.
    pub fn read(payload: &[u8]) -> Option<Result<TradeEvent, Undecoded>> {
        if payload.get(..8)? != TRADE_EVENT {
            return None;
        }
        let u = |at: usize| -> Option<u64> {
            payload
                .get(at..at + 8)
                .and_then(|b| b.try_into().ok())
                .map(u64::from_le_bytes)
        };
        // Past the reserves, a field the decoder does not read.
        let read = || {
            Some(TradeEvent {
                base_reserve: u(8)?,
                quote_reserve: u(16)?,
                fee: u(32)?,
                sol_price: f64::from_bits(u(40)?),
                base_in: u(48)?,
                base_out: u(56)?,
                quote_in: u(64)?,
                quote_out: u(72)?,
            })
        };
        Some(read().ok_or(Undecoded::Layout))
    }

    /// Whether it says what the trade moved: of a buy, `paid` lamports in
    /// and `sent` of the coin out; of a sale, `paid` of the coin in and the
    /// curve's SOL less the fee, `sent`, out; nothing the other way.
    pub fn moved(&self, buy: bool, paid: u64, sent: u64) -> bool {
        if buy {
            (self.quote_in, self.base_out, self.base_in, self.quote_out) == (paid, sent, 0, 0)
        } else {
            (self.base_in, self.base_out, self.quote_in) == (paid, 0, 0)
                && self.quote_out.checked_sub(self.fee) == Some(sent)
        }
    }
}

/// The address the `i`-th account of `call` names, or `Layout`.
fn need(cx: &Cx<'_>, call: CallAt, i: usize) -> Result<Address, Undecoded> {
    cx.account(call, i).copied().ok_or(Undecoded::Layout)
}

/// The place among the keys of the `i`-th account of `call`, or `Layout`.
fn key(cx: &Cx<'_>, call: CallAt, i: usize) -> Result<u8, Undecoded> {
    cx.call(call)
        .and_then(|c| c.accounts.get(i).copied())
        .ok_or(Undecoded::Layout)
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

/// **The trade events `call` logged**: `None` where its lines are not
/// all there; `Some(None)` where there are none; `Layout` where two of
/// them are there, or one does not read.
fn logged(cx: &Cx<'_>, call: CallAt) -> Result<Option<Option<TradeEvent>>, Undecoded> {
    let Some(payloads) = cx.log_data(call) else {
        // Its lines are there, and one of its payloads does not read.
        if cx.logs(call).is_some() {
            return Err(Undecoded::Layout);
        }
        return Ok(None);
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
    Ok(Some(found))
}

/// **The one trade event `call` logged**: `None` where its lines are not
/// all there; `Layout` where none or two of them are there, or one does
/// not read.
fn event_of(cx: &Cx<'_>, call: CallAt) -> Result<Option<TradeEvent>, Undecoded> {
    match logged(cx, call)? {
        None => Ok(None),
        Some(Some(e)) => Ok(Some(e)),
        Some(None) => Err(Undecoded::Layout),
    }
}

/// **The one move under `call` from the account at `from` into the one
/// at `to`**: `None` where there is none, `Unbalanced` where there are
/// two.
fn one_move<'a>(
    cx: &Cx<'a>,
    call: CallAt,
    from: u8,
    to: u8,
) -> Result<Option<&'a Transfer>, Undecoded> {
    let mut found = None;
    for t in cx.transfers(call) {
        if t.source == Some(from) && t.destination == Some(to) && found.replace(t).is_some() {
            return Err(Undecoded::Unbalanced);
        }
    }
    Ok(found)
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

/// The places of a trade's or a buy's accounts: the pool, the trader, the
/// coin and SOL, the trader's account of each, and the pool's vault of
/// each.
struct Places {
    pool: usize,
    trader: usize,
    base_mint: usize,
    quote_mint: usize,
    base_account: usize,
    quote_account: Option<usize>,
    base_vault: usize,
    quote_vault: usize,
}

const TRADE: Places = Places {
    pool: trade_at::POOL,
    trader: trade_at::TRADER,
    base_mint: trade_at::BASE_MINT,
    quote_mint: trade_at::QUOTE_MINT,
    base_account: trade_at::BASE_ACCOUNT,
    quote_account: Some(trade_at::QUOTE_ACCOUNT),
    base_vault: trade_at::BASE_VAULT,
    quote_vault: trade_at::QUOTE_VAULT,
};

/// A creator's buy pays its lamports from its own account.
const CREATE: Places = Places {
    pool: create_at::POOL,
    trader: create_at::CREATOR,
    base_mint: create_at::BASE_MINT,
    quote_mint: create_at::QUOTE_MINT,
    base_account: create_at::BASE_ACCOUNT,
    quote_account: None,
    base_vault: create_at::BASE_VAULT,
    quote_vault: create_at::QUOTE_VAULT,
};

/// **A trade's leg and its pool's trade**, from its two transfers, held to
/// its event where its lines are all there; `Unbalanced` where either
/// transfer is not there.
fn trade(call: CallAt, cx: &Cx<'_>, buy: bool, out: &mut Records) -> Result<(), Undecoded> {
    let e = event_of(cx, call)?;
    if !leg(call, cx, &TRADE, buy, e.as_ref(), out)? {
        return Err(Undecoded::Unbalanced);
    }
    Ok(())
}

/// **The leg of a buy or a sale** at the places `at`, where its two
/// transfers are there (`false` where neither is), and its pool's trade.
fn leg(
    call: CallAt,
    cx: &Cx<'_>,
    at: &Places,
    buy: bool,
    e: Option<&TradeEvent>,
    out: &mut Records,
) -> Result<bool, Undecoded> {
    let (pool, trader) = (need(cx, call, at.pool)?, need(cx, call, at.trader)?);
    let (base, quote) = (
        need(cx, call, at.base_mint)?,
        need(cx, call, at.quote_mint)?,
    );
    let (base_account, base_vault, quote_vault) = (
        key(cx, call, at.base_account)?,
        key(cx, call, at.base_vault)?,
        key(cx, call, at.quote_vault)?,
    );
    let quote_account = match at.quote_account {
        Some(i) => key(cx, call, i)?,
        None => key(cx, call, at.trader)?,
    };
    let (paid, sent) = if buy {
        (
            one_move(cx, call, quote_account, quote_vault)?,
            one_move(cx, call, base_vault, base_account)?,
        )
    } else {
        (
            one_move(cx, call, base_account, base_vault)?,
            one_move(cx, call, quote_vault, quote_account)?,
        )
    };
    let (paid, sent) = match (paid, sent) {
        (Some(p), Some(s)) => (p, s),
        (None, None) => return Ok(false),
        _ => return Err(Undecoded::Unbalanced),
    };
    let (in_mint, out_mint) = if buy { (quote, base) } else { (base, quote) };
    let mint_is = |t: &Transfer, m: &Address| match t.kind {
        Move::Lamports => *m == NATIVE_MINT,
        _ => t.mint.is_none_or(|x| x == *m),
    };
    if !mint_is(paid, &in_mint) || !mint_is(sent, &out_mint) {
        return Err(Undecoded::Layout);
    }
    if e.is_some_and(|e| !e.moved(buy, paid.atoms, sent.atoms)) {
        return Err(Undecoded::Unbalanced);
    }
    let got = sent.atoms - withheld(cx, sent)?;
    let mut fees = FeeList::new();
    if let Some(e) = e.filter(|e| e.fee > 0) {
        // One fits: a list holds four.
        let _ = fees.push(Fee {
            kind: FeeKind::Other,
            mint: quote,
            atoms: e.fee,
            recipient: None,
        });
    }
    let side = |mint: Address, atoms: u64, account: u8| Side {
        mint,
        atoms,
        decimals: decimals(cx, &mint),
        account: cx.tx().key(account).copied(),
    };
    let (input, output) = if buy {
        (
            side(quote, paid.atoms, quote_account),
            side(base, got, base_account),
        )
    } else {
        (
            side(base, paid.atoms, base_account),
            side(quote, got, quote_account),
        )
    };
    out.leg(Leg {
        at: call,
        program: PROGRAM,
        pool: Some(pool),
        base: Some(base),
        trader,
        input,
        output,
        fees,
        reserves_after: e.map(|e| {
            if buy {
                [e.quote_reserve, e.base_reserve]
            } else {
                [e.base_reserve, e.quote_reserve]
            }
        }),
    });
    out.launch(Launch::Trade(CurveTrade {
        at: call,
        program: PROGRAM,
        mint: base,
        curve: Some(pool),
        reserves: e.map(|e| Reserves {
            virtual_base: e.base_reserve,
            virtual_quote: e.quote_reserve,
            real_base: None,
            real_quote: None,
        }),
    }));
    Ok(true)
}

/// **A standard pool created**, from its accounts, and its creator's buy
/// where it made one, held to its event where its lines are all there.
fn create(call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
    let base = need(cx, call, create_at::BASE_MINT)?;
    out.launch(Launch::Create(Create {
        at: call,
        program: PROGRAM,
        mint: base,
        curve: Some(need(cx, call, create_at::POOL)?),
        creator: Some(need(cx, call, create_at::CREATOR)?),
        quote: Some(need(cx, call, create_at::QUOTE_MINT)?),
        name: None,
        symbol: None,
        uri: None,
        decimals: decimals(cx, &base),
        supply: None,
        reserves: None,
    }));
    // A create that buys nothing logs no trade; one that buys logs it,
    // where its lines are all there.
    let lines = logged(cx, call)?;
    let bought = leg(call, cx, &CREATE, true, lines.flatten().as_ref(), out)?;
    if lines.is_some_and(|e| e.is_some() != bought) {
        return Err(Undecoded::Unbalanced);
    }
    Ok(())
}
