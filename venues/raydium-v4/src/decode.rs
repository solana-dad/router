//! **Raydium AMM v4's calls, read back from a transaction** ([`DECODER`],
//! the module's face for `dad-decode`).
//!
//! The program states what a call did in one line it logs itself,
//! `Program log: ray_log: <base64>` ([`RayLog`]): the bytes of a record
//! whose first byte says which. The decoder reads:
//!
//! - a swap (`swap_base_in`, `swap_base_out`, and their second forms
//!   `swap_base_in_v2`, `swap_base_out_v2`): a [`Leg`] of the
//!   instruction's trader on the pool, from the two transfers under the
//!   call, held to its line where its lines are there;
//! - a pool created (`initialize2`), liquidity put in (`deposit`) and
//!   taken out (`withdraw`): a [`Liquidity`] of the pool, from the
//!   transfers under the call and the shares minted or burnt there, held
//!   to its line where its lines are there.
//!
//! **What moved is read from the transfers.** The pool's two vaults are
//! accounts of the token program, which withholds nothing: what left the
//! trader is what its vault received, and what reached the trader what
//! the other vault sent. A swap moves exactly two amounts under its call,
//! one into a vault of the pool from the trader's account and one out of
//! the pool's other vault; anything else under it is
//! [`Undecoded::Unbalanced`]. So a swap reads without the logs, and a
//! feed that carries none still has its legs.
//!
//! **The line says the rest, and is held to what moved.** Of a swap it
//! states its kind and the instruction's two amounts, the way it went,
//! what moved, and the reserves the swap was priced on: what the two
//! vaults held less what the pool owes out of them (its fees not yet
//! taken out). A line whose kind, amounts or way are not the call's, or
//! whose amounts are not what moved, is [`Undecoded::Layout`] or
//! [`Undecoded::Unbalanced`]; a call whose lines are all there and that
//! logged none of its line or two of them is `Layout`. Where the lines
//! of a call are not all there (no logs, or logs cut short) the call is
//! read from its transfers alone.
//!
//! **The reserves after a swap** are those it was priced on, the input's
//! plus what its vault received and the output's less what its vault
//! sent: a swap takes nothing of what the pool owes, so they are the
//! reserves the next swap is priced on. A leg says them where its line is
//! read, and none elsewhere.
//!
//! **A swap's fee is not said.** The program charges a fee out of the
//! input at the rate the pool's account holds, an account the transaction
//! does not carry, and states it nowhere: a leg's fees are none. A pool
//! prices its coin in its pc: a leg names the coin, the mint of the
//! pool's first vault, as its base.
//!
//! Not read, as today's decoder reads none of them either: the program's
//! payouts of what a pool owes (`withdrawpnl`), its order book's
//! instructions and its administration. Their transfers out of a vault
//! are the authority's, an account that never trades.
//!
//! The bytes are read as the program writes them, little-endian, field by
//! field; a line of another length than its kind's does not read.

use dad_decode::walk::{NATIVE_DECIMALS, NATIVE_MINT};
use dad_decode::{
    Address, CallAt, Change, Cx, Decode, FeeList, Identity, Kind, Leg, Liquidity, Move, Needs,
    Records, Side, Transfer, Undecoded,
};

use crate::program::{instruction, AUTHORITY, PROGRAM};

/// **The decoder of Raydium AMM v4's pools**: what a registry is handed.
pub struct RaydiumV4Decoder;

/// The decoder's one value.
pub static DECODER: RaydiumV4Decoder = RaydiumV4Decoder;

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

/// **The tags the decoder reads** that [`crate::program::instruction`]
/// does not hold: the first byte of an instruction's data.
pub mod tag {
    /// `initialize2`: a pool created, with what its creator puts in.
    pub const INITIALIZE2: u8 = 1;
    /// `deposit`, `withdraw`.
    pub const DEPOSIT: u8 = 3;
    pub const WITHDRAW: u8 = 4;
}

