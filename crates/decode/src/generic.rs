//! **What is read of the transfers no decoder reads**: the swap of a
//! program no decoder claims, the wallets a transaction funds, and the
//! holders it moves tokens between.
//!
//! # A swap read from transfers
//!
//! Each call of a program no decoder reads, but the chain's own, is read
//! from the transfers it was for ([`crate::Transfer::by`]). So is a call
//! a decoder gave back for want of its logs ([`crate::Undecoded::Needs`]
//! of [`crate::Needs::LOGS`]: the transaction carries none, or a node cut
//! them short before the call's own lines), which would otherwise leave
//! a swap that moved tokens out of the trades. It is a leg
//! ([`crate::Source::Transfers`]) where they are a swap:
//!
//! - **The sides.** Token transfers, mints and burns, and lamports. A
//!   mint of a third mint, beside transfers of two, into an owner neither
//!   transfer names, is the pool's fee in its shares, not a side. Lamports
//!   beside two token mints are rent or a prepaid fee; beside one, they
//!   are a side, but where one owner sends both or receives both, which
//!   is a deposit or a payout and no swap; and only between the swapper
//!   and one counterparty, an owner that took what the swapper paid and
//!   paid what it got: a lamport fee to one owner beside tokens paid out
//!   by another (a claim) is no swap. A mint or a burn is a side, so a
//!   deposit for a receipt minted to the wallet (a stake pool's) reads as
//!   a buy of the receipt.
//! - **Two mints, crossed, one a quote.** The sides move two mints, and
//!   neither all leave one owner (a deposit) nor all reach one (a
//!   withdrawal). A mint's side comes from the mint, a burn's goes to it.
//!   One of the two is a quote of the build
//!   ([`crate::Decoders::with_quotes`]): between two other tokens, a
//!   program no decoder reads moves shares, positions and claims, and no
//!   transfer says which side is the base. Not on a call a decoder gave
//!   back: its program is one the build reads, and trades two mints of
//!   any kind, and a mint or a burn among its sides is a receipt (a
//!   position's, a pool's shares) for a deposit or of a withdrawal, no
//!   swap.
//! - **The swapper.** Of the owner that sent the first mint moved and
//!   the one it reached, where each receives the other mint: the one whose
//!   accounts in these moves also move under another program's call or at
//!   the top level (a wallet's or a router's: the next hop, the payout),
//!   where the other's move only under this program's calls (a pool's);
//!   else the one that signed, where the other did not; else the one that
//!   sent the first mint moved. A pool that pays out before it takes in
//!   reads the right way round. Where they do not each receive the other
//!   mint, the swapper is the first mint's sender, and its counterparties
//!   in the two mints may be two owners: but for lamports (above), no
//!   rule asks one owner to be the pool.
//! - **The leg.** What the swapper sent of one mint and received of the
//!   other, its accounts, the transfers' decimals; no pool, which only a
//!   decoder of the venue can name.
//!
//! # Funding candidates
//!
//! A System transfer of lamports into an account with none before and
//! some after, that is no token account at the end, that the System
//! program did not make a program's account in the transaction (created
//! with data or a program owner, allocated, assigned), and that is no
//! registered program, no account a decoder says never trades, and no
//! pool a record names. How much is too little, which lists of owners are
//! not wallets, and whether the account is a key someone signs for (on
//! the curve), are the reader's.
//!
//! An account a chain program emptied into such an account, where no
//! System transfer moved the lamports ([`mod@crate::emptied`]), funds it
//! by the same rules.
//!
//! # Holder edges
//!
//! Where the transaction made no leg and no liquidity: each transfer
//! between two owners the balances name, two different ones, neither a
//! registered program, an account a decoder says never trades, nor an
//! account the System program made a program's in the transaction.

use solana_address::Address;

use crate::decode::{Needs, Undecoded};
use crate::record::{FeeList, Leg, Side};
use crate::trade::{Attribution, In, Role, Source, TradeLeg};
use crate::transfer::{Move, Transfer};
use crate::tx::CallAt;
use crate::walk::{NATIVE_DECIMALS, NATIVE_MINT, SYSTEM_PROGRAM};

