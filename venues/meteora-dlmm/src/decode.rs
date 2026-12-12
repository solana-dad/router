//! **Meteora DLMM's swaps and liquidity, read back from a transaction**
//! ([`DECODER`], the module's face for `dad-decode`).
//!
//! Every swap of the program (`swap`, `swap2`, `swap_exact_out`,
//! `swap_exact_out2`, `swap_with_price_impact`, `swap_with_price_impact2`,
//! one layout of accounts: [`at`]) states what it did in a `Swap` event it
//! logs by calling itself ([`SwapEvent`]): the pair, the trader, the bins
//! it crossed, what came in and what went out, the way, and its fees. The
//! event is a call of the transaction's own, so it reads without the logs.
//! The decoder needs the token balances ([`Decode::needs`]): only they say
//! what a Token-2022 mint withheld of an output.
//!
//! A swap is a [`Leg`] of the instruction's `user` on its pair, from its
//! event, held to the instruction and to what moved under its call:
//!
//! - the event's pair and trader are the instruction's, and its way is
//!   that of the two reserves the instruction names;
//! - what left the trader's input account into the input's reserve is the
//!   event's input, and what the output's reserve sent into the trader's
//!   output account is the event's output, the host's fee left out: where
//!   the event states one, it is the one transfer of that many atoms out of
//!   either reserve into the account the instruction names the host's,
//!   which can be one of the trader's own two.
//!
//! A swap call with no event or two, an event whose bytes do not read or
//! that names another pair, trader or way, is [`Undecoded::Layout`]; one
//! whose transfers are not its event's, [`Undecoded::Unbalanced`]: nothing
//! of it is kept.
//!
//! **The sides** are what left the trader (the event's input: a host's
//! fee paid into the trader's own account is a fee with that account as
//! its recipient, not a smaller input or a larger output) and what reached
//! it: what the reserve sent, less what a Token-2022 mint withheld on the
//! way, as the receiving account's balance says it was not given (what came
//! into it less what went out less what it gained; an account the
//! transaction opened and closed, which no balance names, held nothing),
//! where only that transfer of the mint's program could have withheld it,
//! else `Unbalanced`: no line of the program says what was withheld of
//! each of two moves into one account.
//!
//! **The fees** are the swap's second event's, `Swap2Evt` ([`FeeSplit`]):
//! the liquidity providers', the limit orders' and the host's, which with
//! the `Swap` event's `protocol_fee` add up to its `fee`, and the mint they
//! were taken in (a pair takes its fee of the input, or always in Y: its
//! `collect_fee_mode`, which the `Swap` event does not say). The host's is
//! a referral, paid out of a reserve into the account the instruction
//! names (`host_fee_in`). A `Swap2Evt` that does not agree with the `Swap`
//! event is `Layout`; a swap that logged none states no fee. On C1's first
//! 1,500 transactions that call the program, every swap logged both, and
//! both modes are met. A pair prices its X in its Y: a leg names X, the
//! instruction's `token_x_mint`, as its base. It states no reserves after:
//! a pair's liquidity is its bins, not two amounts.
//!
//! **Liquidity** put in (`add_liquidity` and its forms, of both mints or
//! of one) or taken out (`remove_liquidity` and its forms) is a
//! [`Liquidity`] of each `AddLiquidity` or `RemoveLiquidity` event the call
//! logged ([`LiquidityEvent`]), of the event's owner on its pair, held to
//! what moved into or out of each reserve under the call; a rebalance
//! (`rebalance_liquidity`), which logs neither, is read from what moved
//! into and out of the reserves. A position is no share of
//! a mint: no record says an `lp`.
//!
//! Not read here: positions opened or closed, limit orders, fees and
//! rewards claimed: no record.

use dad_decode::walk::{NATIVE_DECIMALS, NATIVE_MINT, TOKEN_2022_PROGRAM};
use dad_decode::{
    Address, CallAt, Change, Cx, Decode, Fee, FeeKind, FeeList, Identity, Kind, Leg, Liquidity,
    Move, Needs, Records, Side, Transfer, Undecoded,
};

use crate::program::{instruction, EVENT_AUTHORITY, PROGRAM, SWAP_EVENT};

/// **The decoder of Meteora DLMM's pairs**: what a registry is handed.
pub struct MeteoraDlmmDecoder;

