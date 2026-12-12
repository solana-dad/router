//! **Accounts emptied into another**: lamports a chain program moved out
//! of an account it keeps, on its authority's word, where no System
//! transfer moved them.
//!
//! A wallet can be born of such a move as of a transfer: a stake account
//! made and withdrawn in one transaction, a stake account made for a
//! withdrawer who later withdraws it, a closed wrapped-SOL account. Each
//! one read here is an [`Emptied`]: the call, the account, where its
//! lamports went, the signer the instruction names, how many, and who
//! they came from as far as the transaction shows.
//!
//! # What is read
//!
//! - **Withdrawals**, the lamports the instruction names: the Stake
//!   program's `Withdraw` (`[stake, recipient, clock, stake_history,
//!   withdraw_authority, ..]`), the Vote program's `Withdraw` (`[vote,
//!   recipient, withdraw_authority]`), the System program's
//!   `WithdrawNonceAccount` (`[nonce, recipient, recent_blockhashes,
//!   rent, nonce_authority]`).
//! - **Closes**, all the account held: SPL Token's or Token-2022's
//!   `CloseAccount` (`[account, recipient, owner, ..]`) of an account of
//!   that program's own native mint (SPL Token's `So111…112`, Token-2022's
//!   `9pan9bMn…`), by its balance or else by the `InitializeAccount`
//!   that opened it, that no `Transfer` or `TransferChecked` filled in
//!   the transaction (a swap's wrapped-SOL output is filled so, and its
//!   close is the unwrap; any other token account holds only its rent);
//!   the lookup table program's `CloseLookupTable` (`[table, authority,
//!   recipient]`); the upgradeable loader's `Close` (`[account,
//!   recipient, authority, ..]`). What a close moves is what the account
//!   held when it was closed: what it held before the transaction, plus
//!   what the System program, or an `UnwrapLamports` with an amount, moved
//!   into it in the calls before the close, less the wrapped SOL a token
//!   `Transfer`, `TransferChecked` or `UnwrapLamports` sent on in them;
//!   wrapped SOL that reaches the close's recipient (an `UnwrapLamports`
//!   into it, a transfer to an account also closed into it) is not sent
//!   on. Where the balance at the close is not stated (after an
//!   `UnwrapLamports` that names no amount, or more sent out than seen come
//!   in), the close is not read, unless an earlier close of the account
//!   came between.
//!
//! - **Unwraps**, the lamports the instruction names: SPL Token's or
//!   Token-2022's `UnwrapLamports` (`[account, destination, authority]`,
//!   then an optional amount) of an account of its program's native mint,
//!   with an amount; one with none moves a token balance the transaction
//!   does not state. Unlike a close, an account a `Transfer` or
//!   `TransferChecked` filled is read too: a sale's proceeds unwrapped
//!   straight into an empty wallet fund it. A later close of the account
//!   into the same destination counts the unwrap in what it moves, and the
//!   unwrap is not read again, unless a token transfer filled the account:
//!   that close is not read.
//!
//! A token program's `Batch` (p-token, tag 255) is read as the
//! instructions it carries, each at the batch's place.
//!
//! An account closed into itself moves nothing, and is not read.
//!
//! # Who the lamports came from
//!
//! - Where the account held nothing before the transaction, the payer
//!   that moved the most into it through the System program in the
//!   transaction (`Transfer`, `TransferWithSeed`, `CreateAccount`,
//!   `CreateAccountWithSeed`; what a program moves into an account it
//!   owns is no payer's). Between equal payers, the first to pay in a
//!   top-level instruction, else the first to pay in an inner call.
//! - Else the authority the instruction names, unless it is the
//!   recipient itself: a wallet that withdraws to itself what someone
//!   else put in an account for it did not fund itself.
//! - Else the account.

use solana_address::Address;

use crate::transfer::{balance, lamports_owner, Opened};
use crate::tx::{Call, CallAt, Tx};
use crate::walk::{NATIVE_MINT, SYSTEM_PROGRAM, TOKEN_2022_PROGRAM, TOKEN_PROGRAM};

/// The Stake program.
pub const STAKE_PROGRAM: Address =
    Address::from_str_const("Stake11111111111111111111111111111111111111");
/// The Vote program.
pub const VOTE_PROGRAM: Address =
    Address::from_str_const("Vote111111111111111111111111111111111111111");