/// The mint a transfer moves: the native mint for lamports.
fn mint(t: &Transfer) -> Option<Address> {
    match t.kind {
        Move::Lamports => Some(NATIVE_MINT),
        _ => t.mint,
    }
}

/// Who a side comes from: its source's owner, or the source itself; for
/// a mint, the mint.
fn sender(x: &In<'_>, t: &Transfer) -> Option<Address> {
    match t.kind {
        Move::MintTo | Move::MintToChecked => t.mint,
        _ => t
            .source_owner
            .or_else(|| t.source.and_then(|k| x.tx.key(k).copied())),
    }
}

/// Who a side goes to: its destination's owner, or the destination; for a
/// burn, the mint.
fn receiver(x: &In<'_>, t: &Transfer) -> Option<Address> {
    match t.kind {
        Move::Burn | Move::BurnChecked => t.mint,
        _ => t
            .destination_owner
            .or_else(|| t.destination.and_then(|k| x.tx.key(k).copied())),
    }
}

/// What a side delivered: what left, less a Token-2022 fee held back.
fn delivered(t: &Transfer) -> u64 {
    t.atoms.saturating_sub(t.fee.unwrap_or(0))
}

/// Up to three different mints of `mints`: how many there are, three
/// meaning three or more.
fn count(mints: impl Iterator<Item = Option<Address>>) -> (usize, [Option<Address>; 3]) {
    let mut seen = [None; 3];
    let mut n = 0;
    for m in mints {
        if n < 3 && !seen[..n].contains(&m) {
            seen[n] = m;
            n += 1;
        }
    }
    (n, seen)
}

/// **A leg for each call of a program no decoder reads** whose transfers
/// are a swap, pushed to `out`.
pub(crate) fn swaps(x: &In<'_>, out: &mut Vec<TradeLeg>, group: &mut Vec<u32>) {
    for (i, node) in x.walk.nodes.iter().enumerate() {
        if node.event || node.leaf {
            continue;
        }
        let Some(program) = x.tx.calls.get(i).and_then(|c| x.tx.key(c.program)) else {
            continue;
        };
        if x.decoders.reads(program) && !wants_its_logs(x, node.at) {
            continue;
        }
        group.clear();
        group.extend(
            x.transfers
                .iter()
                .enumerate()
                .filter(|(_, t)| t.by == Some(node.at))
                .map(|(k, _)| k as u32),
        );
        let declined = x.decoders.reads(program);
        if let Some(leg) = read(x, *program, node.at, group, declined) {
            out.push(TradeLeg {
                leg,
                source: Source::Transfers,
                role: Role::Trade,
                wallet: leg.trader,
                by: Attribution::Named,
            });
        }
    }
}

/// Whether the decoder of the call at `at` gave it back for want of its
/// logs: the transaction carries none, or not all of the call's lines.
fn wants_its_logs(x: &In<'_>, at: CallAt) -> bool {
    x.undecoded.iter().any(|(call, why)| {
        *call == at && matches!(why, Undecoded::Needs(needs) if needs.contains(Needs::LOGS))
    })
}