/// The decoder's one value.
pub static DECODER: MeteoraDlmmDecoder = MeteoraDlmmDecoder;

/// The module's own names and program ([`crate::MODULE`]'s `Info`); the
/// program's event authority, which signs its event calls, never trades.
static IDENTITY: Identity = Identity {
    name: crate::INFO.name,
    label: crate::INFO.label,
    aliases: crate::INFO.aliases,
    programs: &[PROGRAM],
    kind: Kind::Venue,
    never_traders: &[EVENT_AUTHORITY],
};

/// **The discriminators the decoder reads** that [`crate::program`] does
/// not hold: `sha256("global:<name>")`.
pub mod discriminator {
    pub const SWAP_WITH_PRICE_IMPACT: [u8; 8] = [56, 173, 230, 208, 173, 228, 156, 205];
    pub const SWAP_WITH_PRICE_IMPACT2: [u8; 8] = [74, 98, 192, 214, 177, 51, 75, 51];
    /// `sha256("event:Swap2Evt")`: the second event of a swap, its fee's
    /// parts and mint.
    pub const SWAP2_EVT: [u8; 8] = [46, 116, 82, 215, 148, 27, 84, 77];

    /// Liquidity put into a position of both mints.
    pub const ADD_LIQUIDITY: [u8; 8] = [181, 157, 89, 67, 143, 182, 52, 72];
    pub const ADD_LIQUIDITY2: [u8; 8] = [228, 162, 78, 28, 70, 219, 116, 115];
    pub const ADD_LIQUIDITY_BY_STRATEGY: [u8; 8] = [7, 3, 150, 127, 148, 40, 61, 200];
    pub const ADD_LIQUIDITY_BY_STRATEGY2: [u8; 8] = [3, 221, 149, 218, 111, 141, 118, 213];
    pub const ADD_LIQUIDITY_BY_WEIGHT: [u8; 8] = [28, 140, 238, 99, 231, 162, 21, 149];
    pub const ADD_LIQUIDITY_BY_WEIGHT2: [u8; 8] = [209, 59, 63, 91, 111, 200, 153, 228];
    /// Liquidity put into a position of one mint.
    pub const ADD_LIQUIDITY_ONE_SIDE: [u8; 8] = [94, 155, 103, 151, 70, 95, 220, 165];
    pub const ADD_LIQUIDITY_ONE_SIDE_PRECISE: [u8; 8] = [161, 194, 103, 84, 171, 71, 250, 154];
    pub const ADD_LIQUIDITY_ONE_SIDE_PRECISE2: [u8; 8] = [33, 51, 163, 201, 117, 98, 125, 231];
    pub const ADD_LIQUIDITY_BY_STRATEGY_ONE_SIDE: [u8; 8] = [41, 5, 238, 175, 100, 225, 6, 205];
    /// Liquidity taken out of a position, and a position's liquidity moved.
    pub const REMOVE_LIQUIDITY: [u8; 8] = [80, 85, 209, 72, 24, 206, 177, 108];
    pub const REMOVE_LIQUIDITY2: [u8; 8] = [230, 215, 82, 127, 241, 101, 227, 146];
    pub const REMOVE_LIQUIDITY_BY_RANGE: [u8; 8] = [26, 82, 102, 152, 240, 74, 105, 26];
    pub const REMOVE_LIQUIDITY_BY_RANGE2: [u8; 8] = [204, 2, 195, 145, 53, 145, 145, 205];
    pub const REMOVE_ALL_LIQUIDITY: [u8; 8] = [10, 51, 61, 35, 112, 105, 24, 85];
    pub const REBALANCE_LIQUIDITY: [u8; 8] = [92, 4, 176, 193, 119, 185, 83, 9];
    /// `sha256("event:AddLiquidity")` and `sha256("event:RemoveLiquidity")`.
    pub const ADD_LIQUIDITY_EVENT: [u8; 8] = [31, 94, 125, 90, 227, 52, 61, 186];
    pub const REMOVE_LIQUIDITY_EVENT: [u8; 8] = [116, 244, 97, 232, 103, 31, 152, 58];
}

