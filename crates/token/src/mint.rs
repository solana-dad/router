//! **A mint's bytes**: the SPL Token layout, and the Token-2022 extensions
//! written after it.
//!
//! Three things a swap needs of a mint are in its extensions: the fee a
//! transfer withholds ([`transfer_fee_config`]), whether a transfer can be
//! made at all right now ([`transfer_guards`]), and how long the token
//! accounts of the mint are ([`token_account_len`]), which is what their
//! rent is charged on. Its [`supply`] and its [`decimals`] are in the
//! layout every mint has.
//!
//! A mint is 82 bytes, under either token program. A Token-2022 mint with
//! extensions is padded with zeros to 165 bytes, then one byte that says it
//! is a mint, then its extensions as type, length and value. Bytes of any
//! other shape are not a mint, as the token program itself reads them, and
//! are answered with [`MintError`]: "no fee" for bytes that cannot be read
//! would be a guess. So is an extension the program could not have written:
//! one of a length its type does not have.

use dad_venue::{Account, Accounts, Address, Refusal};

use crate::account::{MULTISIG_LEN, TOKEN_ACCOUNT_LEN};
use crate::address::{is_token_program, TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use crate::fee::{TransferFee, TransferFeeConfig};

/// The length of a mint without extensions.
pub const MINT_LEN: usize = 82;

/// Where a mint says how many of its atoms exist: after its optional
/// authority.
const SUPPLY_OFFSET: usize = 36;
/// Where a mint says how many decimals its amounts have.
const DECIMALS_OFFSET: usize = 44;
/// Where a mint says it was initialized.
const INITIALIZED_OFFSET: usize = 45;
/// Where the byte that tells a mint from a token account sits in an account
/// with extensions: right after the length of a token account.
const ACCOUNT_TYPE_OFFSET: usize = TOKEN_ACCOUNT_LEN;
const ACCOUNT_TYPE_MINT: u8 = 1;
/// An extension is two bytes of type, two of length, then its value.
const TLV_HEADER_LEN: usize = 4;

/// The extension types this crate reads (`ExtensionType` of Token-2022).
mod ext {
    /// A zero type ends what is written: the rest is padding.
    pub const UNINITIALIZED: u16 = 0;
    pub const TRANSFER_FEE_CONFIG: u16 = 1;
    pub const DEFAULT_ACCOUNT_STATE: u16 = 6;
    pub const NON_TRANSFERABLE: u16 = 9;
    pub const TRANSFER_HOOK: u16 = 14;
    pub const PAUSABLE: u16 = 26;
}

/// Bytes that do not read as a mint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MintError {
    /// Not the length or the type of a mint, or not a token program's.
    NotAMint,
    /// An extension says it is longer than the account.
    Truncated,
    /// An extension the token program could not have written: a length its
    /// type does not have, or a value it does not take.
    Malformed,
}

impl MintError {
    /// The reason, as a module refuses with it.
    pub const fn reason(self) -> &'static str {
        match self {
            MintError::NotAMint => "the account is not a mint",
            MintError::Truncated => "the mint's extensions do not fit its account",
            MintError::Malformed => "an extension of the mint does not read",
        }
    }
}

impl std::fmt::Display for MintError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.reason())
    }
}

impl std::error::Error for MintError {}

impl From<MintError> for Refusal {
    fn from(e: MintError) -> Refusal {
        Refusal::Degenerate(e.reason())
    }
}

/// **The extensions of a mint**, in the order they are written, each as its
/// type and its value. Empty for a mint of [`MINT_LEN`] bytes.
///
/// A mint is what the token program takes for one: initialized; of
/// [`MINT_LEN`] bytes, or with zeros from there to the length of a token
/// account and the byte that says "mint" after them; never of the length
/// of a multisig.
pub fn extensions(mint: &[u8]) -> Result<Extensions<'_>, MintError> {
    if mint.get(INITIALIZED_OFFSET) != Some(&1) {
        return Err(MintError::NotAMint);
    }
    if mint.len() == MINT_LEN {
        return Ok(Extensions { rest: &[] });
    }
    let padded = mint
        .get(MINT_LEN..ACCOUNT_TYPE_OFFSET)
        .is_some_and(|padding| padding.iter().all(|&b| b == 0));
    let says_mint = mint.get(ACCOUNT_TYPE_OFFSET) == Some(&ACCOUNT_TYPE_MINT);
    if !padded || !says_mint || mint.len() == MULTISIG_LEN {
        return Err(MintError::NotAMint);
    }
    Ok(Extensions {
        rest: mint.get(ACCOUNT_TYPE_OFFSET + 1..).unwrap_or(&[]),
    })
}

/// The walk of a mint's extensions ([`extensions`]).
#[derive(Debug, Clone)]
pub struct Extensions<'a> {
    rest: &'a [u8],
}

