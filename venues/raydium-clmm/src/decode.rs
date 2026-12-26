//! **Raydium CLMM's calls, read back from a transaction** ([`DECODER`],
//! the module's face for `dad-decode`).
//!
//! The program states what a swap did in an event it logs as a line of its
//! own (`Program data:`, [`SwapEvent`]), one a pool it swapped on, and what
//! a position's liquidity did in others ([`PositionOpened`],
//! [`LiquidityAdded`], [`LiquidityRemoved`], and [`LiquidityChange`], which
//! names the pool). The decoder reads:
//!
//! - a swap (`swap`, `swap_v2`): a [`Leg`] of the instruction's payer on
//!   the pool, from its event;
//! - a swap through several pools (`swap_router_base_in`): a [`Leg`] on
//!   each, from its events in turn;
//! - a position opened with liquidity (`open_position`,
//!   `open_position_v2`, `open_position_with_token22_nft`) and liquidity
//!   put into a position (`increase_liquidity`, `increase_liquidity_v2`):
//!   a [`Liquidity`] the payer put into the pool, from its event;
//! - liquidity taken out of a position (`decrease_liquidity`,
//!   `decrease_liquidity_v2`): a [`Liquidity`] taken out of the pool by the
//!   position's owner, from its event. A position is no share of a mint:
//!   no record says an `lp`.
//!
//! An event names its pool and, of a swap, the trader, the trader's two
//! accounts and the way it went: each is held to the instruction's
//! accounts at the places its layout gives them ([`Layout`]); an event that
//! names another pool, trader or account, a call that logged none of its
//! events or more, and an event whose bytes do not read, are
//! [`Undecoded::Layout`], with nothing of the call kept. Events are read
//! from the call's own lines, so another program's of the same first bytes
//! is never this one's. A swap's event is also held to the two transfers
//! under its call: what left the payer's account is the event's input with
//! what its mint withheld, what the output's vault sent its output with
//! what its mint withheld, and nothing else moved, else
//! [`Undecoded::Unbalanced`].
//!
//! Where the lines of a call are not all there (a transaction without
//! logs, or whose logs were cut short), a swap (`swap`, `swap_v2`) is read
//! from those two transfers: what left the payer, what the
//! vault sent less what the output's mint withheld in the payer's account
//! as the balances say, and no fee, which no transfer says. A route of the
//! program's own and a position's liquidity are then [`Undecoded::Needs`]
//! of the logs. The decoder needs the token balances ([`Decode::needs`]):
//! `swap` names its vaults and not their mints.
//!
//! Not read: a pool created (it holds no liquidity until a position is
//! opened), the collections of the protocol's, the fund's and the
//! creator's fees and of the rewards, a position closed, the limit orders,
//! and every instruction that sets up an account. They are no swap, and
//! the tokens they move are a position's or the protocol's, never a trade.
//!
//! **A swap's two sides** are what left the trader's account and what
//! reached it. The event states what the input's vault received and what
//! the trader received, and what each mint withheld of its transfer: the
//! trader paid what the vault received and what the input's mint withheld,
//! and got what the event states (the vault sent that and what the
//! output's mint withheld). Its fee is the trade fee, in the mint the pool
//! takes it in: the input's, or of a pool that takes it in one of its two
//! mints whichever way it swaps, the output's. The fee stays in its vault,
//! the liquidity providers' part in the pool's fee growth and the
//! protocol's and the fund's owed out of it until each is collected. A
//! pool prices neither of its two mints over the other: a leg names no
//! base. A pool of concentrated liquidity has no reserves a next swap is
//! priced on but its price and its liquidity at that price: a leg says
//! none.
//!
//! **The mints** of `swap`, whose accounts name none, are those of the
//! pool's vaults as the token balances list them; `swap_v2` and
//! `swap_router_base_in` name theirs, and each is held to its vault's
//! balance where the transaction lists one.
//!
//! The bytes are read as the program writes them, little-endian, field by
//! field; an event the program has since made longer reads the same. The
//! programs built from this one before a [`SwapEvent`] stated its fees
//! write one that ends at its tick: it reads, with no fee said. One cut
//! anywhere else does not.
//!
//! **A program built from this one** can have swaps of its own, of the
//! accounts of `swap_v2`: its [`Decoder`] is told their first bytes
//! ([`Decoder::with_swaps`]).

use dad_decode::walk::{NATIVE_DECIMALS, NATIVE_MINT, TOKEN_2022_PROGRAM};
use dad_decode::{
    Address, CallAt, Change, Cx, Decode, Fee, FeeKind, FeeList, Identity, Kind, Leg, Liquidity,
    Move, Needs, Records, Side, Transfer, Undecoded,
};

use crate::program::{instruction, PROGRAM};

/// **The decoder of concentrated pools of this program's layout**: what
/// a registry is handed. A program built from this one's source has one
/// of its own, under its own identity.
pub struct Decoder {
    identity: &'static Identity,
    /// The program its calls are of: the identity's first.
    program: Address,
    /// The first bytes of its own swaps, of the accounts of `swap_v2`.
    swaps: &'static [[u8; 8]],
}

