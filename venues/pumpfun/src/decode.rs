//! **Pump.fun's calls, read back from a transaction** ([`DECODER`], the
//! module's face for `dad-decode`).
//!
//! The program states what it did in the events it logs by calling
//! itself ([`Event`]), and the decoder reads those, under the call that
//! logged them:
//!
//! - a trade (`TradeEvent`): the coin and the quote moved, the trader,
//!   the fees, and the curve's reserves after it, virtual and real. It is
//!   a [`Leg`] of the trader, whose two sides are what left the trader and
//!   what reached it, the fees on top on a buy and taken out on a sale (the
//!   protocol's, the creator's, and a coin's cashback, which the program
//!   credits to the trader's own account to claim later), and a
//!   [`Launch::Trade`] with the curve's reserves;
//! - the part of a buy that empties its curve and is filled at the price
//!   of the pool the curve moves into (`PostCompleteBuyEvent`): a second
//!   leg of the same buyer;
//! - a coin created (`CreateEvent`, under `create` or `create_v2`), a curve
//!   complete (`CompleteEvent`) and moved into its pool
//!   (the migration's event, under `migrate` or `migrate_v2`).
//!
//! What no event names, the instruction does: the curve, the quote's mint
//! and the trader's accounts are read from the instruction's accounts at
//! the places its layout gives them ([`Layout`]), and never derived. A
//! trade's event under an instruction of no layout here gives its leg with
//! no curve and no accounts. The program of the pool a curve moves into
//! is the one the migration called that is not the chain's own.
//!
//! A curve quoted in SOL moves lamports, the native mint
//! ([`dad_decode::walk::NATIVE_MINT`]); one quoted in a token states its
//! amounts in the part of the event the program appended for it, and the
//! event's fixed SOL fields are zero there. The decimals of a side are
//! those a token balance of its mint says, `None` where none does; a
//! created coin's are those its mint was initialised with under the
//! create's call.
//!
//! The bytes are read as the program writes them, little-endian, field by
//! field. An event that does not read is [`Undecoded::Layout`], and so is
//! one that names otherwise what its instruction names: a trade's or a
//! past part's coin, trader, curve and quote, a complete's coin, curve and
//! quote (SOL on the first layout), a create's coin and curve; nothing of
//! its call is kept. A migration's event is read alone: its instruction is
//! not read. The events' fields the records do not carry (a
//! create's wallet and flags, the fees' rates) are read by
//! [`Event::read`] for whoever writes rows from them.

use dad_decode::walk::{LEAVES, NATIVE_DECIMALS, NATIVE_MINT, TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_decode::{
    Address, CallAt, Complete, Create, CurveTrade, Cx, Decode, Fee, FeeKind, FeeList, Identity,
    Kind, Launch, Leg, Migrate, Needs, Records, Reserves, Side, Span, Undecoded,
};

use crate::program::{instruction, PROGRAM};

/// **The decoder of Pump.fun's curve**: what a registry is handed.
pub struct PumpFunDecoder;

/// The decoder's one value.
pub static DECODER: PumpFunDecoder = PumpFunDecoder;

/// The module's own names and program ([`crate::MODULE`]'s `Info`).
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
/// (`sha256("global:<name>")`), and of an event's past
/// [`dad_decode::EVENT_TAG`] (`sha256("event:<Name>")`).
pub mod discriminator {
    /// `buy`: receive exactly this many tokens, on a curve quoted in SOL.
    pub const BUY: [u8; 8] = [102, 6, 61, 18, 1, 218, 235, 234];
    /// `buy_exact_sol_in`: spend exactly this many lamports.
    pub const BUY_EXACT_SOL_IN: [u8; 8] = [56, 252, 116, 8, 158, 223, 205, 95];
    /// `sell`.
    pub const SELL: [u8; 8] = [51, 230, 133, 164, 1, 127, 131, 173];
    /// `multi_hop_curve_swap`: the curve hops of a route the pool program
    /// runs, which it alone calls.
    pub const MULTI_HOP_CURVE_SWAP: [u8; 8] = [225, 154, 117, 22, 215, 86, 246, 103];
    /// `create`, `create_v2`.
    pub const CREATE: [u8; 8] = [24, 30, 200, 40, 5, 28, 7, 119];
    pub const CREATE_V2: [u8; 8] = [214, 144, 76, 236, 95, 139, 49, 180];
    /// `migrate`, `migrate_v2`.
    pub const MIGRATE: [u8; 8] = [155, 234, 231, 146, 236, 158, 162, 30];
    pub const MIGRATE_V2: [u8; 8] = [187, 203, 18, 31, 206, 237, 254, 41];

    /// `TradeEvent`.
    pub const TRADE_EVENT: [u8; 8] = [189, 219, 127, 211, 78, 230, 97, 238];
    /// `CreateEvent`.
    pub const CREATE_EVENT: [u8; 8] = [27, 114, 169, 77, 222, 235, 99, 118];
    /// `CompleteEvent`.
    pub const COMPLETE_EVENT: [u8; 8] = [95, 114, 97, 156, 212, 46, 152, 8];
    /// The migration's event, of `migrate` and `migrate_v2`.
    pub const MIGRATION_EVENT: [u8; 8] = [189, 233, 93, 185, 92, 148, 234, 148];
    /// `PostCompleteBuyEvent`.
    pub const POST_COMPLETE_BUY_EVENT: [u8; 8] = [111, 176, 109, 139, 49, 108, 213, 251];
}

use discriminator as d;

/// **Where a trade's instruction names what its event does not**: the
/// places of its accounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// `buy`, `buy_exact_sol_in`, `sell`: a curve quoted in SOL, `[global,
    /// fee recipient, mint, curve, its token account, the trader's token
    /// account, the trader, …]`.
    First,
    /// `buy_v2`, `buy_exact_quote_in_v2`, `sell_v2`: the mint at 1, the
    /// quote at 2, the curve at 10, the trader at 13 and its accounts of
    /// the mint and the quote at 14 and 15.
    V2,
    /// `buy_v3`, `buy_exact_quote_in_v3`, `sell_v3`: the mint at 1, the
    /// quote at 2, the curve at 5, the trader at 8 and its accounts at 9
    /// and 10.
    V3,
    /// `multi_hop_curve_swap`: thirteen accounts, then five a hop, `[mint,
    /// quote, curve, its account of the mint, its account of the quote]`.
    Hops,
}