/// **Where every swap names its accounts**: `[pair, bitmap extension,
/// reserve X, reserve Y, the trader's account of the input, of the output,
/// X's mint, Y's mint, oracle, the host's account of the fee, user, …]`.
pub mod at {
    pub const PAIR: usize = 0;
    pub const RESERVE_X: usize = 2;
    pub const RESERVE_Y: usize = 3;
    pub const USER_IN: usize = 4;
    pub const USER_OUT: usize = 5;
    pub const MINT_X: usize = 6;
    pub const MINT_Y: usize = 7;
    pub const HOST: usize = 9;
    pub const USER: usize = 10;
}

/// Whether an instruction is one of the program's swaps, by its first
/// eight bytes.
pub fn is_swap(data: &[u8]) -> bool {
    let Some(disc) = data.get(..8) else {
        return false;
    };
    [
        instruction::SWAP,
        instruction::SWAP2,
        instruction::SWAP_EXACT_OUT,
        instruction::SWAP_EXACT_OUT2,
        discriminator::SWAP_WITH_PRICE_IMPACT,
        discriminator::SWAP_WITH_PRICE_IMPACT2,
    ]
    .iter()
    .any(|d| d[..] == *disc)
}

impl Decode for MeteoraDlmmDecoder {
    fn identity(&self) -> &'static Identity {
        &IDENTITY
    }

    /// The token balances: its events are calls of the transaction, and
    /// only the balances say what a Token-2022 mint withheld of an output.
    fn needs(&self) -> Needs {
        Needs::TOKENS
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        let Some(data) = cx.data(call) else {
            return Ok(());
        };
        if is_swap(data) {
            return swap(call, cx, out);
        }
        match liquidity_layout(data) {
            Some(layout) => liquidity(call, cx, layout, out),
            None => Ok(()),
        }
    }
}

/// **A `Swap` event**: the pair, the trader, the first and last bins it
/// crossed, what came into the pair and what left it, the way, and its
/// fees, all in the input's mint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwapEvent {
    pub pair: Address,
    pub from: Address,
    pub start_bin_id: i32,
    pub end_bin_id: i32,
    /// What left the trader, and what the output's reserve sent.
    pub amount_in: u64,
    pub amount_out: u64,
    /// `true` where X went in and Y came out.
    pub swap_for_y: bool,
    /// The whole fee; of it, the protocol's and the host's.
    pub fee: u64,
    pub protocol_fee: u64,
    pub fee_bps: u128,
    pub host_fee: u64,
}

impl SwapEvent {
    /// **An event's data past its tag** (as [`Cx::events`] gives it, its
    /// discriminator first): `None` for another event, [`Undecoded::Layout`]
    /// for one whose bytes do not read.
    pub fn read(data: &[u8]) -> Option<Result<SwapEvent, Undecoded>> {
        if data.get(..8)? != SWAP_EVENT {
            return None;
        }
        let mut f = Fields {
            p: &data[8..],
            at: 0,
        };
        Some(SwapEvent::fields(&mut f).ok_or(Undecoded::Layout))
    }

    fn fields(f: &mut Fields<'_>) -> Option<SwapEvent> {
        Some(SwapEvent {
            pair: f.key()?,
            from: f.key()?,
            start_bin_id: f.i32()?,
            end_bin_id: f.i32()?,
            amount_in: f.u64()?,
            amount_out: f.u64()?,
            swap_for_y: f.flag()?,
            fee: f.u64()?,
            protocol_fee: f.u64()?,
            fee_bps: f.u128()?,
            host_fee: f.u64()?,
        })
    }
}

/// **A `Swap2Evt`**, the swap's second event: the pair and the trader, then
/// its fee's parts, which add up to the `Swap` event's `fee` with its
/// `protocol_fee`, and the mint the fee was taken in. Its fields between the
/// bins and the parts (41 bytes) are not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeeSplit {
    pub pair: Address,
    pub from: Address,
    /// The liquidity providers', the limit orders' and the host's.
    pub liquidity_fee: u64,
    pub orders_fee: u64,
    pub host_fee: u64,
    /// Whether the fee was taken of the input, and whether in X.
    pub fee_on_input: bool,
    pub fee_in_x: bool,
}