impl Decoder {
    /// The decoder of the program `identity` names first.
    pub const fn new(identity: &'static Identity) -> Decoder {
        Decoder {
            identity,
            program: identity.programs[0],
            swaps: &[],
        }
    }

    /// The same, which reads as `swap_v2` the instructions that begin with
    /// `swaps`: those a program built from this one added.
    pub const fn with_swaps(self, swaps: &'static [[u8; 8]]) -> Decoder {
        Decoder { swaps, ..self }
    }

    /// The layout of an instruction of its program.
    fn layout(&self, data: &[u8]) -> Option<Layout> {
        let own = |disc: &[u8; 8]| data.starts_with(disc);
        match self.swaps.iter().any(own) {
            true => Some(Layout::Swap { v2: true }),
            false => Layout::of(data),
        }
    }
}

/// The decoder's one value.
pub static DECODER: Decoder = Decoder::new(&IDENTITY);

/// The module's own names and program ([`crate::MODULE`]'s `Info`). A
/// pool is its vaults' authority: no account of the program's is the same
/// for every pool.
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
/// (`sha256("global:<name>")`), and of an event's line
/// (`sha256("event:<Name>")`).
pub mod discriminator {
    /// `swap_router_base_in`: one swap through several pools.
    pub const SWAP_ROUTER_BASE_IN: [u8; 8] = [69, 125, 115, 218, 245, 186, 242, 196];
    /// A position opened, with the liquidity put into it.
    pub const OPEN_POSITION: [u8; 8] = [135, 128, 47, 77, 15, 152, 240, 49];
    pub const OPEN_POSITION_V2: [u8; 8] = [77, 184, 74, 214, 112, 86, 241, 199];
    pub const OPEN_POSITION_WITH_TOKEN22_NFT: [u8; 8] = [77, 255, 174, 82, 125, 29, 201, 46];
    /// Liquidity put into a position, and taken out.
    pub const INCREASE_LIQUIDITY: [u8; 8] = [46, 156, 243, 118, 13, 205, 251, 178];
    pub const INCREASE_LIQUIDITY_V2: [u8; 8] = [133, 29, 89, 223, 69, 238, 176, 10];
    pub const DECREASE_LIQUIDITY: [u8; 8] = [160, 38, 208, 111, 104, 91, 44, 1];
    pub const DECREASE_LIQUIDITY_V2: [u8; 8] = [58, 127, 188, 62, 79, 82, 196, 96];
    /// The events: a swap, a position opened, liquidity put in and taken
    /// out, and the pool's liquidity changed by either.
    pub const SWAP_EVENT: [u8; 8] = [64, 198, 205, 232, 38, 8, 113, 226];
    pub const CREATE_PERSONAL_POSITION_EVENT: [u8; 8] = [100, 30, 87, 249, 196, 223, 154, 206];
    pub const INCREASE_LIQUIDITY_EVENT: [u8; 8] = [49, 79, 105, 212, 32, 34, 30, 84];
    pub const DECREASE_LIQUIDITY_EVENT: [u8; 8] = [58, 222, 86, 58, 68, 50, 85, 56];
    pub const LIQUIDITY_CHANGE_EVENT: [u8; 8] = [126, 240, 175, 206, 158, 88, 153, 107];
}

use discriminator as d;

/// **Where an instruction names what its events do not.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// `swap`: `[payer, config, pool, the payer's account of the input, of
    /// the output, the input's vault, the output's, the observation
    /// account, the token program, …]`. `swap_v2` (`v2`) then names the
    /// Token-2022 program, the memo program, the input's mint and the
    /// output's.
    Swap { v2: bool },
    /// `swap_router_base_in`: `[payer, its account of the input, the
    /// input's mint, two token programs, the memo program]`, then of each
    /// pool in turn `[config, pool, the payer's account of its output, its
    /// vault of the input, of the output, the output's mint, the
    /// observation account, …]`.
    Router,
    /// A position opened: `open_position` (`[payer, the position's owner,
    /// its mint, its account, its metadata, pool, …, the payer's account of
    /// token 0 at 10, of token 1, token 0's vault, token 1's, …]`, and
    /// `open_position_v2`, which names the vaults' mints at 20 and 21), and
    /// `open_position_with_token22_nft` (no metadata: the pool at 4, the
    /// payer's accounts at 9 and 10, the vaults at 11 and 12, their mints at
    /// 18 and 19).
    Open { pool: usize, mints: Option<usize> },
    /// Liquidity put in: `[the position's owner, its account, pool, …,
    /// the owner's account of token 0 at 7, of token 1, token 0's vault,
    /// token 1's, the token program]`; `v2` then names the Token-2022
    /// program and the vaults' mints.
    Increase { v2: bool },
    /// Liquidity taken out: `[the position's owner, its account, the
    /// position, pool, …, token 0's vault at 5, token 1's, …, the owner's
    /// account of token 0 at 9, of token 1, the token program]`; `v2` then
    /// names the Token-2022 program, the memo program and the vaults' mints.
    Decrease { v2: bool },
}