impl Layout {
    /// The layout of a trade's instruction, by its first eight bytes.
    pub fn of(data: &[u8]) -> Option<Layout> {
        let disc: [u8; 8] = data.get(..8)?.try_into().ok()?;
        Some(match disc {
            d::BUY | d::BUY_EXACT_SOL_IN | d::SELL => Layout::First,
            instruction::BUY_V2 | instruction::BUY_EXACT_QUOTE_IN_V2 | instruction::SELL_V2 => {
                Layout::V2
            }
            instruction::BUY_V3 | instruction::BUY_EXACT_QUOTE_IN_V3 | instruction::SELL_V3 => {
                Layout::V3
            }
            d::MULTI_HOP_CURVE_SWAP => Layout::Hops,
            _ => return None,
        })
    }

    fn places(self) -> Places {
        match self {
            Layout::First => Places {
                mint: 2,
                quote: None,
                curve: 3,
                user_base: Some(5),
                user_quote: None,
                user: Some(6),
            },
            Layout::V2 => Places {
                mint: 1,
                quote: Some(2),
                curve: 10,
                user_base: Some(14),
                user_quote: Some(15),
                user: Some(13),
            },
            Layout::V3 => Places {
                mint: 1,
                quote: Some(2),
                curve: 5,
                user_base: Some(9),
                user_quote: Some(10),
                user: Some(8),
            },
            // A hop's own, from where it starts.
            Layout::Hops => Places {
                mint: 0,
                quote: Some(1),
                curve: 2,
                user_base: None,
                user_quote: None,
                user: None,
            },
        }
    }
}

/// The places of a trade's accounts in its instruction (or in its hop):
/// the mint, the quote's mint (none on the first layout, quoted in SOL),
/// the curve, the trader's accounts of the mint and the quote, the trader.
#[derive(Debug, Clone, Copy)]
struct Places {
    mint: usize,
    quote: Option<usize>,
    curve: usize,
    user_base: Option<usize>,
    user_quote: Option<usize>,
    user: Option<usize>,
}

/// Where the hops of `multi_hop_curve_swap` start, and how many accounts
/// each names.
const HOPS_AT: usize = 13;
const HOP_LEN: usize = 5;