/// **Where an instruction names what the decoder reads.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// A swap: `exact_in` for `swap_base_in` and `swap_base_in_v2`; the
    /// places of the pool's two vaults and of the trader. Of the first
    /// form, with the pool's target orders (18 accounts): `[token program,
    /// pool, authority, open orders, target orders, the coin's vault, the
    /// pc's, the order book's eight, the trader's account of the input, of
    /// the output, the trader]`; without them (17) the same less the
    /// fifth. Of the second form: `[token program, pool, authority, the
    /// coin's vault, the pc's, the trader's account of the input, of the
    /// output, the trader]`.
    Swap {
        exact_in: bool,
        vaults: [usize; 2],
        trader: usize,
    },
    /// `initialize2`: `[token program, associated token program, system
    /// program, rent, pool, authority, open orders, the shares' mint, the
    /// coin's mint, the pc's, the coin's vault, the pc's, target orders,
    /// config, fee account, market program, market, creator, the
    /// creator's account of the coin, of the pc, of the shares]`.
    Initialize,
    /// `deposit` ([`Change::Add`]) and `withdraw` ([`Change::Remove`]):
    /// `[token program, pool, authority, open orders, target orders, the
    /// shares' mint, the coin's vault, the pc's, …]`.
    Liquidity(Change),
}

impl Layout {
    /// The layout of a call, by the first byte of its data and how many
    /// accounts it names: `None` for an instruction the decoder does not
    /// read, `Some(Err(Layout))` for a swap of a number of accounts the
    /// program takes in no form.
    pub fn of(data: &[u8], accounts: usize) -> Option<Result<Layout, Undecoded>> {
        let swap = |exact_in: bool, first_form: bool| {
            let at = match (first_form, accounts) {
                (true, 18) => Some(([5, 6], 17)),
                (true, 17) => Some(([4, 5], 16)),
                (false, n) if n >= 8 => Some(([3, 4], 7)),
                _ => None,
            };
            at.map(|(vaults, trader)| Layout::Swap {
                exact_in,
                vaults,
                trader,
            })
            .ok_or(Undecoded::Layout)
        };
        Some(match *data.first()? {
            instruction::SWAP_BASE_IN => swap(true, true),
            instruction::SWAP_BASE_OUT => swap(false, true),
            instruction::SWAP_BASE_IN_V2 => swap(true, false),
            instruction::SWAP_BASE_OUT_V2 => swap(false, false),
            tag::INITIALIZE2 => Ok(Layout::Initialize),
            tag::DEPOSIT => Ok(Layout::Liquidity(Change::Add)),
            tag::WITHDRAW => Ok(Layout::Liquidity(Change::Remove)),
            _ => return None,
        })
    }
}

/// Where a pool's creation, a deposit and a withdrawal name the pool, the
/// shares' mint and the two vaults.
mod at {
    pub const INITIALIZE_POOL: usize = 4;
    pub const INITIALIZE_LP_MINT: usize = 7;
    pub const INITIALIZE_VAULTS: [usize; 2] = [10, 11];
    pub const INITIALIZE_CREATOR: usize = 17;
    pub const LIQUIDITY_POOL: usize = 1;
    pub const LIQUIDITY_LP_MINT: usize = 5;
    pub const LIQUIDITY_VAULTS: [usize; 2] = [6, 7];
}

impl Decode for RaydiumV4Decoder {
    fn identity(&self) -> &'static Identity {
        &IDENTITY
    }

    /// The token balances: a pool's vaults are named by the instruction,
    /// their mints only by the balances.
    fn needs(&self) -> Needs {
        Needs::TOKENS
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        let Some(c) = cx.call(call) else {
            return Ok(());
        };
        match Layout::of(c.data, c.accounts.len()) {
            None => Ok(()),
            Some(Err(why)) => Err(why),
            Some(Ok(Layout::Swap {
                exact_in,
                vaults,
                trader,
            })) => swap(call, cx, exact_in, vaults, trader, out),
            Some(Ok(Layout::Initialize)) => liquidity(
                call,
                cx,
                Change::Open,
                [
                    at::INITIALIZE_POOL,
                    at::INITIALIZE_LP_MINT,
                    at::INITIALIZE_VAULTS[0],
                    at::INITIALIZE_VAULTS[1],
                ],
                out,
            ),
            Some(Ok(Layout::Liquidity(change))) => liquidity(
                call,
                cx,
                change,
                [
                    at::LIQUIDITY_POOL,
                    at::LIQUIDITY_LP_MINT,
                    at::LIQUIDITY_VAULTS[0],
                    at::LIQUIDITY_VAULTS[1],
                ],
                out,
            ),
        }
    }
}