/// The address lookup table program.
pub const LOOKUP_TABLE_PROGRAM: Address =
    Address::from_str_const("AddressLookupTab1e1111111111111111111111111");
/// The upgradeable BPF loader.
pub const UPGRADEABLE_LOADER: Address =
    Address::from_str_const("BPFLoaderUpgradeab1e11111111111111111111111");
/// Token-2022's native mint: the wrapped SOL of a Token-2022 account. A
/// Token-2022 account is never of [`NATIVE_MINT`], a mint of SPL Token:
/// `InitializeAccount` takes only a mint its own program owns, and makes
/// the account native only for this one.
pub const TOKEN_2022_NATIVE_MINT: Address =
    Address::from_str_const("9pan9bMn5HatX4EJdBwg9VgCa7Uz5HL8N1m5D3NdXejP");

/// `StakeInstruction::Withdraw`, a `u32`, then the lamports.
const STAKE_WITHDRAW: u32 = 4;
/// `VoteInstruction::Withdraw`, a `u32`, then the lamports.
const VOTE_WITHDRAW: u32 = 3;
/// `SystemInstruction::WithdrawNonceAccount`, a `u32`, then the lamports.
const NONCE_WITHDRAW: u32 = 5;
/// `ProgramInstruction::CloseLookupTable`, a `u32`.
const LOOKUP_TABLE_CLOSE: u32 = 4;
/// `UpgradeableLoaderInstruction::Close`, a `u32`.
const LOADER_CLOSE: u32 = 5;
/// The System program's moves of lamports from a payer, each a `u32`.
const CREATE_ACCOUNT: u32 = 0;
const TRANSFER: u32 = 2;
const CREATE_ACCOUNT_WITH_SEED: u32 = 3;
const TRANSFER_WITH_SEED: u32 = 11;
/// SPL Token's instructions, by their first byte.
const INITIALIZE_ACCOUNT: u8 = 1;
const TOKEN_TRANSFER: u8 = 3;
const CLOSE_ACCOUNT: u8 = 9;
const TRANSFER_CHECKED: u8 = 12;
const INITIALIZE_ACCOUNT_2: u8 = 16;
const INITIALIZE_ACCOUNT_3: u8 = 18;
/// `UnwrapLamports`: `[source, destination, authority, ..]`, then an
/// optional amount (a `u8` tag, 1 for some, and a `u64`); without one, the
/// account's whole token balance.
const UNWRAP_LAMPORTS: u8 = 45;
/// p-token's `Batch`: the instructions it carries one after the other,
/// each as a `u8` count of its accounts, a `u8` length of its data, then
/// the data; its accounts are theirs in the same order. A batch inside a
/// batch is refused.
const BATCH: u8 = 255;

/// **What emptied an account.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Emptying {
    /// A stake account's `Withdraw`.
    Stake,
    /// A vote account's `Withdraw`.
    Vote,
    /// A nonce account's `WithdrawNonceAccount`.
    Nonce,
    /// A wrapped-SOL token account's `CloseAccount`, or its
    /// `UnwrapLamports` with an amount.
    TokenAccount,
    /// A lookup table's `CloseLookupTable`.
    LookupTable,
    /// The upgradeable loader's `Close` of a buffer or another of its
    /// accounts.
    ProgramBuffer,
}

/// **An account emptied into another** ([`mod@crate::emptied`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Emptied {
    /// The call that emptied it.
    pub at: CallAt,
    /// That call's program.
    pub program: Address,
    pub kind: Emptying,
    /// The accounts, by their places among the keys.
    pub account: u8,
    pub recipient: u8,
    /// The signer the instruction names to empty the account; `None` for
    /// a loader `Close` that names none.
    pub authority: Option<u8>,
    /// The lamports moved: those a withdrawal names; for a close, what
    /// the account held when it was closed.
    pub lamports: u64,
    /// Who they came from, as far as the transaction shows.
    pub funder: u8,
    /// The recipient's owner: the recipient, or its owner as a token
    /// account, as a transfer's side says it.
    pub recipient_owner: Option<Address>,
}

fn tag(d: &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(..4)?.try_into().ok()?))
}