impl Decode for PumpFunDecoder {
    fn identity(&self) -> &'static Identity {
        &IDENTITY
    }

    fn needs(&self) -> Needs {
        Needs::CALLS
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        let layout = cx.data(call).and_then(Layout::of);
        for (at, data) in cx.events(call) {
            match Event::read(data) {
                None => {}
                Some(Err(why)) => return Err(why),
                Some(Ok(Event::Trade(e))) => trade(call, cx, layout, &e, out)?,
                Some(Ok(Event::PostCompleteBuy(e))) => {
                    post_complete_buy(call, cx, layout, &e, out)?
                }
                Some(Ok(Event::Create(e))) => create(call, at, cx, &e, out)?,
                Some(Ok(Event::Complete(e))) => {
                    // The curve the trade's instruction names, and its quote.
                    held(cx, call, layout, &e.mint, None, Some(&e.curve), e.quote)?;
                    out.launch(Launch::Complete(Complete {
                        at: call,
                        program: PROGRAM,
                        mint: e.mint,
                        curve: Some(e.curve),
                        quote: e.quote,
                    }))
                }
                Some(Ok(Event::Migration(e))) => migrate(call, cx, &e, out),
            }
        }
        Ok(())
    }
}

/// **An event the program logged**, of those the decoder reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Trade(TradeEvent),
    PostCompleteBuy(PostCompleteBuy),
    Create(CreateEvent),
    Complete(CompleteEvent),
    Migration(MigrationEvent),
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
            d::POST_COMPLETE_BUY_EVENT => PostCompleteBuy::read(p).map(Event::PostCompleteBuy),
            d::CREATE_EVENT => CreateEvent::read(p).map(Event::Create),
            d::COMPLETE_EVENT => CompleteEvent::read(p).map(Event::Complete),
            d::MIGRATION_EVENT => MigrationEvent::read(p).map(Event::Migration),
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
    fn new(p: &'a [u8], at: usize) -> Fields<'a> {
        Fields { p, at }
    }

    fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let b = self.p.get(self.at..end)?;
        self.at = end;
        Some(b)
    }

    fn u64(&mut self) -> Option<u64> {
        self.bytes(8)
            .and_then(|b| b.try_into().ok())
            .map(u64::from_le_bytes)
    }

    fn u32(&mut self) -> Option<u32> {
        self.bytes(4)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_le_bytes)
    }

    fn key(&mut self) -> Option<Address> {
        self.bytes(32).and_then(|b| Address::try_from(b).ok())
    }

    /// A `bool` as the program writes one: 0 or 1, nothing else.
    fn flag(&mut self) -> Option<bool> {
        match self.bytes(1)? {
            [0] => Some(false),
            [1] => Some(true),
            _ => None,
        }
    }

    /// A string: its length as a `u32`, then its bytes; the range of the
    /// bytes in the payload.
    fn string(&mut self) -> Option<(u32, u32)> {
        let n = self.u32()? as usize;
        let start = self.at;
        self.bytes(n)?;
        Some((u32::try_from(start).ok()?, u32::try_from(self.at).ok()?))
    }
}

/// The zero key, read as the native mint: how the program names SOL as a
/// curve's quote.
fn quote_or_native(key: Address) -> Address {
    if key == Address::default() {
        NATIVE_MINT
    } else {
        key
    }
}

/// **A `TradeEvent`**: the fixed fields through the fees, then, where the
/// event goes on (as every one does since the program states a curve's
/// quote mint), what each upgrade appended, up to the quote's own amounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TradeEvent {
    pub mint: Address,
    /// Lamports into a curve quoted in SOL on a buy, out of it on a sale;
    /// zero on a curve quoted in a token.
    pub sol_amount: u64,
    pub token_amount: u64,
    pub is_buy: bool,
    pub user: Address,
    pub timestamp: i64,
    pub virtual_sol_reserves: u64,
    pub virtual_token_reserves: u64,
    pub real_sol_reserves: u64,
    pub real_token_reserves: u64,
    pub fee_recipient: Address,
    pub fee_basis_points: u64,
    pub fee: u64,
    pub creator: Address,
    pub creator_fee_basis_points: u64,
    pub creator_fee: u64,
    /// What follows the fixed fields, where the event goes on.
    pub tail: Option<TradeTail>,
}

/// **What the program appended to a `TradeEvent`** after its volume
/// fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TradeTail {
    /// The range of the instruction's name in the payload.
    pub ix_name: (u32, u32),
    pub mayhem_mode: bool,
    pub cashback_fee_basis_points: u64,
    pub cashback: u64,
    pub buyback_fee_basis_points: u64,
    pub buyback_fee: u64,
    /// The zero key on a curve quoted in SOL.
    pub quote_mint: Address,
    /// `(quote_amount, virtual_quote_reserves, real_quote_reserves)`, in
    /// the quote's atoms: on a curve quoted in a token, what it moved and
    /// holds.
    pub quote: Option<(u64, u64, u64)>,
    /// The creation-slot tax the trade paid, in the quote: a part of
    /// `fee`, not added to it, whose rate is in `fee_basis_points` beside
    /// the protocol's. 0 on a trade that paid none; `None` on an event
    /// from before the tax, which ends sooner.
    pub block0_fee: Option<u64>,
}

