//! **PumpSwap's calls, read back from a transaction** ([`DECODER`], the
//! module's face for `dad-decode`).
//!
//! The program states what it did in the events it logs by calling
//! itself ([`Event`]), and the decoder reads those, under the call that
//! logged them:
//!
//! - a swap (`BuyEvent`, `SellEvent`), under either family of swaps, a
//!   hop of `multi_hop_swap` or a `boost_buy_and_burn`: a [`Leg`] of the
//!   event's trader on the event's pool;
//! - a pool created (`CreatePoolEvent`), liquidity put in (`DepositEvent`)
//!   and taken out (`WithdrawEvent`): a [`Liquidity`] of the pool.
//!
//! An event names its pool and its trader, but not the pool's mints: those
//! are read from the instruction's accounts at the places its layout gives
//! them ([`Layout`]), and the event is held to them. An event that names
//! another pool or another trader than its instruction, or one logged
//! under an instruction of no layout here, is [`Undecoded::Layout`], and
//! nothing of its call is kept.
//!
//! **A swap's two sides** are what left the trader and what reached it.
//! The pool prices its quote: a buy pays what entered the pool's price
//! and the liquidity providers' share (`quote_amount_in_with_lp_fee`),
//! and on top of it the protocol's share, the coin creator's and, on a
//! coin that pays cashback, the cashback, which the program credits to
//! the trader's own account of its volume, to claim later; a sale is paid
//! what left the pool's price less the liquidity providers' share
//! (`quote_amount_out_without_lp_fee`), less the same three. The fees are
//! those four, each in the quote; the protocol's holds the share of it
//! the program pays to a buyback wallet. A leg says the pool's base as
//! the mint its pool prices ([`Leg::base`]).
//!
//! **A route of `multi_hop_swap`** is one call that swaps on each of its
//! pools in turn, and calls a launch curve's program for each curve on
//! its way: each pool's hop is a leg of its own, its mints those of the
//! hop that names its pool, its trader the route's, and it is placed at
//! the event that logged it ([`Leg::at`]), where it ran among the route's
//! calls. So a route out of a curve and into a pool reads in the order it
//! ran, the curve's leg before the pool's, as one route of its trader.
//! The route's events are its pool hops in turn: an event that names a
//! pool of no hop after the last event's is `Layout`.
//! The coin between two hops never reaches an account of the trader: the
//! event names none for it, and the leg names none.
//!
//! **What the event does not say.** A swap's event states the pool's two
//! vaults before the swap, not after: a leg says no reserves after it.
//! What else the events carry (the vaults before, the fees' rates, the
//! buyback's share, the pool's virtual reserve and the coin creator's
//! fees it holds) is read by [`Event::read`] for whoever writes rows from
//! them.
//!
//! The bytes are read as the program writes them, little-endian, field by
//! field. An event that does not read is [`Undecoded::Layout`].

use dad_decode::walk::{NATIVE_DECIMALS, NATIVE_MINT, SYSTEM_PROGRAM};
use dad_decode::{
    Address, CallAt, Change, Cx, Decode, Fee, FeeKind, FeeList, Identity, Kind, Leg, Liquidity,
    Needs, Records, Side, Undecoded,
};

use crate::program::{instruction, PROGRAM};

/// **The decoder of PumpSwap's pools**: what a registry is handed.
pub struct PumpSwapDecoder;

/// The decoder's one value.
pub static DECODER: PumpSwapDecoder = PumpSwapDecoder;

/// The module's own names and program ([`crate::MODULE`]'s `Info`).
static IDENTITY: Identity = Identity {
    name: crate::INFO.name,
    label: crate::INFO.label,
    aliases: crate::INFO.aliases,
    programs: &[PROGRAM],
    kind: Kind::Venue,
    never_traders: &[],
};

/// **The discriminators the decoder reads** that [`crate::program`] does
/// not hold: the first eight bytes of an instruction's data
/// (`sha256("global:<name>")`), and of an event's past
/// [`dad_decode::EVENT_TAG`] (`sha256("event:<Name>")`).
pub mod discriminator {
    /// `multi_hop_swap`: one route through the program's pools and the
    /// launch curves, exact in.
    pub const MULTI_HOP_SWAP: [u8; 8] = [43, 100, 73, 19, 233, 246, 111, 148];
    /// `boost_buy_and_burn`: a buy paid by a buyback wallet whose coins
    /// the program burns.
    pub const BOOST_BUY_AND_BURN: [u8; 8] = [105, 68, 6, 175, 0, 7, 35, 162];
    /// `create_pool`, `deposit`, `withdraw`.
    pub const CREATE_POOL: [u8; 8] = [233, 146, 209, 142, 207, 104, 64, 188];
    pub const DEPOSIT: [u8; 8] = [242, 35, 198, 137, 82, 225, 242, 182];
    pub const WITHDRAW: [u8; 8] = [183, 18, 70, 156, 148, 109, 161, 34];

