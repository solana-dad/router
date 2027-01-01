//! **Raydium CPMM's calls, read back from a transaction** ([`DECODER`],
//! the module's face for `dad-decode`).
//!
//! The program states what a swap did in an event it logs as a line of
//! its own (`Program data:`, [`SwapEvent`]), and what a deposit or a
//! withdrawal did in another ([`LpChangeEvent`]); a pool's creation logs
//! none. The decoder reads:
//!
//! - a swap (`swap_base_input`, `swap_base_output`): a [`Leg`] of the
//!   instruction's signer on the pool, from its event, or from its
//!   transfers where its lines are not all there;
//! - a pool created (`initialize`): a [`Liquidity`] that opens it, from
//!   the instruction's amounts and the shares minted under it;
//! - liquidity put in (`deposit`) and taken out (`withdraw`): a
//!   [`Liquidity`] of the pool, from its event and the shares the
//!   instruction names.
//!
//! An event names its pool and, of a swap, the two mints and the way it
//! went: each is held to the instruction's accounts at the places its
//! layout gives them ([`Layout`]), and an event that names another pool,
//! another mint or another way, a call of a swap or of liquidity that
//! logged none of its event or two, and an event whose bytes do not read,
//! are [`Undecoded::Layout`], with nothing of the call kept. The event is
//! read from the call's own lines, so another program's event of the same
//! first bytes is never this one's.
//!
//! **Where the lines of a call are not all there** (a transaction without
//! logs, as the self-check's feed carries it, or whose logs were cut
//! short) a swap is read from its two transfers: what left the trader's
//! account into the input's vault, and what the output's vault sent the
//! trader's account less what a Token-2022 mint withheld of it there,
//! which the token balances say (what the program moved into the account
//! over the transaction, less what out, less what its balance gained):
//! none there is none of the swap's, and some is all the swap's where
//! its transfer is the one into the account; where others reached it too
//! (a route split over pools), the swap's part is what the one rate that
//! took it of them all takes of its own, and with no such rate the swap is
//! [`Undecoded::Needs`] of the logs. Its leg, on the
//! instruction's pool, has no fee and no reserves, which no transfer
//! says. A deposit and a withdrawal without their lines are `Needs` of
//! the logs; a pool's creation reads without them. The decoder needs the
//! token balances ([`Decode::needs`]): a transaction without them is not
//! handed over.
//!
//! Not read, as today's decoder reads none of them either: a pool created
//! with a permission (`initialize_with_permission`), and the program's
//! collections of the fees a pool owes (`collect_protocol_fee`,
//! `collect_fund_fee`, `collect_creator_fee`, and an instruction of no
//! argument and sixteen accounts that pays them out of a vault): no record.
//! Their transfers out of a vault are the authority's, an account that never
//! trades.
//!
//! **A swap's two sides** are what left the trader's account and what
//! reached it: the input the vault received and what its mint withheld
//! on the way in, the output the vault sent less what its mint withheld
//! on the way out. Its fees are the trade fee, in the input's mint, which
//! stays in the input vault, its liquidity providers' part in the
//! reserves and the protocol's and the fund's shares owed out of it until
//! each is collected; and the pool creator's fee, where the pool takes
//! one, in the input's mint or in the output's, which stays in its vault
//! until it is collected. A pool prices neither of its two mints over the
//! other: a leg names no base.
//!
//! **The reserves after a swap** are the pool's two vaults less the fees
//! they hold for others, the reserves the next swap is priced on. The
//! event states those the swap itself was priced on, before it, and what
//! it moved; the reserves after it are the input's before, plus what the
//! vault received, less the creator's fee taken there and the protocol's
//! and the fund's shares of the trade fee, which are of the rates of the
//! pool's config, an account the transaction does not carry. So a leg
//! says the reserves after it where the program says them: where the next
//! call of the program that names the pool is a swap on it, whose event
//! states the reserves it was priced on, and nothing moved into or out
//! of the pool's vaults between the two but under the first. Elsewhere it
//! says none, rather than a number one of those shares off.
//!
//! The bytes are read as the program writes them, little-endian, field by
//! field; an event the program has since made longer reads the same.

