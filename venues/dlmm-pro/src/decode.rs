//! **Meteora DLMM Pro's swaps, read back from a transaction** ([`DECODER`],
//! the module's face for `dad-decode`).
//!
//! A swap (`swap`, seventeen accounts and its tick arrays: [`swap_at`])
//! moves two tokens under its call: what the trader's input account sends
//! into the input's reserve, and what the output's reserve sends into the
//! trader's output account, the pool authority signing. A swap is a
//! [`Leg`] of the instruction's trader on its pool, read from those two
//! moves alone:
//!
//! - the input is what the first moved, and its reserve says the way: X's
//!   or Y's, the output coming out of the other;
//! - the output is what the second moved, less what a Token-2022 mint
//!   withheld of it in the account it reached;
//! - X, the instruction's `token_x_mint`, is the base the pool prices in
//!   Y.
//!
//! The program also states each swap in an event it logs by calling itself,
//! whose layout no interface the program publishes states: the decoder does
//! not read it. A leg states no fee and no reserves after: a pool's
//! liquidity is its ticks, not two amounts. On mainnet's swaps, each
//! event's two amounts were what its two moves were.
//!
//! A swap whose call moves anything else, or moves either side twice, or
//! moves neither, is [`Undecoded::Unbalanced`]; one that names too few
//! accounts, a move of another mint than its side's, or a referral's
//! account (the program's address stands for none: what the program pays a
//! referral, and out of what, no recorded swap shows) is
//! [`Undecoded::Layout`]. Not read: a swap that fills in part
//! (`swap_partial_fill`), liquidity and limit orders; no record.

use dad_decode::walk::{NATIVE_DECIMALS, NATIVE_MINT, TOKEN_2022_PROGRAM};
use dad_decode::{
    Address, CallAt, Cx, Decode, FeeList, Identity, Kind, Leg, Move, Needs, Records, Side,
    Transfer, Undecoded,
};

use crate::program::{instruction, POOL_AUTHORITY, PROGRAM};

/// **The decoder of DLMM Pro's pools**: what a registry is handed.
pub struct DlmmProDecoder;

/// The decoder's one value.
pub static DECODER: DlmmProDecoder = DlmmProDecoder;

/// The module's own names and program ([`crate::MODULE`]'s `Info`). The
/// pool authority holds every pool's reserves, and never trades.
static IDENTITY: Identity = Identity {
    name: crate::INFO.name,
    label: crate::INFO.label,
    aliases: crate::INFO.aliases,
    programs: &[PROGRAM],
    kind: Kind::Venue,
    never_traders: &[POOL_AUTHORITY],
};

/// Where a swap names its accounts ([`crate::trade::swap`]).
pub mod swap_at {
    pub const POOL: usize = 0;
    pub const RESERVE_X: usize = 3;
    pub const RESERVE_Y: usize = 4;
    /// The trader's token accounts it takes from and pays into.
    pub const USER_IN: usize = 5;
    pub const USER_OUT: usize = 6;
    /// A referral's account, or the program's address for none.
    pub const REFERRAL: usize = 7;
    pub const MINT_X: usize = 8;
    pub const MINT_Y: usize = 9;
    /// The trader: the swap's signer.
    pub const TRADER: usize = 11;
    /// The fewest accounts a swap names: its own, before its tick arrays.
    pub const LEN: usize = 17;
}

impl Decode for DlmmProDecoder {
    fn identity(&self) -> &'static Identity {
        &IDENTITY
    }

    /// The token balances: only they say what a Token-2022 mint withheld
    /// of an output.
    fn needs(&self) -> Needs {
        Needs::TOKENS
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        let is_swap = cx
            .data(call)
            .and_then(|d| d.get(..8))
            .is_some_and(|d| d == instruction::SWAP);
        if !is_swap {
            return Ok(());
        }
        swap(call, cx, out)
    }
}

/// The address the `i`-th account of `call` names, or `Layout`.
fn need(cx: &Cx<'_>, call: CallAt, i: usize) -> Result<Address, Undecoded> {
    cx.account(call, i).copied().ok_or(Undecoded::Layout)
}