fn word(d: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        d.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

/// The calls in the order the payers of an account are ranked: the
/// top-level instructions, then the inner calls.
fn tops_first<'c>(tx: &'c Tx<'c>) -> impl Iterator<Item = &'c Call<'c>> + 'c {
    let top = tx.calls.iter().filter(|c| c.inner.is_none());
    top.chain(tx.calls.iter().filter(|c| c.inner.is_some()))
}

/// **A call as it ran**, with a token program's `Batch` opened into the
/// instructions it carries: each at its batch's place, `sub` its place in
/// the batch (0 for a call in none).
#[derive(Clone, Copy)]
struct Op<'c> {
    call: Call<'c>,
    sub: u16,
}

impl Op<'_> {
    /// Where it ran, in the order the calls ran.
    fn ran(&self) -> (CallAt, u16) {
        (self.call.at(), self.sub)
    }

    /// Whether it is a `CloseAccount` of the program at `program` that
    /// closes `account` into `recipient`.
    fn closes(&self, program: u8, account: u8, recipient: u8) -> bool {
        let c = &self.call;
        c.program == program
            && c.data.first() == Some(&CLOSE_ACCOUNT)
            && c.accounts.first() == Some(&account)
            && c.accounts.get(1) == Some(&recipient)
    }
}

/// `call`, or the instructions it carries where it is a token program's
/// `Batch`. A batch the program would refuse opens as far as it reads.
fn open<'c>(tx: &Tx<'c>, call: &Call<'c>) -> impl Iterator<Item = Op<'c>> + 'c {
    let call = *call;
    let batch = tx
        .key(call.program)
        .is_some_and(|p| *p == TOKEN_PROGRAM || *p == TOKEN_2022_PROGRAM)
        && call.data.first() == Some(&BATCH);
    let (mut accounts, mut data) = (call.accounts, call.data.get(1..).unwrap_or_default());
    let (mut sub, mut whole) = (0u16, !batch);
    std::iter::from_fn(move || {
        if whole {
            whole = false;
            return Some(Op { call, sub });
        }
        if !batch {
            return None;
        }
        let [n, len, rest @ ..] = data else {
            return None;
        };
        let (n, len) = (usize::from(*n), usize::from(*len));
        if len == 0 || rest.len() < len || accounts.len() < n {
            return None;
        }
        let op = Op {
            call: Call {
                accounts: &accounts[..n],
                data: &rest[..len],
                ..call
            },
            sub,
        };
        (accounts, data, sub) = (&accounts[n..], &rest[len..], sub.saturating_add(1));
        Some(op)
    })
}

/// **Every call `tx` ran**, in its order, a token program's `Batch` opened
/// into the instructions it carries: a `CloseAccount`, `Transfer` or
/// `UnwrapLamports` in a batch moves wrapped SOL as one outside it does.
fn ops<'c>(tx: &'c Tx<'c>) -> impl Iterator<Item = Op<'c>> + 'c {
    tx.calls.iter().flat_map(move |c| open(tx, c))
}

/// A System move of lamports by `call`: the payer, the account paid and
/// the lamports.
fn deposit(tx: &Tx<'_>, call: &Call<'_>) -> Option<(u8, u8, u64)> {
    if tx.key(call.program) != Some(&SYSTEM_PROGRAM) {
        return None;
    }
    let (d, a) = (call.data, call.accounts);
    let (from, to, lamports) = match tag(d)? {
        TRANSFER | CREATE_ACCOUNT => (a.first(), a.get(1), word(d, 4)),
        TRANSFER_WITH_SEED => (a.first(), a.get(2), word(d, 4)),
        // The tag, the base, the seed's length as a `u64` and its bytes,
        // then the lamports.
        CREATE_ACCOUNT_WITH_SEED => (
            a.first(),
            a.get(1),
            word(d, 36)
                .and_then(|n| usize::try_from(n).ok())
                .and_then(|n| n.checked_add(44))
                .and_then(|at| word(d, at)),
        ),
        _ => return None,
    };
    Some((*from?, *to?, lamports?))
}

/// **What the System program moved into `account` from another**
/// (`Transfer`, `TransferWithSeed`, `CreateAccount`,
/// `CreateAccountWithSeed`), call by call, the top-level instructions
/// first: each payer, by its place among the keys, and its lamports. Who
/// put the lamports in an account a wallet later empties is read here,
/// one transaction of the account's at a time.
pub fn deposits<'c>(tx: &'c Tx<'c>, account: u8) -> impl Iterator<Item = (u8, u64)> + 'c {
    tops_first(tx).filter_map(move |c| {
        let (from, to, lamports) = deposit(tx, c)?;
        (to == account && from != account && lamports > 0).then_some((from, lamports))
    })
}

