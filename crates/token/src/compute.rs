//! **What a token program burns to move tokens**, by the mint moved.
//!
//! A venue's program hands every transfer of a swap to the token program
//! of the mint, and what that program burns is part of what the swap
//! burns. Under SPL Token it is one number, and seven units more for
//! wrapped SOL. Under Token-2022 the program looks through the mint's
//! extensions, and through those of the two token accounts, one entry at
//! a time, so a transfer burns by what the mint carries and by where
//! each extension is among its bytes: a module reads it off the mint
//! with [`transfer_units`], and declares it in its leg's number for each
//! transfer its swap makes.
//!
//! A venue's own program may look through a mint too, for the transfer
//! fee it must price: [`fee_look`] says how far such a look goes. And
//! the runtime charges a program for the bytes of every account it hands
//! to a program it calls ([`handed_units`]): a long mint costs each
//! transfer a little more.
//!
//! The numbers are measured on the two programs as the chain runs them,
//! and the proofs of this repository hold each transfer of each swap
//! they run to them.

use dad_venue::Address;

use crate::account::TOKEN_ACCOUNT_LEN;
use crate::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT, WRAPPED_SOL_MINT_2022};
use crate::mint::{extensions, transfer_fee_config, MintError, MINT_LEN};

/// **A transfer under SPL Token.**
pub const TOKEN_TRANSFER_UNITS: u32 = 105;

/// What a transfer of wrapped SOL burns more, under SPL Token: its
/// accounts hold the lamports they stand for, and those move with the
/// amount.
pub const TOKEN_NATIVE_UNITS: u32 = 7;

/// **A transfer under Token-2022 of a mint with no extension**, between
/// two accounts as the associated-token program makes them.
pub const TOKEN_2022_TRANSFER_UNITS: u32 = 2_031;

/// What a transfer of wrapped SOL burns more, under Token-2022.
pub const TOKEN_2022_NATIVE_UNITS: u32 = 56;

/// A transfer under Token-2022 of a mint whose account says it has
/// extensions and ends there, with none.
const NO_ENTRY_UNITS: u32 = 2_537;

/// A transfer under Token-2022 of a mint with bytes where its
/// extensions are, before any of them is looked at.
const EXTENDED_UNITS: u32 = 2_545;

/// What one entry costs the program each time it looks past it: an
/// extension of the mint, or one of an account.
const ENTRY_UNITS: u32 = 54;

/// What a look that finds nothing costs more where bytes follow the
/// mint's last extension: four or more are read as one more entry, an
/// empty one, which ends the look; fewer cannot hold an entry, and end
/// it sooner.
const TRAILING_ENTRY_UNITS: u32 = 39;
const TRAILING_BYTES_UNITS: u32 = 25;

/// What the program does once it has found each of the four extensions
/// it looks for: the fee it computes at the clock's epoch, where neither
/// of the mint's two schedules takes any; the pause it reads; the
/// delegate it reads, and compares with who signed where the mint names
/// one; the program of a hook it reads.
const FEE_UNITS: u32 = 206;
const PAUSE_UNITS: u32 = 14;
const DELEGATE_UNITS: u32 = 19;
const DELEGATE_NAMED_UNITS: u32 = 7;
const HOOK_UNITS: u32 = 19;

/// What the fee costs the program at the most where a schedule of the
/// mint takes one: its arithmetic at the largest amounts, and the
/// account the fee is withheld on found and written.
const FEE_CHARGED_UNITS: u32 = 592;

/// The extensions of a mint the program looks for at every transfer, by
/// the number it gives each: the transfer fee, the pause, the permanent
/// delegate and the transfer hook.
const FEE: u16 = 1;
const PAUSABLE: u16 = 26;
const PERMANENT_DELEGATE: u16 = 12;
const TRANSFER_HOOK: u16 = 14;
/// A mint whose tokens do not move: it obliges an entry on its accounts
/// as the fee, the pause and the hook do.
const NON_TRANSFERABLE: u16 = 9;

/// **What the runtime charges a program that hands an account of `len`
/// bytes to a program it calls**: one unit for every 250 bytes, whole.
/// A venue's program hands the mint to the token program at each
/// transfer of it.
pub const fn handed_units(len: usize) -> u32 {
    let units = len / 250;
    if units > u32::MAX as usize {
        u32::MAX
    } else {
        units as u32
    }
}

/// What a mint's extensions are to a program that looks through them:
/// how many, where each of the four a transfer looks for stands, and
/// what follows the last.
struct Entries {
    count: u32,
    /// Where each stands, counted from one; 0 where the mint has none.
    fee: u32,
    pause: u32,
    delegate: u32,
    hook: u32,
    does_not_move: bool,
    /// Whether the permanent delegate is somebody: an extension written
    /// with no key in it names nobody.
    delegate_named: bool,
    /// The bytes after the last extension.
    trailing: usize,
}

