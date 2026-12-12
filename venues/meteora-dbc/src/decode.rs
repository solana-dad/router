//! **The dynamic bonding curve's calls, read back from a transaction**
//! ([`DECODER`], the module's face for `dad-decode`).
//!
//! The program states what a swap did in the events it logs by calling
//! itself ([`Event`]), and the decoder reads those, under the call that
//! logged them:
//!
//! - a swap (`swap`, `swap2`, `swap2_with_transfer_hook`) logs its result
//!   up to three times, in the event of each build that added one
//!   (`EvtSwap`, `EvtSwap2`, `EvtSwap3`, or the hook pool's forms): one
//!   [`Leg`] of the instruction's payer on its curve, from the latest of
//!   them, and a [`Launch::Trade`] beside it;
//! - the swap that takes a curve to its threshold logs `EvtCurveComplete`
//!   after it: a [`Launch::Complete`] of the curve's coin;
//! - a curve made (`initialize_virtual_pool_with_spl_token`, `_token2022`,
//!   `_token2022_transfer_hook`) logs `EvtInitializePool`: a
//!   [`Launch::Create`], its texts read from the instruction;
//! - a migration (`migrate_meteora_damm`, `migration_damm_v2`) logs
//!   nothing of its own: a [`Launch::Migrate`] from its accounts, into the
//!   pool it names, of the program its instruction migrates to.
//!
//! An event names its curve and its config, never the coin, the quote or
//! the trader: those are read from the instruction's accounts at the
//! places its layout gives them ([`Layout`]), and the event is held to
//! them. An event that names another curve or another config than its
//! instruction, a create's that names another coin or creator, one logged
//! under an instruction of no layout here, a second of one kind under one
//! call, or a swap's that names another direction than its others, is
//! [`Undecoded::Layout`], and nothing of its call is kept; so is a swap
//! that logged none.
//!
//! **A swap's two sides** are what left the trader and what reached it:
//! the latest event says them, `EvtSwap3` as the trader's accounts saw
//! them (a Token-2022 fee on the transfer in what left, out of what
//! reached), the two before it as the curve's vaults saw them.
//! The fee is the program's three parts (the trading fee of the partner
//! and the creator, which the config parts and the event does not; the
//! protocol's; a referral's, paid out at once), in the coin where the
//! config takes it from a buy's output and in the quote otherwise; a part
//! of nothing is not listed. A leg says the curve's coin as the mint it
//! prices ([`Leg::base`]).
//!
//! **What the events say beyond the records.** A swap states the quote
//! the curve tracks after it and no coin: the contract's reserves are a
//! pair, so a leg says none, and [`SwapEvent::quote_reserve`] reads it for
//! whoever writes rows from it. The config a call names, which a launch's
//! brand is read from, is [`config`]'s.
//!
//! The bytes are read as the program writes them, little-endian, field by
//! field. An event that does not read is [`Undecoded::Layout`].

