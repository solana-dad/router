//! **What moved, call by call**: lamports through the System program, and
//! tokens through SPL Token and Token-2022.
//!
//! Read are the System program's `Transfer`, and of both token programs
//! `Transfer`, `TransferChecked`, `MintTo`, `MintToChecked`, `Burn`,
//! `BurnChecked`, and Token-2022's `TransferCheckedWithFee`, each as the
//! program reads its bytes: the amount where the program takes it, and
//! bytes past what it reads left alone. Where the bytes of one of these
//! do not read (too short, too few accounts), the call is
//! [`Undecoded::Layout`] and nothing of it is a transfer. A token
//! program's `CloseAccount` is kept for where it sent the account's
//! lamports ([`crate::Closed`]).
//!
//! A token program's `Batch` (p-token, tag 255) is read as the
//! instructions it carries, each at the batch's place and for the call the
//! batch was for. One the program would refuse, or with an instruction
//! that does not read, is [`Undecoded::Layout`], and nothing of it is a
//! transfer.
//!
//! Each transfer says the call it was for ([`Transfer::by`]: the nearest
//! caller up the tree that is not one of the chain's own programs, see
//! [`crate::walk`]) and the owners of its two sides, from the
//! transaction's balances:
//!
//! - of a token account, the owner its balance says;
//! - of a lamport's side, the account itself, or the owner its balance
//!   says where it is a token account (lamports into a wrapped SOL
//!   account are its owner's).
//!
//! A token account the transaction opened and closed has no balance: its
//! owner and mint are those the instruction that opened it names (the
//! token programs' `InitializeAccount`, `InitializeAccount2` and
//! `InitializeAccount3`, and the associated token account program's
//! create), the first of them where it was opened twice. A balance, where
//! there is one, says them first.
//!
//! The mint of a move whose instruction does not name it (`Transfer`) is
//! the one its two accounts agree on; where they name two, or neither
//! names one, it is `None`. Decimals are the
//! instruction's where it says them, else those of a balance of the
//! move's mint, else `None`.

use solana_address::Address;

use crate::batch::open;
use crate::decode::Undecoded;
use crate::tx::{Call, CallAt, TokenBalance, Tx};
use crate::walk::{
    Walk, ASSOCIATED_TOKEN_PROGRAM, NONE, SYSTEM_PROGRAM, TOKEN_2022_PROGRAM, TOKEN_PROGRAM,
};

/// The instruction a transfer was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Move {
    /// The System program's `Transfer`: lamports.
    Lamports,
    Transfer,
    TransferChecked,
    /// Token-2022's: the fee is in the instruction.
    TransferCheckedWithFee,
    MintTo,
    MintToChecked,
    Burn,
    BurnChecked,
}

/// **One transfer**: a call of the System program or of a token program
/// that moved lamports or tokens, or an instruction a `Batch` of one
/// carried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transfer {
    /// The call that moved them: the batch, for each move in one.
    pub at: CallAt,
    /// The call it was for; `None` for the transaction's own.
    pub by: Option<CallAt>,
    pub program: Address,
    pub kind: Move,
    /// The token's mint; `None` for lamports, and for a token whose mint
    /// neither the instruction nor a balance names.
    pub mint: Option<Address>,
    pub decimals: Option<u8>,
    /// What left the source: for a move with a fee, before the fee.
    pub atoms: u64,
    /// The fee a `TransferCheckedWithFee` says.
    pub fee: Option<u64>,
    /// The accounts, by their places among the keys: no source for a
    /// mint, no destination for a burn.
    pub source: Option<u8>,
    pub destination: Option<u8>,
    pub authority: Option<u8>,
    pub source_owner: Option<Address>,
    pub destination_owner: Option<Address>,
}

/// SPL Token's instructions, by their first byte.
const TRANSFER: u8 = 3;
const MINT_TO: u8 = 7;
const BURN: u8 = 8;
const CLOSE_ACCOUNT: u8 = 9;
const TRANSFER_CHECKED: u8 = 12;
const MINT_TO_CHECKED: u8 = 14;
const BURN_CHECKED: u8 = 15;
/// Token-2022's transfer-fee extension, and its `TransferCheckedWithFee`.
const TRANSFER_FEE_EXTENSION: u8 = 26;
const TRANSFER_CHECKED_WITH_FEE: u8 = 1;
/// The System program's `Transfer`, a `u32`.
const SYSTEM_TRANSFER: u32 = 2;
/// The token programs' instructions that open an account.
const INITIALIZE_ACCOUNT: u8 = 1;
const INITIALIZE_ACCOUNT_2: u8 = 16;
const INITIALIZE_ACCOUNT_3: u8 = 18;
/// The associated token account program's `Create` (also with no data)
/// and `CreateIdempotent`.
const CREATE: u8 = 0;
const CREATE_IDEMPOTENT: u8 = 1;

/// **A token account the transaction opened**: its mint and its owner,
/// as the instruction that opened it names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Opened {
    pub account: u8,
    pub mint: Address,
    pub owner: Address,
}

