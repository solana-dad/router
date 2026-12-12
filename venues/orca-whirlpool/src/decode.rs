//! **Orca Whirlpool's calls, read back from a transaction** ([`DECODER`],
//! the module's face for `dad-decode`).
//!
//! The program states what a swap did in an event it logs as a line of
//! its own (`Program data:`, [`Traded`]), one a pool swapped on, and what
//! liquidity put in or taken out did in another ([`LiquidityEvent`]). The
//! decoder reads:
//!
//! - a swap (`swap`, `swap_v2`): a [`Leg`] of the instruction's token
//!   authority on the pool, from its event;
//! - a route through two pools (`two_hop_swap`, `two_hop_swap_v2`): a leg
//!   on each pool, from each pool's event, in the order they ran;
//! - liquidity put in (`increase_liquidity`, `increase_liquidity_v2`,
//!   `increase_liquidity_by_token_amounts_v2`) and taken out
//!   (`decrease_liquidity`, `decrease_liquidity_v2`): a [`Liquidity`] of the
//!   pool and the position's authority, from its event.
//!
//! An event names its pool, and a swap's the way it went: each is held to
//! the instruction's accounts and data, and an event that names another
//! pool or another way, a call that logged none of its events or more, and
//! an event whose bytes do not read, are [`Undecoded::Layout`], with
//! nothing of the call kept. The events are read from the call's own
//! lines, so another program's event of the same first bytes is never
//! this one's. Where the lines of a call are not all there (a transaction
//! without logs, or whose logs were cut short) a swap through one pool
//! (`swap`, `swap_v2`) is read from the two transfers under its call: what
//! left the trader's account of the input, what the output's vault sent
//! less what the output's mint withheld in the trader's account as the
//! balances say, and no fee, which no transfer says; where the coin
//! reached that account twice no line says what was withheld of each, and
//! the swap is [`Undecoded::Needs`] of the logs. A route through two pools
//! and liquidity are then [`Undecoded::Needs`] of the logs.
//!
//! The instructions of the token program alone (`swap`, `two_hop_swap`,
//! `increase_liquidity`, `decrease_liquidity`) name no mint: a side's mint
//! is the one the token balances of its pool's vault say. The decoder
//! needs the token balances ([`Decode::needs`]).
//!
//! Not read: a pool's creation (it puts nothing in), a position opened or
//! closed (nothing moves but its rent), the collections of a position's
//! fees and rewards and of the protocol's fees (their transfers out of a
//! vault are no trade), and `reposition_liquidity_v2`, which moves a
//! position's tokens both ways in one call: no record, as today's decoder
//! reads none of them either.
//!
//! **A swap's two sides** are what left the trader's account and what
//! reached it: the event's input, which the trader paid, the input's mint
//! withholding its part on the way into the vault; and the event's output,
//! which the vault sent, less what the output's mint withheld on the way
//! out. Its fees are the liquidity providers' and the protocol's, both of
//! the input, both staying in the input's vault (the protocol's until it
//! is collected). A pool prices neither of its two mints over the other: a
//! leg names no base. The program prices a swap on its liquidity and price,
//! not on what its vaults hold: a leg says no reserves after it.
//!
//! **A swap that moved nothing** (its input and its output both zero: a
//! swap through a range that holds no liquidity, which moves the price and
//! nothing else) is no trade and gives no leg.
//!
//! **The two pools of a route** are its event's in turn: the first event
//! names the first pool, the second the second. In `two_hop_swap` each
//! hop's two accounts are the trader's, and the coin between them passes
//! through the trader's account of it. In `two_hop_swap_v2` the first
//! pool's vault pays the second's directly: the first leg's output and the
//! second leg's input name no account of the trader.
//!
//! The bytes are read as the program writes them, little-endian, field by
//! field; an event the program has since made longer reads the same.

