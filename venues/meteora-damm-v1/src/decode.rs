//! **Meteora DAMM v1's swaps, read back from a transaction** ([`DECODER`],
//! the module's face for `dad-decode`).
//!
//! A pool holds no tokens of its own, only shares of two of Meteora's
//! vaults: a swap takes the protocol's part of its fee (and a host's,
//! where it names one) from the trader's account, deposits the rest of its
//! input into the input's vault for shares, and withdraws its output from
//! the other vault into the trader's account, through the vault program
//! ([`VAULT_PROGRAM`]). The program then states the swap in an event it
//! logs as a line of its own (`Program data:`, [`SwapEvent`]), which
//! names no pool, mint or account. The decoder reads:
//!
//! - a swap (`swap`, 15 accounts, or more where it names a host's
//!   account): a [`Leg`] of the account the instruction names as the
//!   user, on the pool, read from what moved under its call and the vault
//!   program's calls it made: what left the trader's account of the input,
//!   less what came back to it, and what reached its account of the
//!   output, less what left it. The mints are those the moves say, and the
//!   pool's token A, the mint of its vault's token account as the token
//!   balances say, is the mint it prices (the face needs the balances).
//!
//! Where the call's lines are all there, its event is held to what moved:
//! the output it states (what the pool's reserve fell by) to what reached
//! the trader or one atom more, as the vault's rounding of its shares
//! leaves it, the protocol's part
//! to what reached the account the instruction names for it, a host's to
//! what reached the host's; otherwise the call is
//! [`Undecoded::Unbalanced`], and a call that logged none of its event or
//! two is [`Undecoded::Layout`]. The event's input is not held: it is
//! what the pool's shares of the input's vault grew by, which the vault's
//! rounding puts an atom or more off what the trader sent. The event gives
//! the fees, all in the input's mint: the liquidity providers', which
//! stays in the pool, and the protocol's and the host's, each taken out of
//! the whole fee and paid to its account. Where the lines are
//! not all there (a transaction without logs, or whose logs were cut
//! short) the same leg, with no fee. A swap whose moves name no input or
//! no output, or one of two mints, is `Unbalanced`.
//!
//! The pool prices on what its shares are worth at the clock, which no
//! event states: a leg says no reserves after it. Not read, as today's
//! decoder reads none of them either on the recorded transactions:
//! liquidity put in or taken out, and fees claimed: no record.

use dad_decode::walk::{NATIVE_DECIMALS, NATIVE_MINT};
use dad_decode::{
    Address, CallAt, Cx, Decode, Fee, FeeKind, FeeList, Identity, Kind, Leg, Move, Needs, Records,
    Side, Transfer, Undecoded,
};

use crate::program::{instruction, PROGRAM, VAULT_PROGRAM};

/// **The decoder of DAMM v1's pools**: what a registry is handed.
pub struct DammV1Decoder;

/// The decoder's one value.
pub static DECODER: DammV1Decoder = DammV1Decoder;

/// The module's own names and program ([`crate::INFO`]). A pool holds
/// shares of vaults every pool of a mint shares: no address of the
/// program never trades.
static IDENTITY: Identity = Identity {
    name: crate::INFO.name,
    label: crate::INFO.label,
    aliases: crate::INFO.aliases,
    programs: &[PROGRAM],
    kind: Kind::Venue,
    never_traders: &[],
};

/// **The discriminators the decoder reads** that [`crate::program`] does
/// not hold: the first eight bytes of an event's line
/// (`sha256("event:<Name>")`).
pub mod discriminator {
    /// `Swap`, which every swap logs.
    pub const SWAP_EVENT: [u8; 8] = [81, 108, 227, 190, 205, 208, 10, 196];
}

/// Where a swap names its accounts.
pub mod swap_at {
    pub const POOL: usize = 0;
    pub const USER_SOURCE: usize = 1;
    pub const USER_DESTINATION: usize = 2;
    /// The token accounts of the vaults of token A and of token B.
    pub const A_TOKEN_VAULT: usize = 5;
    pub const B_TOKEN_VAULT: usize = 6;
    /// The protocol's account of the input's mint, its fee's.
    pub const PROTOCOL_FEE: usize = 11;
    pub const USER: usize = 12;
    /// A host's account of the input's mint, where the swap names one.
    pub const HOST_FEE: usize = 15;
    /// The fewest accounts a swap names.
    pub const LEN: usize = 15;
}