/// The record's kind a line's first byte names.
pub mod log_type {
    pub const INIT: u8 = 0;
    pub const DEPOSIT: u8 = 1;
    pub const WITHDRAW: u8 = 2;
    pub const SWAP_BASE_IN: u8 = 3;
    pub const SWAP_BASE_OUT: u8 = 4;
}

/// The way of a swap, as a line says it.
pub mod direction {
    /// The pc in, the coin out.
    pub const PC_TO_COIN: u64 = 1;
    /// The coin in, the pc out.
    pub const COIN_TO_PC: u64 = 2;
}

/// The prefix of the line, past `Program log: `.
pub const RAY_LOG: &str = "ray_log: ";

/// The longest line the decoder reads, decoded: a deposit's.
const LONGEST: usize = DepositLog::LEN;

/// **A line the program logged**, of those the decoder reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RayLog {
    Init(InitLog),
    Deposit(DepositLog),
    Withdraw(WithdrawLog),
    Swap(SwapLog),
}

impl RayLog {
    /// **A line's bytes**, decoded from its base64: `None` where they do
    /// not read (a kind the program does not write, or a length other than
    /// its kind's).
    pub fn read(b: &[u8]) -> Option<RayLog> {
        let mut f = Fields { p: b, at: 1 };
        Some(match *b.first()? {
            log_type::INIT if b.len() == InitLog::LEN => RayLog::Init(InitLog {
                time: f.u64()?,
                pc_decimals: f.u8()?,
                coin_decimals: f.u8()?,
                pc_lot_size: f.u64()?,
                coin_lot_size: f.u64()?,
                pc_amount: f.u64()?,
                coin_amount: f.u64()?,
                market: f.key()?,
            }),
            log_type::DEPOSIT if b.len() == DepositLog::LEN => RayLog::Deposit(DepositLog {
                max_coin: f.u64()?,
                max_pc: f.u64()?,
                base: f.u64()?,
                pool_coin: f.u64()?,
                pool_pc: f.u64()?,
                pool_lp: f.u64()?,
                calc_pnl_x: f.u128()?,
                calc_pnl_y: f.u128()?,
                deduct_coin: f.u64()?,
                deduct_pc: f.u64()?,
                mint_lp: f.u64()?,
            }),
            log_type::WITHDRAW if b.len() == WithdrawLog::LEN => RayLog::Withdraw(WithdrawLog {
                withdraw_lp: f.u64()?,
                user_lp: f.u64()?,
                pool_coin: f.u64()?,
                pool_pc: f.u64()?,
                pool_lp: f.u64()?,
                calc_pnl_x: f.u128()?,
                calc_pnl_y: f.u128()?,
                out_coin: f.u64()?,
                out_pc: f.u64()?,
            }),
            kind @ (log_type::SWAP_BASE_IN | log_type::SWAP_BASE_OUT)
                if b.len() == SwapLog::LEN =>
            {
                RayLog::Swap(SwapLog {
                    exact_in: kind == log_type::SWAP_BASE_IN,
                    first: f.u64()?,
                    second: f.u64()?,
                    direction: f.u64()?,
                    user_source: f.u64()?,
                    pool_coin: f.u64()?,
                    pool_pc: f.u64()?,
                    result: f.u64()?,
                })
            }
            _ => return None,
        })
    }
}

/// **A pool's creation**: when it opens, the decimals and lot sizes of its
/// two mints, what its creator put in of each, and its market.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InitLog {
    pub time: u64,
    pub pc_decimals: u8,
    pub coin_decimals: u8,
    pub pc_lot_size: u64,
    pub coin_lot_size: u64,
    pub pc_amount: u64,
    pub coin_amount: u64,
    pub market: Address,
}

impl InitLog {
    pub const LEN: usize = 1 + 8 + 1 + 1 + 8 * 4 + 32;
}