use dad_decode::walk::{NATIVE_DECIMALS, NATIVE_MINT, TOKEN_2022_PROGRAM};
use dad_decode::{
    Address, CallAt, Change, Cx, Decode, Fee, FeeKind, FeeList, Identity, Kind, Leg, Liquidity,
    Move, Needs, Records, Side, Transfer, Undecoded,
};

use crate::program::{instruction, PROGRAM, TRADED_EVENT};

/// **The decoder of Orca's whirlpools**: what a registry is handed.
pub struct OrcaWhirlpoolDecoder;

/// The decoder's one value.
pub static DECODER: OrcaWhirlpoolDecoder = OrcaWhirlpoolDecoder;

/// The module's own names and program ([`crate::INFO`]). A pool's vaults
/// are owned by the pool's own account, one address a pool: no address
/// of the program's never trades.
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
    /// `two_hop_swap`, `two_hop_swap_v2`: a route through two pools.
    pub const TWO_HOP_SWAP: [u8; 8] = [195, 96, 237, 108, 68, 162, 219, 230];
    pub const TWO_HOP_SWAP_V2: [u8; 8] = [186, 143, 209, 29, 254, 2, 194, 117];
    /// Liquidity put in: by its amount of liquidity, under the token
    /// program and under either, and by the amounts of its two tokens.
    pub const INCREASE_LIQUIDITY: [u8; 8] = [46, 156, 243, 118, 13, 205, 251, 178];
    pub const INCREASE_LIQUIDITY_V2: [u8; 8] = [133, 29, 89, 223, 69, 238, 176, 10];
    pub const INCREASE_LIQUIDITY_BY_TOKEN_AMOUNTS_V2: [u8; 8] =
        [239, 251, 9, 124, 210, 198, 53, 43];
    /// Liquidity taken out.
    pub const DECREASE_LIQUIDITY: [u8; 8] = [160, 38, 208, 111, 104, 91, 44, 1];
    pub const DECREASE_LIQUIDITY_V2: [u8; 8] = [58, 127, 188, 62, 79, 82, 196, 96];
    /// `LiquidityIncreased`, `LiquidityDecreased`: what the two liquidity
    /// instructions log.
    pub const LIQUIDITY_INCREASED_EVENT: [u8; 8] = [30, 7, 144, 181, 102, 254, 155, 161];
    pub const LIQUIDITY_DECREASED_EVENT: [u8; 8] = [166, 1, 36, 71, 112, 202, 181, 171];
}

use discriminator as d;

/// **Where an instruction names what its events do not.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// `swap`: `[token program, trader, pool, the trader's account of
    /// mint A, A's vault, the trader's account of mint B, B's vault, three
    /// tick arrays, the oracle]`; `a_to_b` at byte 41 of its data.
    Swap,
    /// `swap_v2`: `[A's token program, B's, the memo program, trader,
    /// pool, mint A, mint B, the trader's account of A, A's vault, the
    /// trader's account of B, B's vault, …]`; `a_to_b` at byte 41.
    SwapV2,
    /// `two_hop_swap`: `[token program, trader, pool one, pool two, then
    /// for pool one and for pool two in turn the trader's account of its
    /// mint A, A's vault, the trader's account of its mint B, B's vault,
    /// …]`; each pool's `a_to_b` at bytes 25 and 26.
    TwoHop,
    /// `two_hop_swap_v2`: `[pool one, pool two, the input's mint, the
    /// coin between, the output's mint, three token programs, the
    /// trader's account of the input, pool one's vault of the input, its
    /// vault of the coin between, pool two's, pool two's vault of the
    /// output, the trader's account of the output, trader, …]`; each
    /// pool's `a_to_b` at bytes 25 and 26.
    TwoHopV2,
    /// Liquidity of the token program alone: `[pool, token program, the
    /// position's authority, the position, its token account, the
    /// authority's account of mint A, of mint B, A's vault, B's vault, …]`.
    Liquidity(Change),
    /// Liquidity under either token program: `[pool, A's token program,
    /// B's, the memo program, the position's authority, the position, its
    /// token account, mint A, mint B, the authority's account of A, of B,
    /// A's vault, B's vault, …]`.
    LiquidityV2(Change),
}

