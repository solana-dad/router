//! **Saros DLMM's swaps, read back from a transaction** ([`DECODER`],
//! the module's face for `dad-decode`).
//!
//! A swap (`swap`, seventeen accounts and a hook's arrays: [`swap_at`])
//! moves two tokens under its call: what the trader's account of one side
//! sends into the pair's vault of that side, and what the pair's vault of
//! the other side sends into the trader's account of it, the pair signing.
//! A swap is a [`Leg`] of the instruction's trader on its pair, read from
//! those two moves alone, whichever side the instruction pinned:
//!
//! - the input is what the first moved, and its vault says the way;
//! - the output is what the second moved, less what a Token-2022 mint
//!   withheld of it in the account it reached;
//! - X, the instruction's `token_mint_x`, is the base the pair prices in Y.
//!
//! The program also states each swap in an event it logs by calling itself,
//! and a pair with a hook calls the rewarder hook, which moves no token: the
//! decoder reads neither. A leg states no fee and no reserves after: a
//! pair's liquidity is its bins, not two amounts.
//!
//! A swap whose call moves anything else, or moves either side twice, or
//! moves neither, is [`Undecoded::Unbalanced`]; one that names too few
//! accounts or a move of another mint than its side's is
//! [`Undecoded::Layout`]. Not read: liquidity; no record.

use dad_decode::walk::{NATIVE_DECIMALS, NATIVE_MINT, TOKEN_2022_PROGRAM};
use dad_decode::{
    Address, CallAt, Cx, Decode, FeeList, Identity, Kind, Leg, Move, Needs, Records, Side,
    Transfer, Undecoded,
};

use crate::program::{instruction, PROGRAM};

/// **The decoder of Saros DLMM's pairs**: what a registry is handed.
pub struct SarosDlmmDecoder;

/// The decoder's one value.
pub static DECODER: SarosDlmmDecoder = SarosDlmmDecoder;

/// The module's own names and program ([`crate::MODULE`]'s `Info`). Each
/// pair holds its own vaults: no address of the program's trades for all.
static IDENTITY: Identity = Identity {
    name: crate::INFO.name,
    label: crate::INFO.label,
    aliases: crate::INFO.aliases,
    programs: &[PROGRAM],
    kind: Kind::Venue,
    never_traders: &[],
};

/// Where a swap names its accounts ([`crate::trade::swap`]).
pub mod swap_at {
    pub const PAIR: usize = 0;
    pub const MINT_X: usize = 1;
    pub const MINT_Y: usize = 2;
    pub const VAULT_X: usize = 5;
    pub const VAULT_Y: usize = 6;
    /// The trader's token accounts of X and of Y: one gives, the other
    /// receives.
    pub const USER_X: usize = 7;
    pub const USER_Y: usize = 8;
    /// The trader: the swap's signer.
    pub const TRADER: usize = 9;
    /// The fewest accounts a swap names: its own, before a hook's arrays.
    pub const LEN: usize = 17;
}

impl Decode for SarosDlmmDecoder {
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
    if c.accounts.len() < at::LEN {
        return Err(Undecoded::Layout);
    }
    let (vault_x, vault_y) = (need(cx, call, at::VAULT_X)?, need(cx, call, at::VAULT_Y)?);
    let (user_x, user_y) = (need(cx, call, at::USER_X)?, need(cx, call, at::USER_Y)?);
    let tx = cx.tx();
    let key = |k: Option<u8>| k.and_then(|k| tx.key(k)).copied();
    // Each move with whether it is X's: the trader's into the pair's
    // vault of the same side, and the pair's out to the trader's.
    let (mut paid, mut sent) = (None, None);
    for t in cx.transfers(call) {
        if !matches!(
            t.kind,
            Move::Transfer | Move::TransferChecked | Move::TransferCheckedWithFee
        ) {
            return Err(Undecoded::Unbalanced);
        }
        match (key(t.source), key(t.destination)) {
            (Some(from), Some(to))
                if paid.is_none()
                    && ((from, to) == (user_x, vault_x) || (from, to) == (user_y, vault_y)) =>
            {
                paid = Some((t, to == vault_x));
            }
            (Some(from), Some(to))
                if sent.is_none()
                    && ((from, to) == (vault_x, user_x) || (from, to) == (vault_y, user_y)) =>
            {
                sent = Some((t, from == vault_x));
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
    let (user_in, user_out) = if x_in {
        (user_x, user_y)
    } else {
        (user_y, user_x)
    };
    let got = sent
        .atoms
        .checked_sub(withheld(cx, sent)?)
        .ok_or(Undecoded::Unbalanced)?;
    out.leg(Leg {
        at: call,
        program: PROGRAM,
        pool: Some(need(cx, call, at::PAIR)?),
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