/// The swap of the call at `at` of `program`, whose transfers are
/// `group`, or `None`. `declined`: the call is one its decoder gave back
/// for want of its logs.
fn read(x: &In<'_>, program: Address, at: CallAt, group: &[u32], declined: bool) -> Option<Leg> {
    let all = || group.iter().filter_map(|&k| x.transfers.get(k as usize));
    let moved = |t: &&Transfer| {
        matches!(
            t.kind,
            Move::Transfer | Move::TransferChecked | Move::TransferCheckedWithFee
        )
    };
    // A token side whose mint is not known is no side to read.
    if all().any(|t| t.kind != Move::Lamports && t.mint.is_none()) {
        return None;
    }
    let (n_moved, moved_mints) = count(all().filter(moved).map(|t| t.mint));
    // A third mint minted beside two transferred, to an owner neither
    // transfer names: the pool's fee in its shares.
    let named = |owner: Option<Address>| {
        owner.is_some()
            && all()
                .filter(moved)
                .any(|t| t.source_owner == owner || t.destination_owner == owner)
    };
    let fee = |t: &Transfer| {
        n_moved == 2
            && matches!(t.kind, Move::MintTo | Move::MintToChecked)
            && !moved_mints[..2].contains(&t.mint)
            && !named(t.destination_owner)
    };
    let token = |t: &&Transfer| t.kind != Move::Lamports && !fee(t);
    let (n_tokens, _) = count(all().filter(token).map(|t| t.mint));
    let lamports = |t: &&Transfer| t.kind == Move::Lamports;
    let with_lamports = match n_tokens {
        0 => return None,
        1 if all().any(|t| lamports(&t)) => {
            // One owner on both sides: a deposit or a payout.
            let both = all().filter(lamports).any(|l| {
                all()
                    .filter(token)
                    .any(|t| sender(x, l) == sender(x, t) || receiver(x, l) == receiver(x, t))
            });
            if both {
                return None;
            }
            true
        }
        _ => false,
    };
    let side = move |t: &&Transfer| token(t) || (with_lamports && lamports(t));
    let sides = || all().filter(side);
    let (n, mints) = count(sides().map(mint));
    if n != 2 || sides().count() < 2 {
        return None;
    }
    // A call its decoder gave back swaps through its pool's vaults: a mint
    // or a burn among its sides is a receipt (a position's, a pool's
    // shares) for a deposit or of a withdrawal, no swap.
    if declined && sides().any(|t| !moved(&t) && t.kind != Move::Lamports) {
        return None;
    }
    // A quote on one side: between two other tokens, a program no
    // decoder reads moves shares, positions and claims, and no transfer
    // says which side is the base. A call its decoder gave back is of a
    // program the build reads, whose crossed moves between two mints are
    // its swaps, on a pool of any two.
    let quotes = x.decoders.quotes();
    if !declined && !mints[..2].iter().flatten().any(|m| quotes.contains(m)) {
        return None;
    }
    // Crossed: not all from one owner, not all to one.
    let first = sides().next()?;
    let one = |of: &dyn Fn(&Transfer) -> Option<Address>| sides().all(|t| of(t) == of(first));
    if one(&|t| sender(x, t)) || one(&|t| receiver(x, t)) {
        return None;
    }
    let (first_mint, other_mint) = (mints[0]?, mints[1]?);
    // The two owners that may be the swapper: the first mint's first
    // sender, and the first owner it reached, each receiving the other.
    let a = sender(x, first)?;
    let gets = |owner: Address, m: Address| {
        sides().any(|t| mint(t) == Some(m) && receiver(x, t) == Some(owner))
    };
    let sends = |owner: Address, m: Address| {
        sides().any(|t| mint(t) == Some(m) && sender(x, t) == Some(owner))
    };
    let b = sides()
        .filter(|t| mint(t) == Some(first_mint))
        .filter_map(|t| receiver(x, t))
        .find(|&r| r != a);
    let swapper_is_a = match b {
        Some(b) if gets(a, other_mint) && sends(b, other_mint) => {
            let (a_else, b_else) = (
                elsewhere(x, program, sides(), a, first_mint),
                elsewhere(x, program, sides(), b, other_mint),
            );
            let signed = |o: Address| {
                x.tx.keys
                    .iter()
                    .take(x.tx.header.signers as usize)
                    .any(|k| *k == o)
            };
            if a_else != b_else {
                a_else
            } else if signed(a) != signed(b) {
                signed(a)
            } else {
                true
            }
        }
        _ => true,
    };
    let (swapper, input_mint, output_mint) = if swapper_is_a {
        (a, first_mint, other_mint)
    } else {
        (b?, other_mint, first_mint)
    };
    let paid = || sides().filter(|t| mint(t) == Some(input_mint) && sender(x, t) == Some(swapper));
    let got =
        || sides().filter(|t| mint(t) == Some(output_mint) && receiver(x, t) == Some(swapper));
    // Lamports are a side only between the swapper and one counterparty:
    // the owner that took what it paid is one that paid what it got. A fee
    // paid in lamports to one owner beside tokens paid out by another (a
    // claim) is no swap.
    if with_lamports
        && !paid()
            .filter_map(|t| receiver(x, t))
            .any(|r| got().any(|t| sender(x, t) == Some(r)))
    {
        return None;
    }
    let input = paid().try_fold(0u64, |a, t| a.checked_add(t.atoms))?;
    let output = got().try_fold(0u64, |a, t| a.checked_add(delivered(t)))?;
    if input == 0 || output == 0 {
        return None;
    }
    let decimals = |t: Option<&Transfer>, m: Address| {
        if m == NATIVE_MINT {
            Some(NATIVE_DECIMALS)
        } else {
            t.and_then(|t| t.decimals)
        }
    };
    let (p, g) = (paid().next(), got().next());
    Some(Leg {
        at,
        program,
        pool: None,
        trader: swapper,
        input: Side {
            mint: input_mint,
            atoms: input,
            decimals: decimals(p, input_mint),
            account: p.and_then(|t| t.source).and_then(|k| x.tx.key(k).copied()),
        },
        output: Side {
            mint: output_mint,
            atoms: output,
            decimals: decimals(g, output_mint),
            account: g
                .and_then(|t| t.destination)
                .and_then(|k| x.tx.key(k).copied()),
        },
        fees: FeeList::new(),
        reserves_after: None,
        base: None,
    })
}