impl Layout {
    /// The layout of an instruction, by its first eight bytes.
    pub fn of(data: &[u8]) -> Option<Layout> {
        let disc: [u8; 8] = data.get(..8)?.try_into().ok()?;
        Some(match disc {
            instruction::SWAP => Layout::Swap,
            instruction::SWAP_V2 => Layout::SwapV2,
            d::TWO_HOP_SWAP => Layout::TwoHop,
            d::TWO_HOP_SWAP_V2 => Layout::TwoHopV2,
            d::INCREASE_LIQUIDITY => Layout::Liquidity(Change::Add),
            d::DECREASE_LIQUIDITY => Layout::Liquidity(Change::Remove),
            d::INCREASE_LIQUIDITY_V2 | d::INCREASE_LIQUIDITY_BY_TOKEN_AMOUNTS_V2 => {
                Layout::LiquidityV2(Change::Add)
            }
            d::DECREASE_LIQUIDITY_V2 => Layout::LiquidityV2(Change::Remove),
            _ => return None,
        })
    }

    /// Whether the instruction is a swap, through one pool or two.
    pub fn is_swap(self) -> bool {
        matches!(
            self,
            Layout::Swap | Layout::SwapV2 | Layout::TwoHop | Layout::TwoHopV2
        )
    }
}

impl Decode for OrcaWhirlpoolDecoder {
    fn identity(&self) -> &'static Identity {
        &IDENTITY
    }

    /// The token balances: the token program's instructions name their
    /// vaults and not their mints, and a swap without its lines is read
    /// from its transfers, whose output only the balances say what a
    /// Token-2022 mint withheld of.
    fn needs(&self) -> Needs {
        Needs::TOKENS
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        match cx.data(call).and_then(Layout::of) {
            None => Ok(()),
            Some(layout @ (Layout::Swap | Layout::SwapV2)) => swap(call, cx, layout, out),
            Some(layout @ (Layout::TwoHop | Layout::TwoHopV2)) => two_hop(call, cx, layout, out),
            Some(Layout::Liquidity(change)) => liquidity(call, cx, false, change, out),
            Some(Layout::LiquidityV2(change)) => liquidity(call, cx, true, change, out),
        }
    }
}

/// **An event the program logged**, of those the decoder reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Traded(Traded),
    Liquidity(LiquidityEvent),
}