impl Entries {
    /// The extensions of a Token-2022 mint longer than [`MINT_LEN`].
    fn of(mint: &[u8]) -> Result<Entries, MintError> {
        let mut entries = Entries {
            count: 0,
            fee: 0,
            pause: 0,
            delegate: 0,
            hook: 0,
            does_not_move: false,
            delegate_named: false,
            trailing: 0,
        };
        // What the entries take of the bytes after the mint's own.
        let mut written = 0usize;
        for entry in extensions(mint)? {
            let (kind, value) = entry?;
            entries.count = entries.count.saturating_add(1);
            written = written.saturating_add(4 + value.len());
            let met = match kind {
                FEE => &mut entries.fee,
                PAUSABLE => &mut entries.pause,
                PERMANENT_DELEGATE => &mut entries.delegate,
                TRANSFER_HOOK => &mut entries.hook,
                NON_TRANSFERABLE => {
                    entries.does_not_move = true;
                    continue;
                }
                _ => continue,
            };
            // A program stops at the first of a type.
            if *met == 0 {
                *met = entries.count;
                if kind == PERMANENT_DELEGATE {
                    entries.delegate_named = value.iter().take(32).any(|byte| *byte != 0);
                }
            }
        }
        // The length of a token account, which every account with
        // extensions starts with, and the byte that says what it is;
        // then the entries.
        entries.trailing = mint
            .len()
            .saturating_sub(TOKEN_ACCOUNT_LEN + 1)
            .saturating_sub(written);
        Ok(entries)
    }

    /// The entries a look for an extension that stands at `met` goes
    /// past, its own among them: all of them where the mint has none.
    const fn looked(&self, met: u32) -> u32 {
        if met == 0 {
            self.count
        } else {
            met
        }
    }
}

/// **What a call of Token-2022 burns more to move tokens to a wallet's
/// account that its owner left at its costliest** ([`own_units`]). The
/// owner of a token account can leave it, with the token program's own
/// instructions, in states that make every transfer from or to it burn
/// more than its mint's number: room made for every extension an account
/// can take (`Reallocate`, which takes an associated account to 572
/// bytes and leaves the room empty), the guard against a program's call
/// and a memo wanted on what it receives switched on, in either order,
/// and off again, itself approved as its account's delegate, for all it
/// holds or for exactly what a swap takes ([`OWN_CLEARED_UNITS`]), and
/// itself made its account's close authority (`SetAuthority`). A
/// transfer still runs, and the program looks the account's extensions
/// up one at a time and passes them. A module reads none of the wallets'
/// accounts, so a leg that counts them counts the costliest state there
/// is, for each transfer its swap makes from or to a wallet's account.
///
/// Measured call by call in the swaps of one module's program, at states
/// that set its own numbers, the accounts left in every order, as their
/// owner's delegate for nothing, for all or for exactly what the swap
/// takes, with room or not, their owner their close authority or not
/// (`conformance/tests/pumpswap.rs`): the account the call pays into,
/// the guard first, costs it 230 units more, the memo first 176, and the
/// room 39 more, its delegate nothing; the account it takes from, the
/// memo first, 248, the guard first 194, the delegate 39 more and the
/// room 39 more, and the call that clears the delegate 8 more again; the
/// close authority nothing, in every state (a venue's program that reads
/// the account burns more for it, [`OWN_READ_UNITS`]). The most, 269 and
/// 326, are these numbers, the clearing apart. And on every call the
/// swaps of every module of this repository make, on every recorded pool
/// and every recorded mint, at the costliest
/// (`conformance/tests/compute.rs`): none more, the call that clears no
/// more than its 8 more.
pub const OWN_TO_UNITS: u32 = 269;
/// The same from such an account ([`OWN_TO_UNITS`]).
pub const OWN_FROM_UNITS: u32 = 326;

/// **What each extension of the mint that lets its accounts take a
/// confidential state or confidential fees adds**, under Token-2022, to
/// a call from or to a wallet's account ([`own_units`]): the owner can
/// set that state up in its account, an entry the program passes too.
/// One more entry is passed at most twice in a call, 54 units each; two
/// such entries, the guard and the memo, cost a call 248 units at most
/// on an account of no room.
pub const OWN_EXTENSION_UNITS: u32 = 125;

/// **What a call of SPL Token burns more to move tokens from a wallet's
/// account whose owner is its delegate**: no more than this in every
/// swap of every module measured (`conformance/tests/compute.rs`), and
/// the call that clears the delegate [`TOKEN_OWN_CLEARED_UNITS`] more
/// again. A transfer to such an account burns nothing more, and an
/// account of that program can be given nothing else but a close
/// authority, held within these numbers on every call of every module's
/// swaps (`conformance/tests/compute.rs`).
pub const TOKEN_OWN_FROM_UNITS: u32 = 6;