impl Layout {
    /// The layout of an instruction, by its first eight bytes.
    pub fn of(data: &[u8]) -> Option<Layout> {
        let disc: [u8; 8] = data.get(..8)?.try_into().ok()?;
        Some(match disc {
            instruction::SWAP => Layout::Swap { v2: false },
            instruction::SWAP_V2 => Layout::Swap { v2: true },
            d::SWAP_ROUTER_BASE_IN => Layout::Router,
            d::OPEN_POSITION => Layout::Open {
                pool: 5,
                mints: None,
            },
            d::OPEN_POSITION_V2 => Layout::Open {
                pool: 5,
                mints: Some(20),
            },
            d::OPEN_POSITION_WITH_TOKEN22_NFT => Layout::Open {
                pool: 4,
                mints: Some(18),
            },
            d::INCREASE_LIQUIDITY => Layout::Increase { v2: false },
            d::INCREASE_LIQUIDITY_V2 => Layout::Increase { v2: true },
            d::DECREASE_LIQUIDITY => Layout::Decrease { v2: false },
            d::DECREASE_LIQUIDITY_V2 => Layout::Decrease { v2: true },
            _ => return None,
        })
    }
}

impl Decode for Decoder {
    fn identity(&self) -> &'static Identity {
        self.identity
    }

    /// The token balances: `swap` names its vaults and not their mints,
    /// and without its lines only the balances say what a Token-2022 mint
    /// withheld of its output.
    fn needs(&self) -> Needs {
        Needs::TOKENS
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        match cx.data(call).and_then(|data| self.layout(data)) {
            None => Ok(()),
            Some(Layout::Swap { v2 }) => swap(self.program, call, cx, v2, out),
            Some(Layout::Router) => router(self.program, call, cx, out),
            Some(Layout::Open { pool, mints }) => open(self.program, call, cx, pool, mints, out),
            Some(Layout::Increase { v2 }) => increase(self.program, call, cx, v2, out),
            Some(Layout::Decrease { v2 }) => decrease(self.program, call, cx, v2, out),
        }
    }
}

/// **An event the program logged**, of those the decoder reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Swap(SwapEvent),
    Opened(PositionOpened),
    Added(LiquidityAdded),
    Removed(LiquidityRemoved),
    Change(LiquidityChange),
}