/// The payer that moved the most into `account`, the first of equals.
fn largest_payer(tx: &Tx<'_>, account: u8) -> Option<u8> {
    let mut best: Option<(u8, u64)> = None;
    for (i, (from, _)) in deposits(tx, account).enumerate() {
        if deposits(tx, account).take(i).any(|(f, _)| f == from) {
            continue;
        }
        let total = deposits(tx, account)
            .filter(|&(f, _)| f == from)
            .fold(0u64, |s, (_, l)| s.saturating_add(l));
        if best.is_none_or(|(_, b)| total > b) {
            best = Some((from, total));
        }
    }
    best.map(|(p, _)| p)
}

/// The mint of the token account `account`: its balance's, else the one
/// the first `InitializeAccount` of it names.
fn mint_of(tx: &Tx<'_>, of: &[u16], account: u8) -> Option<Address> {
    if let Some(b) = balance(tx, of, account) {
        return Some(b.mint);
    }
    tops_first(tx).flat_map(|c| open(tx, c)).find_map(|op| {
        let c = op.call;
        let program = tx.key(c.program)?;
        if *program != TOKEN_PROGRAM && *program != TOKEN_2022_PROGRAM {
            return None;
        }
        match c.data.first() {
            Some(&(INITIALIZE_ACCOUNT | INITIALIZE_ACCOUNT_2 | INITIALIZE_ACCOUNT_3)) => {}
            _ => return None,
        }
        (c.accounts.first() == Some(&account))
            .then(|| c.accounts.get(1).and_then(|&m| tx.key(m)).copied())
            .flatten()
    })
}

/// Whether a token `Transfer` or `TransferChecked` moved into `account`.
fn filled(tx: &Tx<'_>, account: u8) -> bool {
    ops(tx).any(|op| {
        let c = op.call;
        let Some(program) = tx.key(c.program) else {
            return false;
        };
        if *program != TOKEN_PROGRAM && *program != TOKEN_2022_PROGRAM {
            return false;
        }
        let at = match c.data.first() {
            Some(&TOKEN_TRANSFER) => 1,
            Some(&TRANSFER_CHECKED) => 2,
            _ => return false,
        };
        c.accounts.get(at) == Some(&account)
    })
}

/// **Whether a `CloseAccount` of `program` closes `account` into
/// `recipient`** in `tx`. Wrapped SOL a native account sends to such an
/// account reaches `recipient` all the same: an account made with wrapped
/// SOL that it sends to a second wrapped-SOL account of the wallet's, both
/// closed into the wallet. The account is then native too: a token
/// transfer between accounts of two mints is refused.
fn closed_into(tx: &Tx<'_>, program: u8, account: u8, recipient: u8) -> bool {
    ops(tx).any(|op| op.closes(program, account, recipient))
}

/// **The wrapped SOL `account` sends on before its close into
/// `recipient`** by the program at `program`: its `Transfer`s and
/// `TransferChecked`s to accounts not closed into `recipient`
/// ([`closed_into`]), its `UnwrapLamports` to accounts other than itself
/// and `recipient`. `None` past an `UnwrapLamports` that names no amount.
fn sent_on(tx: &Tx<'_>, program: u8, account: u8, recipient: u8) -> Option<u64> {
    let close = ops(tx)
        .filter(|op| op.closes(program, account, recipient))
        .map(|op| op.ran())
        .min()?;
    let mut out = Some(0u64);
    for op in ops(tx) {
        let (d, a) = (op.call.data, op.call.accounts);
        if op.ran() >= close || op.call.program != program || a.first() != Some(&account) {
            continue;
        }
        match d.first() {
            Some(&(TOKEN_TRANSFER | TRANSFER_CHECKED)) => {
                let at = if d[0] == TOKEN_TRANSFER { 1 } else { 2 };
                if !a
                    .get(at)
                    .is_some_and(|&b| closed_into(tx, program, b, recipient))
                {
                    out = out.map(|o| o.saturating_add(word(d, 1).unwrap_or(0)));
                }
            }
            Some(&UNWRAP_LAMPORTS)
                if a.get(1) != Some(&account) && a.get(1) != Some(&recipient) =>
            {
                out = match (d.get(1), word(d, 2)) {
                    (Some(1), Some(l)) => out.map(|o| o.saturating_add(l)),
                    _ => None,
                };
            }
            _ => {}
        }
    }
    out
}