/// **Liquidity put in**: the instruction's limits and base side, the
/// pool's reserves and shares before, what the vaults received of each
/// mint, and the shares minted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DepositLog {
    pub max_coin: u64,
    pub max_pc: u64,
    pub base: u64,
    pub pool_coin: u64,
    pub pool_pc: u64,
    pub pool_lp: u64,
    pub calc_pnl_x: u128,
    pub calc_pnl_y: u128,
    pub deduct_coin: u64,
    pub deduct_pc: u64,
    pub mint_lp: u64,
}

impl DepositLog {
    pub const LEN: usize = 1 + 8 * 6 + 16 * 2 + 8 * 3;
}

/// **Liquidity taken out**: the shares burnt and those the owner held,
/// the pool's reserves and shares before, and what the vaults sent of
/// each mint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WithdrawLog {
    pub withdraw_lp: u64,
    pub user_lp: u64,
    pub pool_coin: u64,
    pub pool_pc: u64,
    pub pool_lp: u64,
    pub calc_pnl_x: u128,
    pub calc_pnl_y: u128,
    pub out_coin: u64,
    pub out_pc: u64,
}

impl WithdrawLog {
    pub const LEN: usize = 1 + 8 * 5 + 16 * 2 + 8 * 2;
}

/// **A swap**: the instruction's two amounts, the way it went, what the
/// trader's input account held, the reserves it was priced on, and what
/// it moved that the instruction did not pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwapLog {
    /// `swap_base_in`'s kind (3); `swap_base_out`'s (4) otherwise.
    pub exact_in: bool,
    /// With the input pinned, the input and the least output; with the
    /// output pinned, the most input and the output.
    pub first: u64,
    pub second: u64,
    /// [`direction::PC_TO_COIN`] or [`direction::COIN_TO_PC`].
    pub direction: u64,
    pub user_source: u64,
    /// What the coin's vault and the pc's held before the swap, less what
    /// the pool owes out of each: the reserves the swap was priced on.
    pub pool_coin: u64,
    pub pool_pc: u64,
    /// With the input pinned, the output; with the output pinned, the
    /// input.
    pub result: u64,
}

impl SwapLog {
    pub const LEN: usize = 1 + 8 * 7;

    /// What the input's vault received and the output's sent.
    pub fn moved(&self) -> [u64; 2] {
        if self.exact_in {
            [self.first, self.result]
        } else {
            [self.result, self.second]
        }
    }

    /// Whether the coin went in.
    pub fn coin_in(&self) -> Option<bool> {
        match self.direction {
            direction::COIN_TO_PC => Some(true),
            direction::PC_TO_COIN => Some(false),
            _ => None,
        }
    }

    /// **The reserves after the swap**, of its input's mint and of its
    /// output's: those it was priced on, moved by what it moved.
    pub fn reserves_after(&self) -> Option<[u64; 2]> {
        let [paid, got] = self.moved();
        let (input, output) = if self.coin_in()? {
            (self.pool_coin, self.pool_pc)
        } else {
            (self.pool_pc, self.pool_coin)
        };
        Some([input.checked_add(paid)?, output.checked_sub(got)?])
    }
}

/// **The fields of a line, read in turn**: `None` past its end.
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
        Some(self.bytes(1)?[0])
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
}

/// **The one line `call` logged**: `Ok(None)` where its lines are not all
/// there; `Layout` where they are and it logged none of its line, two of
/// them, or one that does not read.
fn ray_log(cx: &Cx<'_>, call: CallAt) -> Result<Option<RayLog>, Undecoded> {
    let Some(lines) = cx.logs(call) else {
        return Ok(None);
    };
    let mut found = None;
    for line in lines {
        let Some(text) = line.strip_prefix(RAY_LOG) else {
            continue;
        };
        let mut buf = [0u8; LONGEST];
        let n = dad_decode::base64::decode(text.as_bytes(), &mut buf).ok_or(Undecoded::Layout)?;
        let log = RayLog::read(&buf[..n]).ok_or(Undecoded::Layout)?;
        if found.replace(log).is_some() {
            return Err(Undecoded::Layout);
        }
    }
    found.map(Some).ok_or(Undecoded::Layout)
}