impl FeeSplit {
    /// **An event's data past its tag**: `None` for another event,
    /// [`Undecoded::Layout`] for one whose bytes do not read.
    pub fn read(data: &[u8]) -> Option<Result<FeeSplit, Undecoded>> {
        if data.get(..8)? != discriminator::SWAP2_EVT {
            return None;
        }
        let mut f = Fields {
            p: &data[8..],
            at: 0,
        };
        let read = |f: &mut Fields<'_>| {
            let (pair, from) = (f.key()?, f.key()?);
            f.bytes(8 + 41)?;
            Some(FeeSplit {
                pair,
                from,
                liquidity_fee: f.u64()?,
                orders_fee: {
                    f.bytes(8)?;
                    f.u64()?
                },
                host_fee: f.u64()?,
                fee_on_input: f.flag()?,
                fee_in_x: f.flag()?,
            })
        };
        Some(read(&mut f).ok_or(Undecoded::Layout))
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

    fn i32(&mut self) -> Option<i32> {
        self.bytes(4)
            .and_then(|b| b.try_into().ok())
            .map(i32::from_le_bytes)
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
        match self.bytes(1)?[0] {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }
}

/// The key of the `i`-th account of `call`, or `Layout`.
fn key(cx: &Cx<'_>, call: CallAt, i: usize) -> Result<u8, Undecoded> {
    cx.call(call)
        .and_then(|c| c.accounts.get(i).copied())
        .ok_or(Undecoded::Layout)
}

/// The address of the `i`-th account of `call`, or `Layout`.
fn need(cx: &Cx<'_>, call: CallAt, i: usize) -> Result<Address, Undecoded> {
    cx.account(call, i).copied().ok_or(Undecoded::Layout)
}

/// Whether `t` moved tokens from one account to another.
fn is_move(t: &Transfer) -> bool {
    matches!(
        t.kind,
        Move::Transfer | Move::TransferChecked | Move::TransferCheckedWithFee
    )
}

/// What the transfers under `call` moved from `from` into `to`, summed,
/// but `except`; and how many of them there were, and the first.
fn moved<'a>(
    cx: &Cx<'a>,
    call: CallAt,
    (from, to): (u8, u8),
    except: Option<&Transfer>,
) -> (u64, usize, Option<&'a Transfer>) {
    let (mut sum, mut n, mut first) = (0u64, 0usize, None);
    for t in cx.transfers(call).filter(|t| {
        is_move(t)
            && t.source == Some(from)
            && t.destination == Some(to)
            && except.is_none_or(|x| x != *t)
    }) {
        first = first.or(Some(t));
        n += 1;
        sum = sum.saturating_add(t.atoms);
    }
    (sum, n, first)
}

/// The decimals of `mint`: the transfer's, the native mint's, or those a
/// token balance of the transaction says of it.
fn decimals(cx: &Cx<'_>, t: Option<&Transfer>, mint: &Address) -> Option<u8> {
    if let Some(d) = t.and_then(|t| t.decimals) {
        return Some(d);
    }
    if *mint == NATIVE_MINT {
        return Some(NATIVE_DECIMALS);
    }
    cx.tx()
        .tokens?
        .iter()
        .find(|b| b.mint == *mint)
        .map(|b| b.decimals)
}