impl<'a> Iterator for Extensions<'a> {
    type Item = Result<(u16, &'a [u8]), MintError>;

    /// The token program's own rule: fewer than two bytes cannot hold a
    /// type, and are the end; a zero type is the end; a type with no room
    /// for its length, or a value longer than what is left, is malformed.
    fn next(&mut self) -> Option<Self::Item> {
        let kind = u16::from_le_bytes(self.rest.get(..2)?.try_into().ok()?);
        if kind == ext::UNINITIALIZED {
            self.rest = &[];
            return None;
        }
        let entry = self.rest.get(2..TLV_HEADER_LEN).and_then(|len| {
            let len = usize::from(u16::from_le_bytes(len.try_into().ok()?));
            self.rest.get(TLV_HEADER_LEN..)?.split_at_checked(len)
        });
        match entry {
            Some((value, rest)) => {
                self.rest = rest;
                Some(Ok((kind, value)))
            }
            None => {
                self.rest = &[];
                Some(Err(MintError::Truncated))
            }
        }
    }
}

/// The value of the first extension of type `kind`, which is the one the
/// token program reads; every entry is walked, so a mint whose extensions
/// do not fit its account is an error whichever type is asked.
fn first(mint: &[u8], kind: u16) -> Result<Option<&[u8]>, MintError> {
    let mut found = None;
    for entry in extensions(mint)? {
        let (this, value) = entry?;
        if this == kind && found.is_none() {
            found = Some(value);
        }
    }
    Ok(found)
}

/// The value of the first extension of type `kind`, which must be `len`
/// bytes.
fn sized(mint: &[u8], kind: u16, len: usize) -> Result<Option<&[u8]>, MintError> {
    match first(mint, kind)? {
        Some(value) if value.len() == len => Ok(Some(value)),
        Some(_) => Err(MintError::Malformed),
        None => Ok(None),
    }
}

/// The decimals of a mint's amounts, from its bytes.
pub fn decimals(mint: &[u8]) -> Result<u8, MintError> {
    extensions(mint)?;
    mint.get(DECIMALS_OFFSET)
        .copied()
        .ok_or(MintError::NotAMint)
}

/// The supply of a mint, in atoms, from its bytes: what exists of it now,
/// burns taken off.
pub fn supply(mint: &[u8]) -> Result<u64, MintError> {
    extensions(mint)?;
    le_u64(mint, SUPPLY_OFFSET).ok_or(MintError::NotAMint)
}

/// **Whether two accounts' bytes are one mint but for its supply**: both
/// read as a mint, and every byte but the supply's is the same.
pub fn same_but_supply(a: &[u8], b: &[u8]) -> bool {
    let rest = SUPPLY_OFFSET + 8;
    extensions(a).is_ok()
        && a.len() == b.len()
        && a.get(..SUPPLY_OFFSET) == b.get(..SUPPLY_OFFSET)
        && a.get(rest..) == b.get(rest..)
}

/// **What a call of a token program does to a mint's supply**: the place
/// among the call's accounts of the mint it moves, and the atoms it adds
/// (`MintTo`, `MintToChecked`) or takes off (`Burn`, `BurnChecked`),
/// signed. `None` for any other call, and for a program that is not a
/// token program. The four are the only calls of either program that
/// move a supply, and they move nothing else of the mint: the supply after
/// a transaction is the supply before it with each of its calls' amounts.
pub fn supply_moved(program: &Address, data: &[u8]) -> Option<(usize, i128)> {
    if !is_token_program(program) {
        return None;
    }
    let amount = i128::from(le_u64(data, 1)?);
    match data.first()? {
        // MintTo, MintToChecked: the mint, the account credited, the
        // authority.
        7 | 14 => Some((0, amount)),
        // Burn, BurnChecked: the account debited, the mint, the authority.
        8 | 15 => Some((1, -amount)),
        _ => None,
    }
}

/// **`mint` with its supply `supply`**, every other byte as it was; `None`
/// where the bytes are not a mint's.
pub fn with_supply(mint: &[u8], supply: u64) -> Option<Vec<u8>> {
    extensions(mint).ok()?;
    let mut bytes = mint.to_vec();
    bytes
        .get_mut(SUPPLY_OFFSET..SUPPLY_OFFSET + 8)?
        .copy_from_slice(&supply.to_le_bytes());
    Some(bytes)
}

fn le_u64(d: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(d.get(at..at + 8)?.try_into().ok()?))
}

fn le_u16(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(at..at + 2)?.try_into().ok()?))
}

/// The value of `TransferFeeConfig`: two authorities (32 each), the
/// withheld amount (8), then the older and the newer schedule (18 each).
const TRANSFER_FEE_CONFIG_LEN: usize = 108;

/// One schedule: epoch (8), maximum fee (8), basis points (2). The program
/// writes no rate above the whole.
fn schedule(d: &[u8], at: usize) -> Result<TransferFee, MintError> {
    let read = || {
        Some(TransferFee {
            epoch: le_u64(d, at)?,
            maximum_fee: le_u64(d, at + 8)?,
            transfer_fee_basis_points: le_u16(d, at + 16)?,
        })
    };
    read()
        .filter(|fee| fee.transfer_fee_basis_points <= crate::fee::ONE_IN_BASIS_POINTS)
        .ok_or(MintError::Malformed)
}

/// **The transfer fee of a mint**, from its bytes. `None` for a mint without
/// the extension: its transfers deliver what is sent.
pub fn transfer_fee_config(mint: &[u8]) -> Result<Option<TransferFeeConfig>, MintError> {
    let Some(value) = sized(mint, ext::TRANSFER_FEE_CONFIG, TRANSFER_FEE_CONFIG_LEN)? else {
        return Ok(None);
    };
    Ok(Some(TransferFeeConfig {
        older: schedule(value, 72)?,
        newer: schedule(value, 90)?,
    }))
}