impl Event {
    /// **A `Program data:` payload** (as [`Cx::log_data`] gives it, its
    /// discriminator first): `None` for one of no discriminator the
    /// decoder reads, [`Undecoded::Layout`] for one whose bytes do not.
    pub fn read(payload: &[u8]) -> Option<Result<Event, Undecoded>> {
        let disc: [u8; 8] = payload.get(..8)?.try_into().ok()?;
        let p = &payload[8..];
        let event = match disc {
            TRADED_EVENT => Traded::read(p).map(Event::Traded),
            d::LIQUIDITY_INCREASED_EVENT => {
                LiquidityEvent::read(p, Change::Add).map(Event::Liquidity)
            }
            d::LIQUIDITY_DECREASED_EVENT => {
                LiquidityEvent::read(p, Change::Remove).map(Event::Liquidity)
            }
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

/// **A `Traded` event**: the pool, the way, its price before and after
/// (Q64.64 square roots), what went in and what came out with what the
/// mints withheld of each, and the fees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Traded {
    pub pool: Address,
    /// Mint A in, mint B out.
    pub a_to_b: bool,
    pub pre_sqrt_price: u128,
    pub post_sqrt_price: u128,
    /// What the trader paid, the input's mint withholding
    /// [`Traded::input_transfer_fee`] of it on the way into the vault.
    pub input_amount: u64,
    /// What the vault sent, the output's mint withholding
    /// [`Traded::output_transfer_fee`] of it on the way to the trader.
    pub output_amount: u64,
    pub input_transfer_fee: u64,
    pub output_transfer_fee: u64,
    /// The liquidity providers' fee and the protocol's, of the input.
    pub lp_fee: u64,
    pub protocol_fee: u64,
}

impl Traded {
    /// The event's payload past its discriminator; `None` where it ends
    /// before its last field, or its way is neither 0 nor 1.
    pub fn read(p: &[u8]) -> Option<Traded> {
        let mut f = Fields { p, at: 0 };
        Some(Traded {
            pool: f.key()?,
            a_to_b: f.flag()?,
            pre_sqrt_price: f.u128()?,
            post_sqrt_price: f.u128()?,
            input_amount: f.u64()?,
            output_amount: f.u64()?,
            input_transfer_fee: f.u64()?,
            output_transfer_fee: f.u64()?,
            lp_fee: f.u64()?,
            protocol_fee: f.u64()?,
        })
    }

    /// What reached the trader: what the vault sent less what the mint
    /// withheld of it; `None` where the mint withheld more.
    pub fn got(&self) -> Option<u64> {
        self.output_amount.checked_sub(self.output_transfer_fee)
    }

    /// Whether the swap moved nothing either way.
    pub fn is_empty(&self) -> bool {
        self.input_amount == 0 && self.output_amount == 0
    }
}

/// **A `LiquidityIncreased` or `LiquidityDecreased` event**: the pool,
/// the position and its range, the liquidity, and what moved of each of
/// the pool's two mints with what each mint withheld.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiquidityEvent {
    pub change: Change,
    pub pool: Address,
    pub position: Address,
    pub tick_lower_index: i32,
    pub tick_upper_index: i32,
    pub liquidity: u128,
    /// Put in: what left the authority, each mint withholding its fee of
    /// it on the way into the vault. Taken out: what the vault sent, each
    /// mint withholding its fee of it on the way to the authority.
    pub token_a_amount: u64,
    pub token_b_amount: u64,
    pub token_a_transfer_fee: u64,
    pub token_b_transfer_fee: u64,
}

impl LiquidityEvent {
    /// The event's payload past its discriminator, of the change its
    /// discriminator says; `None` where it ends before its last field.
    pub fn read(p: &[u8], change: Change) -> Option<LiquidityEvent> {
        let mut f = Fields { p, at: 0 };
        Some(LiquidityEvent {
            change,
            pool: f.key()?,
            position: f.key()?,
            tick_lower_index: f.i32()?,
            tick_upper_index: f.i32()?,
            liquidity: f.u128()?,
            token_a_amount: f.u64()?,
            token_b_amount: f.u64()?,
            token_a_transfer_fee: f.u64()?,
            token_b_transfer_fee: f.u64()?,
        })
    }