use dad_decode::walk::{NATIVE_DECIMALS, NATIVE_MINT, TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_decode::{
    Address, CallAt, Complete, Create, CurveTrade, Cx, Decode, Fee, FeeKind, FeeList, Identity,
    Kind, Launch, Leg, Migrate, Needs, Records, Side, Span, Undecoded,
};

use crate::program::{instruction, migration, POOL_AUTHORITY, PROGRAM};

/// **The decoder of the bonding curve**: what a registry is handed.
pub struct DbcDecoder;

/// The decoder's one value.
pub static DECODER: DbcDecoder = DbcDecoder;

/// The module's own names and program ([`crate::MODULE`]'s `Info`); the
/// one authority of every curve's vaults never trades.
static IDENTITY: Identity = Identity {
    name: crate::INFO.name,
    label: crate::INFO.label,
    aliases: crate::INFO.aliases,
    programs: &[PROGRAM],
    kind: Kind::Launch,
    never_traders: &[POOL_AUTHORITY],
};

/// **The discriminators the decoder reads** that [`crate::program`] does
/// not hold: the first eight bytes of an instruction's data
/// (`sha256("global:<name>")`), and of an event's past
/// [`dad_decode::EVENT_TAG`] (`sha256("event:<Name>")`).
pub mod discriminator {
    /// `initialize_virtual_pool_with_spl_token`,
    /// `initialize_virtual_pool_with_token2022`,
    /// `initialize_virtual_pool_with_token2022_transfer_hook`.
    pub const INITIALIZE_WITH_SPL_TOKEN: [u8; 8] = [140, 85, 215, 176, 102, 54, 104, 79];
    pub const INITIALIZE_WITH_TOKEN2022: [u8; 8] = [169, 118, 51, 78, 145, 110, 220, 155];
    pub const INITIALIZE_WITH_TOKEN2022_TRANSFER_HOOK: [u8; 8] =
        [182, 13, 233, 177, 42, 145, 135, 2];
    /// `migrate_meteora_damm`: into Meteora's first constant-product
    /// program.
    pub const MIGRATE_METEORA_DAMM: [u8; 8] = [27, 1, 48, 22, 180, 63, 118, 217];
    /// `migration_damm_v2`: into the other pool program a curve migrates
    /// to ([`crate::program::migration::DAMM_V2_PROGRAM`]).
    pub const MIGRATION_DAMM_V2: [u8; 8] = [156, 169, 230, 103, 53, 228, 80, 64];
    /// `create_config`, `create_config2`: a config, from its parameters;
    /// the second takes a transfer fee for the coins made under it.
    pub const CREATE_CONFIG: [u8; 8] = [201, 207, 243, 114, 75, 111, 47, 189];
    pub const CREATE_CONFIG2: [u8; 8] = [9, 202, 24, 203, 143, 212, 252, 81];

    /// `EvtSwap`, `EvtSwap2`, `EvtSwap3`.
    pub const EVT_SWAP: [u8; 8] = [27, 60, 21, 213, 138, 170, 187, 147];
    pub const EVT_SWAP2: [u8; 8] = [189, 66, 51, 168, 38, 80, 117, 153];
    pub const EVT_SWAP3: [u8; 8] = [187, 119, 248, 13, 175, 255, 64, 63];
    /// `EvtSwap2WithTransferHook`, `EvtSwap3WithTransferHook`: the same
    /// fields, from a curve whose coin calls a program on transfer.
    pub const EVT_SWAP2_WITH_TRANSFER_HOOK: [u8; 8] = [134, 59, 168, 120, 94, 51, 114, 231];
    pub const EVT_SWAP3_WITH_TRANSFER_HOOK: [u8; 8] = [156, 88, 188, 49, 227, 146, 165, 93];
    /// `EvtCurveComplete`, `EvtCurveCompleteWithTransferHook`.
    pub const EVT_CURVE_COMPLETE: [u8; 8] = [229, 231, 86, 84, 156, 134, 75, 24];
    pub const EVT_CURVE_COMPLETE_WITH_TRANSFER_HOOK: [u8; 8] = [59, 47, 109, 205, 13, 31, 44, 159];
    /// `EvtInitializePool`, `EvtInitializePoolWithTransferHook`.
    pub const EVT_INITIALIZE_POOL: [u8; 8] = [228, 50, 246, 85, 203, 66, 134, 37];
    pub const EVT_INITIALIZE_POOL_WITH_TRANSFER_HOOK: [u8; 8] =
        [213, 137, 164, 53, 193, 74, 15, 110];
}

use discriminator as d;

/// **Where an instruction names what its events do not**: the places of
/// its accounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// `swap`, `swap2`, `swap2_with_transfer_hook`: `[pool authority,
    /// config, curve, the trader's account of the input, of the output,
    /// the curve's vault of the coin, of the quote, the coin, the quote,
    /// the payer, the two token programs, a referral's account or the
    /// program's address where there is none, …]`.
    Swap,
    /// The three creates: `[config, pool authority, creator, coin, quote,
    /// curve, …]`, the coin's name, symbol and address of its metadata in
    /// the data.
    Create,
    /// `migrate_meteora_damm`: `[curve, migration metadata, config, pool
    /// authority, the new pool, its config, its share mint, the coin, the
    /// quote, …]`.
    MigrateV1,
    /// `migration_damm_v2`: `[curve, migration metadata, config, pool
    /// authority, the new pool, …]`, the coin at 13 and the quote at 14.
    MigrateV2,
}