/// The value of `Pausable`: an authority (32) and the flag (1).
const PAUSABLE_LEN: usize = 33;
/// The value of `TransferHook`: an authority (32) and a program (32).
const TRANSFER_HOOK_LEN: usize = 64;
/// The value of `DefaultAccountState`: the state a new account starts in.
const DEFAULT_ACCOUNT_STATE_LEN: usize = 1;
const ACCOUNT_STATE_FROZEN: u8 = 2;

/// What can stop a transfer of a mint at this instant.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TransferGuards {
    /// The issuer has paused every transfer of the mint.
    pub paused: bool,
    /// The program every transfer calls into, when one is set. Its extra
    /// accounts are not resolved here.
    pub transfer_hook: Option<Address>,
    /// The mint's tokens cannot be transferred at all.
    pub non_transferable: bool,
    /// A new token account of the mint starts frozen: an account a swap
    /// creates can neither send nor receive until the issuer thaws it. An
    /// account that exists says for itself whether it is frozen
    /// ([`crate::account::TokenAccount::frozen`]).
    pub frozen_by_default: bool,
    /// The mint carries `Pausable` or `TransferHook` at all, armed or not.
    /// Its authority can arm either at any instant: a reader that keeps such
    /// a mint follows its account, and never remembers the answer.
    pub guarded: bool,
}

impl TransferGuards {
    /// `true` when no transfer of the mint can be built right now, whatever
    /// the accounts: it is paused, it calls a program, or it does not
    /// transfer.
    pub const fn blocks_transfer(&self) -> bool {
        self.paused || self.transfer_hook.is_some() || self.non_transferable
    }
}

/// **`true` where a quote must read the mint again at every call**: a
/// Token-2022 mint with an extension that can come to stop a transfer or
/// to withhold a part of it ([`TransferGuards::guarded`], a mint that does
/// not transfer, a transfer fee). Which extensions a mint has is settled
/// when it is created; what they say is not.
pub fn watched(mint: &Account) -> Result<bool, Refusal> {
    if mint.owner == TOKEN_PROGRAM {
        return Ok(false);
    }
    let guards = transfer_guards(&mint.data)?;
    let taxed = transfer_fee_config(&mint.data)?.is_some();
    Ok(guards.guarded || guards.non_transferable || taxed)
}

/// **Whose mint a module refuses to move**, in the words of its answer: a
/// mint of its pool, of its curve or of its pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MintOf {
    Pool,
    Curve,
    Pair,
}

/// **A mint a swap moves, refused where no transfer of it can be built
/// now** ([`TransferGuards::blocks_transfer`]): inactive where its issuer
/// paused it, unsupported where it calls a program on transfer or does not
/// transfer.
pub fn refuse_unmovable(mint: &[u8], of: MintOf) -> Result<(), Refusal> {
    let guards = transfer_guards(mint)?;
    let (paused, blocked) = match of {
        MintOf::Pool => (
            "a mint of the pool is paused",
            "a mint of the pool calls a program on transfer, or does not transfer",
        ),
        MintOf::Curve => (
            "a mint of the curve is paused",
            "a mint of the curve calls a program on transfer, or does not transfer",
        ),
        MintOf::Pair => (
            "a mint of the pair is paused",
            "a mint of the pair calls a program on transfer, or does not transfer",
        ),
    };
    if guards.paused {
        return Err(Refusal::Inactive(paused));
    }
    if guards.blocks_transfer() {
        return Err(Refusal::Unsupported(blocked));
    }
    Ok(())
}

/// **The transfer fee of a mint a swap moves**, from its bytes
/// ([`transfer_fee_config`]), once [`refuse_unmovable`] lets it move.
pub fn movable_fee(mint: &[u8], of: MintOf) -> Result<Option<TransferFeeConfig>, Refusal> {
    refuse_unmovable(mint, of)?;
    Ok(transfer_fee_config(mint)?)
}

/// **The guards of a mint**, from its bytes. A mint without extensions has
/// none.
///
/// Each extension is read at its own length and at no other:
/// `ScaledUiAmount` (type 25, 56 bytes) sits next to `Pausable` (type 26,
/// 33 bytes), and a reader that takes one for the other declares paused a
/// mint that is trading.
pub fn transfer_guards(mint: &[u8]) -> Result<TransferGuards, MintError> {
    let pausable = sized(mint, ext::PAUSABLE, PAUSABLE_LEN)?;
    let hook = sized(mint, ext::TRANSFER_HOOK, TRANSFER_HOOK_LEN)?;
    let default_state = sized(mint, ext::DEFAULT_ACCOUNT_STATE, DEFAULT_ACCOUNT_STATE_LEN)?;
    Ok(TransferGuards {
        paused: pausable.is_some_and(|value| value.get(32).is_some_and(|&flag| flag != 0)),
        transfer_hook: hook
            .and_then(|value| Address::try_from(value.get(32..64)?).ok())
            .filter(|program| *program != Address::default()),
        non_transferable: sized(mint, ext::NON_TRANSFERABLE, 0)?.is_some(),
        frozen_by_default: match default_state.and_then(|value| value.first()) {
            None => false,
            Some(&ACCOUNT_STATE_FROZEN) => true,
            // Uninitialized (0) cannot be written; initialized is 1.
            Some(&1) => false,
            Some(_) => return Err(MintError::Malformed),
        },
        guarded: pausable.is_some() || hook.is_some(),
    })
}