impl Event {
    /// **A `Program data:` payload** (as [`Cx::log_data`] gives it, its
    /// discriminator first): `None` for one of no discriminator the
    /// decoder reads, [`Undecoded::Layout`] for one whose bytes do not.
    pub fn read(payload: &[u8]) -> Option<Result<Event, Undecoded>> {
        let disc: [u8; 8] = payload.get(..8)?.try_into().ok()?;
        let p = &payload[8..];
        let event = match disc {
            d::SWAP_EVENT => SwapEvent::read(p).map(Event::Swap),
            d::CREATE_PERSONAL_POSITION_EVENT => PositionOpened::read(p).map(Event::Opened),
            d::INCREASE_LIQUIDITY_EVENT => LiquidityAdded::read(p).map(Event::Added),
            d::DECREASE_LIQUIDITY_EVENT => LiquidityRemoved::read(p).map(Event::Removed),
            d::LIQUIDITY_CHANGE_EVENT => LiquidityChange::read(p).map(Event::Change),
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

    fn u64(&mut self) -> Option<u64> {
        self.bytes(8)
            .and_then(|b| b.try_into().ok())
            .map(u64::from_le_bytes)
    }

    fn u128(&mut self) -> Option<u128> {
        self.bytes(16)
            .and_then(|b| b.try_into().ok())
            .map(u128::from_le_bytes)
    }

    fn i32(&mut self) -> Option<i32> {
        self.bytes(4)
            .and_then(|b| b.try_into().ok())
            .map(i32::from_le_bytes)
    }

    fn key(&mut self) -> Option<Address> {
        self.bytes(32).and_then(|b| Address::try_from(b).ok())
    }

    /// A `bool` as the program writes one: 0 or 1, nothing else.
    fn flag(&mut self) -> Option<bool> {
        match self.bytes(1)?[0] {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }
}

/// **A `SwapEvent`**: the pool, the trader and its two accounts, what
/// moved of each of the pool's mints and what each mint withheld, the way,
/// the pool's price, liquidity and tick after it, and the trade fee in
/// each mint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwapEvent {
    pub pool: Address,
    pub sender: Address,
    /// The trader's accounts of token 0 and of token 1.
    pub token_account_0: Address,
    pub token_account_1: Address,
    /// Of the input, what its vault received; of the output, what reached
    /// the trader.
    pub amount_0: u64,
    pub transfer_fee_0: u64,
    pub amount_1: u64,
    pub transfer_fee_1: u64,
    /// `true` where token 0 went in and token 1 came out.
    pub zero_for_one: bool,
    pub sqrt_price_x64: u128,
    pub liquidity: u128,
    pub tick: i32,
    /// The trade fee in atoms of token 0 and of token 1: one of the two is
    /// none, the other in the mint the pool takes it in. `None` where the
    /// event does not state it, as those of the programs built from this
    /// one before it did.
    pub fees: Option<[u64; 2]>,
}

impl SwapEvent {
    /// The event's payload past its discriminator; `None` where it ends
    /// before its tick, or between its tick and the end of its fees, or its
    /// way is neither 0 nor 1.
    pub fn read(p: &[u8]) -> Option<SwapEvent> {
        let mut f = Fields { p, at: 0 };
        Some(SwapEvent {
            pool: f.key()?,
            sender: f.key()?,
            token_account_0: f.key()?,
            token_account_1: f.key()?,
            amount_0: f.u64()?,
            transfer_fee_0: f.u64()?,
            amount_1: f.u64()?,
            transfer_fee_1: f.u64()?,
            zero_for_one: f.flag()?,
            sqrt_price_x64: f.u128()?,
            liquidity: f.u128()?,
            tick: f.i32()?,
            fees: match f.at == p.len() {
                true => None,
                false => Some([f.u64()?, f.u64()?]),
            },
        })
    }

    /// What left the trader: what the input's vault received and what its
    /// mint withheld of the transfer.
    pub fn paid(&self) -> Option<u64> {
        let (amount, fee) = if self.zero_for_one {
            (self.amount_0, self.transfer_fee_0)
        } else {
            (self.amount_1, self.transfer_fee_1)
        };
        amount.checked_add(fee)
    }

    /// What reached the trader, as the event states it.
    pub fn got(&self) -> u64 {
        if self.zero_for_one {
            self.amount_1
        } else {
            self.amount_0
        }
    }

    /// The trader's accounts of the input and of the output.
    pub fn accounts(&self) -> [Address; 2] {
        if self.zero_for_one {
            [self.token_account_0, self.token_account_1]
        } else {
            [self.token_account_1, self.token_account_0]
        }
    }
}

/// **A `CreatePersonalPositionEvent`**: the pool, who paid for the
/// position and who holds it, its range and liquidity, and what moved of
/// each of the pool's mints into its vaults and what each mint withheld.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PositionOpened {
    pub pool: Address,
    pub minter: Address,
    pub owner: Address,
    pub tick_lower: i32,
    pub tick_upper: i32,
    pub liquidity: u128,
    pub amount_0: u64,
    pub amount_1: u64,
    pub transfer_fee_0: u64,
    pub transfer_fee_1: u64,
}

impl PositionOpened {
    /// The event's payload past its discriminator; `None` where it ends
    /// before its last field.
    pub fn read(p: &[u8]) -> Option<PositionOpened> {
        let mut f = Fields { p, at: 0 };
        Some(PositionOpened {
            pool: f.key()?,
            minter: f.key()?,
            owner: f.key()?,
            tick_lower: f.i32()?,
            tick_upper: f.i32()?,
            liquidity: f.u128()?,
            amount_0: f.u64()?,
            amount_1: f.u64()?,
            transfer_fee_0: f.u64()?,
            transfer_fee_1: f.u64()?,
        })
    }
}

/// **An `IncreaseLiquidityEvent`**: the position's mint, the liquidity it
/// gained, and what moved of each of the pool's mints into its vaults and
/// what each mint withheld.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiquidityAdded {
    pub position_mint: Address,
    pub liquidity: u128,
    pub amount_0: u64,
    pub amount_1: u64,
    pub transfer_fee_0: u64,
    pub transfer_fee_1: u64,
}

impl LiquidityAdded {
    /// The event's payload past its discriminator; `None` where it ends
    /// before its last field.
    pub fn read(p: &[u8]) -> Option<LiquidityAdded> {
        let mut f = Fields { p, at: 0 };
        Some(LiquidityAdded {
            position_mint: f.key()?,
            liquidity: f.u128()?,
            amount_0: f.u64()?,
            amount_1: f.u64()?,
            transfer_fee_0: f.u64()?,
            transfer_fee_1: f.u64()?,
        })
    }
}

/// **A `DecreaseLiquidityEvent`**: the position's mint, the liquidity it
/// lost, what of each of the pool's mints that liquidity was and what the
/// position had earned of each, the rewards it was paid, and what each
/// mint withheld of the vaults' transfers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiquidityRemoved {
    pub position_mint: Address,
    pub liquidity: u128,
    pub amount_0: u64,
    pub amount_1: u64,
    pub fee_0: u64,
    pub fee_1: u64,
    pub rewards: [u64; 3],
    pub transfer_fee_0: u64,
    pub transfer_fee_1: u64,
}

impl LiquidityRemoved {
    /// The event's payload past its discriminator; `None` where it ends
    /// before its last field.
    pub fn read(p: &[u8]) -> Option<LiquidityRemoved> {
        let mut f = Fields { p, at: 0 };
        Some(LiquidityRemoved {
            position_mint: f.key()?,
            liquidity: f.u128()?,
            amount_0: f.u64()?,
            amount_1: f.u64()?,
            fee_0: f.u64()?,
            fee_1: f.u64()?,
            rewards: [f.u64()?, f.u64()?, f.u64()?],
            transfer_fee_0: f.u64()?,
            transfer_fee_1: f.u64()?,
        })
    }