use dad_decode::walk::{NATIVE_DECIMALS, NATIVE_MINT, TOKEN_2022_PROGRAM};
use dad_decode::{
    Address, CallAt, Change, Cx, Decode, Fee, FeeKind, FeeList, Identity, Kind, Leg, Liquidity,
    Move, Needs, Records, Side, Transfer, Undecoded,
};

use crate::program::{instruction, AUTHORITY, PROGRAM, SWAP_EVENT};

/// **The decoder of Raydium CPMM's pools**: what a registry is handed.
pub struct RaydiumCpmmDecoder;

/// The decoder's one value.
pub static DECODER: RaydiumCpmmDecoder = RaydiumCpmmDecoder;

/// The module's own names and program ([`crate::MODULE`]'s `Info`); the
/// authority of every pool's vaults never trades.
static IDENTITY: Identity = Identity {
    name: crate::INFO.name,
    label: crate::INFO.label,
    aliases: crate::INFO.aliases,
    programs: &[PROGRAM],
    kind: Kind::Venue,
    never_traders: &[AUTHORITY],
};

/// **The discriminators the decoder reads** that [`crate::program`] does
/// not hold: the first eight bytes of an instruction's data
/// (`sha256("global:<name>")`), and of an event's line
/// (`sha256("event:<Name>")`).
pub mod discriminator {
    /// `initialize`: a pool created, with what its creator puts in.
    pub const INITIALIZE: [u8; 8] = [175, 175, 109, 31, 13, 152, 155, 237];
    /// `deposit`, `withdraw`.
    pub const DEPOSIT: [u8; 8] = [242, 35, 198, 137, 82, 225, 242, 182];
    pub const WITHDRAW: [u8; 8] = [183, 18, 70, 156, 148, 109, 161, 34];
    /// `LpChangeEvent`, which `deposit` and `withdraw` log.
    pub const LP_CHANGE_EVENT: [u8; 8] = [121, 163, 205, 201, 57, 218, 117, 60];
}

use discriminator as d;

/// **Where an instruction names what its event does not.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// Both swaps, `exact_in` for `swap_base_input`: `[trader, authority,
    /// config, pool, the trader's account of the input, of the output, the
    /// input's vault, the output's, the input's token program, the
    /// output's, the input's mint, the output's, the observation account]`.
    Swap { exact_in: bool },
    /// `initialize`: `[creator, config, authority, pool, token 0's mint,
    /// token 1's, the shares' mint, the creator's account of token 0, of
    /// token 1, of the shares, token 0's vault, token 1's, …]`; then in
    /// its data what the creator puts in of each.
    Initialize,
    /// `deposit` ([`Change::Add`]) and `withdraw` ([`Change::Remove`]):
    /// `[owner, authority, pool, the owner's account of the shares, of
    /// token 0, of token 1, token 0's vault, token 1's, two token
    /// programs, token 0's mint, token 1's, the shares' mint, …]`; then
    /// in its data the shares minted or burnt.
    Liquidity(Change),
}

impl Layout {
    /// The layout of an instruction, by its first eight bytes.
    pub fn of(data: &[u8]) -> Option<Layout> {
        let disc: [u8; 8] = data.get(..8)?.try_into().ok()?;
        Some(match disc {
            instruction::SWAP_BASE_INPUT => Layout::Swap { exact_in: true },
            instruction::SWAP_BASE_OUTPUT => Layout::Swap { exact_in: false },
            d::INITIALIZE => Layout::Initialize,
            d::DEPOSIT => Layout::Liquidity(Change::Add),
            d::WITHDRAW => Layout::Liquidity(Change::Remove),
            _ => return None,
        })
    }
}