/// What an extension of a MINT obliges its token ACCOUNTS to carry: the
/// length of the value of the account's own extension, `None` where it
/// obliges nothing. The outer `None`: a type this crate does not know as a
/// mint's, so what it obliges is not known either.
///
/// It is the token program's own list of what an account is initialized
/// with, and the accounts recorded in this crate's tests are as long as it
/// says. Most extensions of a mint cost its accounts nothing: assuming
/// otherwise would overstate the rent by more than the rent.
fn account_obligation(mint_extension: u16) -> Option<Option<usize>> {
    Some(match mint_extension {
        // The mint's extension forces one on the account.
        1 => Some(8),  // TransferFeeConfig → TransferFeeAmount, 8 bytes
        9 => Some(0),  // NonTransferable → NonTransferableAccount, empty
        14 => Some(1), // TransferHook → TransferHookAccount, 1 byte
        26 => Some(0), // Pausable → PausableAccount, empty
        // On a mint, and nothing on its accounts: MintCloseAuthority,
        // ConfidentialTransferMint, DefaultAccountState,
        // InterestBearingConfig, PermanentDelegate,
        // ConfidentialTransferFeeConfig, MetadataPointer, TokenMetadata,
        // GroupPointer, TokenGroup, GroupMemberPointer, TokenGroupMember,
        // ConfidentialMintBurn, ScaledUiAmount, PermissionedBurn.
        3 | 4 | 6 | 10 | 12 | 16 | 18..=25 | 28 => None,
        _ => return None,
    })
}

/// **The length of the token account the associated-token program creates
/// for a mint of `token_program`**: what its rent is charged on.
///
/// - Under SPL Token: [`TOKEN_ACCOUNT_LEN`], always.
/// - Under Token-2022: that, the byte that says it is an account,
///   `ImmutableOwner` (which every associated account of the program
///   carries, whatever the mint), and what each extension of the mint
///   obliges, each type once.
/// - `Ok(None)`: the mint carries an extension this crate does not know.
///   The length is unknown, and a caller that needs a number says so
///   instead of picking one.
pub fn token_account_len(mint: &[u8], token_program: &Address) -> Result<Option<usize>, MintError> {
    let extensions = extensions(mint)?;
    if *token_program == TOKEN_PROGRAM {
        // An SPL Token mint has no room for extensions.
        return if mint.len() == MINT_LEN {
            Ok(Some(TOKEN_ACCOUNT_LEN))
        } else {
            Err(MintError::NotAMint)
        };
    }
    if *token_program != TOKEN_2022_PROGRAM {
        return Err(MintError::NotAMint);
    }
    // The account-type byte and an empty `ImmutableOwner`.
    let mut len = TOKEN_ACCOUNT_LEN + 1 + TLV_HEADER_LEN;
    let mut seen = [false; 32];
    let mut known = true;
    for entry in extensions {
        let (kind, _) = entry?;
        let Some(obliged) = account_obligation(kind) else {
            known = false;
            continue;
        };
        // In range: `account_obligation` knows no type past 28.
        let Some(first_time) = seen.get_mut(usize::from(kind)) else {
            known = false;
            continue;
        };
        if let (Some(value), false) = (obliged, *first_time) {
            len = len
                .checked_add(TLV_HEADER_LEN + value)
                .ok_or(MintError::Malformed)?;
        }
        *first_time = true;
    }
    Ok(known.then_some(len))
}

/// **The token program a mint lives under**: the owner of its account,
/// which must be one of the two token programs.
pub fn token_program_of(accounts: &dyn Accounts, mint: &Address) -> Result<Address, Refusal> {
    let owner = accounts.account(mint)?.owner;
    if is_token_program(&owner) {
        Ok(owner)
    } else {
        Err(Refusal::Degenerate("the mint is not a token program's"))
    }
}

/// The bytes of `mint` where a swap must read them: `None` for an SPL
/// Token mint, which has no extension and is not read. A Token-2022 mint
/// the caller does not hold is refused: what its extensions say is unknown,
/// and "nothing" would be a guess. So is a program that is neither.
fn extended(
    accounts: &dyn Accounts,
    mint: &Address,
    token_program: &Address,
) -> Result<Option<std::sync::Arc<[u8]>>, Refusal> {
    if *token_program == TOKEN_PROGRAM {
        return Ok(None);
    }
    if *token_program != TOKEN_2022_PROGRAM {
        return Err(Refusal::Degenerate("not a token program"));
    }
    Ok(Some(accounts.owned(mint, &TOKEN_2022_PROGRAM)?.data))
}

/// **The transfer fee of `mint`**, a mint of `token_program`, from what the
/// caller holds. `None` for an SPL Token mint and for a Token-2022 mint
/// whose transfers withhold nothing.
pub fn transfer_fee(
    accounts: &dyn Accounts,
    mint: &Address,
    token_program: &Address,
) -> Result<Option<TransferFeeConfig>, Refusal> {
    match extended(accounts, mint, token_program)? {
        Some(data) => Ok(transfer_fee_config(&data)?.filter(|c| c.charges(None))),
        None => Ok(None),
    }
}