/// **What `account` held when the call at `close` ran**, which is what a
/// close of it into `recipient` moves: `held` before the transaction, plus
/// what the System program moved into it in the calls that ran before
/// ([`deposits`]'s moves) and what an `UnwrapLamports` with an amount moved
/// into it from another account, less the wrapped SOL that left it in them
/// by a token `Transfer`, `TransferChecked` or `UnwrapLamports`, and
/// nothing past an earlier close of it. A native account's tokens are its
/// lamports.
///
/// What reaches `recipient` is not sent on: an `UnwrapLamports` into it, a
/// transfer to an account the transaction also closes into it
/// ([`closed_into`]), less what that account itself sends on before its
/// close ([`sent_on`]: 1 SOL to it, 0.6 of it on to a pool, both closed
/// into the wallet, and 0.6 left the wallet's way). `None` where the balance at the close is not known:
/// past an `UnwrapLamports` out of it that names no amount (it moves the
/// account's whole token balance, which the transaction does not state),
/// or past more sent out than the walk saw come in (lamports reached it
/// another way: another account closed into it, a program's credit). An
/// earlier close of it ends either: the account held nothing after it.
fn held_at(
    tx: &Tx<'_>,
    account: u8,
    recipient: u8,
    held: u64,
    close: (CallAt, u16),
) -> Option<u64> {
    // `None`: not known since the last close of the account, if any.
    let mut lamports = Some(held);
    let sub = |l: Option<u64>, out: u64| l.and_then(|l| l.checked_sub(out));
    // Of what each account closed into `recipient` sends on, what the
    // transfers to it read so far were charged with.
    let mut passed: Vec<(u8, u64)> = Vec::new();
    for op in ops(tx).filter(|op| op.ran() < close) {
        let c = &op.call;
        if let Some((from, to, l)) = deposit(tx, c) {
            if to == account && from != account {
                lamports = lamports.map(|v| v.saturating_add(l));
            }
            continue;
        }
        let Some(program) = tx.key(c.program) else {
            continue;
        };
        if *program != TOKEN_PROGRAM && *program != TOKEN_2022_PROGRAM {
            continue;
        }
        let (d, a) = (c.data, c.accounts);
        let (source, to) = (a.first(), a.get(1));
        if source != Some(&account) {
            // An `UnwrapLamports` of another account's into this one.
            if d.first() == Some(&UNWRAP_LAMPORTS) && to == Some(&account) {
                lamports = match (d.get(1), word(d, 2)) {
                    (Some(1), Some(l)) => lamports.map(|v| v.saturating_add(l)),
                    _ => None,
                };
            }
            continue;
        }
        match d.first() {
            Some(&(TOKEN_TRANSFER | TRANSFER_CHECKED)) => {
                // `Transfer` is `[source, destination, ..]`,
                // `TransferChecked` `[source, mint, destination, ..]`.
                let destination = if d[0] == TOKEN_TRANSFER { to } else { a.get(2) };
                let sent = word(d, 1).unwrap_or(0);
                lamports = match destination {
                    // What `b` sends on of it does not reach `recipient`:
                    // the part past what earlier transfers to `b` were
                    // already charged with leaves `account` here.
                    Some(&b) if closed_into(tx, c.program, b, recipient) => {
                        match sent_on(tx, c.program, b, recipient) {
                            Some(out) => {
                                let charged = passed.iter().filter(|p| p.0 == b).map(|p| p.1).sum();
                                let away = sent.min(out.saturating_sub(charged));
                                passed.push((b, away));
                                sub(lamports, away)
                            }
                            None => None,
                        }
                    }
                    _ => sub(lamports, sent),
                };
            }
            Some(&UNWRAP_LAMPORTS) if to != Some(&account) && to != Some(&recipient) => {
                lamports = match (d.get(1), word(d, 2)) {
                    (Some(1), Some(l)) => sub(lamports, l),
                    _ => None,
                };
            }
            Some(&CLOSE_ACCOUNT) if to != Some(&account) => lamports = Some(0),
            _ => {}
        }
    }
    lamports
}