/// Where a swap names its pool, the input's and the output's vaults and
/// mints, and the trader's two accounts.
mod swap_at {
    pub const TRADER: usize = 0;
    pub const POOL: usize = 3;
    pub const INPUT_ACCOUNT: usize = 4;
    pub const OUTPUT_ACCOUNT: usize = 5;
    pub const INPUT_VAULT: usize = 6;
    pub const OUTPUT_VAULT: usize = 7;
    pub const INPUT_MINT: usize = 10;
    pub const OUTPUT_MINT: usize = 11;
}

impl Decode for RaydiumCpmmDecoder {
    fn identity(&self) -> &'static Identity {
        &IDENTITY
    }

    /// The token balances: a swap whose lines are not all there is read
    /// from its transfers, and only the balances say what a Token-2022
    /// mint withheld of its output.
    fn needs(&self) -> Needs {
        Needs::TOKENS
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        match cx.data(call).and_then(Layout::of) {
            None => Ok(()),
            Some(Layout::Swap { exact_in }) => swap(call, cx, exact_in, out),
            Some(Layout::Initialize) => initialize(call, cx, out),
            Some(Layout::Liquidity(change)) => liquidity(call, cx, change, out),
        }
    }
}

/// **An event the program logged**, of those the decoder reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Swap(SwapEvent),
    LpChange(LpChangeEvent),
}

impl Event {
    /// **A `Program data:` payload** (as [`Cx::log_data`] gives it, its
    /// discriminator first): `None` for one of no discriminator the
    /// decoder reads, [`Undecoded::Layout`] for one whose bytes do not.
    pub fn read(payload: &[u8]) -> Option<Result<Event, Undecoded>> {
        let disc: [u8; 8] = payload.get(..8)?.try_into().ok()?;
        let p = &payload[8..];
        let event = match disc {
            SWAP_EVENT => SwapEvent::read(p).map(Event::Swap),
            d::LP_CHANGE_EVENT => LpChangeEvent::read(p).map(Event::LpChange),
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

/// **A `SwapEvent`**: the pool, the reserves the swap was priced on, what
/// the vaults received and sent and what the mints withheld of each, the
/// way, the two mints, and the fees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwapEvent {
    pub pool: Address,
    /// The pool's two vaults before the swap, less the fees they held for
    /// others: the reserves it was priced on.
    pub input_vault_before: u64,
    pub output_vault_before: u64,
    /// What the input vault received, and what the output vault sent.
    pub input_amount: u64,
    pub output_amount: u64,
    /// What each mint withheld: of what the trader sent, and of what the
    /// output vault sent.
    pub input_transfer_fee: u64,
    pub output_transfer_fee: u64,
    /// `true` for `swap_base_input`.
    pub base_input: bool,
    pub input_mint: Address,
    pub output_mint: Address,
    /// The trade fee, in atoms of the input.
    pub trade_fee: u64,
    /// The pool creator's fee: of the input where
    /// [`SwapEvent::creator_fee_on_input`], of the output otherwise.
    pub creator_fee: u64,
    pub creator_fee_on_input: bool,
}

impl SwapEvent {
    /// The event's payload past its discriminator; `None` where it ends
    /// before its last field, or a flag is neither 0 nor 1.
    pub fn read(p: &[u8]) -> Option<SwapEvent> {
        let mut f = Fields { p, at: 0 };
        Some(SwapEvent {
            pool: f.key()?,
            input_vault_before: f.u64()?,
            output_vault_before: f.u64()?,
            input_amount: f.u64()?,
            output_amount: f.u64()?,
            input_transfer_fee: f.u64()?,
            output_transfer_fee: f.u64()?,
            base_input: f.flag()?,
            input_mint: f.key()?,
            output_mint: f.key()?,
            trade_fee: f.u64()?,
            creator_fee: f.u64()?,
            creator_fee_on_input: f.flag()?,
        })
    }

    /// What left the trader: what the vault received and what the mint
    /// withheld of it.
    pub fn paid(&self) -> Option<u64> {
        self.input_amount.checked_add(self.input_transfer_fee)
    }

    /// What reached the trader: what the vault sent less what the mint
    /// withheld of it.
    pub fn got(&self) -> Option<u64> {
        self.output_amount.checked_sub(self.output_transfer_fee)
    }
}

/// **An `LpChangeEvent`**: the pool, its shares and its reserves before,
/// what moved of each of its two mints and what each mint withheld, and
/// whether liquidity was put in or taken out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LpChangeEvent {
    pub pool: Address,
    pub lp_amount_before: u64,
    pub token_0_vault_before: u64,
    pub token_1_vault_before: u64,
    /// Of a deposit, what the vaults received, the owner having sent
    /// that and what each mint withheld; of a withdrawal, what reached
    /// the owner, the vaults having sent that and what each mint withheld.
    pub token_0_amount: u64,
    pub token_1_amount: u64,
    pub token_0_transfer_fee: u64,
    pub token_1_transfer_fee: u64,
    /// [`Change::Add`] for a deposit (0), [`Change::Remove`] for a
    /// withdrawal (1).
    pub change: Change,
}

impl LpChangeEvent {
    /// The event's payload past its discriminator; `None` where it ends
    /// before its last field, or its kind is neither 0 nor 1.
    pub fn read(p: &[u8]) -> Option<LpChangeEvent> {
        let mut f = Fields { p, at: 0 };
        Some(LpChangeEvent {
            pool: f.key()?,
            lp_amount_before: f.u64()?,
            token_0_vault_before: f.u64()?,
            token_1_vault_before: f.u64()?,
            token_0_amount: f.u64()?,
            token_1_amount: f.u64()?,
            token_0_transfer_fee: f.u64()?,
            token_1_transfer_fee: f.u64()?,
            change: if f.flag()? {
                Change::Remove
            } else {
                Change::Add
            },
        })
    }