    /// What of token 0 and of token 1 reached the owner: what the vaults
    /// sent of the liquidity and of the position's earnings, less what each
    /// mint withheld.
    pub fn got(&self) -> Option<[u64; 2]> {
        Some([
            self.amount_0
                .checked_add(self.fee_0)?
                .checked_sub(self.transfer_fee_0)?,
            self.amount_1
                .checked_add(self.fee_1)?
                .checked_sub(self.transfer_fee_1)?,
        ])
    }
}

/// **A `LiquidityChangeEvent`**: the pool whose liquidity changed, its
/// tick, the position's range, and the pool's liquidity before and after.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiquidityChange {
    pub pool: Address,
    pub tick: i32,
    pub tick_lower: i32,
    pub tick_upper: i32,
    pub liquidity_before: u128,
    pub liquidity_after: u128,
}

impl LiquidityChange {
    /// The event's payload past its discriminator; `None` where it ends
    /// before its last field.
    pub fn read(p: &[u8]) -> Option<LiquidityChange> {
        let mut f = Fields { p, at: 0 };
        Some(LiquidityChange {
            pool: f.key()?,
            tick: f.i32()?,
            tick_lower: f.i32()?,
            tick_upper: f.i32()?,
            liquidity_before: f.u128()?,
            liquidity_after: f.u128()?,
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

/// **The mint of a vault's side**: the one the instruction names at
/// `named`, held to the vault's balance at `vault` where the transaction
/// lists one; where it names none, the vault's. `Layout` where the two
/// disagree, `Needs` of the token balances where neither says.
fn mint(
    cx: &Cx<'_>,
    call: CallAt,
    named: Option<usize>,
    vault: usize,
) -> Result<Address, Undecoded> {
    let held = cx
        .call(call)
        .and_then(|c| c.accounts.get(vault))
        .and_then(|&k| cx.balance(k))
        .map(|b| b.mint);
    match named {
        Some(i) => {
            let m = need(cx, call, i)?;
            match held {
                Some(h) if h != m => Err(Undecoded::Layout),
                _ => Ok(m),
            }
        }
        None => held.ok_or(Undecoded::Needs(Needs::TOKENS)),
    }
}

/// **The events `call` logged** of those the decoder reads, into `found`
/// in order: `Needs` of the logs where its lines are not all there,
/// `Layout` where one does not read or there are more than `found` holds.
/// How many it logged.
fn events_of(cx: &Cx<'_>, call: CallAt, found: &mut [Option<Event>]) -> Result<usize, Undecoded> {
    let Some(payloads) = cx.log_data(call) else {
        // Its lines are there, and one of its payloads does not read.
        if cx.logs(call).is_some() {
            return Err(Undecoded::Layout);
        }
        return Err(Undecoded::Needs(Needs::LOGS));
    };
    let mut n = 0;
    for p in payloads {
        match Event::read(p.bytes) {
            None => {}
            Some(Err(why)) => return Err(why),
            Some(Ok(e)) => {
                *found.get_mut(n).ok_or(Undecoded::Layout)? = Some(e);
                n += 1;
            }
        }
    }
    Ok(n)
}

/// **A swap's leg** on `e.pool`: its input of `mint_in`, its output of
/// `mint_out` (token 0's first where `e.zero_for_one`).
fn leg(
    program: Address,
    cx: &Cx<'_>,
    call: CallAt,
    e: &SwapEvent,
    [mint_in, mint_out]: [Address; 2],
    out: &mut Records,
) -> Result<(), Undecoded> {
    let [account_in, account_out] = e.accounts();
    let input = Side {
        mint: mint_in,
        atoms: e.paid().ok_or(Undecoded::Layout)?,
        decimals: decimals(cx, &mint_in),
        account: Some(account_in),
    };
    let output = Side {
        mint: mint_out,
        atoms: e.got(),
        decimals: decimals(cx, &mint_out),
        account: Some(account_out),
    };
    let [mint_0, mint_1] = if e.zero_for_one {
        [mint_in, mint_out]
    } else {
        [mint_out, mint_in]
    };
    out.leg(Leg {
        at: call,
        program,
        pool: Some(e.pool),
        base: None,
        trader: e.sender,
        input,
        output,
        fees: fees(e, [mint_0, mint_1]),
        reserves_after: None,
    });
    Ok(())
}

/// A swap's fee: the trade fee, in the mint it was taken in; none where the
/// event states none.
fn fees(e: &SwapEvent, [mint_0, mint_1]: [Address; 2]) -> FeeList {
    let mut list = FeeList::new();
    let [fee_0, fee_1] = e.fees.unwrap_or_default();
    for (mint, atoms) in [(mint_0, fee_0), (mint_1, fee_1)] {
        if atoms > 0 {
            // Two fit: a list holds four.
            let _ = list.push(Fee {
                kind: FeeKind::Lp,
                mint,
                atoms,
                recipient: None,
            });
        }
    }
    list
}

/// **Where `swap` and `swap_v2` name what a leg reads**: the payer, the
/// pool, the payer's accounts of the input and of the output, the input's
/// vault and the output's; `swap_v2` then its input's mint and its
/// output's.
pub mod swap_at {
    pub const PAYER: usize = 0;
    pub const POOL: usize = 2;
    pub const INPUT_ACCOUNT: usize = 3;
    pub const OUTPUT_ACCOUNT: usize = 4;
    pub const INPUT_VAULT: usize = 5;
    pub const OUTPUT_VAULT: usize = 6;
    pub const INPUT_MINT: usize = 11;
    pub const OUTPUT_MINT: usize = 12;
}

/// **A swap's leg** (`swap`, `swap_v2`), from its one event, held to the
/// two transfers under its call ([`two_moves`]): what left the payer's
/// account is what the event says the vault received and the input's mint
/// withheld, what the output's vault sent what reached the payer and the
/// output's mint withheld, else `Unbalanced`. Where the call's lines are
/// not all there, from those two transfers alone ([`swap_moved`]).
fn swap(
    program: Address,
    call: CallAt,
    cx: &Cx<'_>,
    v2: bool,
    out: &mut Records,
) -> Result<(), Undecoded> {
    let mut found = [None; 1];
    match events_of(cx, call, &mut found) {
        Ok(1) => {}
        Ok(_) => return Err(Undecoded::Layout),
        Err(Undecoded::Needs(n)) if n.contains(Needs::LOGS) => {
            return swap_moved(program, call, cx, v2, out)
        }
        Err(why) => return Err(why),
    }
    let Some(Event::Swap(e)) = found[0] else {
        return Err(Undecoded::Layout);
    };
    let at = |i: usize| account(cx, call, i);
    if at(swap_at::PAYER) != Some(e.sender)
        || at(swap_at::POOL) != Some(e.pool)
        || [at(swap_at::INPUT_ACCOUNT), at(swap_at::OUTPUT_ACCOUNT)] != e.accounts().map(Some)
    {
        return Err(Undecoded::Layout);
    }
    let mints = swap_mints(cx, call, v2)?;
    let (paid, sent) = two_moves(cx, call, mints)?;
    let out_fee = if e.zero_for_one {
        e.transfer_fee_1
    } else {
        e.transfer_fee_0
    };
    if Some(paid.atoms) != e.paid() || Some(sent.atoms) != e.got().checked_add(out_fee) {
        return Err(Undecoded::Unbalanced);
    }
    leg(program, cx, call, &e, mints, out)
}

/// The input's mint and the output's of a swap: those `swap_v2` names,
/// held to its vaults' balances, or those of `swap`'s vaults.
fn swap_mints(cx: &Cx<'_>, call: CallAt, v2: bool) -> Result<[Address; 2], Undecoded> {
    let (named_in, named_out) = if v2 {
        (Some(swap_at::INPUT_MINT), Some(swap_at::OUTPUT_MINT))
    } else {
        (None, None)
    };
    Ok([
        mint(cx, call, named_in, swap_at::INPUT_VAULT)?,
        mint(cx, call, named_out, swap_at::OUTPUT_VAULT)?,
    ])
}

/// **The two transfers under a swap's call**: one from the payer's account
/// of the input into the input's vault, one from the output's vault into
/// the payer's account of the output. Anything else under the call is
/// `Unbalanced`, a transfer of a mint that is not its side's `Layout`.
fn two_moves<'a>(
    cx: &Cx<'a>,
    call: CallAt,
    [mint_in, mint_out]: [Address; 2],
) -> Result<(&'a Transfer, &'a Transfer), Undecoded> {
    let at = |i: usize| need(cx, call, i);
    let ends = |from: usize, to: usize| -> Result<(Address, Address), Undecoded> {
        Ok((at(from)?, at(to)?))
    };
    let into = ends(swap_at::INPUT_ACCOUNT, swap_at::INPUT_VAULT)?;
    let back = ends(swap_at::OUTPUT_VAULT, swap_at::OUTPUT_ACCOUNT)?;
    let tx = cx.tx();
    let key = |k: Option<u8>| k.and_then(|k| tx.key(k)).copied();
    let (mut paid, mut sent) = (None, None);
    for t in cx.transfers(call) {
        if !matches!(
            t.kind,
            Move::Transfer | Move::TransferChecked | Move::TransferCheckedWithFee
        ) {
            return Err(Undecoded::Unbalanced);
        }
        match (key(t.source), key(t.destination)) {
            (Some(from), Some(to)) if (from, to) == into && paid.is_none() => paid = Some(t),
            (Some(from), Some(to)) if (from, to) == back && sent.is_none() => sent = Some(t),
            _ => return Err(Undecoded::Unbalanced),
        }
    }
    let (Some(paid), Some(sent)) = (paid, sent) else {
        return Err(Undecoded::Unbalanced);
    };
    if paid.mint.is_some_and(|m| m != mint_in) || sent.mint.is_some_and(|m| m != mint_out) {
        return Err(Undecoded::Layout);
    }
    Ok((paid, sent))
}

/// **A swap's leg without its lines**, from the two transfers under its
/// call ([`two_moves`]): what left the payer's account, and what the
/// output's vault sent less what the output's mint withheld of it in the
/// payer's account ([`withheld`]). No fee, which no transfer says.
fn swap_moved(
    program: Address,
    call: CallAt,
    cx: &Cx<'_>,
    v2: bool,
    out: &mut Records,
) -> Result<(), Undecoded> {
    let mints = swap_mints(cx, call, v2)?;
    let (paid, sent) = two_moves(cx, call, mints)?;
    let got = sent
        .atoms
        .checked_sub(withheld(cx, sent)?)
        .ok_or(Undecoded::Unbalanced)?;
    let side = |mint: Address, atoms: u64, i: usize| Side {
        mint,
        atoms,
        decimals: decimals(cx, &mint),
        account: account(cx, call, i),
    };
    out.leg(Leg {
        at: call,
        program,
        pool: Some(need(cx, call, swap_at::POOL)?),
        base: None,
        trader: need(cx, call, swap_at::PAYER)?,
        input: side(mints[0], paid.atoms, swap_at::INPUT_ACCOUNT),
        output: side(mints[1], got, swap_at::OUTPUT_ACCOUNT),
        fees: FeeList::new(),
        reserves_after: None,
    });
    Ok(())
}

/// **What the mint withheld of the transfer `t` in the account it
/// reached**: none of the token program's, the fee of a move that states
/// one. Of Token-2022's, what it withheld there over the transaction is
/// what it moved into the account, less what it moved out and less what
/// the account's balance gained: none there is none of `t`, and where
/// some, all of it is `t`'s where `t` is the one move into the account.
/// An account no balance names, where the transaction lists them, held
/// nothing before or after (it was opened and closed there). `Needs` of
/// the balances where the transaction lists none (or an empty list),
/// of the logs where another move reached the account too;
/// `Unbalanced` where it is more than `t` moved, or less than nothing.
fn withheld(cx: &Cx<'_>, t: &Transfer) -> Result<u64, Undecoded> {
    if let Some(fee) = t.fee {
        return Ok(fee);
    }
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
    // An account no balance of a transaction that lists them names held
    // nothing before or after (the transaction opened and closed it): what
    // is left of what reached it is what the mint withheld. Without the
    // balances, none listed (a feed that carries none hands an empty list),
    // nothing says what it held.
    if b.is_none() && cx.tx().tokens.is_none_or(|t| t.is_empty()) {
        return Err(Undecoded::Needs(Needs::TOKENS));
    }
    if into != 1 {
        return Err(Undecoded::Needs(Needs::LOGS));
    }
    if all > t.atoms {
        return Err(Undecoded::Unbalanced);
    }
    Ok(all)
}

/// The accounts `swap_router_base_in` names before its pools, and how
/// many each pool names before its tick arrays.
const ROUTER_HEAD: usize = 6;
const ROUTER_HOP: usize = 7;
/// The most pools one route crosses here; a route of more is `Layout`.
const ROUTER_MOST: usize = 8;

/// **A route's legs** (`swap_router_base_in`), one a pool in the order it
/// swapped, each from its event. A pool's accounts are found as the next
/// whose pool is the event's: what names its tick arrays between two
/// pools has no fixed length.
fn router(program: Address, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
    let mut found = [None; ROUTER_MOST];
    let n = events_of(cx, call, &mut found)?;
    if n == 0 {
        return Err(Undecoded::Layout);
    }
    let len = cx.call(call).map_or(0, |c| c.accounts.len());
    let payer = need(cx, call, 0)?;
    // The input of the next pool: its mint and the payer's account of it.
    let mut input = (mint(cx, call, Some(2), usize::MAX)?, need(cx, call, 1)?);
    let mut from = ROUTER_HEAD;
    for e in found.iter().take(n) {
        let Some(Event::Swap(e)) = e else {
            return Err(Undecoded::Layout);
        };
        let hop = (from..len.saturating_sub(ROUTER_HOP - 1))
            .find(|&h| account(cx, call, h + 1) == Some(e.pool))
            .ok_or(Undecoded::Layout)?;
        let output_account = need(cx, call, hop + 2)?;
        if e.sender != payer || e.accounts() != [input.1, output_account] {
            return Err(Undecoded::Layout);
        }
        if mint(cx, call, None, hop + 3).is_ok_and(|m| m != input.0) {
            return Err(Undecoded::Layout);
        }
        let output = mint(cx, call, Some(hop + 5), hop + 4)?;
        leg(program, cx, call, e, [input.0, output], out)?;
        input = (output, output_account);
        from = hop + ROUTER_HOP;
    }
    Ok(())
}

/// **A position opened**: what its payer put into the pool of each of its
/// mints, as its event says (what the vaults received and what each mint
/// withheld).
fn open(
    program: Address,
    call: CallAt,
    cx: &Cx<'_>,
    pool_at: usize,
    mints: Option<usize>,
    out: &mut Records,
) -> Result<(), Undecoded> {
    let mut found = [None; 2];
    let n = events_of(cx, call, &mut found)?;
    let mut opened = None;
    for e in found.iter().take(n) {
        match e {
            Some(Event::Opened(o)) if opened.is_none() => opened = Some(*o),
            Some(Event::Change(c)) if Some(c.pool) == account(cx, call, pool_at) => {}
            _ => return Err(Undecoded::Layout),
        }
    }
    let e = opened.ok_or(Undecoded::Layout)?;
    // The payer's accounts and the vaults, after the pool and the
    // position's three accounts (and its metadata, before the pool).
    let accounts_at = pool_at + 5;
    if account(cx, call, pool_at) != Some(e.pool) || account(cx, call, 0) != Some(e.minter) {
        return Err(Undecoded::Layout);
    }
    let paid = [
        e.amount_0
            .checked_add(e.transfer_fee_0)
            .ok_or(Undecoded::Layout)?,
        e.amount_1
            .checked_add(e.transfer_fee_1)
            .ok_or(Undecoded::Layout)?,
    ];
    put(
        program,
        call,
        cx,
        (Change::Add, e.pool, e.minter),
        (accounts_at, accounts_at + 2, mints),
        paid,
        out,
    )
}

/// **Liquidity put into a position**: what its owner put in of each of the
/// pool's mints, as its event says, the pool the one the event of the
/// pool's liquidity names.
fn increase(
    program: Address,
    call: CallAt,
    cx: &Cx<'_>,
    v2: bool,
    out: &mut Records,
) -> Result<(), Undecoded> {
    let mut found = [None; 2];
    let n = events_of(cx, call, &mut found)?;
    let (mut added, mut changed) = (None, None);
    for e in found.iter().take(n) {
        match e {
            Some(Event::Added(a)) if added.is_none() => added = Some(*a),
            Some(Event::Change(c)) if changed.is_none() => changed = Some(*c),
            _ => return Err(Undecoded::Layout),
        }
    }
    let (Some(e), Some(c)) = (added, changed) else {
        return Err(Undecoded::Layout);
    };
    if account(cx, call, 2) != Some(c.pool) {
        return Err(Undecoded::Layout);
    }
    let owner = need(cx, call, 0)?;
    let paid = [
        e.amount_0
            .checked_add(e.transfer_fee_0)
            .ok_or(Undecoded::Layout)?,
        e.amount_1
            .checked_add(e.transfer_fee_1)
            .ok_or(Undecoded::Layout)?,
    ];
    put(
        program,
        call,
        cx,
        (Change::Add, c.pool, owner),
        (7, 9, v2.then_some(13)),
        paid,
        out,
    )
}

/// **Liquidity taken out of a position**: what reached its owner of each of
/// the pool's mints, as its event says (the liquidity and what the
/// position had earned), the pool the one the event of the pool's
/// liquidity names.
fn decrease(
    program: Address,
    call: CallAt,
    cx: &Cx<'_>,
    v2: bool,
    out: &mut Records,
) -> Result<(), Undecoded> {
    let mut found = [None; 2];
    let n = events_of(cx, call, &mut found)?;
    let (mut removed, mut changed) = (None, None);
    for e in found.iter().take(n) {
        match e {
            Some(Event::Removed(r)) if removed.is_none() => removed = Some(*r),
            Some(Event::Change(c)) if changed.is_none() => changed = Some(*c),
            _ => return Err(Undecoded::Layout),
        }
    }
    let (Some(e), Some(c)) = (removed, changed) else {
        return Err(Undecoded::Layout);
    };
    if account(cx, call, 3) != Some(c.pool) {
        return Err(Undecoded::Layout);
    }
    let owner = need(cx, call, 0)?;
    let got = e.got().ok_or(Undecoded::Unbalanced)?;
    put(
        program,
        call,
        cx,
        (Change::Remove, c.pool, owner),
        (9, 5, v2.then_some(14)),
        got,
        out,
    )
}

/// **The liquidity record** of `call`: `change` of `pool` by `owner`, its
/// two sides `moved` of token 0 and token 1, the owner's accounts of them
/// at `accounts` and the next place, the vaults at `vaults` and the next,
/// and where the instruction names the vaults' mints, at `mints` and the
/// next.
fn put(
    program: Address,
    call: CallAt,
    cx: &Cx<'_>,
    (change, pool, owner): (Change, Address, Address),
    (accounts, vaults, mints): (usize, usize, Option<usize>),
    moved: [u64; 2],
    out: &mut Records,
) -> Result<(), Undecoded> {
    let mint_0 = mint(cx, call, mints, vaults)?;
    let mint_1 = mint(cx, call, mints.map(|m| m + 1), vaults + 1)?;
    let side = |mint: Address, atoms: u64, i: usize| Side {
        mint,
        atoms,
        decimals: decimals(cx, &mint),
        account: account(cx, call, i),
    };
    out.liquidity(Liquidity {
        at: call,
        program,
        change,
        pool,
        owner,
        sides: [
            Some(side(mint_0, moved[0], accounts)),
            Some(side(mint_1, moved[1], accounts + 1)),
        ],
        lp: None,
    });
    Ok(())
}