/// **What a venue's program burns more for each wallet's account it
/// reads, left at its costliest**, beside the calls of the token program
/// ([`OWN_TO_UNITS`]): its own reading of the longer account and of the
/// close authority its owner set there, and its handing to the programs
/// it calls. Measured on the swaps of every module of this repository on
/// every recorded pool, both accounts at their costliest: up to 58 units
/// for the two; two modules whose programs look through the account they
/// pay into for the memo it wants burn more, up to 227 and 165, and
/// count no wallet's account by this number
/// (`conformance/tests/compute.rs`, whose page names them).
///
/// It bounds the two accounts of a swap together, as a leg counts both.
/// One account alone at its costliest, the other as made, costs some
/// programs more than this, up to 43; a leg that counts one account by
/// it is held to what that account costs by the same proof, and the
/// only such legs, Pump.fun's on a curve quoted in SOL, burn 15 at the
/// most there.
pub const OWN_READ_UNITS: u32 = 29;

/// **What the call that clears a wallet's delegate burns more, once for
/// each account a swap takes from** ([`cleared_units`]). An owner can
/// approve itself its account's delegate for exactly what a swap takes
/// from it: each transfer it signs spends of the allowance, and the last
/// one spends it to nothing and clears the delegate, which under
/// Token-2022 costs that call this much more than [`OWN_FROM_UNITS`],
/// and under SPL Token [`TOKEN_OWN_CLEARED_UNITS`] more than
/// [`TOKEN_OWN_FROM_UNITS`]. One call a swap clears it, the last from the
/// account, however many it makes: a module adds this once for the
/// account, not on each transfer. Measured in the swaps of one module's
/// program, in every other state of the account (334, 295, 280 and 241
/// units, each 8 over its state's, `conformance/tests/pumpswap.rs`), and
/// on every call of every module's swaps that clears it, 8 and 1 over
/// the call's number at the most (`conformance/tests/compute.rs`).
pub const OWN_CLEARED_UNITS: u32 = 8;
/// The same under SPL Token ([`OWN_CLEARED_UNITS`]).
pub const TOKEN_OWN_CLEARED_UNITS: u32 = 1;

/// **What a swap's transfers from a wallet's account under
/// `token_program` burn more, once**, for the delegate the last of them
/// can clear ([`OWN_CLEARED_UNITS`]).
pub fn cleared_units(token_program: &Address) -> u32 {
    if *token_program == TOKEN_PROGRAM {
        TOKEN_OWN_CLEARED_UNITS
    } else {
        OWN_CLEARED_UNITS
    }
}

/// **What a transfer of `mint`, a mint of `token_program`, from a
/// wallet's account (`from`) or to one burns more in the token program**,
/// for what the account's owner can leave it in: under Token-2022
/// [`OWN_FROM_UNITS`] or [`OWN_TO_UNITS`], and [`OWN_EXTENSION_UNITS`]
/// for each extension of the mint that lets its accounts take a
/// confidential state or confidential fees ([`own_extensions`]); under
/// SPL Token, from the account, [`TOKEN_OWN_FROM_UNITS`]. A module adds
/// [`cleared_units`] once for each wallet's account a swap takes from,
/// and [`OWN_READ_UNITS`] for each wallet's account its program reads.
pub fn own_units(mint: &[u8], token_program: &Address, from: bool) -> Result<u32, MintError> {
    if *token_program == TOKEN_PROGRAM {
        extensions(mint)?;
        return Ok(if from { TOKEN_OWN_FROM_UNITS } else { 0 });
    }
    let confidential = own_extensions(mint, token_program)?.saturating_sub(ANY_ACCOUNTS_OWN);
    let call = if from { OWN_FROM_UNITS } else { OWN_TO_UNITS };
    Ok(call.saturating_add(confidential.saturating_mul(OWN_EXTENSION_UNITS)))
}

/// **The extensions an owner can give its own token account of `mint`**,
/// a mint of `token_program`, at the most: none under SPL Token, which
/// reads none; under Token-2022 the two any account can take, the guard
/// against a program's call and a memo wanted on what it receives, and
/// one more for each of the mint's extensions that lets its accounts take
/// a confidential state or confidential fees.
pub fn own_extensions(mint: &[u8], token_program: &Address) -> Result<u32, MintError> {
    if *token_program == TOKEN_PROGRAM {
        extensions(mint)?;
        return Ok(0);
    }
    if *token_program != TOKEN_2022_PROGRAM {
        return Err(MintError::NotAMint);
    }
    let mut own = ANY_ACCOUNTS_OWN;
    for entry in extensions(mint)? {
        let (kind, _) = entry?;
        if kind == CONFIDENTIAL_TRANSFER_MINT || kind == CONFIDENTIAL_TRANSFER_FEE_CONFIG {
            own += 1;
        }
    }
    Ok(own)
}