/// Whether the accounts `owner` moves in `sides` (sending `sends`,
/// receiving the other) move under a call of another program than
/// `program`, or at the top level.
fn elsewhere<'t>(
    x: &In<'_>,
    program: Address,
    sides: impl Iterator<Item = &'t Transfer> + Clone,
    owner: Address,
    sends: Address,
) -> bool {
    let accounts = sides.filter_map(move |t| {
        if mint(t) == Some(sends) && sender(x, t) == Some(owner) {
            t.source
        } else if mint(t) != Some(sends) && receiver(x, t) == Some(owner) {
            t.destination
        } else {
            None
        }
    });
    let other = |t: &Transfer| {
        t.by.and_then(|by| x.walk.index(by))
            .and_then(|i| x.tx.calls.get(i as usize))
            .and_then(|c| x.tx.key(c.program))
            != Some(&program)
    };
    accounts.into_iter().any(|k| {
        x.transfers
            .iter()
            .any(|t| other(t) && (t.source == Some(k) || t.destination == Some(k)))
    })
}

/// The System program's instructions that make an account a program's,
/// by their first four bytes.
const CREATE_ACCOUNT: u32 = 0;
const ASSIGN: u32 = 1;
const CREATE_ACCOUNT_WITH_SEED: u32 = 3;
const ALLOCATE: u32 = 8;
const ALLOCATE_WITH_SEED: u32 = 9;
const ASSIGN_WITH_SEED: u32 = 10;