impl Decode for DammV1Decoder {
    fn identity(&self) -> &'static Identity {
        &IDENTITY
    }

    /// The token balances: a swap names its vaults' token accounts and not
    /// their mints.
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

/// **A `Swap` event**: what the pool took in, what it paid out, and the
/// three fees, all but the output in the input's mint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwapEvent {
    /// What the pool's shares of the input's vault grew by, the
    /// protocol's and the host's parts of the fee added.
    pub in_amount: u64,
    /// What the pool's reserve of the output fell by ([`SwapEvent::paid_out`]).
    pub out_amount: u64,
    /// The liquidity providers' part of the fee, which stays in the
    /// pool: the protocol's and the host's are taken out of it first.
    pub trade_fee: u64,
    pub protocol_fee: u64,
    pub host_fee: u64,
}

impl SwapEvent {
    /// A `Program data:` payload, its discriminator first: `None` for one
    /// of another discriminator, [`Undecoded::Layout`] for one that ends
    /// before its last field.
    pub fn read(payload: &[u8]) -> Option<Result<SwapEvent, Undecoded>> {
        if payload.get(..8)? != discriminator::SWAP_EVENT {
            return None;
        }
        let u = |i: usize| -> Option<u64> {
            let at = 8 + 8 * i;
            payload
                .get(at..at + 8)
                .and_then(|b| b.try_into().ok())
                .map(u64::from_le_bytes)
        };
        let read = || {
            Some(SwapEvent {
                in_amount: u(0)?,
                out_amount: u(1)?,
                trade_fee: u(2)?,
                protocol_fee: u(3)?,
                host_fee: u(4)?,
            })
        };
        Some(read().ok_or(Undecoded::Layout))
    }