/// Where the fixed fields of a `TradeEvent` end, its fees included, and
/// where the name of its instruction starts, after five fields of the
/// trader's volume.
const TRADE_FIXED: usize = 217;
const TRADE_NAME_AT: usize = 250;
/// One holder of a coin's shares in a `TradeEvent`: an address and its
/// share in basis points (`u16`).
const SHAREHOLDER_LEN: usize = 34;

impl TradeEvent {
    /// The event's payload past its discriminator; `None` where the fixed
    /// fields do not read, or where the event goes on and what follows does
    /// not read.
    pub fn read(p: &[u8]) -> Option<TradeEvent> {
        let mut f = Fields::new(p, 0);
        let mint = f.key()?;
        let sol_amount = f.u64()?;
        let token_amount = f.u64()?;
        let is_buy = f.flag()?;
        let user = f.key()?;
        let timestamp = f.u64()? as i64;
        let virtual_sol_reserves = f.u64()?;
        let virtual_token_reserves = f.u64()?;
        let real_sol_reserves = f.u64()?;
        let real_token_reserves = f.u64()?;
        let fee_recipient = f.key()?;
        let fee_basis_points = f.u64()?;
        let fee = f.u64()?;
        let creator = f.key()?;
        let creator_fee_basis_points = f.u64()?;
        let creator_fee = f.u64()?;
        let tail = if p.len() > TRADE_FIXED {
            Some(TradeTail::read(p)?)
        } else {
            None
        };
        Some(TradeEvent {
            mint,
            sol_amount,
            token_amount,
            is_buy,
            user,
            timestamp,
            virtual_sol_reserves,
            virtual_token_reserves,
            real_sol_reserves,
            real_token_reserves,
            fee_recipient,
            fee_basis_points,
            fee,
            creator,
            creator_fee_basis_points,
            creator_fee,
            tail,
        })
    }
}

impl TradeTail {
    fn read(p: &[u8]) -> Option<TradeTail> {
        let mut f = Fields::new(p, TRADE_NAME_AT);
        let ix_name = f.string()?;
        let mayhem_mode = f.flag()?;
        let cashback_fee_basis_points = f.u64()?;
        let cashback = f.u64()?;
        let buyback_fee_basis_points = f.u64()?;
        let buyback_fee = f.u64()?;
        let holders = f.u32()? as usize;
        f.bytes(holders.checked_mul(SHAREHOLDER_LEN)?)?;
        let quote_mint = f.key()?;
        let quote = match (f.u64(), f.u64(), f.u64()) {
            (Some(a), Some(v), Some(r)) => Some((a, v, r)),
            _ => None,
        };
        // After the quote's amounts, four fields the records do not carry
        // (the holders' rate and reward, the creator's fee not claimed,
        // what the quote's mint withheld), then the tax.
        let block0_fee = quote.and_then(|_| {
            f.bytes(4 * 8)?;
            f.u64()
        });
        Some(TradeTail {
            ix_name,
            mayhem_mode,
            cashback_fee_basis_points,
            cashback,
            buyback_fee_basis_points,
            buyback_fee,
            quote_mint,
            quote,
            block0_fee,
        })
    }
}

/// **A `PostCompleteBuyEvent`**, through the creator's fee.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PostCompleteBuy {
    pub user: Address,
    pub mint: Address,
    pub curve: Address,
    /// The native mint for a curve quoted in SOL.
    pub quote: Address,
    pub timestamp: i64,
    pub base_out: u64,
    /// What entered, before the fees.
    pub quote_in: u64,
    pub fee: u64,
    pub creator_fee: u64,
}

impl PostCompleteBuy {
    /// The event's payload past its discriminator.
    pub fn read(p: &[u8]) -> Option<PostCompleteBuy> {
        let mut f = Fields::new(p, 0);
        let user = f.key()?;
        let mint = f.key()?;
        let curve = f.key()?;
        let quote = quote_or_native(f.key()?);
        let timestamp = f.u64()? as i64;
        let base_out = f.u64()?;
        let quote_in = f.u64()?;
        let _fee_basis_points = f.u64()?;
        let fee = f.u64()?;
        let _creator_fee_basis_points = f.u64()?;
        let creator_fee = f.u64()?;
        Some(PostCompleteBuy {
            user,
            mint,
            curve,
            quote,
            timestamp,
            base_out,
            quote_in,
            fee,
            creator_fee,
        })
    }
}