/// **The keys the System program made a program's account** in the
/// transaction: created with space or a program owner, allocated space,
/// assigned to a program. One whose bytes do not read is counted as made:
/// the program would have refused it, and the transaction succeeded.
pub(crate) fn made(x: &In<'_>, out: &mut Vec<u8>) {
    let word = |d: &[u8], at: usize| {
        d.get(at..at.checked_add(8)?)
            .and_then(|b| b.try_into().ok())
            .map(u64::from_le_bytes)
    };
    let space = |d: &[u8], at: usize| word(d, at).is_none_or(|s| s > 0);
    let owner = |d: &[u8], at: usize| {
        d.get(at..at.saturating_add(32))
            .filter(|o| o.len() == 32)
            .is_none_or(|o| o != SYSTEM_PROGRAM.as_ref())
    };
    // Past a seed: its length as a `u64` at 36, then its bytes.
    let past_seed = |d: &[u8]| {
        word(d, 36)
            .and_then(|n| usize::try_from(n).ok())
            .and_then(|n| n.checked_add(44))
    };
    for call in x.tx.calls {
        if x.tx.key(call.program) != Some(&SYSTEM_PROGRAM) {
            continue;
        }
        let (d, a) = (call.data, call.accounts);
        let Some(tag) = d
            .get(..4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        else {
            continue;
        };
        let (account, makes) = match tag {
            CREATE_ACCOUNT => (a.get(1), space(d, 12) || owner(d, 20)),
            ASSIGN => (a.first(), owner(d, 4)),
            ALLOCATE => (a.first(), space(d, 4)),
            CREATE_ACCOUNT_WITH_SEED => (
                a.get(1),
                past_seed(d).is_none_or(|at| space(d, at + 8) || owner(d, at + 16)),
            ),
            ALLOCATE_WITH_SEED => (
                a.first(),
                past_seed(d).is_none_or(|at| space(d, at) || owner(d, at + 8)),
            ),
            ASSIGN_WITH_SEED => (a.first(), past_seed(d).is_none_or(|at| owner(d, at))),
            _ => continue,
        };
        if let (Some(&k), true) = (account, makes) {
            if !out.contains(&k) {
                out.push(k);
            }
        }
    }
}

/// Whether `key` is no wallet to the registry: a program a decoder reads,
/// an account a decoder says never trades, or a pool a record names.
fn not_a_wallet(x: &In<'_>, legs: &[TradeLeg], key: &Address) -> bool {
    x.decoders.reads(key)
        || x.decoders.never_trades(key)
        || legs.iter().any(|l| l.leg.pool.as_ref() == Some(key))
        || x.records.liquidities().iter().any(|l| l.pool == *key)
}

/// Whether `to` is a wallet a move of lamports funded: it held none
/// before and holds some after, it is no token account and no account the
/// System program made, and it is no program or pool to the registry.
fn funded(x: &In<'_>, legs: &[TradeLeg], made: &[u8], to: u8) -> bool {
    let Some(l) = x.tx.lamports else {
        return false;
    };
    let (before, after) = (l.before.get(to as usize), l.after.get(to as usize));
    let fresh = before == Some(&0) && after.is_some_and(|&a| a > 0);
    let token_account = crate::transfer::balance(x.tx, x.of, to).is_some_and(|b| b.after.is_some());
    fresh
        && !token_account
        && !made.contains(&to)
        && x.tx.key(to).is_some_and(|k| !not_a_wallet(x, legs, k))
}

/// **The funding candidates**: transfers, by their places.
pub(crate) fn funding(x: &In<'_>, legs: &[TradeLeg], made: &[u8], out: &mut Vec<u32>) {
    for (i, t) in x.transfers.iter().enumerate() {
        let Some(to) = t.destination.filter(|_| t.kind == Move::Lamports) else {
            continue;
        };
        if funded(x, legs, made, to) {
            out.push(i as u32);
        }
    }
}

/// **The funding candidates no transfer made**: accounts emptied into an
/// account [`funding`] would take from a transfer, by their places.
pub(crate) fn funding_emptied(x: &In<'_>, legs: &[TradeLeg], made: &[u8], out: &mut Vec<u32>) {
    for (i, e) in x.emptied.iter().enumerate() {
        if funded(x, legs, made, e.recipient) {
            out.push(i as u32);
        }
    }
}

/// **The holder edges**: transfers, by their places; none where the
/// transaction made a leg or moved liquidity.
pub(crate) fn edges(x: &In<'_>, legs: &[TradeLeg], made: &[u8], out: &mut Vec<u32>) {
    if !legs.is_empty() || !x.records.liquidities().is_empty() {
        return;
    }
    let made_by = |owner: &Address| made.iter().any(|&k| x.tx.key(k) == Some(owner));
    for (i, t) in x.transfers.iter().enumerate() {
        let (Some(from), Some(to)) = (t.source_owner, t.destination_owner) else {
            continue;
        };
        if from != to
            && [from, to]
                .iter()
                .all(|o| !not_a_wallet(x, legs, o) && !made_by(o))
        {
            out.push(i as u32);
        }
    }
}