impl Layout {
    /// The layout of an instruction, by its first eight bytes.
    pub fn of(data: &[u8]) -> Option<Layout> {
        let disc: [u8; 8] = data.get(..8)?.try_into().ok()?;
        Some(match disc {
            instruction::SWAP | instruction::SWAP2 | instruction::SWAP2_WITH_TRANSFER_HOOK => {
                Layout::Swap
            }
            d::INITIALIZE_WITH_SPL_TOKEN
            | d::INITIALIZE_WITH_TOKEN2022
            | d::INITIALIZE_WITH_TOKEN2022_TRANSFER_HOOK => Layout::Create,
            d::MIGRATE_METEORA_DAMM => Layout::MigrateV1,
            d::MIGRATION_DAMM_V2 => Layout::MigrateV2,
            _ => return None,
        })
    }

    /// Where the instruction names the curve's config.
    pub const fn config_at(self) -> usize {
        match self {
            Layout::Swap => 1,
            Layout::Create => 0,
            Layout::MigrateV1 | Layout::MigrateV2 => 2,
        }
    }

    /// Where it names the curve.
    pub const fn curve_at(self) -> usize {
        match self {
            Layout::Swap => 2,
            Layout::Create => 5,
            Layout::MigrateV1 | Layout::MigrateV2 => 0,
        }
    }

    /// Where it names the coin and the quote.
    pub const fn mints_at(self) -> (usize, usize) {
        match self {
            Layout::Swap => (7, 8),
            Layout::Create => (3, 4),
            Layout::MigrateV1 => (7, 8),
            Layout::MigrateV2 => (13, 14),
        }
    }
}

/// Where a swap names the trader's two accounts, the payer, and a
/// referral's account.
const INPUT_ACCOUNT: usize = 3;
const OUTPUT_ACCOUNT: usize = 4;
const PAYER: usize = 9;
const REFERRAL: usize = 12;
/// Where a create names its creator, and where a migration names the
/// pool it makes.
const CREATOR: usize = 2;
const NEW_POOL: usize = 4;

/// **The config the call `at` names**, where it is a swap, a create or a
/// migration of the program ([`Layout::config_at`]): what a launch's
/// brand is read from.
pub fn config(cx: &Cx<'_>, at: CallAt) -> Option<Address> {
    let layout = cx.data(at).and_then(Layout::of)?;
    cx.account(at, layout.config_at()).copied()
}

impl Decode for DbcDecoder {
    fn identity(&self) -> &'static Identity {
        &IDENTITY
    }

    fn needs(&self) -> Needs {
        Needs::CALLS
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        let layout = cx.data(call).and_then(Layout::of);
        // A swap's events, one of each form at most, and its complete.
        let mut swaps: [Option<SwapEvent>; 3] = [None; 3];
        let mut complete: Option<CurveComplete> = None;
        let mut created = false;
        for (_, data) in cx.events(call) {
            match Event::read(data) {
                None => {}
                Some(Err(why)) => return Err(why),
                Some(Ok(Event::Swap(e))) => {
                    held(cx, call, layout, Layout::Swap, &e.pool, &e.config)?;
                    let slot = &mut swaps[e.form as usize];
                    if slot.is_some() {
                        return Err(Undecoded::Layout);
                    }
                    *slot = Some(e);
                }
                Some(Ok(Event::Complete(e))) => {
                    held(cx, call, layout, Layout::Swap, &e.pool, &e.config)?;
                    if complete.replace(e).is_some() {
                        return Err(Undecoded::Layout);
                    }
                }
                Some(Ok(Event::Initialize(e))) => {
                    if std::mem::replace(&mut created, true) {
                        return Err(Undecoded::Layout);
                    }
                    create(call, cx, layout, &e, out)?
                }
            }
        }
        match layout {
            Some(Layout::Swap) => swap(call, cx, &swaps, complete.as_ref(), out),
            Some(Layout::MigrateV1) | Some(Layout::MigrateV2) => migrate(call, cx, layout, out),
            _ => Ok(()),
        }
    }
}

