//! **Mints a leg is declared at without their bytes**: the costliest a
//! mint of Token-2022 can be, for a pool that knows what a transaction
//! showed of a mint, and holds not its account.
//!
//! What a transfer burns under Token-2022 goes by the mint's extensions,
//! where each one stands, and the mint's length ([`crate::compute`]); so
//! does what a venue's program burns to look through it. A pool opened
//! from the transaction that made it knows of each mint its token program,
//! and whether the transaction moved it whole. Its leg declares a mint
//! under Token-2022 it does not hold at one of these, whose every number
//! in [`crate::compute`], and whose extensions and bytes, are the most
//! of any mint it can be:
//!
//! - [`METADATA_COIN`], a coin a launchpad made with its metadata in its
//!   mint and nobody to update it: a metadata pointer and the metadata,
//!   the only extensions such a coin carries, its texts as long as the
//!   launchpad's call of the token program can carry them (a call between
//!   programs carries 10 KiB of data at the most). Nothing can lengthen
//!   it after.
//! - [`WHOLE_MINT`], any mint a transfer moved whole: every extension a
//!   mint can carry but the one that stops every transfer; a transfer fee
//!   whose newer schedule takes one (a fee was not in force: the transfer
//!   moved whole; one can come into force); the hook with no program, the
//!   pause, off, and the permanent delegate, somebody; the four extensions
//!   a transfer looks for last, the fee the very last; and its metadata as
//!   long as one call of the token program can write it. A mint whose
//!   metadata its authority lengthened since, or that calls a program on
//!   transfer, is more than this.

use std::ops::Deref;

use dad_venue::{Account, Accounts, Address, Held, Refusal};

use crate::account::TOKEN_ACCOUNT_LEN;
use crate::mint::MINT_LEN;

/// What a call of the token program between programs carries at the
/// most, and what of it the texts of a metadata can take: the call's
/// discriminator and the three texts' lengths are the rest.
const CALL_DATA: usize = 10 * 1024;
const TEXTS: usize = CALL_DATA - 8 - 3 * 4;
/// A metadata: who updates it, its mint, its three texts with their
/// lengths, and the list of its further fields, empty.
const METADATA: usize = 32 + 32 + 3 * 4 + TEXTS + 4;

/// Where the extensions start: a token account's length, padded, and the
/// byte that says "mint".
const EXTENSIONS_AT: usize = TOKEN_ACCOUNT_LEN + 1;

/// The extensions of [`METADATA_COIN`], by type and length.
const METADATA_COIN_ENTRIES: [(u16, usize); 2] = [(18, 64), (19, METADATA)];

/// The extensions of [`WHOLE_MINT`], by type and length: the close
/// authority, the confidential transfers, the default state, the
/// interest, the metadata pointer and the metadata, the group pointer and
/// the group, the member pointer and the member, the confidential mint
/// and burn, the scaled amount, the confidential fees; then the hook, the
/// pause, the permanent delegate and the transfer fee.
const WHOLE_MINT_ENTRIES: [(u16, usize); 17] = [
    (3, 32),
    (4, 65),
    (6, 1),
    (10, 52),
    (18, 64),
    (19, METADATA),
    (20, 64),
    (21, 80),
    (22, 64),
    (23, 72),
    (24, 196),
    (25, 56),
    (16, 129),
    (14, 64),
    (26, 33),
    (12, 32),
    (1, 108),
];

const fn len_of(entries: &[(u16, usize)]) -> usize {
    let mut len = EXTENSIONS_AT;
    let mut i = 0;
    while i < entries.len() {
        len += 4 + entries[i].1;
        i += 1;
    }
    len
}

/// The length of [`METADATA_COIN`].
pub const METADATA_COIN_LEN: usize = len_of(&METADATA_COIN_ENTRIES);
/// The length of [`WHOLE_MINT`].
pub const WHOLE_MINT_LEN: usize = len_of(&WHOLE_MINT_ENTRIES);

/// The mint of `entries`: initialized, of no authority and no supply,
/// each entry its type and length, its value zeros but where the
/// numbers above go by it: the delegate is somebody, the default state
/// is an account that moves, the newer fee schedule takes one basis
/// point, and the metadata's last text holds the texts' room.
const fn mint<const N: usize>(entries: &[(u16, usize)]) -> [u8; N] {
    let mut bytes = [0u8; N];
    bytes[45] = 1;
    bytes[TOKEN_ACCOUNT_LEN] = 1;
    let mut at = EXTENSIONS_AT;
    let mut i = 0;
    while i < entries.len() {
        let (kind, len) = entries[i];
        let k = kind.to_le_bytes();
        let l = (len as u16).to_le_bytes();
        bytes[at] = k[0];
        bytes[at + 1] = k[1];
        bytes[at + 2] = l[0];
        bytes[at + 3] = l[1];
        let value = at + 4;
        match kind {
            // The permanent delegate.
            12 => bytes[value] = 1,
            // The default state: initialized.
            6 => bytes[value] = 1,
            // The newer schedule's basis points.
            1 => bytes[value + 106] = 1,
            // The metadata's uri, after the name and the symbol.
            19 => {
                let t = (TEXTS as u32).to_le_bytes();
                let uri = value + 64 + 8;
                bytes[uri] = t[0];
                bytes[uri + 1] = t[1];
                bytes[uri + 2] = t[2];
                bytes[uri + 3] = t[3];
            }
            _ => {}
        }
        at = value + len;
        i += 1;
    }
    bytes
}

