//! **DAMM v2's calls, read back from a transaction** ([`DECODER`], the
//! module's face for `dad-decode`).
//!
//! The program states what it did in the events it logs by calling
//! itself ([`Event`]), and the decoder reads those, under the call that
//! logged them:
//!
//! - a swap (`EvtSwap2`, under `swap` and `swap2`): a [`Leg`] of the
//!   instruction's signer on the event's pool;
//! - a pool created (`EvtInitializePool`, under the three instructions
//!   that make one), liquidity put in and taken out
//!   (`EvtLiquidityChange`, under `add_liquidity`, `remove_liquidity` and
//!   `remove_all_liquidity`): a [`Liquidity`] of the pool.
//!
//! A position's fees claimed (`claim_position_fee`) and a farm's rewards
//! move tokens out of a pool's vaults, but change no liquidity and are no
//! swap: no record.
//!
//! An event names its pool, but not always the pool's mints or the
//! trader: those are read from the instruction's accounts at the places
//! its layout gives them ([`Layout`]), and the event is held to them. An
//! event that names another pool than its instruction, a swap's whose way
//! the input account's mint (as a token balance says it) does not take, a
//! second swap event under one swap, a liquidity event's that names
//! another position or another owner (the instruction's signer, which the
//! program holds to the holder of the position's token) or a change its
//! instruction does not make, a create's that names other mints, creator
//! or payer, and one logged under an instruction of no layout here, is
//! [`Undecoded::Layout`], and nothing of its call is kept.
//!
//! **A swap's two sides** are what left the trader's account and what
//! reached it. The program takes the input from the account the
//! instruction names (`included_transfer_fee_amount_in`), and pays the
//! output out of its vault into the account the instruction names
//! (`included_transfer_fee_amount_out`): on a mint that withholds a
//! Token-2022 transfer fee, what reaches that account is what the
//! withholding leaves (`excluded_transfer_fee_amount_out`), and that is
//! the output. The pool's fee is out of those amounts, in the token its
//! mode says: the liquidity providers' part (claimed, and on a pool that
//! compounds, kept in the pool), the protocol's, and a referrer's, which
//! the program pays out of the vault to the account the instruction names.
//! A leg says the pool's token a as the mint its pool prices
//! ([`Leg::base`]).
//!
//! **The reserves after a swap** are the amounts the pool tracks of its
//! two tokens once the swap is applied (`reserve_a_amount`,
//! `reserve_b_amount`): what it prices the next swap on, not its vaults,
//! which also hold the fees nobody has collected. A pool of the
//! program's first layout tracks no amounts and its event states both at
//! zero, which no swap leaves on a pool that tracks them (its input's side
//! ends above zero): such a leg says no reserves.
//!
//! The bytes are read as the program writes them, little-endian, field by
//! field. An event that does not read is [`Undecoded::Layout`].

use dad_decode::walk::{NATIVE_DECIMALS, NATIVE_MINT};
use dad_decode::{
    Address, CallAt, Change, Cx, Decode, Fee, FeeKind, FeeList, Identity, Kind, Leg, Liquidity,
    Needs, Records, Side, Undecoded,
};

use crate::program::{instruction, POOL_AUTHORITY, PROGRAM};

/// **The decoder of DAMM v2's pools**: what a registry is handed.
pub struct DammV2Decoder;

/// The decoder's one value.
pub static DECODER: DammV2Decoder = DammV2Decoder;

/// The module's own names and program ([`crate::MODULE`]'s `Info`). The
/// pool authority holds every vault of every pool: it is never a trader.
static IDENTITY: Identity = Identity {
    name: crate::INFO.name,
    label: crate::INFO.label,
    aliases: crate::INFO.aliases,
    programs: &[PROGRAM],
    kind: Kind::Venue,
    never_traders: &[POOL_AUTHORITY],
};