/// **An event the program logged**, of those the decoder reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Swap(SwapEvent),
    Complete(CurveComplete),
    Initialize(InitializePool),
}

impl Event {
    /// **An event's data past [`dad_decode::EVENT_TAG`]** (as
    /// [`Cx::events`] gives it): `None` for one of no discriminator the
    /// decoder reads, [`Undecoded::Layout`] for one whose bytes do not.
    pub fn read(data: &[u8]) -> Option<Result<Event, Undecoded>> {
        let disc: [u8; 8] = data.get(..8)?.try_into().ok()?;
        let p = &data[8..];
        let event = match disc {
            d::EVT_SWAP => SwapEvent::first(p, false).map(Event::Swap),
            d::EVT_SWAP2 => SwapEvent::second(p, false).map(Event::Swap),
            d::EVT_SWAP2_WITH_TRANSFER_HOOK => SwapEvent::second(p, true).map(Event::Swap),
            d::EVT_SWAP3 => SwapEvent::third(p, false).map(Event::Swap),
            d::EVT_SWAP3_WITH_TRANSFER_HOOK => SwapEvent::third(p, true).map(Event::Swap),
            d::EVT_CURVE_COMPLETE => CurveComplete::read(p, false).map(Event::Complete),
            d::EVT_CURVE_COMPLETE_WITH_TRANSFER_HOOK => {
                CurveComplete::read(p, true).map(Event::Complete)
            }
            d::EVT_INITIALIZE_POOL => InitializePool::read(p, false).map(Event::Initialize),
            d::EVT_INITIALIZE_POOL_WITH_TRANSFER_HOOK => {
                InitializePool::read(p, true).map(Event::Initialize)
            }
            _ => return None,
        };
        Some(event.ok_or(Undecoded::Layout))
    }
}

/// **The fields of a payload, read in turn**: `None` past its end.
pub(crate) struct Fields<'a> {
    p: &'a [u8],
    at: usize,
}

impl<'a> Fields<'a> {
    pub(crate) fn new(p: &'a [u8]) -> Fields<'a> {
        Fields { p, at: 0 }
    }

    /// Whether every byte was read.
    pub(crate) fn done(&self) -> bool {
        self.at == self.p.len()
    }

    pub(crate) fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let b = self.p.get(self.at..end)?;
        self.at = end;
        Some(b)
    }

    pub(crate) fn u8(&mut self) -> Option<u8> {
        self.bytes(1).map(|b| b[0])
    }

    pub(crate) fn u16(&mut self) -> Option<u16> {
        self.bytes(2)
            .and_then(|b| b.try_into().ok())
            .map(u16::from_le_bytes)
    }

    pub(crate) fn u32(&mut self) -> Option<u32> {
        self.bytes(4)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_le_bytes)
    }

    pub(crate) fn u64(&mut self) -> Option<u64> {
        self.bytes(8)
            .and_then(|b| b.try_into().ok())
            .map(u64::from_le_bytes)
    }

    pub(crate) fn u128(&mut self) -> Option<u128> {
        self.bytes(16)
            .and_then(|b| b.try_into().ok())
            .map(u128::from_le_bytes)
    }

    fn key(&mut self) -> Option<Address> {
        self.bytes(32).and_then(|b| Address::try_from(b).ok())
    }

    /// A `bool` as the program writes one: 0 or 1, nothing else.
    pub(crate) fn flag(&mut self) -> Option<bool> {
        match self.u8()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    /// A trade's direction: 0 from the coin to the quote (a sale), 1 the
    /// other way (a buy); nothing else.
    fn buy(&mut self) -> Option<bool> {
        match self.u8()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }
}