    /// `BuyEvent`, `SellEvent`.
    pub const BUY_EVENT: [u8; 8] = [103, 244, 82, 31, 44, 245, 119, 119];
    pub const SELL_EVENT: [u8; 8] = [62, 47, 55, 10, 165, 3, 220, 42];
    /// `CreatePoolEvent`, `DepositEvent`, `WithdrawEvent`.
    pub const CREATE_POOL_EVENT: [u8; 8] = [177, 49, 12, 210, 160, 118, 167, 116];
    pub const DEPOSIT_EVENT: [u8; 8] = [120, 248, 61, 83, 31, 142, 107, 144];
    pub const WITHDRAW_EVENT: [u8; 8] = [22, 9, 133, 26, 160, 44, 71, 192];
}

use discriminator as d;

/// **Where an instruction names what its events do not.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// Both families of swaps (`buy`, `buy_exact_quote_in`, `sell`, and
    /// their `_v2`): `[pool, trader, global config, base mint, quote mint,
    /// the trader's account of the base, of the quote, …]`.
    Swap,
    /// `multi_hop_swap`: the trader first and the route's own accounts,
    /// sixteen (fifteen on the program's first build of it); then five a
    /// hop to the last account, `[base mint, quote mint, pool or curve,
    /// its account of the base, of the quote]`.
    Hops,
    /// `boost_buy_and_burn`: `[pool, …, base mint, quote mint, …]`, the
    /// buyback wallet at 7 and its account of the quote at 8.
    Boost,
    /// `create_pool`, `deposit`, `withdraw`: `[pool, global config,
    /// owner, base mint, quote mint, pool's share mint, the owner's
    /// account of the base, of the quote, of the shares, …]`.
    Liquidity,
}

impl Layout {
    /// The layout of an instruction, by its first eight bytes.
    pub fn of(data: &[u8]) -> Option<Layout> {
        let disc: [u8; 8] = data.get(..8)?.try_into().ok()?;
        Some(match disc {
            instruction::BUY
            | instruction::BUY_EXACT_QUOTE_IN
            | instruction::SELL
            | instruction::BUY_V2
            | instruction::BUY_EXACT_QUOTE_IN_V2
            | instruction::SELL_V2 => Layout::Swap,
            d::MULTI_HOP_SWAP => Layout::Hops,
            d::BOOST_BUY_AND_BURN => Layout::Boost,
            d::CREATE_POOL | d::DEPOSIT | d::WITHDRAW => Layout::Liquidity,
            _ => return None,
        })
    }
}

/// Where `boost_buy_and_burn` names the buyback wallet that pays, before
/// its account of the quote.
const BOOST_BUYER: usize = 7;

/// The fewest accounts `multi_hop_swap` names before its hops, and how
/// many each hop names.
const HOPS_AFTER: usize = 15;
const HOP_LEN: usize = 5;

impl Decode for PumpSwapDecoder {
    fn identity(&self) -> &'static Identity {
        &IDENTITY
    }

    fn needs(&self) -> Needs {
        Needs::CALLS
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        let layout = cx.data(call).and_then(Layout::of);
        // Where the next hop of `multi_hop_swap` may start: each event is
        // held to a hop after the last one's.
        let mut hops_from = 0;
        for (at, data) in cx.events(call) {
            match Event::read(data) {
                None => {}
                Some(Err(why)) => return Err(why),
                Some(Ok(Event::Swap(e))) => swap((call, at), cx, layout, &e, &mut hops_from, out)?,
                Some(Ok(Event::CreatePool(e))) => create_pool(call, cx, layout, &e, out)?,
                Some(Ok(Event::Liquidity(e))) => liquidity(call, cx, layout, &e, out)?,
            }
        }
        Ok(())
    }
}