/// **The token accounts `tx` opened**, the first opening of each.
pub(crate) fn opened(tx: &Tx<'_>, out: &mut Vec<Opened>) {
    out.clear();
    for call in tx.calls.iter().flat_map(|c| open(tx, c)).map(|op| op.call) {
        let Some(program) = tx.key(call.program) else {
            continue;
        };
        let (d, a) = (call.data, call.accounts);
        let key = |i: usize| a.get(i).copied();
        let address = |i: usize| key(i).and_then(|k| tx.key(k)).copied();
        let named = |at: usize| {
            d.get(at..at + 32)
                .and_then(|b| <[u8; 32]>::try_from(b).ok())
                .map(Address::new_from_array)
        };
        let (account, mint, owner) = if *program == TOKEN_PROGRAM || *program == TOKEN_2022_PROGRAM
        {
            match d.first().copied() {
                Some(INITIALIZE_ACCOUNT) => (key(0), address(1), address(2)),
                Some(INITIALIZE_ACCOUNT_2 | INITIALIZE_ACCOUNT_3) => (key(0), address(1), named(1)),
                _ => continue,
            }
        } else if *program == ASSOCIATED_TOKEN_PROGRAM
            && matches!(d.first().copied(), None | Some(CREATE | CREATE_IDEMPOTENT))
        {
            (key(1), address(3), address(2))
        } else {
            continue;
        };
        if let (Some(account), Some(mint), Some(owner)) = (account, mint, owner) {
            if !out.iter().any(|o| o.account == account) {
                out.push(Opened {
                    account,
                    mint,
                    owner,
                });
            }
        }
    }
}

/// The opening of the token account at `key`.
fn opening(opened: &[Opened], key: u8) -> Option<&Opened> {
    opened.iter().find(|o| o.account == key)
}

/// The place of each key's token balance, `u16::MAX` for none.
pub(crate) fn index_balances(tx: &Tx<'_>, of: &mut Vec<u16>) {
    of.clear();
    of.resize(tx.keys.len(), u16::MAX);
    for (i, b) in tx.tokens.unwrap_or_default().iter().enumerate() {
        if let Some(slot) = of.get_mut(b.account as usize) {
            *slot = i as u16;
        }
    }
}

/// The token balance of key `key`.
pub(crate) fn balance<'t>(tx: &Tx<'t>, of: &[u16], key: u8) -> Option<&'t TokenBalance> {
    let i = *of.get(key as usize)?;
    tx.tokens?.get(i as usize)
}

/// The owner of a lamport's side: the account, or its owner as a token
/// account, by its balance or by the instruction that opened it.
pub(crate) fn lamports_owner(
    tx: &Tx<'_>,
    of: &[u16],
    opened: &[Opened],
    key: u8,
) -> Option<Address> {
    match (balance(tx, of, key), opening(opened, key)) {
        (Some(b), o) => b.owner.or(o.map(|o| o.owner)),
        (None, Some(o)) => Some(o.owner),
        (None, None) => tx.key(key).copied(),
    }
}

fn word(data: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(data.get(at..at + 8)?.try_into().ok()?))
}

/// What one call is, of the moves this reads.
enum Read {
    Not,
    Close { account: u8, destination: u8 },
    Move(Transfer),
}