/// Which of the swap's events: in the order the program added them, each
/// build logging the ones before it too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Form {
    /// `EvtSwap`.
    First = 0,
    /// `EvtSwap2` (and its hook form).
    Second = 1,
    /// `EvtSwap3` (and its hook form).
    Third = 2,
}

/// **A swap's event**, of any of the three forms, its fields in one
/// shape: what each form does not say is `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwapEvent {
    pub form: Form,
    /// Its hook pool's form.
    pub hook: bool,
    pub pool: Address,
    pub config: Address,
    /// A buy: the quote in, the coin out.
    pub buy: bool,
    pub has_referral: bool,
    /// `swap_mode` (0 exact in, 1 a partial fill, 2 exact out); `None` on
    /// the first form, which `swap` alone logged first.
    pub swap_mode: Option<u8>,
    /// What left the trader, as the form says it: the third's, a
    /// Token-2022 fee on the transfer in it; the two before as the
    /// curve's vault of the input saw it, after that fee.
    pub amount_in: u64,
    /// What reached the trader, as the form says it: the third's, after a
    /// Token-2022 fee on the transfer; the two before as the curve's vault
    /// of the output sent it, before that fee.
    pub amount_out: u64,
    /// What reached the curve's vault of the input, after a fee on the
    /// transfer and before the swap's fee where it is taken from the
    /// input; and what the curve's vault of the output sent, a fee on the
    /// transfer in it. Every form says both.
    pub input_arrived: u64,
    pub output_sent: u64,
    /// The input past the swap's fee where it is taken from it.
    pub input_net: Option<u64>,
    /// What a partial fill left with the trader (the second form's).
    pub amount_left: Option<u64>,
    pub trading_fee: u64,
    pub protocol_fee: u64,
    pub referral_fee: u64,
    /// Whether the fee was taken in the coin: the third form's; on the two
    /// before, a buy whose fee was not taken from its input.
    pub fee_in_base: bool,
    pub next_sqrt_price: u128,
    /// The quote the curve tracks after the swap (the second and third
    /// forms).
    pub quote_reserve: Option<u64>,
    /// The quote the curve completes at (the second form's).
    pub migration_threshold: Option<u64>,
    pub timestamp: u64,
}

impl SwapEvent {
    /// `EvtSwap`: `params` (`amount_in`, `minimum_amount_out`), the
    /// result (`actual_input_amount`, `output_amount`, the price after,
    /// the three fees), then `amount_in` again, the fee included as the
    /// vault saw it.
    pub fn first(p: &[u8], hook: bool) -> Option<SwapEvent> {
        let mut f = Fields::new(p);
        let (pool, config, buy, has_referral) = (f.key()?, f.key()?, f.buy()?, f.flag()?);
        let _params_in = f.u64()?;
        let _minimum_out = f.u64()?;
        let actual_input_amount = f.u64()?;
        let output_amount = f.u64()?;
        let next_sqrt_price = f.u128()?;
        let (trading_fee, protocol_fee, referral_fee) = (f.u64()?, f.u64()?, f.u64()?);
        let amount_in = f.u64()?;
        let timestamp = f.u64()?;
        Some(SwapEvent {
            form: Form::First,
            hook,
            pool,
            config,
            buy,
            has_referral,
            swap_mode: None,
            amount_in,
            amount_out: output_amount,
            input_arrived: amount_in,
            output_sent: output_amount,
            input_net: Some(actual_input_amount),
            amount_left: None,
            trading_fee,
            protocol_fee,
            referral_fee,
            fee_in_base: buy && actual_input_amount == amount_in,
            next_sqrt_price,
            quote_reserve: None,
            migration_threshold: None,
            timestamp,
        })
    }