/// **What a Token-2022 mint withheld of `t` at the account it reached**:
/// nothing of a transfer of SPL Token's, which withholds nothing, and the
/// fee of one that says it. Of Token-2022's, what it withheld there over
/// the transaction is what it moved into the account, less what it moved
/// out and less what the account's balance gained (an account no balance
/// names, one the transaction opened and closed, held nothing before or
/// after): none there is none of `t`, and where some, all of it is `t`'s
/// where `t` is the one move into the account. An account no balance
/// names, where the transaction lists them, held nothing before or after
/// (it was opened and closed there). `Needs` of the balances where the
/// transaction lists none (or an empty list). Where other moves reached the account too, the
/// mint's rate is the one whose fee on each, rounded up as Token-2022's,
/// adds up to what it withheld there, and `t`'s fee at that rate is what it
/// withheld of `t` (`3kF9ceJC…`: 453,286,229 DEW9dS from DLMM and 4,605,666
/// from another venue's pool into one account, 4,578,920 withheld, 1% of each rounded
/// up); `Unbalanced` where no one rate does, where it is more than `t`
/// moved, or less than nothing.
fn withheld(cx: &Cx<'_>, t: &Transfer) -> Result<u64, Undecoded> {
    if let Some(fee) = t.fee {
        return Ok(fee);
    }
    if t.program != TOKEN_2022_PROGRAM {
        return Ok(0);
    }
    let to = t.destination.ok_or(Undecoded::Unbalanced)?;
    let (mut net, mut into, mut sum) = (0i128, 0usize, 0u128);
    for m in cx.all_transfers() {
        if m.program != TOKEN_2022_PROGRAM {
            continue;
        }
        if m.destination == Some(to) {
            net += i128::from(m.atoms);
            into += 1;
            sum += u128::from(m.atoms);
        }
        if m.source == Some(to) {
            net -= i128::from(m.atoms);
        }
    }
    let b = cx.balance(to);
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
    if into == 1 {
        return if all > t.atoms {
            Err(Undecoded::Unbalanced)
        } else {
            Ok(all)
        };
    }
    // Several moves into the account: the mint's rate is the one whose fee
    // on each (Token-2022's, the rate's part rounded up) adds up to what it
    // withheld there, and `t`'s is its part; no one rate, `Unbalanced`.
    let fee = |atoms: u64, bps: u64| (u128::from(atoms) * u128::from(bps)).div_ceil(10_000);
    let into_to = || {
        cx.all_transfers()
            .iter()
            .filter(move |m| m.program == TOKEN_2022_PROGRAM && m.destination == Some(to))
            .map(|m| m.atoms)
    };
    let guess = u64::try_from(u128::from(all) * 10_000 / sum.max(1)).unwrap_or(u64::MAX);
    let mut rates = (guess.saturating_sub(2)..=guess.saturating_add(2))
        .filter(|bps| (1..=10_000).contains(bps))
        .filter(|bps| into_to().map(|a| fee(a, *bps)).sum::<u128>() == u128::from(all));
    let (Some(bps), None) = (rates.next(), rates.next()) else {
        return Err(Undecoded::Unbalanced);
    };
    u64::try_from(fee(t.atoms, bps)).map_err(|_| Undecoded::Unbalanced)
}

/// **A swap's fees**, from its `Swap2Evt` held to its `Swap` event: the
/// same pair and trader, the same host's fee, parts that add up to the
/// fee; each part that is not nought, the liquidity's always, in the mint
/// the event says, the host's with the account it was paid into. A swap
/// that logged no `Swap2Evt` states no fee: the `Swap` event does not say
/// the fee's mint. Two are `Layout`.
fn fees(
    cx: &Cx<'_>,
    call: CallAt,
    e: &SwapEvent,
    (mint_x, mint_y): (Address, Address),
    host_paid: Option<&Transfer>,
) -> Result<FeeList, Undecoded> {
    let mut split = None;
    for (_, data) in cx.events(call) {
        match FeeSplit::read(data) {
            None => {}
            Some(Err(why)) => return Err(why),
            Some(Ok(s)) if split.is_none() => split = Some(s),
            Some(Ok(_)) => return Err(Undecoded::Layout),
        }
    }
    let mut fees = FeeList::new();
    let Some(s) = split else {
        return Ok(fees);
    };
    let parts = [s.liquidity_fee, e.protocol_fee, s.orders_fee, s.host_fee]
        .into_iter()
        .try_fold(0u64, u64::checked_add);
    if s.pair != e.pair || s.from != e.from || s.host_fee != e.host_fee || parts != Some(e.fee) {
        return Err(Undecoded::Layout);
    }
    let mint = if s.fee_in_x { mint_x } else { mint_y };
    if host_paid.is_some_and(|t| t.mint.is_some_and(|m| m != mint)) {
        return Err(Undecoded::Unbalanced);
    }
    let host = host_paid
        .and_then(|t| t.destination)
        .and_then(|k| cx.tx().key(k))
        .copied();
    for (kind, atoms, recipient) in [
        (FeeKind::Lp, s.liquidity_fee, None),
        (FeeKind::Protocol, e.protocol_fee, None),
        (FeeKind::Other, s.orders_fee, None),
        (FeeKind::Referral, s.host_fee, host),
    ] {
        if atoms > 0 || kind == FeeKind::Lp {
            // Four fit: a list holds four.
            let _ = fees.push(Fee {
                kind,
                mint,
                atoms,
                recipient,
            });
        }
    }
    Ok(fees)
}