/// **Every account `tx` emptied into another**, in the order the calls
/// ran.
pub(crate) fn read(tx: &Tx<'_>, of: &[u16], opened: &[Opened], out: &mut Vec<Emptied>) {
    out.clear();
    for op in ops(tx) {
        let call = &op.call;
        let Some(&program) = tx.key(call.program) else {
            continue;
        };
        let (d, a) = (call.data, call.accounts);
        let at = |i: usize| a.get(i).copied();
        // The account, the recipient, the authority, the lamports named
        // (`None` for a close: all the account held) and the kind.
        let (account, recipient, authority, named, kind) = if program == STAKE_PROGRAM
            && tag(d) == Some(STAKE_WITHDRAW)
        {
            let Some(l) = word(d, 4) else { continue };
            (at(0), at(1), at(4), Some(l), Emptying::Stake)
        } else if program == VOTE_PROGRAM && tag(d) == Some(VOTE_WITHDRAW) {
            let Some(l) = word(d, 4) else { continue };
            (at(0), at(1), at(2), Some(l), Emptying::Vote)
        } else if program == SYSTEM_PROGRAM && tag(d) == Some(NONCE_WITHDRAW) {
            let Some(l) = word(d, 4) else { continue };
            (at(0), at(1), at(4), Some(l), Emptying::Nonce)
        } else if program == LOOKUP_TABLE_PROGRAM && tag(d) == Some(LOOKUP_TABLE_CLOSE) {
            (at(0), at(2), at(1), None, Emptying::LookupTable)
        } else if program == UPGRADEABLE_LOADER && tag(d) == Some(LOADER_CLOSE) {
            (at(0), at(1), at(2), None, Emptying::ProgramBuffer)
        } else if (program == TOKEN_PROGRAM || program == TOKEN_2022_PROGRAM)
            && d.first() == Some(&CLOSE_ACCOUNT)
        {
            let Some(account) = at(0) else { continue };
            let native = if program == TOKEN_PROGRAM {
                NATIVE_MINT
            } else {
                TOKEN_2022_NATIVE_MINT
            };
            if mint_of(tx, of, account) != Some(native) || filled(tx, account) {
                continue;
            }
            (Some(account), at(1), at(2), None, Emptying::TokenAccount)
        } else if (program == TOKEN_PROGRAM || program == TOKEN_2022_PROGRAM)
            && d.first() == Some(&UNWRAP_LAMPORTS)
        {
            // An `UnwrapLamports` with an amount moves that much of the
            // account's wrapped SOL straight to its destination; one
            // with none moves the whole token balance, which the
            // transaction does not state. A later close of the account
            // into the same destination counts the unwrap in what it
            // moves: the unwrap is not read again. Unlike a close, an
            // account a token transfer filled is read too: a sale's
            // proceeds unwrapped straight into an empty wallet fund it.
            // Its close is not read and counts nothing: the unwrap is read
            // even when that close follows into the same wallet.
            let (Some(account), Some(to), Some(1), Some(l)) = (at(0), at(1), d.get(1), word(d, 2))
            else {
                continue;
            };
            let native = if program == TOKEN_PROGRAM {
                NATIVE_MINT
            } else {
                TOKEN_2022_NATIVE_MINT
            };
            if mint_of(tx, of, account) != Some(native)
                || (!filled(tx, account)
                    && ops(tx).any(|o| o.ran() > op.ran() && o.closes(call.program, account, to)))
            {
                continue;
            }
            (
                Some(account),
                Some(to),
                at(2),
                Some(l),
                Emptying::TokenAccount,
            )
        } else {
            continue;
        };
        let (Some(account), Some(recipient)) = (account, recipient) else {
            continue;
        };
        if account == recipient {
            continue;
        }
        let held = tx
            .lamports
            .and_then(|l| l.before.get(usize::from(account)).copied())
            .unwrap_or(0);
        let lamports = match named {
            Some(l) => l,
            None => match held_at(tx, account, recipient, held, op.ran()) {
                Some(l) => l,
                None => continue,
            },
        };
        let funder = match (held, largest_payer(tx, account)) {
            (0, Some(payer)) => payer,
            _ => match authority {
                Some(a) if a != recipient => a,
                _ => account,
            },
        };
        out.push(Emptied {
            at: call.at(),
            program,
            kind,
            account,
            recipient,
            authority,
            lamports,
            funder,
            recipient_owner: lamports_owner(tx, of, opened, recipient),
        });
    }
}