/// **The guards of `mint`**, a mint of `token_program`, from what the
/// caller holds ([`transfer_guards`]). An SPL Token mint has none.
pub fn guards(
    accounts: &dyn Accounts,
    mint: &Address,
    token_program: &Address,
) -> Result<TransferGuards, Refusal> {
    match extended(accounts, mint, token_program)? {
        Some(data) => Ok(transfer_guards(&data)?),
        None => Ok(TransferGuards::default()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_venue::Account;
    use std::collections::HashMap;
    use std::sync::Arc;

    /// A mint without extensions: initialized, six decimals, a supply.
    fn plain_mint() -> Vec<u8> {
        let mut d = vec![0u8; MINT_LEN];
        // The layout, spelled here and not taken from the code under test:
        // an optional authority (36 bytes), the supply, the decimals, the
        // flag that says it was initialized.
        d[36..44].copy_from_slice(&0x0807_0605_0403_0201u64.to_le_bytes());
        d[44] = 6;
        d[45] = 1;
        d
    }

    /// A Token-2022 mint with these extensions, each a type and its value.
    fn mint_with(extensions: &[(u16, Vec<u8>)]) -> Vec<u8> {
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

    /// The value of `TransferFeeConfig` with these two schedules.
    fn fee_value(older: (u64, u64, u16), newer: (u64, u64, u16)) -> Vec<u8> {
        let mut v = vec![0u8; 72];
        for (epoch, maximum_fee, bps) in [older, newer] {
            v.extend_from_slice(&epoch.to_le_bytes());
            v.extend_from_slice(&maximum_fee.to_le_bytes());
            v.extend_from_slice(&bps.to_le_bytes());
        }
        v
    }

    fn pausable(paused: bool) -> Vec<u8> {
        let mut v = vec![0u8; 33];
        v[32] = u8::from(paused);
        v
    }

    fn hook(program: [u8; 32]) -> Vec<u8> {
        let mut v = vec![0u8; 64];
        v[32..].copy_from_slice(&program);
        v
    }

    /// **A mint a swap moves**: its fee where it moves, the words of its
    /// module's answer where it does not, the pause before the hook.
    #[test]
    fn a_mint_that_cannot_move_is_refused_in_its_modules_words() {
        let fee = mint_with(&[(ext::TRANSFER_FEE_CONFIG, fee_value((0, 9, 25), (0, 9, 25)))]);
        assert_eq!(
            movable_fee(&fee, MintOf::Pool).map(|c| c.is_some()),
            Ok(true)
        );
        assert_eq!(movable_fee(&plain_mint(), MintOf::Curve), Ok(None));
        let paused = mint_with(&[
            (ext::PAUSABLE, pausable(true)),
            (ext::TRANSFER_HOOK, hook([7; 32])),
        ]);
        let hooked = mint_with(&[(ext::TRANSFER_HOOK, hook([7; 32]))]);
        for (of, noun) in [
            (MintOf::Pool, "pool"),
            (MintOf::Curve, "curve"),
            (MintOf::Pair, "pair"),
        ] {
            match refuse_unmovable(&paused, of) {
                Err(Refusal::Inactive(why)) => {
                    assert_eq!(why, format!("a mint of the {noun} is paused"))
                }
                other => panic!("{other:?}"),
            }
            match movable_fee(&hooked, of) {
                Err(Refusal::Unsupported(why)) => assert_eq!(
                    why,
                    format!(
                        "a mint of the {noun} calls a program on transfer, or does not transfer"
                    )
                ),
                other => panic!("{other:?}"),
            }
        }
    }

    // --- what is a mint ----------------------------------------------------

    #[test]
    fn a_mint_is_82_bytes_or_says_it_is_a_mint() {
        assert_eq!(extensions(&plain_mint()).map(Iterator::count), Ok(0));
        assert_eq!(extensions(&mint_with(&[])).map(Iterator::count), Ok(0));
        assert_eq!(decimals(&plain_mint()), Ok(6));
        assert_eq!(decimals(&mint_with(&[(26, pausable(true))])), Ok(6));
        // The supply is the eight bytes before the decimals, at either
        // length: each byte its own.
        assert_eq!(supply(&plain_mint()), Ok(0x0807_0605_0403_0201));
        assert_eq!(
            supply(&mint_with(&[(26, pausable(true))])),
            Ok(0x0807_0605_0403_0201)
        );
        let resized = |len: usize| {
            let mut d = plain_mint();
            d.resize(len, 0);
            d
        };
        let changed = |at: usize, to: u8| {
            let mut d = mint_with(&[(26, pausable(true))]);
            d[at] = to;
            d
        };
        for not_a_mint in [
            // One byte short, one byte long, the length of a token account,
            // and that plus a byte that does not say "mint".
            resized(81),
            resized(83),
            resized(165),
            resized(166),
            // Never initialized, at either length.
            vec![0u8; 82],
            changed(45, 0),
            // An account with extensions that says it is a token account.
            changed(165, 2),
            // Something where the padding must be zero: its first byte, and
            // its last.
            changed(82, 1),
            changed(164, 1),
            // The length of a multisig, whatever the bytes say.
            {
                let mut d = mint_with(&[(26, pausable(true))]);
                d.resize(355, 0);
                d
            },
        ] {
            assert_eq!(
                extensions(&not_a_mint).map(|_| ()),
                Err(MintError::NotAMint),
                "{} bytes",
                not_a_mint.len()
            );
            assert_eq!(transfer_fee_config(&not_a_mint), Err(MintError::NotAMint));
            assert_eq!(transfer_guards(&not_a_mint), Err(MintError::NotAMint));
            assert_eq!(
                token_account_len(&not_a_mint, &TOKEN_2022_PROGRAM),
                Err(MintError::NotAMint)
            );
            assert_eq!(decimals(&not_a_mint), Err(MintError::NotAMint));
            assert_eq!(supply(&not_a_mint), Err(MintError::NotAMint));
        }
        // One byte short of the length of a multisig, and one byte past
        // it, are mints.
        for len in [354, 356] {
            let mut d = mint_with(&[(26, pausable(true))]);
            d.resize(len, 0);
            assert_eq!(transfer_guards(&d).map(|g| g.paused), Ok(true), "{len}");
        }
    }

    /// A zero type ends what is written: the tail of a padded mint is not a
    /// run of empty extensions, and what follows a zero is not read.
    #[test]
    fn a_zero_type_ends_the_walk() {
        let mut d = mint_with(&[(0, vec![])]);
        d.extend_from_slice(&14u16.to_le_bytes());
        d.extend_from_slice(&64u16.to_le_bytes());
        d.extend_from_slice(&hook([7; 32]));
        assert_eq!(transfer_guards(&d).map(|g| g.transfer_hook), Ok(None));
        let mut padded = mint_with(&[(26, pausable(false))]);
        padded.extend_from_slice(&[0u8; 37]);
        assert_eq!(extensions(&padded).map(Iterator::count), Ok(1));
    }

    /// An extension cut short is an error for every reader, wherever it is
    /// cut, and whichever extension the reader was after. A reader that
    /// stopped quietly would answer "not paused" for a pause it never
    /// reached.
    #[test]
    fn a_truncated_extension_is_an_error_not_an_all_clear() {
        let full = mint_with(&[(18, vec![1u8; 64]), (26, pausable(true))]);
        assert_eq!(transfer_guards(&full).map(|g| g.paused), Ok(true));
        for cut in [1, 4, 32, 33] {
            let short = &full[..full.len() - cut];
            assert_eq!(transfer_guards(short), Err(MintError::Truncated), "{cut}");
            assert_eq!(transfer_fee_config(short), Err(MintError::Truncated));
            assert_eq!(
                token_account_len(short, &TOKEN_2022_PROGRAM),
                Err(MintError::Truncated)
            );
        }
        // A type with no room for its length is malformed too; one byte
        // cannot hold a type, and is the end of what is written.
        let no_length = &full[..full.len() - 33 - 1];
        assert_eq!(transfer_guards(no_length), Err(MintError::Truncated));
        let one_byte = &full[..full.len() - 33 - 3];
        assert_eq!(transfer_guards(one_byte).map(|g| g.guarded), Ok(false));
    }

    /// An extension of a length its type does not have is one the program
    /// could not have written: one byte short or one byte long, it is not
    /// read as the type, and not skipped either.
    #[test]
    fn an_extension_of_the_wrong_length_does_not_read() {
        let fee = fee_value((0, 9, 5), (0, 9, 5));
        for (kind, good) in [
            (1u16, fee.clone()),
            (26, pausable(true)),
            (14, hook([7; 32])),
            (6, vec![2]),
            (9, vec![]),
        ] {
            assert!(transfer_guards(&mint_with(&[(kind, good.clone())])).is_ok());
            assert!(transfer_fee_config(&mint_with(&[(kind, good.clone())])).is_ok());
            let mut long = good.clone();
            long.push(0);
            let read = |value: Vec<u8>| {
                let mint = mint_with(&[(kind, value)]);
                if kind == 1 {
                    transfer_fee_config(&mint).map(|_| ())
                } else {
                    transfer_guards(&mint).map(|_| ())
                }
            };
            assert_eq!(read(long), Err(MintError::Malformed), "type {kind}, long");
            if !good.is_empty() {
                let short = good[..good.len() - 1].to_vec();
                assert_eq!(read(short), Err(MintError::Malformed), "type {kind}, short");
            }
        }
        // A rate above the whole, in either schedule, and a default state
        // nobody knows.
        for value in [
            fee_value((0, 9, 10_001), (0, 9, 5)),
            fee_value((0, 9, 5), (0, 9, 10_001)),
        ] {
            assert_eq!(
                transfer_fee_config(&mint_with(&[(1, value)])),
                Err(MintError::Malformed)
            );
        }
        assert!(
            transfer_fee_config(&mint_with(&[(1, fee_value((0, 9, 10_000), (0, 9, 0)))])).is_ok()
        );
        for state in [0u8, 3] {
            assert_eq!(
                transfer_guards(&mint_with(&[(6, vec![state])])),
                Err(MintError::Malformed)
            );
        }
    }

    // --- the transfer fee --------------------------------------------------

    #[test]
    fn the_fee_is_read_where_it_is_written() {
        assert_eq!(transfer_fee_config(&plain_mint()), Ok(None));
        assert_eq!(transfer_fee_config(&mint_with(&[])), Ok(None));
        let value = fee_value((3, 1_000_000_000, 100), (10, 2_000_000_000, 50));
        let expected = TransferFeeConfig {
            older: TransferFee {
                epoch: 3,
                maximum_fee: 1_000_000_000,
                transfer_fee_basis_points: 100,
            },
            newer: TransferFee {
                epoch: 10,
                maximum_fee: 2_000_000_000,
                transfer_fee_basis_points: 50,
            },
        };
        assert_eq!(
            transfer_fee_config(&mint_with(&[(1, value.clone())])),
            Ok(Some(expected))
        );
        // After other extensions too, and the first of two is the one read,
        // as the program reads it.
        let later = mint_with(&[
            (18, vec![1u8; 64]),
            (26, pausable(false)),
            (1, value.clone()),
            (1, fee_value((0, 1, 1), (0, 1, 1))),
        ]);
        assert_eq!(transfer_fee_config(&later), Ok(Some(expected)));
    }

    // --- the guards --------------------------------------------------------

    /// Type 25 (`ScaledUiAmount`, 56 bytes) is not type 26 (`Pausable`, 33):
    /// a multiplier is neither a pause nor a guard.
    #[test]
    fn a_scaled_ui_amount_is_not_a_pause() {
        let g = transfer_guards(&mint_with(&[(25, vec![0xff; 56])])).unwrap();
        assert_eq!(g, TransferGuards::default());
        assert!(!g.blocks_transfer());
    }

    #[test]
    fn what_stops_a_transfer_is_read() {
        let g = transfer_guards(&mint_with(&[(26, pausable(true)), (14, hook([7; 32]))])).unwrap();
        assert!(g.paused);
        assert_eq!(g.transfer_hook, Some(Address::new_from_array([7; 32])));
        assert!(g.blocks_transfer() && g.guarded);
        // Each alone blocks: a pause, a hook with a program, a mint that
        // does not transfer.
        for one in [(26u16, pausable(true)), (14, hook([7; 32])), (9, vec![])] {
            let g = transfer_guards(&mint_with(&[one])).unwrap();
            assert!(g.blocks_transfer());
        }
        assert!(
            transfer_guards(&mint_with(&[(9, vec![])]))
                .unwrap()
                .non_transferable
        );
        // The first of two is the one read, as the program reads it.
        let twice = mint_with(&[(26, pausable(true)), (26, pausable(false))]);
        assert_eq!(transfer_guards(&twice).map(|g| g.paused), Ok(true));
        let twice = mint_with(&[(26, pausable(false)), (26, pausable(true))]);
        assert_eq!(transfer_guards(&twice).map(|g| g.paused), Ok(false));
    }

    /// A hook with no program and a pause that is off block nothing, but the
    /// mint is guarded: its authority can arm either. Accounts that start
    /// frozen do not block a transfer between accounts that exist.
    #[test]
    fn what_is_not_armed_does_not_block_but_guards() {
        for one in [(26u16, pausable(false)), (14, hook([0; 32]))] {
            let g = transfer_guards(&mint_with(&[one])).unwrap();
            assert!(!g.blocks_transfer());
            assert!(g.guarded);
            assert_eq!(g.transfer_hook, None);
        }
        assert_eq!(
            transfer_guards(&plain_mint()),
            Ok(TransferGuards::default())
        );
        let frozen = transfer_guards(&mint_with(&[(6, vec![2])])).unwrap();
        assert!(frozen.frozen_by_default);
        assert!(!frozen.blocks_transfer() && !frozen.guarded);
        let thawed = transfer_guards(&mint_with(&[(6, vec![1])])).unwrap();
        assert_eq!(thawed, TransferGuards::default());
    }

    // --- the length of a token account -------------------------------------

    /// What each kind of mint obliges, counted by hand: the 165 bytes of
    /// any token account; under Token-2022 one byte that says "account"
    /// and an empty immutable owner (4), whatever the mint; then four bytes
    /// and its value for each extension an extension of the mint obliges.
    #[test]
    fn the_account_length_is_what_the_mint_obliges() {
        let t22 = |extensions: &[(u16, Vec<u8>)]| {
            token_account_len(&mint_with(extensions), &TOKEN_2022_PROGRAM)
        };
        let fee = || fee_value((0, 9, 5), (0, 9, 5));
        // No extension at all, at either length of mint: 170, not 165.
        assert_eq!(
            token_account_len(&plain_mint(), &TOKEN_2022_PROGRAM),
            Ok(Some(170))
        );
        assert_eq!(t22(&[]), Ok(Some(170)));
        // The same 82 bytes under SPL Token: 165.
        assert_eq!(
            token_account_len(&plain_mint(), &TOKEN_PROGRAM),
            Ok(Some(165))
        );
        // Each of the four that oblige: 4 + 8, 4 + 0, 4 + 1, 4 + 0.
        assert_eq!(t22(&[(1, fee())]), Ok(Some(182)));
        assert_eq!(t22(&[(9, vec![])]), Ok(Some(174)));
        assert_eq!(t22(&[(14, hook([0; 32]))]), Ok(Some(175)));
        assert_eq!(t22(&[(26, pausable(false))]), Ok(Some(174)));
        // Together, among others that oblige nothing.
        assert_eq!(
            t22(&[
                (18, vec![1; 64]),
                (1, fee()),
                (12, vec![1; 32]),
                (26, pausable(false)),
                (14, hook([0; 32])),
                (19, vec![1; 40]),
            ]),
            Ok(Some(170 + 12 + 4 + 5))
        );
        // Every type that obliges nothing, alone: 170.
        for kind in [3u16, 4, 6, 10, 12, 16, 18, 19, 20, 21, 22, 23, 24, 25, 28] {
            let value = if kind == 6 { vec![1] } else { vec![1; 8] };
            assert_eq!(t22(&[(kind, value)]), Ok(Some(170)), "type {kind}");
        }
        // A type written twice obliges once.
        assert_eq!(t22(&[(1, fee()), (1, fee())]), Ok(Some(182)));
        // A type this crate does not know as a mint's: unknown, not
        // guessed, wherever it stands.
        for kind in [2u16, 7, 27, 29, 77, u16::MAX] {
            assert_eq!(t22(&[(kind, vec![1; 8])]), Ok(None), "type {kind}");
            assert_eq!(t22(&[(1, fee()), (kind, vec![1; 8])]), Ok(None));
            assert_eq!(t22(&[(kind, vec![1; 8]), (1, fee())]), Ok(None));
        }
        // A program that is not a token program has no mints, and an SPL
        // Token mint is 82 bytes.
        assert_eq!(
            token_account_len(&plain_mint(), &Address::new_from_array([9; 32])),
            Err(MintError::NotAMint)
        );
        assert_eq!(
            token_account_len(&mint_with(&[]), &TOKEN_PROGRAM),
            Err(MintError::NotAMint)
        );
    }

    // --- from what a caller holds ------------------------------------------

    fn held(owner: Address, data: Vec<u8>) -> HashMap<Address, Account> {
        [(
            MINT,
            Account {
                data: Arc::from(data),
                owner,
                lamports: 1,
            },
        )]
        .into()
    }

    const MINT: Address = Address::new_from_array([1; 32]);

    #[test]
    fn a_mint_lives_under_the_program_that_owns_it() {
        for tp in [TOKEN_PROGRAM, TOKEN_2022_PROGRAM] {
            assert_eq!(token_program_of(&held(tp, plain_mint()), &MINT), Ok(tp));
        }
        assert!(matches!(
            token_program_of(&held(Address::new_from_array([9; 32]), plain_mint()), &MINT),
            Err(Refusal::Degenerate(_))
        ));
        assert_eq!(token_program_of(&(), &MINT), Err(Refusal::NotHeld(MINT)));
    }

    #[test]
    fn a_fee_and_the_guards_are_known_or_the_mint_is_named() {
        let taxed = mint_with(&[
            (1, fee_value((0, 1_000, 100), (0, 1_000, 100))),
            (26, pausable(true)),
        ]);
        let free = mint_with(&[(1, fee_value((0, 0, 100), (0, 1_000, 0)))]);
        // An SPL Token mint has neither, and is not read.
        assert_eq!(transfer_fee(&(), &MINT, &TOKEN_PROGRAM), Ok(None));
        assert_eq!(
            guards(&(), &MINT, &TOKEN_PROGRAM),
            Ok(TransferGuards::default())
        );
        // A program that is neither token program has no mints.
        let stranger = Address::new_from_array([9; 32]);
        assert!(matches!(
            transfer_fee(&(), &MINT, &stranger),
            Err(Refusal::Degenerate(_))
        ));
        assert!(matches!(
            guards(&(), &MINT, &stranger),
            Err(Refusal::Degenerate(_))
        ));
        // A Token-2022 mint is read, or named.
        assert_eq!(
            transfer_fee(&(), &MINT, &TOKEN_2022_PROGRAM),
            Err(Refusal::NotHeld(MINT))
        );
        assert_eq!(
            guards(&(), &MINT, &TOKEN_2022_PROGRAM),
            Err(Refusal::NotHeld(MINT))
        );
        let chain = held(TOKEN_2022_PROGRAM, taxed.clone());
        let fee = transfer_fee(&chain, &MINT, &TOKEN_2022_PROGRAM)
            .unwrap()
            .unwrap();
        assert_eq!(fee.fee(50_000, 0), Some(500));
        assert_eq!(
            guards(&chain, &MINT, &TOKEN_2022_PROGRAM).map(|g| g.paused),
            Ok(true)
        );
        // A schedule that withholds nothing is no fee.
        assert_eq!(
            transfer_fee(&held(TOKEN_2022_PROGRAM, free), &MINT, &TOKEN_2022_PROGRAM),
            Ok(None)
        );
        assert_eq!(
            transfer_fee(
                &held(TOKEN_2022_PROGRAM, plain_mint()),
                &MINT,
                &TOKEN_2022_PROGRAM
            ),
            Ok(None)
        );
        // The bytes of a mint under another owner are not the mint, and
        // bytes that are not a mint's are refused, not read as "no fee".
        for chain in [
            held(TOKEN_PROGRAM, taxed),
            held(TOKEN_2022_PROGRAM, vec![0u8; 165]),
        ] {
            assert!(matches!(
                transfer_fee(&chain, &MINT, &TOKEN_2022_PROGRAM),
                Err(Refusal::Degenerate(_))
            ));
            assert!(matches!(
                guards(&chain, &MINT, &TOKEN_2022_PROGRAM),
                Err(Refusal::Degenerate(_))
            ));
        }
    }
}