/// **The one `Swap` event `call` logged by calling itself**: `Layout`
/// where it logged none or two, or one does not read.
fn event_of(cx: &Cx<'_>, call: CallAt) -> Result<SwapEvent, Undecoded> {
    let mut found = None;
    for (_, data) in cx.events(call) {
        match SwapEvent::read(data) {
            None => {}
            Some(Err(why)) => return Err(why),
            Some(Ok(e)) if found.is_none() => found = Some(e),
            Some(Ok(_)) => return Err(Undecoded::Layout),
        }
    }
    found.ok_or(Undecoded::Layout)
}

/// **A swap's leg**, from its event, held to its instruction and to what
/// moved under its call.
fn swap(call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
    let e = event_of(cx, call)?;
    let pair = need(cx, call, at::PAIR)?;
    let trader = need(cx, call, at::USER)?;
    if e.pair != pair || e.from != trader {
        return Err(Undecoded::Layout);
    }
    let (mint_x, mint_y) = (need(cx, call, at::MINT_X)?, need(cx, call, at::MINT_Y)?);
    let (reserve_x, reserve_y) = (key(cx, call, at::RESERVE_X)?, key(cx, call, at::RESERVE_Y)?);
    let (user_in, user_out) = (key(cx, call, at::USER_IN)?, key(cx, call, at::USER_OUT)?);
    let (in_mint, out_mint, reserve_in, reserve_out) = if e.swap_for_y {
        (mint_x, mint_y, reserve_x, reserve_y)
    } else {
        (mint_y, mint_x, reserve_y, reserve_x)
    };
    // The host's fee: the one transfer of it out of either reserve into the
    // account the instruction names the host's (the trader's own, at
    // times), where the event states one.
    let host_key = key(cx, call, at::HOST).ok();
    let host_paid = if e.host_fee > 0 {
        let mut found = cx.transfers(call).filter(|t| {
            is_move(t)
                && (t.source == Some(reserve_x) || t.source == Some(reserve_y))
                && t.destination.is_some()
                && t.destination == host_key
                && t.atoms == e.host_fee
        });
        match (found.next(), found.next()) {
            (Some(t), None) => Some(t),
            _ => return Err(Undecoded::Unbalanced),
        }
    } else {
        None
    };
    let (paid, _, first_in) = moved(cx, call, (user_in, reserve_in), host_paid);
    let (back, ..) = moved(cx, call, (reserve_in, user_in), host_paid);
    let (sent, outs, first_out) = moved(cx, call, (reserve_out, user_out), host_paid);
    let first_out = first_out.ok_or(Undecoded::Unbalanced)?;
    if paid != e.amount_in || back != 0 || sent != e.amount_out {
        return Err(Undecoded::Unbalanced);
    }
    // A mint withheld its fee of the one transfer out.
    let kept = match outs {
        1 => withheld(cx, first_out)?,
        _ if first_out.program == TOKEN_2022_PROGRAM => return Err(Undecoded::Unbalanced),
        _ => 0,
    };
    let got = sent.checked_sub(kept).ok_or(Undecoded::Unbalanced)?;
    let fees = fees(cx, call, &e, (mint_x, mint_y), host_paid)?;
    out.leg(Leg {
        at: call,
        program: PROGRAM,
        pool: Some(pair),
        base: Some(mint_x),
        trader,
        input: Side {
            mint: in_mint,
            atoms: e.amount_in,
            decimals: decimals(cx, first_in, &in_mint),
            account: cx.account(call, at::USER_IN).copied(),
        },
        output: Side {
            mint: out_mint,
            atoms: got,
            decimals: decimals(cx, Some(first_out), &out_mint),
            account: cx.account(call, at::USER_OUT).copied(),
        },
        fees,
        reserves_after: None,
    });
    Ok(())
}

/// **How a liquidity instruction names its accounts**: of both mints,
/// `[position, pair, bitmap extension, the owner's account of X, of Y,
/// reserve X, reserve Y, X's mint, Y's mint, …]`; of one,
/// `[position, pair, bitmap extension, the owner's account, the reserve,
/// its mint, …]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiquidityLayout {
    Both,
    One,
}