    /// What of token 0 and of token 1 left the owner (a deposit: what the
    /// vault received and what the mint withheld) or reached it (a
    /// withdrawal: the amount the event states).
    pub fn moved(&self) -> Option<[u64; 2]> {
        let side = |amount: u64, fee: u64| match self.change {
            Change::Remove => Some(amount),
            _ => amount.checked_add(fee),
        };
        Some([
            side(self.token_0_amount, self.token_0_transfer_fee)?,
            side(self.token_1_amount, self.token_1_transfer_fee)?,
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

/// The `u64` at `at` of `call`'s data, or `Layout`.
fn data_u64(cx: &Cx<'_>, call: CallAt, at: usize) -> Result<u64, Undecoded> {
    cx.data(call)
        .and_then(|d| d.get(at..at + 8))
        .and_then(|b| b.try_into().ok())
        .map(u64::from_le_bytes)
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

/// **The one event `call` logged** of those the decoder reads: `Needs`
/// of the logs where its lines are not all there, `Layout` where none or
/// two of them are there or one does not read.
fn event_of(cx: &Cx<'_>, call: CallAt) -> Result<Event, Undecoded> {
    let Some(payloads) = cx.log_data(call) else {
        // Its lines are there, and one of its payloads does not read.
        if cx.logs(call).is_some() {
            return Err(Undecoded::Layout);
        }
        return Err(Undecoded::Needs(Needs::LOGS));
    };
    let mut found = None;
    for p in payloads {
        match Event::read(p.bytes) {
            None => {}
            Some(Err(why)) => return Err(why),
            Some(Ok(e)) if found.is_none() => found = Some(e),
            Some(Ok(_)) => return Err(Undecoded::Layout),
        }
    }
    found.ok_or(Undecoded::Layout)
}

/// **The swap event of the swap `call`**, held to its instruction: its
/// pool, its two mints and its way are those the instruction names.
fn swap_event(cx: &Cx<'_>, call: CallAt, exact_in: bool) -> Result<SwapEvent, Undecoded> {
    let Event::Swap(e) = event_of(cx, call)? else {
        return Err(Undecoded::Layout);
    };
    let at = |i: usize| account(cx, call, i);
    if at(swap_at::POOL) != Some(e.pool)
        || at(swap_at::INPUT_MINT) != Some(e.input_mint)
        || at(swap_at::OUTPUT_MINT) != Some(e.output_mint)
        || e.base_input != exact_in
    {
        return Err(Undecoded::Layout);
    }
    Ok(e)
}

/// **A swap's leg**, from its event; where the call's lines are not all
/// there, from its transfers ([`swap_moved`]).
fn swap(call: CallAt, cx: &Cx<'_>, exact_in: bool, out: &mut Records) -> Result<(), Undecoded> {
    let e = match swap_event(cx, call, exact_in) {
        Ok(e) => e,
        Err(Undecoded::Needs(_)) => return swap_moved(call, cx, out),
        Err(why) => return Err(why),
    };
    let trader = need(cx, call, swap_at::TRADER)?;
    let paid = e.paid().ok_or(Undecoded::Layout)?;
    let got = e.got().ok_or(Undecoded::Unbalanced)?;
    let input = Side {
        mint: e.input_mint,
        atoms: paid,
        decimals: decimals(cx, &e.input_mint),
        account: account(cx, call, swap_at::INPUT_ACCOUNT),
    };
    let output = Side {
        mint: e.output_mint,
        atoms: got,
        decimals: decimals(cx, &e.output_mint),
        account: account(cx, call, swap_at::OUTPUT_ACCOUNT),
    };
    out.leg(Leg {
        at: call,
        program: PROGRAM,
        pool: Some(e.pool),
        base: None,
        trader,
        input,
        output,
        fees: fees(&e),
        reserves_after: reserves_after(cx, call, &e),
    });
    Ok(())
}

/// **A swap's leg without its lines**, from the two transfers under its
/// call: one from the trader's account of the input into the input's
/// vault, what left the trader; one from the output's vault into the
/// trader's account of the output, less what the output's mint withheld
/// of it there ([`withheld`]). Anything else under the call is
/// `Unbalanced`, a transfer whose mint is not the instruction's `Layout`.
/// No fee, which no transfer says, and no reserves.
fn swap_moved(call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
    let at = |i: usize| need(cx, call, i);
    let (trader, pool) = (at(swap_at::TRADER)?, at(swap_at::POOL)?);
    let (input_account, output_account) =
        (at(swap_at::INPUT_ACCOUNT)?, at(swap_at::OUTPUT_ACCOUNT)?);
    let (input_vault, output_vault) = (at(swap_at::INPUT_VAULT)?, at(swap_at::OUTPUT_VAULT)?);
    let (input_mint, output_mint) = (at(swap_at::INPUT_MINT)?, at(swap_at::OUTPUT_MINT)?);
    let tx = cx.tx();
    let key = |k: Option<u8>| k.and_then(|k| tx.key(k)).copied();
    let (mut paid, mut sent) = (None, None);
    for t in cx.transfers(call) {
        if !matches!(t.kind, Move::Transfer | Move::TransferChecked) {
            return Err(Undecoded::Unbalanced);
        }
        match (key(t.source), key(t.destination)) {
            (Some(from), Some(to))
                if (from, to) == (input_account, input_vault) && paid.is_none() =>
            {
                paid = Some(t)
            }
            (Some(from), Some(to))
                if (from, to) == (output_vault, output_account) && sent.is_none() =>
            {
                sent = Some(t)
            }
            _ => return Err(Undecoded::Unbalanced),
        }
    }
    let (Some(paid), Some(sent)) = (paid, sent) else {
        return Err(Undecoded::Unbalanced);
    };
    if paid.mint.is_some_and(|m| m != input_mint) || sent.mint.is_some_and(|m| m != output_mint) {
        return Err(Undecoded::Layout);
    }
    let got = sent.atoms - withheld(cx, sent)?;
    out.leg(Leg {
        at: call,
        program: PROGRAM,
        pool: Some(pool),
        base: None,
        trader,
        input: Side {
            mint: input_mint,
            atoms: paid.atoms,
            decimals: decimals(cx, &input_mint),
            account: Some(input_account),
        },
        output: Side {
            mint: output_mint,
            atoms: got,
            decimals: decimals(cx, &output_mint),
            account: Some(output_account),
        },
        fees: FeeList::new(),
        reserves_after: None,
    });
    Ok(())
}

/// **What the mint withheld of the transfer `t` in the account it
/// reached**: none of the token program's. Of Token-2022's, what it
/// withheld there over the transaction is what it moved into the account,
/// less what it moved out and less what the account's balance gained (an
/// account no balance names held nothing before or after): none there is
/// none of `t`, and where some, all of it is `t`'s where `t` is the one
/// move into the account, and [`at_one_rate`]'s part where others reached it
/// too. `Needs` of the balances where some was withheld in an account no
/// balance names, of the logs where no one rate says `t`'s part;
/// `Unbalanced` where it is more than `t` moved, or less than nothing.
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
    if into != 1 {
        let moved = cx
            .all_transfers()
            .iter()
            .filter(|x| x.program == TOKEN_2022_PROGRAM && x.destination == Some(account))
            .map(|x| x.atoms);
        return at_one_rate(moved, all, t.atoms).ok_or(Undecoded::Needs(Needs::LOGS));
    }
    if all > t.atoms {
        return Err(Undecoded::Unbalanced);
    }
    Ok(all)
}

/// **What a transfer fee took of `atoms`**, where of the transfers `moved`,
/// `atoms` among them, it took `all`: a mint has one rate in a transaction, in
/// basis points, and takes it of each transfer, rounded up. `None` where no
/// rate takes `all` of them (a transfer reached the mint's most), or where
/// the rates that do take `atoms` differently.
fn at_one_rate(moved: impl Iterator<Item = u64> + Clone, all: u64, atoms: u64) -> Option<u64> {
    let took = |rate: u128, atoms: u64| (u128::from(atoms) * rate).div_ceil(10_000);
    let of_all = |rate: u128| moved.clone().map(|a| took(rate, a)).sum::<u128>();
    // The first rate whose sum is `past`: a sum grows with its rate.
    let first = |past: &dyn Fn(u128) -> bool| {
        let (mut low, mut high) = (0, 10_001);
        while low < high {
            let rate = (low + high) / 2;
            if past(of_all(rate)) {
                high = rate;
            } else {
                low = rate + 1;
            }
        }
        low
    };
    let all = u128::from(all);
    let (from, to) = (first(&|sum| sum >= all), first(&|sum| sum > all));
    let part = took(from, atoms);
    (from < to && part == took(to - 1, atoms))
        .then(|| u64::try_from(part).ok())
        .flatten()
}

/// A swap's fees: the trade fee, in the input's mint, and the pool
/// creator's where it took one, in the mint it was taken in.
fn fees(e: &SwapEvent) -> FeeList {
    let mut list = FeeList::new();
    let creator = (e.creator_fee > 0).then_some(Fee {
        kind: FeeKind::Creator,
        mint: if e.creator_fee_on_input {
            e.input_mint
        } else {
            e.output_mint
        },
        atoms: e.creator_fee,
        recipient: None,
    });
    let trade = Fee {
        kind: FeeKind::Lp,
        mint: e.input_mint,
        atoms: e.trade_fee,
        recipient: None,
    };
    for fee in core::iter::once(trade).chain(creator) {
        // Two fit: a list holds four.
        let _ = list.push(fee);
    }
    list
}

/// **The pool's reserves after the swap `call`**, of its input's mint and
/// of its output's, where the program says them: the reserves the next
/// swap on the pool was priced on, where the next call of the program
/// that names the pool is that swap, its event reads and is held to it,
/// and nothing moved into or out of the pool's two vaults between the two
/// calls but under the first. `None` elsewhere.
fn reserves_after(cx: &Cx<'_>, call: CallAt, e: &SwapEvent) -> Option<[u64; 2]> {
    let tx = cx.tx();
    let vaults = [
        account(cx, call, swap_at::INPUT_VAULT)?,
        account(cx, call, swap_at::OUTPUT_VAULT)?,
    ];
    let next = tx.calls.iter().map(|c| c.at()).find(|&at| {
        at > call
            && cx.program(at) == Some(&PROGRAM)
            && cx
                .call(at)
                .is_some_and(|c| c.accounts.iter().any(|&k| tx.key(k) == Some(&e.pool)))
    })?;
    let Some(Layout::Swap { exact_in }) = cx.data(next).and_then(Layout::of) else {
        return None;
    };
    let n = swap_event(cx, next, exact_in).ok()?;
    let touched = |k: Option<u8>| {
        k.and_then(|k| tx.key(k))
            .is_some_and(|a| vaults.contains(a))
    };
    let moved_between = cx.all_transfers().iter().any(|t| {
        t.at > call
            && t.at < next
            && t.by != Some(call)
            && (touched(t.source) || touched(t.destination))
    });
    if moved_between {
        return None;
    }
    if (n.input_mint, n.output_mint) == (e.input_mint, e.output_mint) {
        Some([n.input_vault_before, n.output_vault_before])
    } else if (n.input_mint, n.output_mint) == (e.output_mint, e.input_mint) {
        Some([n.output_vault_before, n.input_vault_before])
    } else {
        None
    }
}

/// **A pool created**: what its creator put in of each mint, as the
/// instruction says, and the shares it was given, as they were minted
/// under the call.
fn initialize(call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
    let at = |i: usize| need(cx, call, i);
    let (creator, pool) = (at(0)?, at(3)?);
    let (mint_0, mint_1, lp_mint) = (at(4)?, at(5)?, at(6)?);
    let (account_0, account_1, account_lp) = (at(7)?, at(8)?, at(9)?);
    let (amount_0, amount_1) = (data_u64(cx, call, 8)?, data_u64(cx, call, 16)?);
    let tx = cx.tx();
    let shares = cx
        .transfers(call)
        .find(|t| {
            matches!(t.kind, Move::MintTo | Move::MintToChecked)
                && t.mint == Some(lp_mint)
                && t.destination.and_then(|k| tx.key(k)) == Some(&account_lp)
        })
        .ok_or(Undecoded::Unbalanced)?;
    let side = |mint: Address, atoms: u64, account: Address| Side {
        mint,
        atoms,
        decimals: decimals(cx, &mint),
        account: Some(account),
    };
    out.liquidity(Liquidity {
        at: call,
        program: PROGRAM,
        change: Change::Open,
        pool,
        owner: creator,
        sides: [
            Some(side(mint_0, amount_0, account_0)),
            Some(side(mint_1, amount_1, account_1)),
        ],
        lp: Some(side(lp_mint, shares.atoms, account_lp)),
    });
    Ok(())
}

/// **Liquidity put in or taken out**: what moved of each of the pool's
/// mints, as its event says, and the shares minted or burnt, as the
/// instruction says.
fn liquidity(
    call: CallAt,
    cx: &Cx<'_>,
    change: Change,
    out: &mut Records,
) -> Result<(), Undecoded> {
    let Event::LpChange(e) = event_of(cx, call)? else {
        return Err(Undecoded::Layout);
    };
    let at = |i: usize| need(cx, call, i);
    if at(2)? != e.pool || e.change != change {
        return Err(Undecoded::Layout);
    }
    let owner = at(0)?;
    let (mint_0, mint_1, lp_mint) = (at(10)?, at(11)?, at(12)?);
    let shares = data_u64(cx, call, 8)?;
    let [moved_0, moved_1] = e.moved().ok_or(Undecoded::Layout)?;
    let side = |mint: Address, atoms: u64, i: usize| Side {
        mint,
        atoms,
        decimals: decimals(cx, &mint),
        account: account(cx, call, i),
    };
    out.liquidity(Liquidity {
        at: call,
        program: PROGRAM,
        change,
        pool: e.pool,
        owner,
        sides: [
            Some(side(mint_0, moved_0, 4)),
            Some(side(mint_1, moved_1, 5)),
        ],
        lp: Some(side(lp_mint, shares, 3)),
    });
    Ok(())
}