/// The extensions any token account under Token-2022 can be given by its
/// owner: the guard against a program's call and a memo wanted.
const ANY_ACCOUNTS_OWN: u32 = 2;
/// A mint's extensions that let its accounts take a confidential state
/// and confidential fees.
const CONFIDENTIAL_TRANSFER_MINT: u16 = 4;
const CONFIDENTIAL_TRANSFER_FEE_CONFIG: u16 = 16;

/// How far a look for the transfer fee goes among a mint's extensions
/// ([`fee_look`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeeLook {
    /// The entries the look goes past: to the fee's, its own among
    /// them, or every one where the mint has no fee.
    pub entries: u32,
    /// Whether the mint carries the fee.
    pub found: bool,
    /// Whether the look ran into bytes written after the last
    /// extension: one that found the fee never does.
    pub past_the_last: bool,
}

/// **How far a program goes that looks for the transfer fee among the
/// extensions of `mint`**, a mint of `token_program`: a venue's program
/// that prices a fee looks once at each swap, and what it burns goes by
/// this. Under SPL Token, and for a mint with no extension, there is
/// nothing to look through.
pub fn fee_look(mint: &[u8], token_program: &Address) -> Result<FeeLook, MintError> {
    const NOTHING: FeeLook = FeeLook {
        entries: 0,
        found: false,
        past_the_last: false,
    };
    if *token_program == TOKEN_PROGRAM {
        // No mint of SPL Token has a fee to look for.
        extensions(mint)?;
        return Ok(NOTHING);
    }
    if *token_program != TOKEN_2022_PROGRAM {
        return Err(MintError::NotAMint);
    }
    if mint.len() == MINT_LEN {
        extensions(mint)?;
        return Ok(NOTHING);
    }
    let entries = Entries::of(mint)?;
    Ok(FeeLook {
        entries: entries.looked(entries.fee),
        found: entries.fee != 0,
        past_the_last: entries.fee == 0 && entries.trailing != 0,
    })
}