/// The layout of a liquidity instruction, by its first eight bytes;
/// `None` for any other.
pub fn liquidity_layout(data: &[u8]) -> Option<LiquidityLayout> {
    use discriminator as d;
    let disc: [u8; 8] = data.get(..8)?.try_into().ok()?;
    match disc {
        d::ADD_LIQUIDITY
        | d::ADD_LIQUIDITY2
        | d::ADD_LIQUIDITY_BY_STRATEGY
        | d::ADD_LIQUIDITY_BY_STRATEGY2
        | d::ADD_LIQUIDITY_BY_WEIGHT
        | d::ADD_LIQUIDITY_BY_WEIGHT2
        | d::REMOVE_LIQUIDITY
        | d::REMOVE_LIQUIDITY2
        | d::REMOVE_LIQUIDITY_BY_RANGE
        | d::REMOVE_LIQUIDITY_BY_RANGE2
        | d::REMOVE_ALL_LIQUIDITY
        | d::REBALANCE_LIQUIDITY => Some(LiquidityLayout::Both),
        d::ADD_LIQUIDITY_ONE_SIDE
        | d::ADD_LIQUIDITY_ONE_SIDE_PRECISE
        | d::ADD_LIQUIDITY_ONE_SIDE_PRECISE2
        | d::ADD_LIQUIDITY_BY_STRATEGY_ONE_SIDE => Some(LiquidityLayout::One),
        _ => None,
    }
}

/// **An `AddLiquidity` or a `RemoveLiquidity` event**: the pair, who put
/// the liquidity in or took it out, the position, and what of X and of Y
/// went into the reserves or came out of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiquidityEvent {
    pub change: Change,
    pub pair: Address,
    pub from: Address,
    pub position: Address,
    pub amounts: [u64; 2],
}

impl LiquidityEvent {
    /// **An event's data past its tag**: `None` for another event,
    /// [`Undecoded::Layout`] for one whose bytes do not read.
    pub fn read(data: &[u8]) -> Option<Result<LiquidityEvent, Undecoded>> {
        let change = match data.get(..8)? {
            d if d == discriminator::ADD_LIQUIDITY_EVENT => Change::Add,
            d if d == discriminator::REMOVE_LIQUIDITY_EVENT => Change::Remove,
            _ => return None,
        };
        let mut f = Fields {
            p: &data[8..],
            at: 0,
        };
        let read = |f: &mut Fields<'_>| {
            Some(LiquidityEvent {
                change,
                pair: f.key()?,
                from: f.key()?,
                position: f.key()?,
                amounts: [f.u64()?, f.u64()?],
            })
        };
        Some(read(&mut f).ok_or(Undecoded::Layout))
    }
}

/// The liquidity events a call logged, at most [`LIQUIDITY_MOST`] of
/// them, in order; how many. `Layout` where one does not read, or there
/// are more.
const LIQUIDITY_MOST: usize = 4;

fn liquidity_events(
    cx: &Cx<'_>,
    call: CallAt,
) -> Result<([Option<LiquidityEvent>; LIQUIDITY_MOST], usize), Undecoded> {
    let (mut found, mut n) = ([None; LIQUIDITY_MOST], 0);
    for (_, data) in cx.events(call) {
        match LiquidityEvent::read(data) {
            None => {}
            Some(Err(why)) => return Err(why),
            Some(Ok(e)) => {
                *found.get_mut(n).ok_or(Undecoded::Layout)? = Some(e);
                n += 1;
            }
        }
    }
    Ok((found, n))
}

/// What the transfers under `call` moved into `reserve` (`into`) or out
/// of it, summed.
fn through(cx: &Cx<'_>, call: CallAt, reserve: u8, into: bool) -> u64 {
    cx.transfers(call)
        .filter(|t| is_move(t))
        .filter(|t| {
            if into {
                t.destination == Some(reserve)
            } else {
                t.source == Some(reserve)
            }
        })
        .fold(0u64, |sum, t| sum.saturating_add(t.atoms))
}