    /// `EvtSwap2`: the parameters (two amounts and the mode), the result
    /// (the input with and without the fee, what a partial fill left, the
    /// output, the price after, the three fees), the quote the curve
    /// tracks after and the one it completes at.
    pub fn second(p: &[u8], hook: bool) -> Option<SwapEvent> {
        let mut f = Fields::new(p);
        let (pool, config, buy, has_referral) = (f.key()?, f.key()?, f.buy()?, f.flag()?);
        let _amount_0 = f.u64()?;
        let _amount_1 = f.u64()?;
        let swap_mode = f.u8()?;
        let included = f.u64()?;
        let excluded = f.u64()?;
        let amount_left = f.u64()?;
        let output_amount = f.u64()?;
        let next_sqrt_price = f.u128()?;
        let (trading_fee, protocol_fee, referral_fee) = (f.u64()?, f.u64()?, f.u64()?);
        let quote_reserve = f.u64()?;
        let migration_threshold = f.u64()?;
        let timestamp = f.u64()?;
        Some(SwapEvent {
            form: Form::Second,
            hook,
            pool,
            config,
            buy,
            has_referral,
            swap_mode: Some(swap_mode),
            amount_in: included,
            amount_out: output_amount,
            input_arrived: included,
            output_sent: output_amount,
            input_net: Some(excluded),
            amount_left: Some(amount_left),
            trading_fee,
            protocol_fee,
            referral_fee,
            fee_in_base: buy && included == excluded,
            next_sqrt_price,
            quote_reserve: Some(quote_reserve),
            migration_threshold: Some(migration_threshold),
            timestamp,
        })
    }

    /// `EvtSwap3`: the mode, whether the fee was taken in the coin, the
    /// input with and without its transfer fee, the output likewise, the
    /// three fees, the price after, the quote the curve tracks after.
    pub fn third(p: &[u8], hook: bool) -> Option<SwapEvent> {
        let mut f = Fields::new(p);
        let (pool, config, buy) = (f.key()?, f.key()?, f.buy()?);
        let swap_mode = f.u8()?;
        let (has_referral, fee_in_base) = (f.flag()?, f.flag()?);
        let in_with_transfer_fee = f.u64()?;
        let in_arrived = f.u64()?;
        let out_sent = f.u64()?;
        let out_received = f.u64()?;
        let (trading_fee, protocol_fee, referral_fee) = (f.u64()?, f.u64()?, f.u64()?);
        let next_sqrt_price = f.u128()?;
        let quote_reserve = f.u64()?;
        let timestamp = f.u64()?;
        Some(SwapEvent {
            form: Form::Third,
            hook,
            pool,
            config,
            buy,
            has_referral,
            swap_mode: Some(swap_mode),
            amount_in: in_with_transfer_fee,
            amount_out: out_received,
            input_arrived: in_arrived,
            output_sent: out_sent,
            input_net: None,
            amount_left: None,
            trading_fee,
            protocol_fee,
            referral_fee,
            fee_in_base,
            next_sqrt_price,
            quote_reserve: Some(quote_reserve),
            migration_threshold: None,
            timestamp,
        })
    }

    /// The whole fee: the three parts.
    pub fn fee(&self) -> Option<u64> {
        self.trading_fee
            .checked_add(self.protocol_fee)?
            .checked_add(self.referral_fee)
    }
}

/// **`EvtCurveComplete`**: the curve and its config, and what it tracks
/// of each token as it completes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurveComplete {
    pub hook: bool,
    pub pool: Address,
    pub config: Address,
    pub base_reserve: u64,
    pub quote_reserve: u64,
}

impl CurveComplete {
    pub fn read(p: &[u8], hook: bool) -> Option<CurveComplete> {
        let mut f = Fields::new(p);
        Some(CurveComplete {
            hook,
            pool: f.key()?,
            config: f.key()?,
            base_reserve: f.u64()?,
            quote_reserve: f.u64()?,
        })
    }
}