/// **What a transfer of the mint at `address` burns in `token_program`**,
/// called by a venue's program with the mint named (`transfer_checked`),
/// between two token accounts as the associated-token program makes
/// them for the mint. `mint` is the mint's bytes.
///
/// - Under SPL Token: [`TOKEN_TRANSFER_UNITS`], and
///   [`TOKEN_NATIVE_UNITS`] more for wrapped SOL.
/// - Under Token-2022, a mint with no extension:
///   [`TOKEN_2022_TRANSFER_UNITS`], and [`TOKEN_2022_NATIVE_UNITS`] more
///   for that program's wrapped SOL.
/// - Under Token-2022, a mint with extensions: the program looks for
///   four of them, the transfer fee, the pause, the permanent delegate
///   and the transfer hook, each from the mint's first extension to the
///   one it wants, or to the last where the mint has none; and it looks
///   twice through the entries of each of the two accounts, which carry
///   one for each of the mint's extensions that obliges one. Every entry
///   it looks past is 54 units. What it finds, it acts on: a delegate
///   that is somebody is compared with who signed.
///
/// The number is what the program burns, to the unit, for a mint whose
/// two fee schedules take nothing, or that has no fee. Where a schedule
/// takes a fee it is the most the program burns: which of the two is in
/// force, and what the amount is, move it by some hundreds of units
/// under that.
///
/// It is the number of a transfer between accounts that carry what the
/// mint obliges and nothing more. An account its owner gave extensions
/// of its own, switched off, burns more, each number for one extension
/// on one transfer: the guard against a program's call 140 units on the
/// sender's and 108 on the receiver's, a memo wanted 122 on the
/// receiver's and 108 on the sender's, the two on one account up to 248;
/// a transfer whose owner signs as its own delegate 39 more, 6 under
/// SPL Token. In a swap, room made in the account for every extension
/// costs a call 39 more again, and at its costliest an account costs a
/// call 269 units more where it receives and 326 where it sends
/// ([`OWN_TO_UNITS`]). A swap makes several transfers
/// from or to a wallet's accounts, and a module that declares them
/// counts these apart, for each such transfer ([`own_units`]). And the
/// number does not count what the program of a transfer hook burns,
/// which a transfer of such a mint calls.
///
/// An error is the mint's: bytes that are not a mint of the program.
pub fn transfer_units(
    address: &Address,
    mint: &[u8],
    token_program: &Address,
) -> Result<u32, MintError> {
    if *token_program == TOKEN_PROGRAM {
        // One number whatever the mint's bytes: the program reads no
        // extension, and moves no mint that is longer than its own.
        extensions(mint)?;
        let native = *address == WRAPPED_SOL_MINT;
        return Ok(TOKEN_TRANSFER_UNITS + if native { TOKEN_NATIVE_UNITS } else { 0 });
    }
    if *token_program != TOKEN_2022_PROGRAM {
        return Err(MintError::NotAMint);
    }
    let native = if *address == WRAPPED_SOL_MINT_2022 {
        TOKEN_2022_NATIVE_UNITS
    } else {
        0
    };
    if mint.len() == MINT_LEN {
        extensions(mint)?;
        return Ok(TOKEN_2022_TRANSFER_UNITS + native);
    }
    let entries = Entries::of(mint)?;
    let four = [entries.fee, entries.pause, entries.delegate, entries.hook];
    let missed = four.iter().filter(|met| **met == 0).count() as u32;
    // A look that finds nothing ends on what follows the last entry.
    let past_the_last = missed
        * match entries.trailing {
            0 => 0,
            1..=3 => TRAILING_BYTES_UNITS,
            _ => TRAILING_ENTRY_UNITS,
        };
    // Room for extensions and not a byte in it: the program has nothing
    // to look through.
    if entries.count == 0 && entries.trailing == 0 {
        return Ok(NO_ENTRY_UNITS + native);
    }
    // The entries each account carries beyond the one every associated
    // account has: one for each extension of the mint that obliges one.
    let obliged = [
        entries.fee != 0,
        entries.pause != 0,
        entries.hook != 0,
        entries.does_not_move,
    ]
    .iter()
    .filter(|carried| **carried)
    .count() as u32;
    let looked_past = four
        .iter()
        .map(|met| entries.looked(*met))
        .fold(4 * obliged, u32::saturating_add);
    // The fee, where the mint has one: a schedule that takes nothing is
    // answered at once, and one that takes any is computed, and the
    // account it is withheld on looked for among those the mint
    // obliges.
    let fee = match transfer_fee_config(mint)? {
        None => 0,
        Some(config)
            if config.older.transfer_fee_basis_points == 0
                && config.newer.transfer_fee_basis_points == 0 =>
        {
            FEE_UNITS
        }
        Some(_) => FEE_CHARGED_UNITS + ENTRY_UNITS * obliged.saturating_sub(1),
    };
    let delegate = DELEGATE_UNITS
        + if entries.delegate_named {
            DELEGATE_NAMED_UNITS
        } else {
            0
        };
    let found = [
        (entries.pause, PAUSE_UNITS),
        (entries.delegate, delegate),
        (entries.hook, HOOK_UNITS),
    ]
    .iter()
    .filter(|(met, _)| *met != 0)
    .map(|(_, units)| *units)
    .sum::<u32>();
    Ok(EXTENDED_UNITS
        .saturating_add(ENTRY_UNITS.saturating_mul(looked_past))
        .saturating_add(past_the_last)
        .saturating_add(fee)
        .saturating_add(found)
        .saturating_add(native))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mint without extensions: initialized, six decimals.
    fn plain_mint() -> Vec<u8> {
        let mut d = vec![0u8; MINT_LEN];
        d[44] = 6;
        d[45] = 1;
        d
    }

    /// A Token-2022 mint with these extensions, each of a type and with
    /// a value, in this order.
    fn mint_of(extensions: &[(u16, Vec<u8>)]) -> Vec<u8> {
        let mut d = plain_mint();
        d.resize(166, 0);
        d[165] = 1;
        for (kind, value) in extensions {
            d.extend_from_slice(&kind.to_le_bytes());
            d.extend_from_slice(&(value.len() as u16).to_le_bytes());
            d.extend_from_slice(value);
        }
        d
    }

    /// The same, each extension of a length and written with ones.
    fn mint_with(extensions: &[(u16, usize)]) -> Vec<u8> {
        let written: Vec<_> = extensions
            .iter()
            .map(|(kind, len)| (*kind, vec![1u8; *len]))
            .collect();
        mint_of(&written)
    }

    /// The value of a transfer fee with these two schedules, each an
    /// epoch, a maximum and a rate.
    fn fee(older: (u64, u64, u16), newer: (u64, u64, u16)) -> (u16, Vec<u8>) {
        let mut v = vec![0u8; 72];
        for (epoch, maximum_fee, bps) in [older, newer] {
            v.extend_from_slice(&epoch.to_le_bytes());
            v.extend_from_slice(&maximum_fee.to_le_bytes());
            v.extend_from_slice(&bps.to_le_bytes());
        }
        (FEE, v)
    }

    const NO_FEE: (u64, u64, u16) = (0, 0, 0);
    const ANY: Address = Address::new_from_array([7; 32]);

    fn units_of(mint: &[u8]) -> u32 {
        transfer_units(&ANY, mint, &TOKEN_2022_PROGRAM).unwrap()
    }

    fn units(extensions: &[(u16, usize)]) -> u32 {
        units_of(&mint_with(extensions))
    }

    /// Extensions the program does not look for and that oblige nothing:
    /// a close authority, a metadata pointer, metadata, a scaled amount.
    const OTHERS: [(u16, usize); 4] = [(3, 32), (18, 64), (19, 120), (25, 56)];

    /// One number under SPL Token, one for a mint with no extension
    /// under Token-2022, each with what wrapped SOL burns more under its
    /// own program, and no number for bytes that are not a mint of the
    /// program asked.
    #[test]
    fn a_mint_with_no_extension_burns_its_programs_number() {
        let plain = plain_mint();
        assert_eq!(transfer_units(&ANY, &plain, &TOKEN_PROGRAM), Ok(105));
        assert_eq!(
            transfer_units(&WRAPPED_SOL_MINT, &plain, &TOKEN_PROGRAM),
            Ok(112)
        );
        assert_eq!(transfer_units(&ANY, &plain, &TOKEN_2022_PROGRAM), Ok(2_031));
        assert_eq!(
            transfer_units(&WRAPPED_SOL_MINT_2022, &plain, &TOKEN_2022_PROGRAM),
            Ok(2_087)
        );
        // Each program's wrapped SOL is another mint to the other.
        assert_eq!(
            transfer_units(&WRAPPED_SOL_MINT_2022, &plain, &TOKEN_PROGRAM),
            Ok(105)
        );
        assert_eq!(
            transfer_units(&WRAPPED_SOL_MINT, &plain, &TOKEN_2022_PROGRAM),
            Ok(2_031)
        );
        // SPL Token reads no extension: its number is the same for
        // bytes that carry some, which it does not move. No program
        // that is neither has a mint; bytes that are not a mint are
        // none's.
        assert_eq!(
            transfer_units(&ANY, &mint_with(&OTHERS), &TOKEN_PROGRAM),
            Ok(105)
        );
        assert_eq!(
            transfer_units(&ANY, &plain, &Address::new_from_array([9; 32])),
            Err(MintError::NotAMint)
        );
        let mut not_initialized = plain_mint();
        not_initialized[45] = 0;
        for program in [TOKEN_PROGRAM, TOKEN_2022_PROGRAM] {
            assert_eq!(
                transfer_units(&ANY, &not_initialized, &program),
                Err(MintError::NotAMint)
            );
            assert_eq!(
                fee_look(&not_initialized, &program),
                Err(MintError::NotAMint)
            );
        }
        // An extension that says it is longer than the account.
        let mut cut = mint_with(&OTHERS);
        cut.truncate(cut.len() - 1);
        assert_eq!(
            transfer_units(&ANY, &cut, &TOKEN_2022_PROGRAM),
            Err(MintError::Truncated)
        );
        assert_eq!(
            fee_look(&cut, &TOKEN_2022_PROGRAM),
            Err(MintError::Truncated)
        );
    }

    /// The program looks four times through a mint that carries none of
    /// the four: 216 units an extension.
    #[test]
    fn every_extension_is_looked_past_four_times_where_none_is_looked_for() {
        // The byte that says the account has extensions, and none.
        assert_eq!(units(&[]), 2_537);
        for n in 1..=OTHERS.len() {
            assert_eq!(units(&OTHERS[..n]), 2_545 + 216 * n as u32, "{n}");
        }
        // What an extension holds does not count, only that it is one.
        assert_eq!(units(&[(19, 5_000)]), units(&[(19, 40)]));
        // The program's wrapped SOL has no extension; what its accounts
        // burn more is counted whatever its bytes are.
        assert_eq!(
            transfer_units(
                &WRAPPED_SOL_MINT_2022,
                &mint_with(&OTHERS),
                &TOKEN_2022_PROGRAM
            ),
            Ok(units(&OTHERS) + 56)
        );
    }

    /// Each of the four is looked for as far as it is, and no further:
    /// first among five it is four times 54 units less than last.
    #[test]
    fn an_extension_the_program_looks_for_ends_its_look_where_it_is() {
        let delegate = (PERMANENT_DELEGATE, 32);
        // One entry, looked at four times, and what the program does
        // with a delegate that is somebody: it reads it, and compares
        // it with who signed.
        assert_eq!(units(&[delegate]), 2_545 + 4 * 54 + 26);
        // Written with no key, the extension names nobody, and there is
        // nothing to compare.
        let nobody = mint_of(&[(PERMANENT_DELEGATE, vec![0; 32])]);
        assert_eq!(units_of(&nobody), 2_545 + 4 * 54 + 19);
        let among = |at: usize| {
            let mut list = OTHERS.to_vec();
            list.insert(at, delegate);
            units(&list)
        };
        // Five entries: three looks go to the fifth, the delegate's to
        // where it is.
        assert_eq!(among(0), 2_545 + 54 * (3 * 5 + 1) + 26);
        assert_eq!(among(2), 2_545 + 54 * (3 * 5 + 3) + 26);
        assert_eq!(among(4), 2_545 + 54 * (3 * 5 + 5) + 26);
        // The first of a type is the one found.
        let mut twice = OTHERS.to_vec();
        twice.insert(1, delegate);
        twice.push(delegate);
        assert_eq!(units(&twice), 2_545 + 54 * (3 * 6 + 2) + 26);
    }

    /// The fee, the pause and the hook oblige an entry on every account
    /// of the mint, which the program looks past twice on each of the
    /// two: 216 units more. The delegate obliges none.
    #[test]
    fn an_extension_that_obliges_the_accounts_is_looked_past_on_both() {
        let no_fee = fee(NO_FEE, NO_FEE);
        assert_eq!(
            units_of(&mint_of(std::slice::from_ref(&no_fee))),
            2_545 + 54 * 4 + 54 * 4 + 206
        );
        assert_eq!(units(&[(PAUSABLE, 33)]), 2_545 + 54 * 4 + 54 * 4 + 14);
        assert_eq!(units(&[(TRANSFER_HOOK, 64)]), 2_545 + 54 * 4 + 54 * 4 + 19);
        assert_eq!(units(&[(PERMANENT_DELEGATE, 32)]), 2_545 + 54 * 4 + 26);
        // A mint that does not move obliges one too, and it is none of
        // the four.
        assert_eq!(units(&[(NON_TRANSFERABLE, 0)]), 2_545 + 54 * 4 + 54 * 4);
        // The four together, first: looks of one, two, three and four
        // entries, three entries more on each account.
        let four = [
            no_fee,
            (PAUSABLE, vec![0; 33]),
            (PERMANENT_DELEGATE, vec![1; 32]),
            (TRANSFER_HOOK, vec![0; 64]),
        ];
        let does = 206 + 14 + 26 + 19;
        assert_eq!(units_of(&mint_of(&four)), 2_545 + 54 * (10 + 12) + does);
        // And last of eight: looks of five, six, seven and eight.
        let last: Vec<_> = OTHERS
            .iter()
            .map(|(kind, len)| (*kind, vec![1u8; *len]))
            .chain(four)
            .collect();
        assert_eq!(units_of(&mint_of(&last)), 2_545 + 54 * (26 + 12) + does);
    }

    /// A fee neither schedule of which takes anything is answered at
    /// once. One that takes any, in force or not, is declared at the
    /// most the program burns for it, and at one entry more for each
    /// other extension that obliges the accounts: the account the fee is
    /// withheld on stands after theirs.
    #[test]
    fn a_fee_that_takes_any_is_declared_at_the_most_it_burns() {
        let base = 2_545 + 54 * 4 + 54 * 4;
        let takes = (0, u64::MAX, 100);
        for (older, newer, units) in [
            (NO_FEE, NO_FEE, 206),
            // A maximum alone takes nothing: the rate is what the
            // program asks first.
            ((0, 9, 0), (5, 9, 0), 206),
            (takes, takes, 592),
            (NO_FEE, (900, u64::MAX, 100), 592),
            ((0, 0, 1), NO_FEE, 592),
        ] {
            let mint = mint_of(&[fee(older, newer)]);
            assert_eq!(units_of(&mint), base + units, "{older:?} {newer:?}");
        }
        let with_a_pause = mint_of(&[(PAUSABLE, vec![0; 33]), fee(takes, takes)]);
        assert_eq!(
            units_of(&with_a_pause),
            2_545 + 54 * (2 + 1 + 2 + 2) + 54 * 8 + 592 + 54 + 14
        );
        // A fee of a length the program does not write is no mint's.
        let odd = mint_with(&[(FEE, 107)]);
        assert_eq!(
            transfer_units(&ANY, &odd, &TOKEN_2022_PROGRAM),
            Err(MintError::Malformed)
        );
    }

    /// Bytes after the last extension end each look that found nothing:
    /// 39 units each where they could hold an entry, 25 where they
    /// could not. A look that found its extension never reaches them.
    #[test]
    fn bytes_after_the_last_extension_end_a_look_that_found_nothing() {
        let exact = mint_with(&OTHERS);
        let units = units_of(&exact);
        for (more, each) in [(1usize, 25u32), (3, 25), (4, 39), (8, 39), (5_000, 39)] {
            let mut padded = exact.clone();
            padded.extend(std::iter::repeat_n(0u8, more));
            assert_eq!(units_of(&padded), units + 4 * each, "{more}");
        }
        let found = mint_with(&[(PERMANENT_DELEGATE, 32), (3, 32)]);
        let units = units_of(&found);
        let mut padded = found.clone();
        padded.extend([0u8; 300]);
        assert_eq!(units_of(&padded), units + 3 * 39);
        // No extension, and bytes where one would be.
        for (more, each) in [(1usize, 25u32), (8, 39)] {
            let mut empty = mint_with(&[]);
            empty.extend(std::iter::repeat_n(0u8, more));
            assert_eq!(units_of(&empty), 2_545 + 4 * each, "{more}");
        }
    }

    /// A look for the fee goes to the fee, or through every extension.
    #[test]
    fn a_look_for_the_fee_goes_as_far_as_the_fee_is() {
        let look = |mint: &[u8]| fee_look(mint, &TOKEN_2022_PROGRAM).unwrap();
        let nothing = FeeLook {
            entries: 0,
            found: false,
            past_the_last: false,
        };
        assert_eq!(fee_look(&plain_mint(), &TOKEN_PROGRAM), Ok(nothing));
        assert_eq!(look(&plain_mint()), nothing);
        assert_eq!(look(&mint_with(&[])), nothing);
        assert_eq!(
            look(&mint_with(&OTHERS)),
            FeeLook {
                entries: 4,
                found: false,
                past_the_last: false
            }
        );
        let mut padded = mint_with(&OTHERS);
        padded.extend([0u8; 2]);
        assert_eq!(
            look(&padded),
            FeeLook {
                entries: 4,
                found: false,
                past_the_last: true
            }
        );
        let mut with_a_fee: Vec<(u16, Vec<u8>)> = OTHERS
            .iter()
            .map(|(kind, len)| (*kind, vec![1u8; *len]))
            .collect();
        with_a_fee.insert(2, fee(NO_FEE, NO_FEE));
        let mut mint = mint_of(&with_a_fee);
        mint.extend([0u8; 40]);
        assert_eq!(
            look(&mint),
            FeeLook {
                entries: 3,
                found: true,
                past_the_last: false
            }
        );
        assert_eq!(
            fee_look(&mint_with(&OTHERS), &TOKEN_PROGRAM),
            Ok(FeeLook {
                entries: 0,
                found: false,
                past_the_last: false
            })
        );
        assert_eq!(
            fee_look(&plain_mint(), &Address::new_from_array([9; 32])),
            Err(MintError::NotAMint)
        );
    }

    /// One unit for every 250 bytes handed, whole.
    #[test]
    fn an_account_handed_to_a_program_costs_a_unit_for_250_bytes() {
        for (len, units) in [
            (0usize, 0u32),
            (82, 0),
            (249, 0),
            (250, 1),
            (499, 1),
            (5_412, 21),
        ] {
            assert_eq!(handed_units(len), units, "{len}");
        }
    }

    /// What an owner can give its own account of a mint: nothing under
    /// SPL Token; under Token-2022 the guard and the memo, and one more
    /// for each of the mint's extensions that lets its accounts take a
    /// confidential state or confidential fees, wherever they are among
    /// its extensions. No count for bytes that are not a mint.
    #[test]
    fn an_owner_can_give_its_account_two_extensions_and_one_for_each_confidential_one() {
        let plain = plain_mint();
        assert_eq!(own_extensions(&plain, &TOKEN_PROGRAM), Ok(0));
        assert_eq!(own_extensions(&plain, &TOKEN_2022_PROGRAM), Ok(2));
        for (extensions, own) in [
            (&OTHERS[..], 2u32),
            (&[(4, 65)][..], 3),
            (&[(16, 129)][..], 3),
            (&[(3, 32), (16, 129), (18, 64), (4, 65)][..], 4),
            (&[(17, 64), (5, 295)][..], 2),
        ] {
            assert_eq!(
                own_extensions(&mint_with(extensions), &TOKEN_2022_PROGRAM),
                Ok(own),
                "{extensions:?}"
            );
        }
        assert_eq!(
            own_extensions(&[0u8; 82], &TOKEN_2022_PROGRAM),
            Err(MintError::NotAMint)
        );
        assert_eq!(own_extensions(&plain, &ANY), Err(MintError::NotAMint));
        // What a transfer is counted at for them: from the account, or to
        // it, at its costliest, and one more extension for each
        // confidential one of the mint.
        for (program, from, units) in [
            (TOKEN_PROGRAM, false, 0),
            (TOKEN_PROGRAM, true, TOKEN_OWN_FROM_UNITS),
            (TOKEN_2022_PROGRAM, false, OWN_TO_UNITS),
            (TOKEN_2022_PROGRAM, true, OWN_FROM_UNITS),
        ] {
            assert_eq!(
                own_units(&plain, &program, from),
                Ok(units),
                "{program} {from}"
            );
        }
        assert_eq!(
            own_units(&mint_with(&[(4, 65)]), &TOKEN_2022_PROGRAM, false),
            Ok(OWN_TO_UNITS + OWN_EXTENSION_UNITS)
        );
        assert_eq!(
            own_units(
                &mint_with(&[(3, 32), (16, 129), (18, 64), (4, 65)]),
                &TOKEN_2022_PROGRAM,
                true
            ),
            Ok(OWN_FROM_UNITS + 2 * OWN_EXTENSION_UNITS)
        );
        assert_eq!(
            [
                OWN_TO_UNITS,
                OWN_FROM_UNITS,
                TOKEN_OWN_FROM_UNITS,
                OWN_READ_UNITS
            ],
            [269, 326, 6, 29]
        );
    }
}