/// **The discriminators the decoder reads** that [`crate::program`] does
/// not hold: the first eight bytes of an instruction's data
/// (`sha256("global:<name>")`), and of an event's past
/// [`dad_decode::EVENT_TAG`] (`sha256("event:<Name>")`).
pub mod discriminator {
    /// `add_liquidity`, `remove_liquidity`, `remove_all_liquidity`.
    pub const ADD_LIQUIDITY: [u8; 8] = [181, 157, 89, 67, 143, 182, 52, 72];
    pub const REMOVE_LIQUIDITY: [u8; 8] = [80, 85, 209, 72, 24, 206, 177, 108];
    pub const REMOVE_ALL_LIQUIDITY: [u8; 8] = [10, 51, 61, 35, 112, 105, 24, 85];
    /// `claim_position_fee`: a position's fees, no liquidity.
    pub const CLAIM_POSITION_FEE: [u8; 8] = [180, 38, 154, 17, 133, 33, 162, 211];
    /// `initialize_pool`, `initialize_customizable_pool`,
    /// `initialize_pool_with_dynamic_config`.
    pub const INITIALIZE_POOL: [u8; 8] = [95, 180, 10, 172, 84, 174, 232, 40];
    pub const INITIALIZE_CUSTOMIZABLE_POOL: [u8; 8] = [20, 161, 241, 24, 189, 221, 180, 2];
    pub const INITIALIZE_POOL_WITH_DYNAMIC_CONFIG: [u8; 8] = [149, 82, 72, 197, 253, 252, 68, 15];

    /// `EvtSwap2`.
    pub const EVT_SWAP2: [u8; 8] = [189, 66, 51, 168, 38, 80, 117, 153];
    /// `EvtLiquidityChange`.
    pub const EVT_LIQUIDITY_CHANGE: [u8; 8] = [197, 171, 78, 127, 224, 211, 87, 13];
    /// `EvtInitializePool`.
    pub const EVT_INITIALIZE_POOL: [u8; 8] = [228, 50, 246, 85, 203, 66, 134, 37];
}

use discriminator as d;

/// **Where an instruction names what its events do not.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// `swap`, `swap2`: `[pool authority, pool, the trader's account of
    /// the input, of the output, vault a, vault b, mint a, mint b, the
    /// trader, token program a, token program b, a referrer's account (the
    /// program's own address for none), …]`.
    Swap,
    /// `add_liquidity`: `[pool, position, the owner's account of a, of b,
    /// vault a, vault b, mint a, mint b, …]`.
    Add,
    /// `remove_liquidity`, `remove_all_liquidity`: the same after the
    /// pool authority, each one place further.
    Remove,
    /// The three instructions that create a pool: `[creator, position's
    /// mint, its account, payer, …, pool, position, mint a, mint b, vault
    /// a, vault b, the payer's account of a, of b, …]`, the pool at the
    /// place given (`initialize_customizable_pool` 5, `initialize_pool` 6,
    /// which names its config first, `initialize_pool_with_dynamic_config`
    /// 7, which also names the pool creator's authority).
    Create { pool: usize },
}

impl Layout {
    /// The layout of an instruction, by its first eight bytes.
    pub fn of(data: &[u8]) -> Option<Layout> {
        let disc: [u8; 8] = data.get(..8)?.try_into().ok()?;
        Some(match disc {
            instruction::SWAP | instruction::SWAP2 => Layout::Swap,
            d::ADD_LIQUIDITY => Layout::Add,
            d::REMOVE_LIQUIDITY | d::REMOVE_ALL_LIQUIDITY => Layout::Remove,
            d::INITIALIZE_CUSTOMIZABLE_POOL => Layout::Create { pool: 5 },
            d::INITIALIZE_POOL => Layout::Create { pool: 6 },
            d::INITIALIZE_POOL_WITH_DYNAMIC_CONFIG => Layout::Create { pool: 7 },
            _ => return None,
        })
    }
}

/// Where `swap` and `swap2` name the pool, the trader's two accounts, the
/// two mints, the trader and a referrer's account.
mod swap_at {
    pub const POOL: usize = 1;
    pub const INPUT: usize = 2;
    pub const OUTPUT: usize = 3;
    pub const MINT_A: usize = 6;
    pub const MINT_B: usize = 7;
    pub const TRADER: usize = 8;
    pub const REFERRAL: usize = 11;
}

/// Where `add_liquidity` and both removals name the owner, past the pool.
const OWNER: usize = 9;

/// Where a create names the creator and the payer.
const CREATOR: usize = 0;
const PAYER: usize = 3;