/// The address the `i`-th account of `call` names, or `Layout`.
fn need(cx: &Cx<'_>, call: CallAt, i: usize) -> Result<Address, Undecoded> {
    cx.account(call, i).copied().ok_or(Undecoded::Layout)
}

/// The key of `side` of a transfer.
fn key(cx: &Cx<'_>, side: Option<u8>) -> Option<Address> {
    side.and_then(|k| cx.tx().key(k)).copied()
}

/// The mint of the token account `account`, as a balance of the
/// transaction says it: `Needs` of the balances where none does.
fn mint_of(cx: &Cx<'_>, account: &Address) -> Result<Address, Undecoded> {
    let tx = cx.tx();
    let k = tx
        .keys
        .iter()
        .position(|k| k == account)
        .and_then(|k| u8::try_from(k).ok())
        .ok_or(Undecoded::Layout)?;
    cx.balance(k)
        .map(|b| b.mint)
        .ok_or(Undecoded::Needs(Needs::TOKENS))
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

/// Whether `t` moved tokens from one account to another (not a mint or a
/// burn).
fn is_transfer(t: &Transfer) -> bool {
    matches!(t.kind, Move::Transfer | Move::TransferChecked)
}

/// **A swap's leg**, from the two transfers under its call, held to its
/// line where it has its lines.
fn swap(
    call: CallAt,
    cx: &Cx<'_>,
    exact_in: bool,
    vault_at: [usize; 2],
    trader_at: usize,
    out: &mut Records,
) -> Result<(), Undecoded> {
    let pool = need(cx, call, 1)?;
    let vaults = [need(cx, call, vault_at[0])?, need(cx, call, vault_at[1])?];
    let trader = need(cx, call, trader_at)?;
    let in_vault = |t: &Transfer| key(cx, t.destination).is_some_and(|k| vaults.contains(&k));
    let out_vault = |t: &Transfer| key(cx, t.source).is_some_and(|k| vaults.contains(&k));
    let (mut paid, mut got) = (None, None);
    for t in cx.transfers(call) {
        if !is_transfer(t) {
            return Err(Undecoded::Unbalanced);
        }
        match (in_vault(t), out_vault(t)) {
            (true, false) if paid.is_none() => paid = Some(*t),
            (false, true) if got.is_none() => got = Some(*t),
            _ => return Err(Undecoded::Unbalanced),
        }
    }
    // Each set once: a third amount under the call is one of the two
    // again, or neither, and refused above.
    let (Some(paid), Some(got)) = (paid, got) else {
        return Err(Undecoded::Unbalanced);
    };
    let coin_in = key(cx, paid.destination) == Some(vaults[0]);
    if key(cx, got.source) != Some(vaults[usize::from(coin_in)]) {
        return Err(Undecoded::Unbalanced);
    }
    let reserves_after = match ray_log(cx, call)? {
        None => None,
        Some(RayLog::Swap(log)) => {
            let data = cx.data(call).ok_or(Undecoded::Layout)?;
            let amount = |at: usize| {
                data.get(at..at + 8)
                    .and_then(|b| b.try_into().ok())
                    .map(u64::from_le_bytes)
            };
            if log.exact_in != exact_in
                || amount(1) != Some(log.first)
                || amount(9) != Some(log.second)
                || log.coin_in() != Some(coin_in)
            {
                return Err(Undecoded::Layout);
            }
            if log.moved() != [paid.atoms, got.atoms] {
                return Err(Undecoded::Unbalanced);
            }
            Some(log.reserves_after().ok_or(Undecoded::Layout)?)
        }
        Some(_) => return Err(Undecoded::Layout),
    };
    let coin = mint_of(cx, &vaults[0])?;
    let side = |t: &Transfer, vault: &Address, account: Option<u8>| {
        let mint = mint_of(cx, vault)?;
        Ok(Side {
            mint,
            atoms: t.atoms,
            decimals: decimals(cx, &mint),
            account: key(cx, account),
        })
    };
    let input = side(&paid, &vaults[usize::from(!coin_in)], paid.source)?;
    let output = side(&got, &vaults[usize::from(coin_in)], got.destination)?;
    if input.mint == output.mint {
        return Err(Undecoded::Layout);
    }
    out.leg(Leg {
        at: call,
        program: PROGRAM,
        pool: Some(pool),
        base: Some(coin),
        trader,
        input,
        output,
        fees: FeeList::new(),
        reserves_after,
    });
    Ok(())
}

/// **A pool created, liquidity put in or taken out**: what moved of each
/// of the pool's two mints between the owner and the pool's vaults under
/// the call, and the shares minted or burnt there, held to its line where
/// it has its lines. `places` are where the call names the pool, the
/// shares' mint and the two vaults.
fn liquidity(
    call: CallAt,
    cx: &Cx<'_>,
    change: Change,
    places: [usize; 4],
    out: &mut Records,
) -> Result<(), Undecoded> {
    let [pool, lp_mint, coin_vault, pc_vault] = [
        need(cx, call, places[0])?,
        need(cx, call, places[1])?,
        need(cx, call, places[2])?,
        need(cx, call, places[3])?,
    ];
    let vaults = [coin_vault, pc_vault];
    let into = change != Change::Remove;
    let mut moved = [0u64; 2];
    let mut accounts = [None; 2];
    let (mut shares, mut owner, mut lp_account) = (None, None, None);
    for t in cx.transfers(call) {
        match t.kind {
            Move::Transfer | Move::TransferChecked => {
                let (vault, other) = if into {
                    (t.destination, t.source)
                } else {
                    (t.source, t.destination)
                };
                let Some(i) = vaults.iter().position(|v| key(cx, vault) == Some(*v)) else {
                    return Err(Undecoded::Unbalanced);
                };
                moved[i] = moved[i].checked_add(t.atoms).ok_or(Undecoded::Layout)?;
                accounts[i] = accounts[i].or(key(cx, other));
            }
            Move::MintTo | Move::MintToChecked | Move::Burn | Move::BurnChecked => {
                let minted = matches!(t.kind, Move::MintTo | Move::MintToChecked);
                if minted != into || t.mint != Some(lp_mint) || shares.is_some() {
                    return Err(Undecoded::Unbalanced);
                }
                shares = Some(t.atoms);
                let account = if minted { t.destination } else { t.source };
                lp_account = key(cx, account);
                owner = if minted {
                    t.destination_owner
                } else {
                    key(cx, t.authority)
                };
            }
            // A pool's creation pays the program's fee for it in lamports.
            Move::Lamports if change == Change::Open => {}
            _ => return Err(Undecoded::Unbalanced),
        }
    }
    let shares = shares.ok_or(Undecoded::Unbalanced)?;
    let owner = match change {
        Change::Open => need(cx, call, at::INITIALIZE_CREATOR)?,
        _ => owner.ok_or(Undecoded::Needs(Needs::TOKENS))?,
    };
    let held = match (ray_log(cx, call)?, change) {
        (None, _) => true,
        (Some(RayLog::Init(l)), Change::Open) => [l.coin_amount, l.pc_amount] == moved,
        (Some(RayLog::Deposit(l)), Change::Add) => {
            [l.deduct_coin, l.deduct_pc] == moved && l.mint_lp == shares
        }
        (Some(RayLog::Withdraw(l)), Change::Remove) => {
            [l.out_coin, l.out_pc] == moved && l.withdraw_lp == shares
        }
        _ => return Err(Undecoded::Layout),
    };
    if !held {
        return Err(Undecoded::Unbalanced);
    }
    let side = |i: usize| -> Result<Side, Undecoded> {
        let mint = mint_of(cx, &vaults[i])?;
        Ok(Side {
            mint,
            atoms: moved[i],
            decimals: decimals(cx, &mint),
            account: accounts[i],
        })
    };
    out.liquidity(Liquidity {
        at: call,
        program: PROGRAM,
        change,
        pool,
        owner,
        sides: [Some(side(0)?), Some(side(1)?)],
        lp: Some(Side {
            mint: lp_mint,
            atoms: shares,
            decimals: decimals(cx, &lp_mint),
            account: lp_account,
        }),
    });
    Ok(())
}