fn read(tx: &Tx<'_>, of: &[u16], opened: &[Opened], call: &Call<'_>) -> Result<Read, Undecoded> {
    let Some(&program) = tx.key(call.program) else {
        return Ok(Read::Not);
    };
    let (d, a) = (call.data, call.accounts);
    let account = |i: usize| a.get(i).copied().ok_or(Undecoded::Layout);
    let mut t = Transfer {
        at: call.at(),
        by: None,
        program,
        kind: Move::Lamports,
        mint: None,
        decimals: None,
        atoms: 0,
        fee: None,
        source: None,
        destination: None,
        authority: None,
        source_owner: None,
        destination_owner: None,
    };
    if program == SYSTEM_PROGRAM {
        let tag = d
            .get(..4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        if tag != Some(SYSTEM_TRANSFER) {
            return Ok(Read::Not);
        }
        t.atoms = word(d, 4).ok_or(Undecoded::Layout)?;
        let (from, to) = (account(0)?, account(1)?);
        t.source = Some(from);
        t.destination = Some(to);
        t.source_owner = lamports_owner(tx, of, opened, from);
        t.destination_owner = lamports_owner(tx, of, opened, to);
        return Ok(Read::Move(t));
    }
    if program != TOKEN_PROGRAM && program != TOKEN_2022_PROGRAM {
        return Ok(Read::Not);
    }
    let checked_decimals = |at: usize| d.get(at).copied().ok_or(Undecoded::Layout);
    let mint_of = |i: usize| -> Result<Address, Undecoded> {
        tx.key(account(i)?).copied().ok_or(Undecoded::Layout)
    };
    match d.first().copied() {
        Some(TRANSFER) => {
            t.kind = Move::Transfer;
            t.atoms = word(d, 1).ok_or(Undecoded::Layout)?;
            t.source = Some(account(0)?);
            t.destination = Some(account(1)?);
            t.authority = Some(account(2)?);
        }
        Some(TRANSFER_CHECKED) => {
            t.kind = Move::TransferChecked;
            t.atoms = word(d, 1).ok_or(Undecoded::Layout)?;
            t.decimals = Some(checked_decimals(9)?);
            t.source = Some(account(0)?);
            t.mint = Some(mint_of(1)?);
            t.destination = Some(account(2)?);
            t.authority = Some(account(3)?);
        }
        Some(TRANSFER_FEE_EXTENSION)
            if program == TOKEN_2022_PROGRAM && d.get(1) == Some(&TRANSFER_CHECKED_WITH_FEE) =>
        {
            t.kind = Move::TransferCheckedWithFee;
            t.atoms = word(d, 2).ok_or(Undecoded::Layout)?;
            t.decimals = Some(checked_decimals(10)?);
            t.fee = Some(word(d, 11).ok_or(Undecoded::Layout)?);
            t.source = Some(account(0)?);
            t.mint = Some(mint_of(1)?);
            t.destination = Some(account(2)?);
            t.authority = Some(account(3)?);
        }
        Some(kind @ (MINT_TO | MINT_TO_CHECKED)) => {
            t.kind = if kind == MINT_TO {
                Move::MintTo
            } else {
                Move::MintToChecked
            };
            t.atoms = word(d, 1).ok_or(Undecoded::Layout)?;
            if kind == MINT_TO_CHECKED {
                t.decimals = Some(checked_decimals(9)?);
            }
            t.mint = Some(mint_of(0)?);
            t.destination = Some(account(1)?);
            t.authority = Some(account(2)?);
        }
        Some(kind @ (BURN | BURN_CHECKED)) => {
            t.kind = if kind == BURN {
                Move::Burn
            } else {
                Move::BurnChecked
            };
            t.atoms = word(d, 1).ok_or(Undecoded::Layout)?;
            if kind == BURN_CHECKED {
                t.decimals = Some(checked_decimals(9)?);
            }
            t.source = Some(account(0)?);
            t.mint = Some(mint_of(1)?);
            t.authority = Some(account(2)?);
        }
        Some(CLOSE_ACCOUNT) => {
            return Ok(Read::Close {
                account: account(0)?,
                destination: account(1)?,
            });
        }
        _ => return Ok(Read::Not),
    }
    let side = |key: Option<u8>| key.and_then(|k| balance(tx, of, k));
    let (from, to) = (side(t.source), side(t.destination));
    let open = |key: Option<u8>| key.and_then(|k| opening(opened, k));
    let (from_open, to_open) = (open(t.source), open(t.destination));
    if t.mint.is_none() {
        let mint =
            |b: Option<&TokenBalance>, o: Option<&Opened>| b.map(|b| b.mint).or(o.map(|o| o.mint));
        t.mint = match (mint(from, from_open), mint(to, to_open)) {
            (Some(a), Some(b)) if a != b => None,
            (a, b) => a.or(b),
        };
    }
    if t.decimals.is_none() {
        // A balance of the move's mint: none where it has none.
        t.decimals = [to, from]
            .into_iter()
            .flatten()
            .find(|b| Some(b.mint) == t.mint)
            .map(|b| b.decimals);
    }
    t.source_owner = from.and_then(|b| b.owner).or(from_open.map(|o| o.owner));
    t.destination_owner = to.and_then(|b| b.owner).or(to_open.map(|o| o.owner));
    Ok(Read::Move(t))
}

/// **Every transfer of `tx`**, and the accounts its `CloseAccount`s
/// closed with where each sent its lamports (the first close of an
/// account), over the tree the walk made. A call whose bytes do not read
/// is put in `undecoded`, and nothing it carries is read.
pub(crate) fn transfers(
    tx: &Tx<'_>,
    w: &Walk,
    of: &[u16],
    opened: &[Opened],
    out: &mut Vec<Transfer>,
    closes: &mut Vec<(u8, u8)>,
    undecoded: &mut Vec<(CallAt, Undecoded)>,
) {
    for (call, node) in tx.calls.iter().zip(&w.nodes) {
        let by = (node.for_call != NONE)
            .then(|| w.at(node.for_call))
            .flatten();
        let (moved, closed) = (out.len(), closes.len());
        let mut carried = open(tx, call);
        let read = carried.try_for_each(|op| {
            match read(tx, of, opened, &op.call)? {
                Read::Not => {}
                Read::Close {
                    account,
                    destination,
                } => {
                    if !closes.iter().any(|&(a, _)| a == account) {
                        closes.push((account, destination));
                    }
                }
                Read::Move(t) => out.push(Transfer { by, ..t }),
            }
            Ok(())
        });
        let refused = carried.refused().then_some(Undecoded::Layout);
        if let Some(why) = read.err().or(refused) {
            out.truncate(moved);
            closes.truncate(closed);
            undecoded.push((node.at, why));
        }
    }
}