impl Decode for DammV2Decoder {
    fn identity(&self) -> &'static Identity {
        &IDENTITY
    }

    fn needs(&self) -> Needs {
        Needs::CALLS
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        let layout = cx.data(call).and_then(Layout::of);
        // A swap logs one event.
        let mut swapped = false;
        for (_, data) in cx.events(call) {
            match Event::read(data) {
                None => {}
                Some(Err(why)) => return Err(why),
                Some(Ok(Event::Swap(_))) if swapped => return Err(Undecoded::Layout),
                Some(Ok(Event::Swap(e))) => {
                    swapped = true;
                    swap(call, cx, layout, &e, out)?
                }
                Some(Ok(Event::Liquidity(e))) => liquidity(call, cx, layout, &e, out)?,
                Some(Ok(Event::Create(e))) => create(call, cx, layout, &e, out)?,
            }
        }
        Ok(())
    }
}

/// **An event the program logged**, of those the decoder reads. Read and
/// used in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Swap(SwapEvent),
    Liquidity(LiquidityEvent),
    Create(CreateEvent),
}

impl Event {
    /// **An event's data past [`dad_decode::EVENT_TAG`]** (as
    /// [`Cx::events`] gives it): `None` for one of no discriminator the
    /// decoder reads, [`Undecoded::Layout`] for one whose bytes do not.
    pub fn read(data: &[u8]) -> Option<Result<Event, Undecoded>> {
        let disc: [u8; 8] = data.get(..8)?.try_into().ok()?;
        let p = &data[8..];
        let event = match disc {
            d::EVT_SWAP2 => SwapEvent::read(p).map(Event::Swap),
            d::EVT_LIQUIDITY_CHANGE => LiquidityEvent::read(p).map(Event::Liquidity),
            d::EVT_INITIALIZE_POOL => CreateEvent::read(p).map(Event::Create),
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
    fn new(p: &'a [u8]) -> Fields<'a> {
        Fields { p, at: 0 }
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
}

/// **An `EvtSwap2`**: the pool, the way and the mode of the swap, its
/// amounts before and after the transfer fees of the two mints, its fees,
/// and what the pool tracks after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwapEvent {
    pub pool: Address,
    /// Token a in for token b out.
    pub a_to_b: bool,
    /// The pool's fee mode: 0 both tokens, 1 token b only, 2 token b,
    /// compounding.
    pub collect_fee_mode: u8,
    pub has_referral: bool,
    /// The instruction's two amounts and its mode: 0 the input pinned, 1
    /// the input pinned with what does not fill left with the trader, 2
    /// the output pinned.
    pub amount_0: u64,
    pub amount_1: u64,
    pub swap_mode: u8,
    /// What reached the pool of the input, its fee in it where the pool
    /// takes its fee on the input, and without it.
    pub included_fee_input_amount: u64,
    pub excluded_fee_input_amount: u64,
    /// What a partial fill left unswapped.
    pub amount_left: u64,
    /// What the pool sent of the output, before the output mint's
    /// transfer fee.
    pub output_amount: u64,
    pub next_sqrt_price: u128,
    /// The liquidity providers' part to claim, the protocol's, the part a
    /// compounding pool keeps (a partner's on the program's earlier
    /// builds), and a referrer's.
    pub claiming_fee: u64,
    pub protocol_fee: u64,
    pub compounding_fee: u64,
    pub referral_fee: u64,
    /// What left the trader (the input mint's transfer fee in it), what
    /// left the pool's vault of the output, and what of it reached the
    /// trader.
    pub included_transfer_fee_amount_in: u64,
    pub included_transfer_fee_amount_out: u64,
    pub excluded_transfer_fee_amount_out: u64,
    pub current_timestamp: u64,
    /// What the pool tracks of token a and of token b after the swap.
    pub reserve_a_amount: u64,
    pub reserve_b_amount: u64,
}

impl SwapEvent {
    /// The event's payload past its discriminator; `None` where it does
    /// not read whole, or names a way, a mode or a flag the program does
    /// not write.
    pub fn read(p: &[u8]) -> Option<SwapEvent> {
        let mut f = Fields::new(p);
        let pool = f.key()?;
        let a_to_b = match f.u8()? {
            0 => true,
            1 => false,
            _ => return None,
        };
        let collect_fee_mode = f.u8().filter(|m| *m <= 2)?;
        let has_referral = f.flag()?;
        let e = SwapEvent {
            pool,
            a_to_b,
            collect_fee_mode,
            has_referral,
            amount_0: f.u64()?,
            amount_1: f.u64()?,
            swap_mode: f.u8().filter(|m| *m <= 2)?,
            included_fee_input_amount: f.u64()?,
            excluded_fee_input_amount: f.u64()?,
            amount_left: f.u64()?,
            output_amount: f.u64()?,
            next_sqrt_price: f.u128()?,
            claiming_fee: f.u64()?,
            protocol_fee: f.u64()?,
            compounding_fee: f.u64()?,
            referral_fee: f.u64()?,
            included_transfer_fee_amount_in: f.u64()?,
            included_transfer_fee_amount_out: f.u64()?,
            excluded_transfer_fee_amount_out: f.u64()?,
            current_timestamp: f.u64()?,
            reserve_a_amount: f.u64()?,
            reserve_b_amount: f.u64()?,
        };
        Some(e)
    }

    /// Whether the pool's fee is in token a: on a pool that takes it in
    /// both tokens, out of what a swap gives of token a; else in token b.
    pub fn fee_in_a(&self) -> bool {
        self.collect_fee_mode == 0 && !self.a_to_b
    }

    /// What the pool tracks after the swap, of the input's mint and of the
    /// output's; `None` where it states both at zero, a pool that tracks
    /// no amounts.
    pub fn reserves_after(&self) -> Option<[u64; 2]> {
        let (a, b) = (self.reserve_a_amount, self.reserve_b_amount);
        if a == 0 && b == 0 {
            return None;
        }
        Some(if self.a_to_b { [a, b] } else { [b, a] })
    }
}

/// **An `EvtLiquidityChange`**: liquidity put into a position (`add`) or
/// taken out of it, what moved of each token, and what the pool tracks
/// after.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiquidityEvent {
    pub pool: Address,
    pub position: Address,
    /// Who holds the position's token.
    pub owner: Address,
    /// What the pool took in (an add) or what reached the owner (a
    /// removal), of each token.
    pub token_a_amount: u64,
    pub token_b_amount: u64,
    /// What left the owner (an add) or the pool's vault (a removal): the
    /// mints' transfer fees in it.
    pub transfer_fee_included_token_a_amount: u64,
    pub transfer_fee_included_token_b_amount: u64,
    pub reserve_a_amount: u64,
    pub reserve_b_amount: u64,
    pub liquidity_delta: u128,
    pub token_a_amount_threshold: u64,
    pub token_b_amount_threshold: u64,
    pub add: bool,
}

impl LiquidityEvent {
    /// The event's payload past its discriminator; `None` where it does
    /// not read whole, or its change is neither an add (0) nor a removal
    /// (1).
    pub fn read(p: &[u8]) -> Option<LiquidityEvent> {
        let mut f = Fields::new(p);
        Some(LiquidityEvent {
            pool: f.key()?,
            position: f.key()?,
            owner: f.key()?,
            token_a_amount: f.u64()?,
            token_b_amount: f.u64()?,
            transfer_fee_included_token_a_amount: f.u64()?,
            transfer_fee_included_token_b_amount: f.u64()?,
            reserve_a_amount: f.u64()?,
            reserve_b_amount: f.u64()?,
            liquidity_delta: f.u128()?,
            token_a_amount_threshold: f.u64()?,
            token_b_amount_threshold: f.u64()?,
            add: match f.u8()? {
                0 => true,
                1 => false,
                _ => return None,
            },
        })
    }

    /// What left the owner (an add) or reached it (a removal), of token a
    /// and of token b.
    pub fn owners(&self) -> [u64; 2] {
        if self.add {
            [
                self.transfer_fee_included_token_a_amount,
                self.transfer_fee_included_token_b_amount,
            ]
        } else {
            [self.token_a_amount, self.token_b_amount]
        }
    }
}

/// **An `EvtInitializePool`**: the pool, its mints, its creator and
/// payer, its fees (read past), its price and liquidity, and what of each
/// token the payer put in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CreateEvent {
    pub pool: Address,
    pub token_a_mint: Address,
    pub token_b_mint: Address,
    /// Who holds the pool's first position.
    pub creator: Address,
    /// Who paid for it.
    pub payer: Address,
    pub alpha_vault: Address,
    /// Whether the fees name a dynamic fee.
    pub dynamic_fee: bool,
    pub sqrt_min_price: u128,
    pub sqrt_max_price: u128,
    pub activation_type: u8,
    pub collect_fee_mode: u8,
    pub liquidity: u128,
    pub sqrt_price: u128,
    pub activation_point: u64,
    pub token_a_flag: u8,
    pub token_b_flag: u8,
    /// What the pool took in of each token, and what left the payer (the
    /// mints' transfer fees in it).
    pub token_a_amount: u64,
    pub token_b_amount: u64,
    pub total_amount_a: u64,
    pub total_amount_b: u64,
    pub pool_type: u8,
}

/// The bytes of a pool's base fee, its compounding share and a byte of
/// padding, which come before its dynamic fee; and those of a dynamic
/// fee.
const BASE_FEE_LEN: usize = 30;
const DYNAMIC_FEE_LEN: usize = 32;

impl CreateEvent {
    /// The event's payload past its discriminator; `None` where it does
    /// not read whole.
    pub fn read(p: &[u8]) -> Option<CreateEvent> {
        let mut f = Fields::new(p);
        let (pool, token_a_mint, token_b_mint) = (f.key()?, f.key()?, f.key()?);
        let (creator, payer, alpha_vault) = (f.key()?, f.key()?, f.key()?);
        f.bytes(BASE_FEE_LEN)?;
        let dynamic_fee = f.flag()?;
        if dynamic_fee {
            f.bytes(DYNAMIC_FEE_LEN)?;
        }
        Some(CreateEvent {
            pool,
            token_a_mint,
            token_b_mint,
            creator,
            payer,
            alpha_vault,
            dynamic_fee,
            sqrt_min_price: f.u128()?,
            sqrt_max_price: f.u128()?,
            activation_type: f.u8()?,
            collect_fee_mode: f.u8()?,
            liquidity: f.u128()?,
            sqrt_price: f.u128()?,
            activation_point: f.u64()?,
            token_a_flag: f.u8()?,
            token_b_flag: f.u8()?,
            token_a_amount: f.u64()?,
            token_b_amount: f.u64()?,
            total_amount_a: f.u64()?,
            total_amount_b: f.u64()?,
            pool_type: f.u8()?,
        })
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

/// The owner of the `i`-th account of `call`, as a token balance names
/// it.
fn owner_of(cx: &Cx<'_>, call: CallAt, i: usize) -> Option<Address> {
    let key = *cx.call(call)?.accounts.get(i)?;
    cx.owner(key)
}

/// **A swap's leg**, from the `EvtSwap2` logged under `call`: of the
/// instruction's signer, on the event's pool, held to the pool the
/// instruction names.
fn swap(
    call: CallAt,
    cx: &Cx<'_>,
    layout: Option<Layout>,
    e: &SwapEvent,
    out: &mut Records,
) -> Result<(), Undecoded> {
    use swap_at as at;
    let account = |i: usize| cx.account(call, i).copied();
    let need = |i: usize| account(i).ok_or(Undecoded::Layout);
    if layout != Some(Layout::Swap) || account(at::POOL) != Some(e.pool) {
        return Err(Undecoded::Layout);
    }
    let (mint_a, mint_b, trader) = (need(at::MINT_A)?, need(at::MINT_B)?, need(at::TRADER)?);
    let (mint_in, mint_out) = if e.a_to_b {
        (mint_a, mint_b)
    } else {
        (mint_b, mint_a)
    };
    // The program takes the way from the input account's mint.
    let input_mint = cx
        .call(call)
        .and_then(|c| c.accounts.get(at::INPUT))
        .and_then(|&key| cx.balance(key))
        .map(|b| b.mint);
    if input_mint.is_some_and(|m| m != mint_in) {
        return Err(Undecoded::Layout);
    }
    let input = Side {
        mint: mint_in,
        atoms: e.included_transfer_fee_amount_in,
        decimals: decimals(cx, &mint_in),
        account: account(at::INPUT),
    };
    let output = Side {
        mint: mint_out,
        atoms: e.excluded_transfer_fee_amount_out,
        decimals: decimals(cx, &mint_out),
        account: account(at::OUTPUT),
    };
    let fee_mint = if e.fee_in_a() { mint_a } else { mint_b };
    let referrer = e
        .has_referral
        .then(|| owner_of(cx, call, at::REFERRAL))
        .flatten();
    out.leg(Leg {
        at: call,
        program: PROGRAM,
        pool: Some(e.pool),
        base: Some(mint_a),
        trader,
        input,
        output,
        fees: fees(fee_mint, e, referrer),
        reserves_after: e.reserves_after(),
    });
    Ok(())
}

/// A swap's fees, in the token the pool takes them in: the liquidity
/// providers' to claim, the protocol's, what a compounding pool keeps for
/// its liquidity where it keeps any, and a referrer's where the swap names
/// one.
fn fees(mint: Address, e: &SwapEvent, referrer: Option<Address>) -> FeeList {
    let mut list = FeeList::new();
    let kept = Some(e.compounding_fee)
        .filter(|atoms| *atoms > 0)
        .map(|atoms| (FeeKind::Lp, atoms, None));
    let referral = e
        .has_referral
        .then_some((FeeKind::Referral, e.referral_fee, referrer));
    for (kind, atoms, recipient) in [
        (FeeKind::Lp, e.claiming_fee, None),
        (FeeKind::Protocol, e.protocol_fee, None),
    ]
    .into_iter()
    .chain(kept)
    .chain(referral)
    {
        // Four fit: a list holds four.
        let _ = list.push(Fee {
            kind,
            mint,
            atoms,
            recipient,
        });
    }
    list
}

/// **Liquidity put in or taken out**, from the `EvtLiquidityChange` logged
/// under `call`: what left the owner of each token or reached it, held to
/// the pool and the change the instruction names.
fn liquidity(
    call: CallAt,
    cx: &Cx<'_>,
    layout: Option<Layout>,
    e: &LiquidityEvent,
    out: &mut Records,
) -> Result<(), Undecoded> {
    // Where the pool sits; the rest follows it.
    let p = match layout {
        Some(Layout::Add) if e.add => 0,
        Some(Layout::Remove) if !e.add => 1,
        _ => return Err(Undecoded::Layout),
    };
    let account = |i: usize| cx.account(call, i).copied();
    let need = |i: usize| account(i).ok_or(Undecoded::Layout);
    // The owner, the instruction's signer: 9 places after the pool.
    if account(p) != Some(e.pool)
        || account(p + 1) != Some(e.position)
        || account(p + OWNER) != Some(e.owner)
    {
        return Err(Undecoded::Layout);
    }
    let (mint_a, mint_b) = (need(p + 6)?, need(p + 7)?);
    let [a, b] = e.owners();
    let side = |mint: Address, atoms: u64, i: usize| Side {
        mint,
        atoms,
        decimals: decimals(cx, &mint),
        account: account(i),
    };
    out.liquidity(Liquidity {
        at: call,
        program: PROGRAM,
        change: if e.add { Change::Add } else { Change::Remove },
        pool: e.pool,
        owner: e.owner,
        sides: [Some(side(mint_a, a, p + 2)), Some(side(mint_b, b, p + 3))],
        lp: None,
    });
    Ok(())
}

/// **A pool created**, from the `EvtInitializePool` logged under `call`:
/// what left its payer of each token, held to the pool, the mints, the
/// creator and the payer the instruction names. A position holds its
/// liquidity: there are no shares.
fn create(
    call: CallAt,
    cx: &Cx<'_>,
    layout: Option<Layout>,
    e: &CreateEvent,
    out: &mut Records,
) -> Result<(), Undecoded> {
    let Some(Layout::Create { pool: p }) = layout else {
        return Err(Undecoded::Layout);
    };
    let account = |i: usize| cx.account(call, i).copied();
    if account(p) != Some(e.pool)
        || account(p + 2) != Some(e.token_a_mint)
        || account(p + 3) != Some(e.token_b_mint)
        || account(CREATOR) != Some(e.creator)
        || account(PAYER) != Some(e.payer)
    {
        return Err(Undecoded::Layout);
    }
    let side = |mint: Address, atoms: u64, i: usize| Side {
        mint,
        atoms,
        decimals: decimals(cx, &mint),
        account: account(i),
    };
    out.liquidity(Liquidity {
        at: call,
        program: PROGRAM,
        change: Change::Open,
        pool: e.pool,
        owner: e.creator,
        sides: [
            Some(side(e.token_a_mint, e.total_amount_a, p + 6)),
            Some(side(e.token_b_mint, e.total_amount_b, p + 7)),
        ],
        lp: None,
    });
    Ok(())
}