/// **`EvtInitializePool`**: the curve, its config, its creator, its coin,
/// its kind (0 a coin of the token program, 1 of Token-2022) and the
/// point it trades from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InitializePool {
    pub hook: bool,
    pub pool: Address,
    pub config: Address,
    pub creator: Address,
    pub base_mint: Address,
    pub pool_type: u8,
    pub activation_point: u64,
}

impl InitializePool {
    pub fn read(p: &[u8], hook: bool) -> Option<InitializePool> {
        let mut f = Fields::new(p);
        Some(InitializePool {
            hook,
            pool: f.key()?,
            config: f.key()?,
            creator: f.key()?,
            base_mint: f.key()?,
            pool_type: f.u8()?,
            activation_point: f.u64()?,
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

/// An event of `pool` and `config` held to the instruction it was logged
/// under: of the layout `want`, naming both there; `Layout` otherwise.
fn held(
    cx: &Cx<'_>,
    call: CallAt,
    layout: Option<Layout>,
    want: Layout,
    pool: &Address,
    config: &Address,
) -> Result<(), Undecoded> {
    let at = |i: usize| account(cx, call, i);
    if layout != Some(want)
        || at(want.curve_at()).as_ref() != Some(pool)
        || at(want.config_at()).as_ref() != Some(config)
    {
        return Err(Undecoded::Layout);
    }
    Ok(())
}

/// **A swap's leg**, from the latest of its events, and the curve's
/// complete where it logged one; `Layout` where it logged no swap, or
/// its events disagree on the direction.
fn swap(
    call: CallAt,
    cx: &Cx<'_>,
    swaps: &[Option<SwapEvent>; 3],
    complete: Option<&CurveComplete>,
    out: &mut Records,
) -> Result<(), Undecoded> {
    let e = swaps
        .iter()
        .rev()
        .flatten()
        .next()
        .ok_or(Undecoded::Layout)?;
    if swaps.iter().flatten().any(|o| o.buy != e.buy) {
        return Err(Undecoded::Layout);
    }
    let need = |i: usize| account(cx, call, i).ok_or(Undecoded::Layout);
    let (base, quote) = Layout::Swap.mints_at();
    let (base, quote) = (need(base)?, need(quote)?);
    let pool = need(Layout::Swap.curve_at())?;
    let trader = need(PAYER)?;
    let (in_mint, out_mint) = if e.buy { (quote, base) } else { (base, quote) };
    let side = |mint: Address, atoms: u64, at: usize| Side {
        mint,
        atoms,
        decimals: decimals(cx, &mint),
        account: account(cx, call, at),
    };
    out.leg(Leg {
        at: call,
        program: PROGRAM,
        pool: Some(pool),
        base: Some(base),
        trader,
        input: side(in_mint, e.amount_in, INPUT_ACCOUNT),
        output: side(out_mint, e.amount_out, OUTPUT_ACCOUNT),
        fees: fees(cx, call, e, if e.fee_in_base { base } else { quote }),
        reserves_after: None,
    });
    out.launch(Launch::Trade(CurveTrade {
        at: call,
        program: PROGRAM,
        mint: base,
        curve: Some(pool),
        reserves: None,
    }));
    if complete.is_some() {
        out.launch(Launch::Complete(Complete {
            at: call,
            program: PROGRAM,
            mint: base,
            curve: Some(pool),
            quote: Some(quote),
        }));
    }
    Ok(())
}

/// A swap's fees, in `mint`: the trading fee (the partner's and the
/// creator's, as the config parts them), the protocol's, and a
/// referral's, paid to the owner of the account the instruction names
/// for it where a balance says it; each where it is more than nothing.
fn fees(cx: &Cx<'_>, call: CallAt, e: &SwapEvent, mint: Address) -> FeeList {
    let referral = cx
        .call(call)
        .and_then(|c| c.accounts.get(REFERRAL).copied())
        .filter(|&k| cx.tx().key(k) != Some(&PROGRAM))
        .and_then(|k| cx.balance(k))
        .and_then(|b| b.owner);
    let mut list = FeeList::new();
    for (kind, atoms, recipient) in [
        (FeeKind::Platform, e.trading_fee, None),
        (FeeKind::Protocol, e.protocol_fee, None),
        (FeeKind::Referral, e.referral_fee, referral),
    ] {
        if atoms > 0 {
            // Three fit: a list holds four.
            let _ = list.push(Fee {
                kind,
                mint,
                atoms,
                recipient,
            });
        }
    }
    list
}

/// **A curve made**: its coin, curve, creator and quote, the texts of its
/// instruction, and the decimals its coin's mint was given under it. The
/// create states no supply and no opening of the curve: the config holds
/// them.
fn create(
    call: CallAt,
    cx: &Cx<'_>,
    layout: Option<Layout>,
    e: &InitializePool,
    out: &mut Records,
) -> Result<(), Undecoded> {
    held(cx, call, layout, Layout::Create, &e.pool, &e.config)?;
    let at = |i: usize| account(cx, call, i);
    let (base, quote) = Layout::Create.mints_at();
    if at(base) != Some(e.base_mint) || at(CREATOR) != Some(e.creator) {
        return Err(Undecoded::Layout);
    }
    let quote = at(quote).ok_or(Undecoded::Layout)?;
    let (name, symbol, uri) = texts(cx.data(call).unwrap_or_default(), call)?;
    out.launch(Launch::Create(Create {
        at: call,
        program: PROGRAM,
        mint: e.base_mint,
        curve: Some(e.pool),
        creator: Some(e.creator),
        quote: Some(quote),
        name: Some(name),
        symbol: Some(symbol),
        uri: Some(uri),
        decimals: minted_decimals(cx, call, &e.base_mint),
        supply: None,
        reserves: None,
    }));
    Ok(())
}

/// The name, symbol and address of a create's coin: three strings after
/// the discriminator, each its length as a `u32`, then its bytes, as
/// spans of the call's data.
fn texts(data: &[u8], call: CallAt) -> Result<(Span, Span, Span), Undecoded> {
    let mut f = Fields { p: data, at: 8 };
    let mut text = || -> Option<Span> {
        let n = u32::from_le_bytes(f.bytes(4)?.try_into().ok()?) as usize;
        let start = u32::try_from(f.at).ok()?;
        f.bytes(n)?;
        let end = u32::try_from(f.at).ok()?;
        Some(Span::Data { call, start, end })
    };
    match (text(), text(), text()) {
        (Some(a), Some(b), Some(c)) => Ok((a, b, c)),
        _ => Err(Undecoded::Layout),
    }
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

/// **A complete curve moved into a pool**: the coin and quote, the curve,
/// the pool the instruction names, of the program it migrates to. The
/// migration states nothing of what it deposited.
fn migrate(
    call: CallAt,
    cx: &Cx<'_>,
    layout: Option<Layout>,
    out: &mut Records,
) -> Result<(), Undecoded> {
    let (layout, to) = match layout {
        Some(Layout::MigrateV1) => (Layout::MigrateV1, migration::DAMM_V1_PROGRAM),
        Some(Layout::MigrateV2) => (Layout::MigrateV2, migration::DAMM_V2_PROGRAM),
        _ => return Ok(()),
    };
    let need = |i: usize| account(cx, call, i).ok_or(Undecoded::Layout);
    let (base, quote) = layout.mints_at();
    out.launch(Launch::Migrate(Migrate {
        at: call,
        program: PROGRAM,
        mint: need(base)?,
        curve: Some(need(layout.curve_at())?),
        quote: Some(need(quote)?),
        to: Some(to),
        pool: Some(need(NEW_POOL)?),
        base_atoms: None,
        quote_atoms: None,
    }));
    Ok(())
}
