//! **Crema's swaps, read back from a transaction** ([`DECODER`], the
//! module's face for `dad-decode`).
//!
//! A swap (`swap`, eleven accounts and its tick arrays: [`swap_at`]) moves
//! two tokens under its call: what the trader's account of one side sends
//! into the pool's vault of that side, and what the pool's vault of the
//! other side sends into the trader's account of it, the pool signing. A
//! swap is a [`Leg`] of the instruction's trader on its pool, read from
//! those two moves alone, whichever side the instruction pinned:
//!
//! - the input is what the first moved, and its vault says the way;
//! - the output is what the second moved: the program trades SPL Token
//!   mints alone, which withhold nothing;
//! - A, the instruction's `token_a`, is the base the pool prices in B.
//!
//! A leg states no fee and no reserves after: a pool's liquidity is its
//! ticks, not two amounts.
//!
//! A swap whose call moves anything else, or moves either side twice, or
//! moves neither, is [`Undecoded::Unbalanced`]; one that names too few
//! accounts or a move of another mint than its side's is
//! [`Undecoded::Layout`]. Not read: liquidity; `swap_with_partner`, which
//! pays a third account; no record.

use dad_decode::walk::{NATIVE_DECIMALS, NATIVE_MINT};
use dad_decode::{
    Address, CallAt, Cx, Decode, FeeList, Identity, Kind, Leg, Move, Needs, Records, Side,
    Transfer, Undecoded,
};

use crate::program::{instruction, PROGRAM};

/// **The decoder of Crema's pools**: what a registry is handed.
pub struct CremaDecoder;

/// The decoder's one value.
pub static DECODER: CremaDecoder = CremaDecoder;

/// The module's own names and program ([`crate::MODULE`]'s `Info`). Each
/// pool holds its own vaults: no address of the program's trades for all.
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
    pub const POOL: usize = 1;
    pub const MINT_A: usize = 2;
    pub const MINT_B: usize = 3;
    /// The trader's token accounts of A and of B: one gives, the other
    /// receives.
    pub const USER_A: usize = 4;
    pub const USER_B: usize = 5;
    pub const VAULT_A: usize = 6;
    pub const VAULT_B: usize = 7;
    /// The trader: the swap's signer.
    pub const TRADER: usize = 9;
    /// The fewest accounts a swap names: its own, before its tick arrays.
    pub const LEN: usize = 11;
}

impl Decode for CremaDecoder {
    fn identity(&self) -> &'static Identity {
        &IDENTITY
    }

    /// The token balances: only they say the decimals of a mint a plain
    /// transfer moved.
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
    let (vault_a, vault_b) = (need(cx, call, at::VAULT_A)?, need(cx, call, at::VAULT_B)?);
    let (user_a, user_b) = (need(cx, call, at::USER_A)?, need(cx, call, at::USER_B)?);
    let tx = cx.tx();
    let key = |k: Option<u8>| k.and_then(|k| tx.key(k)).copied();
    // Each move with whether it is A's: the trader's into the pool's
    // vault of the same side, and the pool's out to the trader's.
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
                    && ((from, to) == (user_a, vault_a) || (from, to) == (user_b, vault_b)) =>
            {
                paid = Some((t, to == vault_a));
            }
            (Some(from), Some(to))
                if sent.is_none()
                    && ((from, to) == (vault_a, user_a) || (from, to) == (vault_b, user_b)) =>
            {
                sent = Some((t, from == vault_a));
            }
            _ => return Err(Undecoded::Unbalanced),
        }
    }
    let (Some((paid, a_in)), Some((sent, a_out))) = (paid, sent) else {
        return Err(Undecoded::Unbalanced);
    };
    if a_in == a_out {
        return Err(Undecoded::Unbalanced);
    }
    let (mint_a, mint_b) = (need(cx, call, at::MINT_A)?, need(cx, call, at::MINT_B)?);
    let (in_mint, out_mint) = if a_in {
        (mint_a, mint_b)
    } else {
        (mint_b, mint_a)
    };
    if paid.mint.is_some_and(|m| m != in_mint) || sent.mint.is_some_and(|m| m != out_mint) {
        return Err(Undecoded::Layout);
    }
    let (user_in, user_out) = if a_in {
        (user_a, user_b)
    } else {
        (user_b, user_a)
    };
    out.leg(Leg {
        at: call,
        program: PROGRAM,
        pool: Some(need(cx, call, at::POOL)?),
        base: Some(mint_a),
        trader: need(cx, call, at::TRADER)?,
        input: Side {
            mint: in_mint,
            atoms: paid.atoms,
            decimals: decimals(cx, paid, &in_mint),
            account: Some(user_in),
        },
        output: Side {
            mint: out_mint,
            atoms: sent.atoms,
            decimals: decimals(cx, sent, &out_mint),
            account: Some(user_out),
        },
        fees: FeeList::new(),
        reserves_after: None,
    });
    Ok(())
}