/// **Liquidity put in or taken out**: a [`Liquidity`] of each
/// `AddLiquidity` and `RemoveLiquidity` event the call logged, of the
/// event's owner on its pair, its sides what of X and of Y the event says
/// moved. The event's pair is the instruction's; what the events put in
/// is what moved into each reserve under the call, what they took out
/// what moved out of it, else `Unbalanced`. Of one mint, the side is the
/// event's one amount that is not nought: X or Y, whichever the reserve
/// is; the other side, which the instruction does not name, is none. A
/// rebalance logs neither event ([`rebalance`]); any other call that
/// logged neither is no record.
fn liquidity(
    call: CallAt,
    cx: &Cx<'_>,
    layout: LiquidityLayout,
    out: &mut Records,
) -> Result<(), Undecoded> {
    let (found, n) = liquidity_events(cx, call)?;
    if n == 0 {
        if cx.data(call).and_then(|d| d.get(..8)) == Some(&discriminator::REBALANCE_LIQUIDITY[..]) {
            return rebalance(call, cx, out);
        }
        return Ok(());
    }
    let pair = need(cx, call, 1)?;
    let (mut put, mut took) = ([0u64; 2], [0u64; 2]);
    for e in found.iter().take(n).flatten() {
        if e.pair != pair {
            return Err(Undecoded::Layout);
        }
        let sum = if e.change == Change::Add {
            &mut put
        } else {
            &mut took
        };
        for (s, a) in sum.iter_mut().zip(e.amounts) {
            *s = s.checked_add(a).ok_or(Undecoded::Unbalanced)?;
        }
    }
    // Each side: its mint, its reserve, and the owner's account.
    let sides: [Option<(Address, u8, usize)>; 2] = match layout {
        LiquidityLayout::Both => [
            Some((need(cx, call, 7)?, key(cx, call, 5)?, 3)),
            Some((need(cx, call, 8)?, key(cx, call, 6)?, 4)),
        ],
        LiquidityLayout::One => {
            let one = Some((need(cx, call, 5)?, key(cx, call, 4)?, 3));
            match (
                put.iter().chain(&took).filter(|a| **a > 0).count(),
                put[0] > 0 || took[0] > 0,
            ) {
                (0, _) => return Ok(()),
                (_, true) if put[1] == 0 && took[1] == 0 => [one, None],
                (_, false) => [None, one],
                _ => return Err(Undecoded::Layout),
            }
        }
    };
    for (i, side) in sides.iter().enumerate() {
        match side {
            Some((_, reserve, _)) => {
                if through(cx, call, *reserve, true) != put[i]
                    || through(cx, call, *reserve, false) != took[i]
                {
                    return Err(Undecoded::Unbalanced);
                }
            }
            None if put[i] > 0 || took[i] > 0 => return Err(Undecoded::Layout),
            None => {}
        }
    }
    for e in found.iter().take(n).flatten() {
        let side = |i: usize| {
            sides[i].map(|(mint, _, account)| Side {
                mint,
                atoms: e.amounts[i],
                decimals: decimals(cx, None, &mint),
                account: cx.account(call, account).copied(),
            })
        };
        out.liquidity(Liquidity {
            at: call,
            program: PROGRAM,
            change: e.change,
            pool: e.pair,
            owner: e.from,
            sides: [side(0), side(1)],
            lp: None,
        });
    }
    Ok(())
}

/// Where `rebalance_liquidity` names its owner.
const REBALANCE_OWNER: usize = 9;

/// **A position rebalanced** (`rebalance_liquidity`), which logs no
/// `AddLiquidity` or `RemoveLiquidity` event: what moved into the two
/// reserves under its call is liquidity its owner put in, what moved out
/// of them liquidity taken out, each a [`Liquidity`] where it is not
/// nought, from the transfers alone.
fn rebalance(call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
    let pair = need(cx, call, 1)?;
    let owner = need(cx, call, REBALANCE_OWNER)?;
    let mints = [need(cx, call, 7)?, need(cx, call, 8)?];
    let reserves = [key(cx, call, 5)?, key(cx, call, 6)?];
    for (change, into) in [(Change::Add, true), (Change::Remove, false)] {
        let moved = reserves.map(|r| through(cx, call, r, into));
        if moved == [0, 0] {
            continue;
        }
        let side = |i: usize| {
            Some(Side {
                mint: mints[i],
                atoms: moved[i],
                decimals: decimals(cx, None, &mints[i]),
                account: cx.account(call, 3 + i).copied(),
            })
        };
        out.liquidity(Liquidity {
            at: call,
            program: PROGRAM,
            change,
            pool: pair,
            owner,
            sides: [side(0), side(1)],
            lp: None,
        });
    }
    Ok(())
}