/// **An event the program logged**, of those the decoder reads. Read and
/// used in place: a variant behind a box would allocate an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum Event {
    Swap(SwapEvent),
    CreatePool(CreatePoolEvent),
    Liquidity(LiquidityEvent),
}

impl Event {
    /// **An event's data past [`dad_decode::EVENT_TAG`]** (as
    /// [`Cx::events`] gives it): `None` for one of no discriminator the
    /// decoder reads, [`Undecoded::Layout`] for one whose bytes do not.
    pub fn read(data: &[u8]) -> Option<Result<Event, Undecoded>> {
        let disc: [u8; 8] = data.get(..8)?.try_into().ok()?;
        let p = &data[8..];
        let event = match disc {
            d::BUY_EVENT => SwapEvent::read(p, true).map(Event::Swap),
            d::SELL_EVENT => SwapEvent::read(p, false).map(Event::Swap),
            d::CREATE_POOL_EVENT => CreatePoolEvent::read(p).map(Event::CreatePool),
            d::DEPOSIT_EVENT => LiquidityEvent::read(p, Change::Add).map(Event::Liquidity),
            d::WITHDRAW_EVENT => LiquidityEvent::read(p, Change::Remove).map(Event::Liquidity),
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

    fn u8(&mut self) -> Option<u8> {
        self.bytes(1).map(|b| b[0])
    }

    fn u16(&mut self) -> Option<u16> {
        self.bytes(2)
            .and_then(|b| b.try_into().ok())
            .map(u16::from_le_bytes)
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

    fn i128(&mut self) -> Option<i128> {
        self.bytes(16)
            .and_then(|b| b.try_into().ok())
            .map(i128::from_le_bytes)
    }

    fn key(&mut self) -> Option<Address> {
        self.bytes(32).and_then(|b| Address::try_from(b).ok())
    }

    /// A `bool` as the program writes one: 0 or 1, nothing else.
    fn flag(&mut self) -> Option<bool> {
        match self.u8()? {
            0 => Some(false),
            1 => Some(true),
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

/// **A `BuyEvent` or a `SellEvent`**: the fields every one has, through
/// the protocol fee recipient's account; the coin creator's three fields
/// where the event goes on; then, where it goes on past them, what each
/// upgrade appended ([`SwapTail`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwapEvent {
    pub is_buy: bool,
    pub timestamp: i64,
    /// `base_amount_out` of a buy, `base_amount_in` of a sale.
    pub base_amount: u64,
    /// `max_quote_amount_in` of a buy, `min_quote_amount_out` of a sale.
    pub quote_limit: u64,
    pub user_base_token_reserves: u64,
    pub user_quote_token_reserves: u64,
    /// The pool's two vaults before the swap.
    pub pool_base_token_reserves: u64,
    pub pool_quote_token_reserves: u64,
    /// `quote_amount_in` of a buy, `quote_amount_out` of a sale.
    pub quote_amount: u64,
    pub lp_fee_basis_points: u64,
    pub lp_fee: u64,
    pub protocol_fee_basis_points: u64,
    pub protocol_fee: u64,
    /// `quote_amount_in_with_lp_fee` of a buy,
    /// `quote_amount_out_without_lp_fee` of a sale.
    pub quote_with_lp_fee: u64,
    /// `user_quote_amount_in` of a buy, `user_quote_amount_out` of a sale.
    pub user_quote_amount: u64,
    pub pool: Address,
    pub user: Address,
    pub user_base_token_account: Address,
    pub user_quote_token_account: Address,
    /// The System program on a swap of the second family, which pays the
    /// protocol no recipient.
    pub protocol_fee_recipient: Address,
    pub protocol_fee_recipient_token_account: Address,
    /// `(coin_creator, coin_creator_fee_basis_points, coin_creator_fee)`;
    /// `None` on an event from before them.
    pub creator: Option<(Address, u64, u64)>,
    pub tail: Option<SwapTail>,
}

/// **What the program appended to a swap's event** after the coin
/// creator's fields: on a buy first its volume fields, the least it
/// would take and its instruction's name; then on both sides the
/// cashback, the buyback's share of the protocol fee, the pool's virtual
/// quote reserve, and later fields. Each field is `None` from the first
/// one the event ends before, as the event grew field by field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwapTail {
    /// The range of a buy's instruction name in the payload; `None` on a
    /// sale.
    pub ix_name: Option<(u32, u32)>,
    pub cashback_fee_basis_points: Option<u64>,
    pub cashback: Option<u64>,
    pub buyback_fee_basis_points: Option<u64>,
    pub buyback_fee: Option<u64>,
    /// Signed: what the price adds to the quote vault's balance.
    pub virtual_quote_reserves: Option<i128>,
    pub can_boost: Option<bool>,
    pub base_supply: Option<u64>,
    pub holder_rewards_basis_points: Option<u64>,
    pub holder_rewards: Option<u64>,
    /// The coin creator's fees the pool's quote vault holds after the
    /// swap, until they are swept.
    pub creator_fees_held: Option<u64>,
}

/// Where the fields every swap's event has end, and where the coin
/// creator's end.
const SWAP_HEAD: usize = 304;
const SWAP_CREATOR_END: usize = 352;

impl SwapEvent {
    /// The event's payload past its discriminator; `None` where the fields
    /// every one has do not read, or where the coin creator's or a buy's
    /// volume fields are cut short.
    pub fn read(p: &[u8], is_buy: bool) -> Option<SwapEvent> {
        let mut f = Fields::new(p, 0);
        let timestamp = f.u64()? as i64;
        let base_amount = f.u64()?;
        let quote_limit = f.u64()?;
        let user_base_token_reserves = f.u64()?;
        let user_quote_token_reserves = f.u64()?;
        let pool_base_token_reserves = f.u64()?;
        let pool_quote_token_reserves = f.u64()?;
        let quote_amount = f.u64()?;
        let lp_fee_basis_points = f.u64()?;
        let lp_fee = f.u64()?;
        let protocol_fee_basis_points = f.u64()?;
        let protocol_fee = f.u64()?;
        let quote_with_lp_fee = f.u64()?;
        let user_quote_amount = f.u64()?;
        let pool = f.key()?;
        let user = f.key()?;
        let user_base_token_account = f.key()?;
        let user_quote_token_account = f.key()?;
        let protocol_fee_recipient = f.key()?;
        let protocol_fee_recipient_token_account = f.key()?;
        let creator = if p.len() > SWAP_HEAD {
            Some((f.key()?, f.u64()?, f.u64()?))
        } else {
            None
        };
        let tail = if p.len() > SWAP_CREATOR_END {
            Some(SwapTail::read(&mut f, is_buy)?)
        } else {
            None
        };
        Some(SwapEvent {
            is_buy,
            timestamp,
            base_amount,
            quote_limit,
            user_base_token_reserves,
            user_quote_token_reserves,
            pool_base_token_reserves,
            pool_quote_token_reserves,
            quote_amount,
            lp_fee_basis_points,
            lp_fee,
            protocol_fee_basis_points,
            protocol_fee,
            quote_with_lp_fee,
            user_quote_amount,
            pool,
            user,
            user_base_token_account,
            user_quote_token_account,
            protocol_fee_recipient,
            protocol_fee_recipient_token_account,
            creator,
            tail,
        })
    }

    /// The coin creator's fee; none on an event from before it.
    pub fn creator_fee(&self) -> u64 {
        self.creator.map_or(0, |(_, _, fee)| fee)
    }

    /// The cashback, credited to the trader's own account of its volume;
    /// none on an event from before it.
    pub fn cashback(&self) -> u64 {
        self.tail.and_then(|t| t.cashback).unwrap_or(0)
    }

    /// The buyback's share of the protocol fee; none on an event from
    /// before it.
    pub fn buyback_fee(&self) -> u64 {
        self.tail.and_then(|t| t.buyback_fee).unwrap_or(0)
    }
}

impl SwapTail {
    fn read(f: &mut Fields<'_>, is_buy: bool) -> Option<SwapTail> {
        let ix_name = if is_buy {
            // `track_volume`, three of the trader's volume, the time it was
            // last counted, and the least the buy would take.
            f.flag()?;
            f.u64()?;
            f.u64()?;
            f.u64()?;
            f.u64()?;
            f.u64()?;
            Some(f.string()?)
        } else {
            None
        };
        let cashback_fee_basis_points = f.u64();
        let cashback = cashback_fee_basis_points.and_then(|_| f.u64());
        let buyback_fee_basis_points = cashback.and_then(|_| f.u64());
        let buyback_fee = buyback_fee_basis_points.and_then(|_| f.u64());
        let virtual_quote_reserves = buyback_fee.and_then(|_| f.i128());
        let can_boost = virtual_quote_reserves.and_then(|_| f.flag());
        let base_supply = can_boost.and_then(|_| f.u64());
        let holder_rewards_basis_points = base_supply.and_then(|_| f.u64());
        let holder_rewards = holder_rewards_basis_points.and_then(|_| f.u64());
        let creator_fees_held = holder_rewards.and_then(|_| f.u64());
        Some(SwapTail {
            ix_name,
            cashback_fee_basis_points,
            cashback,
            buyback_fee_basis_points,
            buyback_fee,
            virtual_quote_reserves,
            can_boost,
            base_supply,
            holder_rewards_basis_points,
            holder_rewards,
            creator_fees_held,
        })
    }
}

/// **A `CreatePoolEvent`**: the pool, its mints with their decimals, what
/// its creator put in, the shares it was given, and the accounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CreatePoolEvent {
    pub timestamp: i64,
    pub index: u16,
    pub creator: Address,
    pub base_mint: Address,
    pub quote_mint: Address,
    pub base_mint_decimals: u8,
    pub quote_mint_decimals: u8,
    pub base_amount_in: u64,
    pub quote_amount_in: u64,
    pub pool_base_amount: u64,
    pub pool_quote_amount: u64,
    pub minimum_liquidity: u64,
    pub initial_liquidity: u64,
    pub lp_token_amount_out: u64,
    pub pool_bump: u8,
    pub pool: Address,
    pub lp_mint: Address,
    pub user_base_token_account: Address,
    pub user_quote_token_account: Address,
}

impl CreatePoolEvent {
    /// The event's payload past its discriminator, through the creator's
    /// account of the quote; what follows is not read.
    pub fn read(p: &[u8]) -> Option<CreatePoolEvent> {
        let mut f = Fields::new(p, 0);
        Some(CreatePoolEvent {
            timestamp: f.u64()? as i64,
            index: f.u16()?,
            creator: f.key()?,
            base_mint: f.key()?,
            quote_mint: f.key()?,
            base_mint_decimals: f.u8()?,
            quote_mint_decimals: f.u8()?,
            base_amount_in: f.u64()?,
            quote_amount_in: f.u64()?,
            pool_base_amount: f.u64()?,
            pool_quote_amount: f.u64()?,
            minimum_liquidity: f.u64()?,
            initial_liquidity: f.u64()?,
            lp_token_amount_out: f.u64()?,
            pool_bump: f.u8()?,
            pool: f.key()?,
            lp_mint: f.key()?,
            user_base_token_account: f.key()?,
            user_quote_token_account: f.key()?,
        })
    }
}

/// **A `DepositEvent` or a `WithdrawEvent`**: the shares minted or burnt,
/// what of each mint moved, the pool and its owner's accounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiquidityEvent {
    /// [`Change::Add`] for a deposit, [`Change::Remove`] for a withdrawal.
    pub change: Change,
    pub timestamp: i64,
    /// The shares minted (a deposit) or burnt (a withdrawal).
    pub lp_token_amount: u64,
    /// The most a deposit would put in, the least a withdrawal would take.
    pub base_limit: u64,
    pub quote_limit: u64,
    pub user_base_token_reserves: u64,
    pub user_quote_token_reserves: u64,
    /// The pool's two vaults before.
    pub pool_base_token_reserves: u64,
    pub pool_quote_token_reserves: u64,
    /// What moved of each mint.
    pub base_amount: u64,
    pub quote_amount: u64,
    pub lp_mint_supply: u64,
    pub pool: Address,
    pub user: Address,
    pub user_base_token_account: Address,
    pub user_quote_token_account: Address,
    pub user_pool_token_account: Address,
}

impl LiquidityEvent {
    /// The event's payload past its discriminator.
    pub fn read(p: &[u8], change: Change) -> Option<LiquidityEvent> {
        let mut f = Fields::new(p, 0);
        Some(LiquidityEvent {
            change,
            timestamp: f.u64()? as i64,
            lp_token_amount: f.u64()?,
            base_limit: f.u64()?,
            quote_limit: f.u64()?,
            user_base_token_reserves: f.u64()?,
            user_quote_token_reserves: f.u64()?,
            pool_base_token_reserves: f.u64()?,
            pool_quote_token_reserves: f.u64()?,
            base_amount: f.u64()?,
            quote_amount: f.u64()?,
            lp_mint_supply: f.u64()?,
            pool: f.key()?,
            user: f.key()?,
            user_base_token_account: f.key()?,
            user_quote_token_account: f.key()?,
            user_pool_token_account: f.key()?,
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

/// An account as an event names it: `None` for the System program, which
/// the program names where there is no account.
fn named(key: Address) -> Option<Address> {
    (key != SYSTEM_PROGRAM && key != Address::default()).then_some(key)
}

/// **What a swap's instruction names of it**: the pool's base and quote
/// mints, and the trader's accounts of each where it names them.
struct Pair {
    base: Address,
    quote: Address,
    user_base: Option<Address>,
    user_quote: Option<Address>,
}

/// The pair `layout` names in `call` for a swap of `e.pool` by `e.user`,
/// or `Layout` where the instruction names another pool or trader, or has
/// no layout here. A hop of `multi_hop_swap` is the first one of its pool
/// from `hops_from` on, which then moves past it: the route's events are
/// its pool hops in turn.
fn pair(
    cx: &Cx<'_>,
    call: CallAt,
    layout: Option<Layout>,
    e: &SwapEvent,
    hops_from: &mut usize,
) -> Result<Pair, Undecoded> {
    let at = |i: usize| account(cx, call, i);
    let need = |i: usize| at(i).ok_or(Undecoded::Layout);
    match layout {
        Some(Layout::Swap) => {
            if at(0) != Some(e.pool) || at(1) != Some(e.user) {
                return Err(Undecoded::Layout);
            }
            Ok(Pair {
                base: need(3)?,
                quote: need(4)?,
                user_base: at(5),
                user_quote: at(6),
            })
        }
        Some(Layout::Boost) => {
            if at(0) != Some(e.pool) || at(BOOST_BUYER) != Some(e.user) {
                return Err(Undecoded::Layout);
            }
            Ok(Pair {
                base: need(3)?,
                quote: need(4)?,
                user_base: None,
                user_quote: at(BOOST_BUYER + 1),
            })
        }
        Some(Layout::Hops) => {
            if at(0) != Some(e.user) {
                return Err(Undecoded::Layout);
            }
            // The hops are the last accounts, five a hop, in the route's
            // order: the next one of this pool.
            let n = cx.call(call).map_or(0, |c| c.accounts.len());
            let h = (1..=n.saturating_sub(HOPS_AFTER) / HOP_LEN)
                .rev()
                .map(|k| n - k * HOP_LEN)
                .find(|&h| h >= *hops_from && at(h + 2) == Some(e.pool))
                .ok_or(Undecoded::Layout)?;
            *hops_from = h + HOP_LEN;
            Ok(Pair {
                base: need(h)?,
                quote: need(h + 1)?,
                user_base: named(e.user_base_token_account),
                user_quote: named(e.user_quote_token_account),
            })
        }
        Some(Layout::Liquidity) | None => Err(Undecoded::Layout),
    }
}

/// **A swap's leg**, from its `BuyEvent` or `SellEvent` logged at
/// `event`. The leg is the call's; a hop of `multi_hop_swap` is its
/// event's, where it ran among the route's calls (the hop of a launch
/// curve before it is the curve program's call).
fn swap(
    (call, event): (CallAt, CallAt),
    cx: &Cx<'_>,
    layout: Option<Layout>,
    e: &SwapEvent,
    hops_from: &mut usize,
    out: &mut Records,
) -> Result<(), Undecoded> {
    let pair = pair(cx, call, layout, e, hops_from)?;
    let (creator, cashback) = (e.creator_fee(), e.cashback());
    // The protocol's, the coin creator's and the cashback, on top of a buy
    // and out of a sale.
    let beside = e
        .protocol_fee
        .checked_add(creator)
        .and_then(|f| f.checked_add(cashback))
        .ok_or(Undecoded::Layout)?;
    let quote_atoms = if e.is_buy {
        e.quote_with_lp_fee
            .checked_add(beside)
            .ok_or(Undecoded::Layout)?
    } else {
        e.quote_with_lp_fee
            .checked_sub(beside)
            .ok_or(Undecoded::Unbalanced)?
    };
    let base = Side {
        mint: pair.base,
        atoms: e.base_amount,
        decimals: decimals(cx, &pair.base),
        account: pair.user_base,
    };
    let quote = Side {
        mint: pair.quote,
        atoms: quote_atoms,
        decimals: decimals(cx, &pair.quote),
        account: pair.user_quote,
    };
    let (input, output) = if e.is_buy {
        (quote, base)
    } else {
        (base, quote)
    };
    let at = if layout == Some(Layout::Hops) {
        event
    } else {
        call
    };
    out.leg(Leg {
        at,
        program: PROGRAM,
        pool: Some(e.pool),
        base: Some(pair.base),
        trader: e.user,
        input,
        output,
        fees: fees(pair.quote, e),
        reserves_after: None,
    });
    Ok(())
}

/// A swap's fees, in the quote: the liquidity providers', the
/// protocol's (its buyback share in it), the coin creator's, and the
/// cashback where the coin pays one.
fn fees(quote: Address, e: &SwapEvent) -> FeeList {
    let mut list = FeeList::new();
    let creator = e.creator.and_then(|(who, _, _)| named(who));
    let cashback = Some(e.cashback())
        .filter(|atoms| *atoms > 0)
        .map(|atoms| (FeeKind::Other, atoms, Some(e.user)));
    for (kind, atoms, recipient) in [
        (FeeKind::Lp, e.lp_fee, None),
        (
            FeeKind::Protocol,
            e.protocol_fee,
            named(e.protocol_fee_recipient),
        ),
        (FeeKind::Creator, e.creator_fee(), creator),
    ]
    .into_iter()
    .chain(cashback)
    {
        // Four fit: a list holds four.
        let _ = list.push(Fee {
            kind,
            mint: quote,
            atoms,
            recipient,
        });
    }
    list
}

/// **A pool created**: what its creator put in of each mint, and the
/// shares it was given.
fn create_pool(
    call: CallAt,
    cx: &Cx<'_>,
    layout: Option<Layout>,
    e: &CreatePoolEvent,
    out: &mut Records,
) -> Result<(), Undecoded> {
    let at = |i: usize| account(cx, call, i);
    if layout != Some(Layout::Liquidity)
        || at(0) != Some(e.pool)
        || at(2) != Some(e.creator)
        || at(3) != Some(e.base_mint)
        || at(4) != Some(e.quote_mint)
        || at(5) != Some(e.lp_mint)
    {
        return Err(Undecoded::Layout);
    }
    out.liquidity(Liquidity {
        at: call,
        program: PROGRAM,
        change: Change::Open,
        pool: e.pool,
        owner: e.creator,
        sides: [
            Some(Side {
                mint: e.base_mint,
                atoms: e.base_amount_in,
                decimals: Some(e.base_mint_decimals),
                account: named(e.user_base_token_account),
            }),
            Some(Side {
                mint: e.quote_mint,
                atoms: e.quote_amount_in,
                decimals: Some(e.quote_mint_decimals),
                account: named(e.user_quote_token_account),
            }),
        ],
        lp: Some(Side {
            mint: e.lp_mint,
            atoms: e.lp_token_amount_out,
            decimals: decimals(cx, &e.lp_mint),
            account: at(8),
        }),
    });
    Ok(())
}

/// **Liquidity put in or taken out**: what moved of each of the pool's
/// mints, and the shares minted or burnt.
fn liquidity(
    call: CallAt,
    cx: &Cx<'_>,
    layout: Option<Layout>,
    e: &LiquidityEvent,
    out: &mut Records,
) -> Result<(), Undecoded> {
    let at = |i: usize| account(cx, call, i);
    if layout != Some(Layout::Liquidity) || at(0) != Some(e.pool) || at(2) != Some(e.user) {
        return Err(Undecoded::Layout);
    }
    let need = |i: usize| at(i).ok_or(Undecoded::Layout);
    let (base, quote, lp) = (need(3)?, need(4)?, need(5)?);
    let side = |mint: Address, atoms: u64, account: Address| Side {
        mint,
        atoms,
        decimals: decimals(cx, &mint),
        account: named(account),
    };
    out.liquidity(Liquidity {
        at: call,
        program: PROGRAM,
        change: e.change,
        pool: e.pool,
        owner: e.user,
        sides: [
            Some(side(base, e.base_amount, e.user_base_token_account)),
            Some(side(quote, e.quote_amount, e.user_quote_token_account)),
        ],
        lp: Some(side(lp, e.lp_token_amount, e.user_pool_token_account)),
    });
    Ok(())
}