/// **A mint of SPL Token**: what a leg declares for one goes by its token
/// program alone, whatever the mint.
pub static TOKEN_MINT: [u8; MINT_LEN] = {
    let mut bytes = [0u8; MINT_LEN];
    bytes[45] = 1;
    bytes
};

/// **A coin a launchpad made, its metadata in its mint and immutable, at
/// its costliest** (see the module).
pub static METADATA_COIN: [u8; METADATA_COIN_LEN] = mint(&METADATA_COIN_ENTRIES);

/// **A mint of Token-2022 a transfer moved whole, at its costliest** (see
/// the module).
pub static WHOLE_MINT: [u8; WHOLE_MINT_LEN] = mint(&WHOLE_MINT_ENTRIES);

/// **A mint's bytes, for what a leg declares of it**: the mint as the
/// caller holds it, or a stand-in for it.
#[derive(Debug, Clone)]
pub enum MintBytes {
    Held(Account),
    StandIn(&'static [u8]),
}

impl Deref for MintBytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self {
            MintBytes::Held(mint) => &mint.data,
            MintBytes::StandIn(bytes) => bytes,
        }
    }
}

/// **The mint at `mint` as `accounts` hold it, its owner `token_program`,
/// or `stand_in` where they do not hold it**: a mint the caller holds is
/// declared at what it is; `None` for a stand-in names the mint, as
/// [`Accounts::owned`] does.
pub fn held_or(
    accounts: &dyn Accounts,
    mint: &Address,
    token_program: &Address,
    stand_in: Option<&'static [u8]>,
) -> Result<MintBytes, Refusal> {
    match (accounts.get(mint), stand_in) {
        (Held::NotHeld, Some(bytes)) => Ok(MintBytes::StandIn(bytes)),
        _ => accounts.owned(mint, token_program).map(MintBytes::Held),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::address::TOKEN_2022_PROGRAM;
    use crate::compute::{fee_look, own_extensions, own_units, transfer_units};
    use crate::mint::{extensions, transfer_fee_config, transfer_guards};
    use dad_venue::Address;

    #[test]
    fn the_two_read_as_the_mints_they_stand_for() {
        let kinds = |mint: &[u8]| -> Vec<(u16, usize)> {
            extensions(mint)
                .unwrap()
                .map(|entry| entry.map(|(kind, value)| (kind, value.len())).unwrap())
                .collect()
        };
        assert_eq!(kinds(&METADATA_COIN), METADATA_COIN_ENTRIES);
        assert_eq!(kinds(&WHOLE_MINT), WHOLE_MINT_ENTRIES);
        // The whole mint moves: no pause on, no hook's program; a fee
        // whose newer schedule takes one.
        let guards = transfer_guards(&WHOLE_MINT).unwrap();
        assert!(!guards.blocks_transfer());
        let fee = transfer_fee_config(&WHOLE_MINT).unwrap().unwrap();
        assert_eq!(fee.older.transfer_fee_basis_points, 0);
        assert_eq!(fee.newer.transfer_fee_basis_points, 1);
        assert_eq!(transfer_fee_config(&METADATA_COIN).unwrap(), None);
    }

    /// The whole mint is over the coin in every number.
    #[test]
    fn the_whole_mint_is_over_the_coin() {
        let at = Address::new_from_array([1; 32]);
        let p = &TOKEN_2022_PROGRAM;
        assert!(
            transfer_units(&at, &WHOLE_MINT, p).unwrap()
                > transfer_units(&at, &METADATA_COIN, p).unwrap()
        );
        assert!(
            own_units(&WHOLE_MINT, p, true).unwrap() > own_units(&METADATA_COIN, p, true).unwrap()
        );
        assert!(
            own_extensions(&WHOLE_MINT, p).unwrap() > own_extensions(&METADATA_COIN, p).unwrap()
        );
        assert!(
            fee_look(&WHOLE_MINT, p).unwrap().entries
                > fee_look(&METADATA_COIN, p).unwrap().entries
        );
        const { assert!(WHOLE_MINT_LEN > METADATA_COIN_LEN) };
    }
}