/// **A `CreateEvent`**: its texts (each a range of the payload), the coin,
/// its curve and who made it are there in every one; each field after
/// them is `None` from the first one the event ends before, as it grew
/// field by field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CreateEvent {
    pub name: (u32, u32),
    pub symbol: (u32, u32),
    pub uri: (u32, u32),
    pub mint: Address,
    pub curve: Address,
    pub user: Address,
    pub creator: Option<Address>,
    pub timestamp: Option<i64>,
    pub virtual_token_reserves: Option<u64>,
    /// Lamports: zero on a curve quoted in a token.
    pub virtual_sol_reserves: Option<u64>,
    pub real_token_reserves: Option<u64>,
    pub token_total_supply: Option<u64>,
    pub token_program: Option<Address>,
    pub is_mayhem_mode: Option<bool>,
    pub is_cashback_enabled: Option<bool>,
    /// The native mint for a curve quoted in SOL.
    pub quote_mint: Option<Address>,
    pub virtual_quote_reserves: Option<u64>,
    pub creator_fee_bps: Option<u64>,
    pub is_holder_reward: Option<bool>,
}

impl CreateEvent {
    /// The event's payload past its discriminator.
    pub fn read(p: &[u8]) -> Option<CreateEvent> {
        let mut f = Fields::new(p, 0);
        let name = f.string()?;
        let symbol = f.string()?;
        let uri = f.string()?;
        let mint = f.key()?;
        let curve = f.key()?;
        let user = f.key()?;
        // Each next field only while the ones before it are there.
        let creator = f.key();
        let timestamp = creator.and_then(|_| f.u64()).map(|t| t as i64);
        let virtual_token_reserves = timestamp.and_then(|_| f.u64());
        let virtual_sol_reserves = virtual_token_reserves.and_then(|_| f.u64());
        let real_token_reserves = virtual_sol_reserves.and_then(|_| f.u64());
        let token_total_supply = real_token_reserves.and_then(|_| f.u64());
        let token_program = token_total_supply.and_then(|_| f.key());
        let is_mayhem_mode = token_program.and_then(|_| f.flag());
        let is_cashback_enabled = is_mayhem_mode.and_then(|_| f.flag());
        let quote_mint = is_cashback_enabled
            .and_then(|_| f.key())
            .map(quote_or_native);
        let virtual_quote_reserves = quote_mint.and_then(|_| f.u64());
        let creator_fee_bps = virtual_quote_reserves.and_then(|_| f.u64());
        let is_holder_reward = creator_fee_bps.and_then(|_| f.flag());
        Some(CreateEvent {
            name,
            symbol,
            uri,
            mint,
            curve,
            user,
            creator,
            timestamp,
            virtual_token_reserves,
            virtual_sol_reserves,
            real_token_reserves,
            token_total_supply,
            token_program,
            is_mayhem_mode,
            is_cashback_enabled,
            quote_mint,
            virtual_quote_reserves,
            creator_fee_bps,
            is_holder_reward,
        })
    }
}

/// **A `CompleteEvent`**: the curve sold its last token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompleteEvent {
    pub user: Address,
    pub mint: Address,
    pub curve: Address,
    pub timestamp: i64,
    /// The native mint for a curve quoted in SOL; `None` on an event that
    /// ends before it.
    pub quote: Option<Address>,
}

impl CompleteEvent {
    /// The event's payload past its discriminator.
    pub fn read(p: &[u8]) -> Option<CompleteEvent> {
        let mut f = Fields::new(p, 0);
        Some(CompleteEvent {
            user: f.key()?,
            mint: f.key()?,
            curve: f.key()?,
            timestamp: f.u64()? as i64,
            quote: f.key().map(quote_or_native),
        })
    }
}

/// **The migration's event**: what the migration deposited
/// into the pool, the fee it kept, the pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MigrationEvent {
    pub user: Address,
    pub mint: Address,
    pub mint_amount: u64,
    /// In the quote's atoms: lamports on a curve quoted in SOL.
    pub quote_amount: u64,
    pub pool_migration_fee: u64,
    pub curve: Address,
    pub timestamp: i64,
    pub pool: Address,
    /// The native mint for a curve quoted in SOL; `None` on an event that
    /// ends before it.
    pub quote: Option<Address>,
}