/// The decimals of `mint`: those the move `t` states, the native mint's,
/// or those a token balance of the transaction says of it.
fn decimals(cx: &Cx<'_>, t: &Transfer, mint: &Address) -> Option<u8> {
    if t.decimals.is_some() {
        return t.decimals;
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

/// **A swap's leg**, from the two moves under its call.
fn swap(call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
    use swap_at as at;
    let c = cx.call(call).ok_or(Undecoded::Layout)?;
    if c.accounts.len() < at::LEN || need(cx, call, at::REFERRAL)? != PROGRAM {
        return Err(Undecoded::Layout);
    }
    let (reserve_x, reserve_y) = (
        need(cx, call, at::RESERVE_X)?,
        need(cx, call, at::RESERVE_Y)?,
    );
    let (user_in, user_out) = (need(cx, call, at::USER_IN)?, need(cx, call, at::USER_OUT)?);
    let reserve = |key: Address| [reserve_x, reserve_y].contains(&key);
    let tx = cx.tx();
    let key = |k: Option<u8>| k.and_then(|k| tx.key(k)).copied();
    // Each move with whether its reserve is X's.
    let (mut paid, mut sent) = (None, None);
    for t in cx.transfers(call) {
        if !matches!(
            t.kind,
            Move::Transfer | Move::TransferChecked | Move::TransferCheckedWithFee
        ) {
            return Err(Undecoded::Unbalanced);
        }
        match (key(t.source), key(t.destination)) {
            (Some(from), Some(to)) if from == user_in && reserve(to) && paid.is_none() => {
                paid = Some((t, to == reserve_x));
            }
            (Some(from), Some(to)) if reserve(from) && to == user_out && sent.is_none() => {
                sent = Some((t, from == reserve_x));
            }
            _ => return Err(Undecoded::Unbalanced),
        }
    }
    let (Some((paid, x_in)), Some((sent, x_out))) = (paid, sent) else {
        return Err(Undecoded::Unbalanced);
    };
    if x_in == x_out {
        return Err(Undecoded::Unbalanced);
    }
    let (mint_x, mint_y) = (need(cx, call, at::MINT_X)?, need(cx, call, at::MINT_Y)?);
    let (in_mint, out_mint) = if x_in {
        (mint_x, mint_y)
    } else {
        (mint_y, mint_x)
    };
    if paid.mint.is_some_and(|m| m != in_mint) || sent.mint.is_some_and(|m| m != out_mint) {
        return Err(Undecoded::Layout);
    }
    let got = sent
        .atoms
        .checked_sub(withheld(cx, sent)?)
        .ok_or(Undecoded::Unbalanced)?;
    out.leg(Leg {
        at: call,
        program: PROGRAM,
        pool: Some(need(cx, call, at::POOL)?),
        base: Some(mint_x),
        trader: need(cx, call, at::TRADER)?,
        input: Side {
            mint: in_mint,
            atoms: paid.atoms,
            decimals: decimals(cx, paid, &in_mint),
            account: Some(user_in),
        },
        output: Side {
            mint: out_mint,
            atoms: got,
            decimals: decimals(cx, sent, &out_mint),
            account: Some(user_out),
        },
        fees: FeeList::new(),
        reserves_after: None,
    });
    Ok(())
}

/// **What the mint withheld of the move `t` in the account it reached**:
/// none of the token program's, the fee of a move that states one. Of
/// Token-2022's, what it withheld there over the transaction is what it
/// moved into the account, less what it moved out and less what the
/// account's balance gained (an account no balance names, which the
/// transaction opened and closed, held nothing before or after): none
/// there is none of `t`, and where some, all of it is `t`'s where `t` is
/// the one move into the account. `Needs` of the balances where some was
/// withheld and the transaction lists none; `Unbalanced` where another
/// move reached the account too (no line says what was withheld of each),
/// or where it is more than `t` moved, or less than nothing.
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
    if b.is_none() && cx.tx().tokens.is_none_or(|t| t.is_empty()) {
        return Err(Undecoded::Needs(Needs::TOKENS));
    }
    if into != 1 || all > t.atoms {
        return Err(Undecoded::Unbalanced);
    }
    Ok(all)
}