    /// What of mint A and of mint B left the authority (put in) or
    /// reached it (taken out: what the vault sent less what the mint
    /// withheld); `None` where a mint withheld more than moved.
    pub fn moved(&self) -> Option<[u64; 2]> {
        let side = |amount: u64, fee: u64| match self.change {
            Change::Remove => amount.checked_sub(fee),
            _ => Some(amount),
        };
        Some([
            side(self.token_a_amount, self.token_a_transfer_fee)?,
            side(self.token_b_amount, self.token_b_transfer_fee)?,
        ])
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

/// The way byte at `at` of `call`'s data: 0 or 1, else `Layout`.
fn data_flag(cx: &Cx<'_>, call: CallAt, at: usize) -> Result<bool, Undecoded> {
    match cx.data(call).and_then(|d| d.get(at)) {
        Some(0) => Ok(false),
        Some(1) => Ok(true),
        _ => Err(Undecoded::Layout),
    }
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

/// **The mint of the vault the `i`-th account of `call` names**, as the
/// transaction's token balances say it: `Needs` of them where the
/// transaction carries none, `Layout` where none is the vault's.
fn vault_mint(cx: &Cx<'_>, call: CallAt, i: usize) -> Result<Address, Undecoded> {
    let key = cx
        .call(call)
        .and_then(|c| c.accounts.get(i))
        .copied()
        .ok_or(Undecoded::Layout)?;
    if cx.tx().tokens.is_none() {
        return Err(Undecoded::Needs(Needs::TOKENS));
    }
    cx.balance(key).map(|b| b.mint).ok_or(Undecoded::Layout)
}

/// **The events of `call` the decoder reads, in the order it logged
/// them**, into `found`: how many there are, `Needs` of the logs where
/// its lines are not all there, `Layout` where one does not read or there
/// are more than `found` holds.
fn events_of<const N: usize>(
    cx: &Cx<'_>,
    call: CallAt,
    found: &mut [Option<Event>; N],
) -> Result<usize, Undecoded> {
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

/// **The `Traded` events of `call`**, exactly `N` of them and nothing
/// else the decoder reads, or `Layout`.
fn traded_of<const N: usize>(cx: &Cx<'_>, call: CallAt) -> Result<[Traded; N], Undecoded> {
    let mut found = [None; N];
    if events_of(cx, call, &mut found)? != N {
        return Err(Undecoded::Layout);
    }
    let mut out = [NONE; N];
    for (o, e) in out.iter_mut().zip(found) {
        let Some(Event::Traded(t)) = e else {
            return Err(Undecoded::Layout);
        };
        *o = t;
    }
    Ok(out)
}

/// What [`traded_of`] fills before it reads.
const NONE: Traded = Traded {
    pool: Address::new_from_array([0; 32]),
    a_to_b: false,
    pre_sqrt_price: 0,
    post_sqrt_price: 0,
    input_amount: 0,
    output_amount: 0,
    input_transfer_fee: 0,
    output_transfer_fee: 0,
    lp_fee: 0,
    protocol_fee: 0,
};

/// A swap's fees: the liquidity providers' and the protocol's, both of
/// the input.
fn fees(input_mint: Address, e: &Traded) -> FeeList {
    let mut list = FeeList::new();
    for (kind, atoms) in [(FeeKind::Lp, e.lp_fee), (FeeKind::Protocol, e.protocol_fee)] {
        // Two fit: a list holds four.
        let _ = list.push(Fee {
            kind,
            mint: input_mint,
            atoms,
            recipient: None,
        });
    }
    list
}

/// **One pool's swap as the trader saw it**: its mints A and B, and the
/// trader's accounts of each where the trader's account took part.
struct Hop {
    pool: Address,
    mints: [Address; 2],
    accounts: [Option<Address>; 2],
}

/// **A leg of `e` on `hop`**, at `call`, of `trader`; nothing where the
/// swap moved nothing.
fn leg(
    call: CallAt,
    cx: &Cx<'_>,
    trader: Address,
    hop: &Hop,
    e: &Traded,
    out: &mut Records,
) -> Result<(), Undecoded> {
    if e.is_empty() {
        return Ok(());
    }
    let got = e.got().ok_or(Undecoded::Unbalanced)?;
    let (i, o) = if e.a_to_b { (0, 1) } else { (1, 0) };
    let side = |k: usize, atoms: u64| Side {
        mint: hop.mints[k],
        atoms,
        decimals: decimals(cx, &hop.mints[k]),
        account: hop.accounts[k],
    };
    out.leg(Leg {
        at: call,
        program: PROGRAM,
        pool: Some(hop.pool),
        base: None,
        trader,
        input: side(i, e.input_amount),
        output: side(o, got),
        fees: fees(hop.mints[i], e),
        reserves_after: None,
    });
    Ok(())
}

/// **Where `swap` and `swap_v2` name what a leg reads**: the trader, the
/// pool, the trader's accounts of A and of B, and A's vault and B's.
struct SwapAt {
    trader: usize,
    pool: usize,
    own: [usize; 2],
    vaults: [usize; 2],
}

impl SwapAt {
    fn of(layout: Layout) -> SwapAt {
        match layout {
            Layout::Swap => SwapAt {
                trader: 1,
                pool: 2,
                own: [3, 5],
                vaults: [4, 6],
            },
            _ => SwapAt {
                trader: 3,
                pool: 4,
                own: [7, 9],
                vaults: [8, 10],
            },
        }
    }
}

/// The mints A and B of a swap: those `swap_v2` names, or those of
/// `swap`'s vaults.
fn swap_mints(cx: &Cx<'_>, call: CallAt, layout: Layout) -> Result<[Address; 2], Undecoded> {
    match layout {
        Layout::Swap => Ok([vault_mint(cx, call, 4)?, vault_mint(cx, call, 6)?]),
        _ => Ok([need(cx, call, 5)?, need(cx, call, 6)?]),
    }
}

/// **A swap through one pool** (`swap`, `swap_v2`), from its event; where
/// the call's lines are not all there, from its two transfers
/// ([`swap_moved`]).
fn swap(call: CallAt, cx: &Cx<'_>, layout: Layout, out: &mut Records) -> Result<(), Undecoded> {
    let e = match traded_of::<1>(cx, call) {
        Ok([e]) => e,
        Err(Undecoded::Needs(n)) if n.contains(Needs::LOGS) => {
            return swap_moved(call, cx, layout, out)
        }
        Err(why) => return Err(why),
    };
    let at = SwapAt::of(layout);
    if need(cx, call, at.pool)? != e.pool || data_flag(cx, call, 41)? != e.a_to_b {
        return Err(Undecoded::Layout);
    }
    let hop = Hop {
        pool: e.pool,
        mints: swap_mints(cx, call, layout)?,
        accounts: at.own.map(|i| account(cx, call, i)),
    };
    leg(call, cx, need(cx, call, at.trader)?, &hop, &e, out)
}

/// **A swap's leg without its lines**, from the two transfers under its
/// call: one from the trader's account of the input into the input's
/// vault, what the trader paid; one from the output's vault into the
/// trader's account of the output, what the vault sent, less what the
/// output's mint withheld of it there ([`withheld`]). The way is the
/// instruction's. Anything else under the call is `Unbalanced`, a
/// transfer of a mint that is not its side's `Layout`. No fee, which no
/// transfer says; a swap that moved nothing gives no leg, as with its
/// lines.
fn swap_moved(
    call: CallAt,
    cx: &Cx<'_>,
    layout: Layout,
    out: &mut Records,
) -> Result<(), Undecoded> {
    let at = SwapAt::of(layout);
    let mints = swap_mints(cx, call, layout)?;
    let (i, o) = if data_flag(cx, call, 41)? {
        (0, 1)
    } else {
        (1, 0)
    };
    let into = (need(cx, call, at.own[i])?, need(cx, call, at.vaults[i])?);
    let back = (need(cx, call, at.vaults[o])?, need(cx, call, at.own[o])?);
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
    if paid.mint.is_some_and(|m| m != mints[i]) || sent.mint.is_some_and(|m| m != mints[o]) {
        return Err(Undecoded::Layout);
    }
    if paid.atoms == 0 && sent.atoms == 0 {
        return Ok(());
    }
    let got = sent
        .atoms
        .checked_sub(withheld(cx, sent)?)
        .ok_or(Undecoded::Unbalanced)?;
    let side = |k: usize, atoms: u64| Side {
        mint: mints[k],
        atoms,
        decimals: decimals(cx, &mints[k]),
        account: account(cx, call, at.own[k]),
    };
    out.leg(Leg {
        at: call,
        program: PROGRAM,
        pool: Some(need(cx, call, at.pool)?),
        base: None,
        trader: need(cx, call, at.trader)?,
        input: side(i, paid.atoms),
        output: side(o, got),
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
/// `Needs` of the balances where some was withheld in an account no
/// balance names, of the logs where another move reached it too;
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
    if b.is_none() {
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

/// **A route through two pools** (`two_hop_swap`, `two_hop_swap_v2`), a
/// leg on each from its event, the first pool's first.
fn two_hop(call: CallAt, cx: &Cx<'_>, layout: Layout, out: &mut Records) -> Result<(), Undecoded> {
    let [one, two] = traded_of::<2>(cx, call)?;
    let (pool_one, pool_two) = match layout {
        Layout::TwoHop => (2, 3),
        _ => (0, 1),
    };
    if need(cx, call, pool_one)? != one.pool
        || need(cx, call, pool_two)? != two.pool
        || data_flag(cx, call, 25)? != one.a_to_b
        || data_flag(cx, call, 26)? != two.a_to_b
    {
        return Err(Undecoded::Layout);
    }
    let (trader, hops) = match layout {
        Layout::TwoHop => {
            // Each pool's four accounts from 4 and from 8: the trader's of
            // A, A's vault, the trader's of B, B's vault.
            let hop = |pool: Address, from: usize| -> Result<Hop, Undecoded> {
                Ok(Hop {
                    pool,
                    mints: [
                        vault_mint(cx, call, from + 1)?,
                        vault_mint(cx, call, from + 3)?,
                    ],
                    accounts: [account(cx, call, from), account(cx, call, from + 2)],
                })
            };
            (1, [hop(one.pool, 4)?, hop(two.pool, 8)?])
        }
        _ => {
            let (input, between, output) =
                (need(cx, call, 2)?, need(cx, call, 3)?, need(cx, call, 4)?);
            // A pool's mints by its way: A is its input where `a_to_b`.
            let ab = |e: &Traded, i: Address, o: Address| if e.a_to_b { [i, o] } else { [o, i] };
            let mine = |e: &Traded, i: Option<Address>, o: Option<Address>| {
                if e.a_to_b {
                    [i, o]
                } else {
                    [o, i]
                }
            };
            let (own_in, own_out) = (account(cx, call, 8), account(cx, call, 13));
            (
                14,
                [
                    Hop {
                        pool: one.pool,
                        mints: ab(&one, input, between),
                        accounts: mine(&one, own_in, None),
                    },
                    Hop {
                        pool: two.pool,
                        mints: ab(&two, between, output),
                        accounts: mine(&two, None, own_out),
                    },
                ],
            )
        }
    };
    let trader = need(cx, call, trader)?;
    leg(call, cx, trader, &hops[0], &one, out)?;
    leg(call, cx, trader, &hops[1], &two, out)
}

/// **Liquidity put in or taken out**: what moved of each of the pool's
/// mints, as its event says, of the position's authority.
fn liquidity(
    call: CallAt,
    cx: &Cx<'_>,
    v2: bool,
    change: Change,
    out: &mut Records,
) -> Result<(), Undecoded> {
    let mut found = [None; 1];
    if events_of(cx, call, &mut found)? != 1 {
        return Err(Undecoded::Layout);
    }
    let Some(Event::Liquidity(e)) = found[0] else {
        return Err(Undecoded::Layout);
    };
    // The authority, the position, and the authority's account of A.
    let (owner, position, own_a) = if v2 { (4, 5, 9) } else { (2, 3, 5) };
    if need(cx, call, 0)? != e.pool || need(cx, call, position)? != e.position || e.change != change
    {
        return Err(Undecoded::Layout);
    }
    let mints = if v2 {
        [need(cx, call, 7)?, need(cx, call, 8)?]
    } else {
        [vault_mint(cx, call, 7)?, vault_mint(cx, call, 8)?]
    };
    let [moved_a, moved_b] = e.moved().ok_or(Undecoded::Unbalanced)?;
    let side = |k: usize, atoms: u64| Side {
        mint: mints[k],
        atoms,
        decimals: decimals(cx, &mints[k]),
        account: account(cx, call, own_a + k),
    };
    out.liquidity(Liquidity {
        at: call,
        program: PROGRAM,
        change,
        pool: e.pool,
        owner: need(cx, call, owner)?,
        sides: [Some(side(0, moved_a)), Some(side(1, moved_b))],
        lp: None,
    });
    Ok(())
}