impl MigrationEvent {
    /// The event's payload past its discriminator.
    pub fn read(p: &[u8]) -> Option<MigrationEvent> {
        let mut f = Fields::new(p, 0);
        Some(MigrationEvent {
            user: f.key()?,
            mint: f.key()?,
            mint_amount: f.u64()?,
            quote_amount: f.u64()?,
            pool_migration_fee: f.u64()?,
            curve: f.key()?,
            timestamp: f.u64()? as i64,
            pool: f.key()?,
            quote: f.key().map(quote_or_native),
        })
    }
}

/// The address the `i`-th account of `call` names.
fn account(cx: &Cx<'_>, call: CallAt, i: usize) -> Option<Address> {
    cx.account(call, i).copied()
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

/// **What a trade's instruction names of it**: its curve, the quote's
/// mint as the instruction names it, and the trader's accounts of the mint
/// and of the quote.
struct Named {
    curve: Option<Address>,
    quote: Option<Address>,
    user_base: Option<Address>,
    user_quote: Option<Address>,
}

/// The accounts `layout` names for a trade of `mint` by `user` (where the
/// event names one) in `call`, or `Layout` where they name another coin or
/// another trader.
fn named(
    cx: &Cx<'_>,
    call: CallAt,
    layout: Option<Layout>,
    mint: &Address,
    user: Option<&Address>,
) -> Result<Named, Undecoded> {
    let Some(layout) = layout else {
        return Ok(Named {
            curve: None,
            quote: None,
            user_base: None,
            user_quote: None,
        });
    };
    let places = layout.places();
    let at = |i: usize| account(cx, call, i);
    // A route's hops: the one of this coin.
    let start = if layout == Layout::Hops {
        let n = cx.call(call).map_or(0, |c| c.accounts.len());
        (HOPS_AT..n)
            .step_by(HOP_LEN)
            .find(|&h| at(h).as_ref() == Some(mint))
            .ok_or(Undecoded::Layout)?
    } else {
        0
    };
    if at(start + places.mint).as_ref() != Some(mint) {
        return Err(Undecoded::Layout);
    }
    if let (Some(u), Some(user)) = (places.user, user) {
        if at(u).as_ref() != Some(user) {
            return Err(Undecoded::Layout);
        }
    }
    let curve = Some(at(start + places.curve).ok_or(Undecoded::Layout)?);
    let quote = match places.quote {
        Some(q) => Some(at(start + q).ok_or(Undecoded::Layout)?),
        None => None,
    };
    Ok(Named {
        curve,
        quote,
        user_base: places.user_base.and_then(at),
        user_quote: places.user_quote.and_then(at),
    })
}

/// **An event held to the trade's instruction**, where `layout` names
/// one: its coin, its trader where it names one, its curve where it names
/// one, its quote where it names one (the native mint on the first layout,
/// whose curves are quoted in SOL). The instruction's accounts, or
/// `Layout` where they disagree.
fn held(
    cx: &Cx<'_>,
    call: CallAt,
    layout: Option<Layout>,
    mint: &Address,
    user: Option<&Address>,
    curve: Option<&Address>,
    quote: Option<Address>,
) -> Result<Named, Undecoded> {
    let n = named(cx, call, layout, mint, user)?;
    let named_quote = if layout == Some(Layout::First) {
        Some(NATIVE_MINT)
    } else {
        n.quote
    };
    let differ =
        |a: Option<Address>, b: Option<&Address>| matches!((a, b), (Some(a), Some(b)) if a != *b);
    if differ(n.curve, curve) || differ(named_quote, quote.as_ref()) {
        return Err(Undecoded::Layout);
    }
    Ok(n)
}

/// The protocol's fee, the creator's, and a coin's cashback where it pays
/// one, in the quote.
fn fees(
    quote: Address,
    protocol: (u64, Option<Address>),
    creator: (u64, Option<Address>),
    cashback: Option<(u64, Address)>,
) -> FeeList {
    let mut list = FeeList::new();
    let cashback = cashback
        .filter(|(atoms, _)| *atoms > 0)
        .map(|(atoms, to)| (FeeKind::Other, (atoms, Some(to))));
    for (kind, (atoms, recipient)) in [(FeeKind::Protocol, protocol), (FeeKind::Creator, creator)]
        .into_iter()
        .chain(cashback)
    {
        // Three fit: a list holds four.
        let _ = list.push(Fee {
            kind,
            mint: quote,
            atoms,
            recipient,
        });
    }
    list
}

/// **A trade's leg and its curve's reserves**, from its `TradeEvent`.
fn trade(
    call: CallAt,
    cx: &Cx<'_>,
    layout: Option<Layout>,
    e: &TradeEvent,
    out: &mut Records,
) -> Result<(), Undecoded> {
    // The quote: SOL on the first layout, else the instruction's, which
    // the event must name too where it goes on far enough; else the
    // event's.
    let event_quote = e.tail.map(|t| quote_or_native(t.quote_mint));
    let n = held(cx, call, layout, &e.mint, Some(&e.user), None, event_quote)?;
    let quote = match (layout, n.quote) {
        (Some(Layout::First), _) => NATIVE_MINT,
        (_, Some(q)) => q,
        (_, None) => event_quote.ok_or(Undecoded::Layout)?,
    };
    let native = quote == NATIVE_MINT;
    // What moved through the curve, and the curve's quote after it.
    let (curve_quote, virtual_quote, real_quote) = if native {
        (e.sol_amount, e.virtual_sol_reserves, e.real_sol_reserves)
    } else {
        if e.sol_amount != 0 {
            return Err(Undecoded::Layout);
        }
        e.tail.and_then(|t| t.quote).ok_or(Undecoded::Layout)?
    };
    // The trader's side: on a buy, what entered the curve and the fees on
    // top; on a sale, what left it less them. The fees are the protocol's,
    // the creator's, and on a coin that pays cashback the cashback, which
    // the program credits to the trader's own account of its volume, to
    // claim later: the trade pays it as it pays a fee. An event from before
    // the program stated a cashback states none.
    let cashback = e.tail.map_or(0, |t| t.cashback);
    let both = e
        .fee
        .checked_add(e.creator_fee)
        .and_then(|f| f.checked_add(cashback))
        .ok_or(Undecoded::Layout)?;
    let traders = if e.is_buy {
        curve_quote.checked_add(both).ok_or(Undecoded::Layout)?
    } else {
        curve_quote.checked_sub(both).ok_or(Undecoded::Unbalanced)?
    };
    let coin = Side {
        mint: e.mint,
        atoms: e.token_amount,
        decimals: decimals(cx, &e.mint),
        account: n.user_base,
    };
    let paid = Side {
        mint: quote,
        atoms: traders,
        decimals: decimals(cx, &quote),
        account: if native { Some(e.user) } else { n.user_quote },
    };
    let (input, output, reserves_after) = if e.is_buy {
        (paid, coin, [real_quote, e.real_token_reserves])
    } else {
        (coin, paid, [e.real_token_reserves, real_quote])
    };
    out.leg(Leg {
        at: call,
        program: PROGRAM,
        pool: n.curve,
        base: Some(e.mint),
        trader: e.user,
        input,
        output,
        fees: fees(
            quote,
            (e.fee, Some(e.fee_recipient)),
            (e.creator_fee, Some(e.creator)),
            Some((cashback, e.user)),
        ),
        reserves_after: Some(reserves_after),
    });
    out.launch(Launch::Trade(CurveTrade {
        at: call,
        program: PROGRAM,
        mint: e.mint,
        curve: n.curve,
        reserves: Some(Reserves {
            virtual_base: e.virtual_token_reserves,
            virtual_quote,
            real_base: Some(e.real_token_reserves),
            real_quote: Some(real_quote),
        }),
    }));
    Ok(())
}

/// **The part of a buy past the curve's last token**
/// (`PostCompleteBuyEvent`): the tokens the migration would have put into
/// the pool, bought at that pool's price, a leg of the same buyer that
/// paid what entered and the two fees on top. It states no reserves of
/// the curve.
fn post_complete_buy(
    call: CallAt,
    cx: &Cx<'_>,
    layout: Option<Layout>,
    e: &PostCompleteBuy,
    out: &mut Records,
) -> Result<(), Undecoded> {
    held(
        cx,
        call,
        layout,
        &e.mint,
        Some(&e.user),
        Some(&e.curve),
        Some(e.quote),
    )?;
    let paid = e
        .quote_in
        .checked_add(e.fee)
        .and_then(|x| x.checked_add(e.creator_fee))
        .ok_or(Undecoded::Layout)?;
    out.leg(Leg {
        at: call,
        program: PROGRAM,
        pool: Some(e.curve),
        base: Some(e.mint),
        trader: e.user,
        input: Side {
            mint: e.quote,
            atoms: paid,
            decimals: decimals(cx, &e.quote),
            account: (e.quote == NATIVE_MINT).then_some(e.user),
        },
        output: Side {
            mint: e.mint,
            atoms: e.base_out,
            decimals: decimals(cx, &e.mint),
            account: None,
        },
        fees: fees(e.quote, (e.fee, None), (e.creator_fee, None), None),
        reserves_after: None,
    });
    out.launch(Launch::Trade(CurveTrade {
        at: call,
        program: PROGRAM,
        mint: e.mint,
        curve: Some(e.curve),
        reserves: None,
    }));
    Ok(())
}

/// **A coin created**: its texts as spans of the event's call, its curve,
/// creator and quote, its supply and the curve as it opens. The quote is
/// the event's; where the event ends before it, the instruction's
/// (`create_v2` names a quote past its sixteenth account on a curve not
/// quoted in SOL; the first `create` makes curves quoted in SOL).
fn create(
    call: CallAt,
    at: CallAt,
    cx: &Cx<'_>,
    e: &CreateEvent,
    out: &mut Records,
) -> Result<(), Undecoded> {
    // Both creates name the mint first and the curve third.
    let is_create = cx
        .data(call)
        .and_then(|d| d.get(..8))
        .is_some_and(|d| d == d::CREATE || d == d::CREATE_V2);
    if is_create && (account(cx, call, 0) != Some(e.mint) || account(cx, call, 2) != Some(e.curve))
    {
        return Err(Undecoded::Layout);
    }
    let quote = e.quote_mint.or_else(|| {
        let data = cx.data(call)?;
        match data.get(..8)?.try_into().ok()? {
            d::CREATE => Some(NATIVE_MINT),
            d::CREATE_V2 => Some(account(cx, call, 16).unwrap_or(NATIVE_MINT)),
            _ => None,
        }
    });
    let virtual_quote = match quote {
        Some(q) if q == NATIVE_MINT => e.virtual_sol_reserves,
        Some(_) => e.virtual_quote_reserves,
        None => None,
    };
    let reserves = e
        .virtual_token_reserves
        .zip(virtual_quote)
        .map(|(vb, vq)| Reserves {
            virtual_base: vb,
            virtual_quote: vq,
            real_base: e.real_token_reserves,
            real_quote: None,
        });
    // Spans of the event's call: past the tag and the discriminator.
    let span = |(s, end): (u32, u32)| Span::Data {
        call: at,
        start: s + 16,
        end: end + 16,
    };
    out.launch(Launch::Create(Create {
        at: call,
        program: PROGRAM,
        mint: e.mint,
        curve: Some(e.curve),
        creator: e.creator,
        quote,
        name: Some(span(e.name)),
        symbol: Some(span(e.symbol)),
        uri: Some(span(e.uri)),
        decimals: minted_decimals(cx, call, &e.mint),
        supply: e.token_total_supply,
        reserves,
    }));
    Ok(())
}

/// The decimals the create's own call gave `mint`: those of the token
/// program's `InitializeMint` or `InitializeMint2` under it, else those a
/// balance says.
fn minted_decimals(cx: &Cx<'_>, call: CallAt, mint: &Address) -> Option<u8> {
    for c in cx.callees(call) {
        let token = cx
            .program(c)
            .is_some_and(|p| *p == TOKEN_PROGRAM || *p == TOKEN_2022_PROGRAM);
        let (Some(data), Some(first)) = (cx.data(c), account(cx, c, 0)) else {
            continue;
        };
        // `InitializeMint` (0) and `InitializeMint2` (20): the decimals
        // right after the instruction's number.
        if token && matches!(data.first(), Some(0) | Some(20)) && first == *mint {
            return data.get(1).copied();
        }
    }
    decimals(cx, mint)
}

/// **A complete curve moved into its pool**: what the migration deposited,
/// the pool, and the program of the pool, the one the migration called
/// that is not the chain's own.
fn migrate(call: CallAt, cx: &Cx<'_>, e: &MigrationEvent, out: &mut Records) {
    let to = cx
        .callees(call)
        .filter_map(|c| cx.program(c).copied())
        .find(|p| *p != PROGRAM && !LEAVES.contains(p));
    out.launch(Launch::Migrate(Migrate {
        at: call,
        program: PROGRAM,
        mint: e.mint,
        curve: Some(e.curve),
        quote: e.quote,
        to,
        pool: Some(e.pool),
        base_atoms: Some(e.mint_amount),
        quote_atoms: Some(e.quote_amount),
    }));
}