    /// Whether it says the trader got `got`: what the pool's reserve of
    /// the output fell by, which the vault's rounding of its shares leaves
    /// at what the trader got or one atom more.
    pub fn paid_out(&self, got: u64) -> bool {
        self.out_amount == got || self.out_amount.checked_sub(1) == Some(got)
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

/// The mint of the token account `i` of `call`, as its balance says;
/// `Needs` of the balances where none does.
fn mint_of(cx: &Cx<'_>, call: CallAt, i: usize) -> Result<Address, Undecoded> {
    let key = *cx
        .call(call)
        .and_then(|c| c.accounts.get(i))
        .ok_or(Undecoded::Layout)?;
    cx.balance(key)
        .map(|b| b.mint)
        .ok_or(Undecoded::Needs(Needs::TOKENS))
}

/// **The one swap event `call` logged**: `None` where its lines are not
/// all there; `Layout` where none or two of them are there, or one does
/// not read.
fn event_of(cx: &Cx<'_>, call: CallAt) -> Result<Option<SwapEvent>, Undecoded> {
    let Some(payloads) = cx.log_data(call) else {
        // Its lines are there, and one of its payloads does not read.
        if cx.logs(call).is_some() {
            return Err(Undecoded::Layout);
        }
        return Ok(None);
    };
    let mut found = None;
    for p in payloads {
        match SwapEvent::read(p.bytes) {
            None => {}
            Some(Err(why)) => return Err(why),
            Some(Ok(e)) if found.is_none() => found = Some(e),
            Some(Ok(_)) => return Err(Undecoded::Layout),
        }
    }
    found.map(Some).ok_or(Undecoded::Layout)
}

/// Whether the transfer `t` is of the swap `call`: its own, or of a call
/// of the vault program it made.
fn of_swap(cx: &Cx<'_>, call: CallAt, t: &Transfer) -> bool {
    match t.by {
        Some(by) if by == call => true,
        Some(by) => cx.program(by) == Some(&VAULT_PROGRAM) && cx.caller(by) == Some(call),
        None => false,
    }
}

/// What moved of a token into the account at `key` under the swap, less
/// what moved out of it, and the mint the moves name.
struct Net {
    gained: i128,
    mint: Option<Address>,
}

fn net(cx: &Cx<'_>, call: CallAt, key: u8) -> Result<Net, Undecoded> {
    let mut n = Net {
        gained: 0,
        mint: None,
    };
    for t in cx.all_transfers().iter().filter(|t| of_swap(cx, call, t)) {
        let sign = match (t.source == Some(key), t.destination == Some(key)) {
            (true, true) | (false, false) => continue,
            (false, true) => 1,
            (true, false) => -1,
        };
        if t.kind == Move::Lamports {
            return Err(Undecoded::Unbalanced);
        }
        match (n.mint, t.mint) {
            (_, None) => return Err(Undecoded::Needs(Needs::TOKENS)),
            (Some(m), Some(x)) if m != x => return Err(Undecoded::Unbalanced),
            (_, Some(x)) => n.mint = Some(x),
        }
        n.gained += sign * i128::from(t.atoms);
    }
    Ok(n)
}

/// What moved under the swap from the account at `from` into the one at
/// `to`.
fn moved(cx: &Cx<'_>, call: CallAt, from: u8, to: u8) -> u64 {
    cx.all_transfers()
        .iter()
        .filter(|t| of_swap(cx, call, t))
        .filter(|t| t.source == Some(from) && t.destination == Some(to))
        .map(|t| t.atoms)
        .sum()
}

/// **A swap's leg**, from what moved under it, held to its event where its
/// lines are all there.
fn swap(call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
    use swap_at as at;
    let c = cx.call(call).ok_or(Undecoded::Layout)?;
    if c.accounts.len() < at::LEN {
        return Err(Undecoded::Layout);
    }
    let key = |i: usize| c.accounts[i];
    let (pool, trader) = (need(cx, call, at::POOL)?, need(cx, call, at::USER)?);
    let (paid, got) = (
        net(cx, call, key(at::USER_SOURCE))?,
        net(cx, call, key(at::USER_DESTINATION))?,
    );
    let (Some(in_mint), Some(out_mint)) = (paid.mint, got.mint) else {
        return Err(Undecoded::Unbalanced);
    };
    let paid_atoms = u64::try_from(-paid.gained).map_err(|_| Undecoded::Unbalanced)?;
    let got_atoms = u64::try_from(got.gained).map_err(|_| Undecoded::Unbalanced)?;
    let (a, b) = (
        mint_of(cx, call, at::A_TOKEN_VAULT)?,
        mint_of(cx, call, at::B_TOKEN_VAULT)?,
    );
    if paid_atoms == 0
        || got_atoms == 0
        || ((a, b) != (in_mint, out_mint) && (b, a) != (in_mint, out_mint))
    {
        return Err(Undecoded::Unbalanced);
    }
    let mut fees = FeeList::new();
    if let Some(e) = event_of(cx, call)? {
        let host = c.accounts.get(at::HOST_FEE).copied();
        let to_host = host.map_or(0, |h| moved(cx, call, key(at::USER_SOURCE), h));
        if !e.paid_out(got_atoms)
            || e.protocol_fee != moved(cx, call, key(at::USER_SOURCE), key(at::PROTOCOL_FEE))
            || (host.is_some_and(|h| h != key(at::USER_SOURCE)) && e.host_fee != to_host)
        {
            return Err(Undecoded::Unbalanced);
        }
        let owner = |k: Option<u8>| k.and_then(|k| cx.balance(k)).and_then(|b| b.owner);
        for (kind, atoms, recipient) in [
            (FeeKind::Lp, e.trade_fee, None),
            (
                FeeKind::Protocol,
                e.protocol_fee,
                owner(Some(key(at::PROTOCOL_FEE))),
            ),
            (FeeKind::Referral, e.host_fee, owner(host)),
        ] {
            if atoms > 0 {
                // Three fit: a list holds four.
                let _ = fees.push(Fee {
                    kind,
                    mint: in_mint,
                    atoms,
                    recipient,
                });
            }
        }
    }
    out.leg(Leg {
        at: call,
        program: PROGRAM,
        pool: Some(pool),
        base: Some(a),
        trader,
        input: Side {
            mint: in_mint,
            atoms: paid_atoms,
            decimals: decimals(cx, &in_mint),
            account: account(cx, call, at::USER_SOURCE),
        },
        output: Side {
            mint: out_mint,
            atoms: got_atoms,
            decimals: decimals(cx, &out_mint),
            account: account(cx, call, at::USER_DESTINATION),
        },
        fees,
        reserves_after: None,
    });
    Ok(())
}
