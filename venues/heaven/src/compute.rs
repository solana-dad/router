//! **What a leg declares its swap burns**: a sum of parts, each declared
//! at the most it was measured to burn on the program, on the recorded
//! pools and on states written over them (`conformance/tests/heaven.rs`,
//! which holds each part to its pairs of states) ([`units`]).
//!
//! - **The swap**, by the pool's kind and the way it goes: every group
//!   of the pool's own fees and of its config's at four tiers, the last
//!   one charged, on either side of the fees and from either groups, the
//!   coin a mint of Token-2022 with no extension, over amounts from a
//!   thousand atoms to past every balance, on every recorded pool. A
//!   standard pool's buy burnt 44,455 at most, its sale 39,183; a Pro
//!   pool's buy 39,639, its sale 39,154. Each is declared a tenth over.
//! - **A mint with extensions**: the token program and the program read
//!   a mint's extensions, each of them, at every read of it. A mint with
//!   any costs [`EXTENDED`] before them, and each extension at most
//!   [`STANDARD_EXTENSION`] on a standard pool and [`PRO_EXTENSION`] on a
//!   Pro pool: the most measured for one more, of sixteen types, written
//!   in front of the others or alone (a transfer hook with no program, in
//!   front of a transfer fee). A mint of one extension burnt 1,506 more
//!   at most, the same transfer hook.
//! - **A transfer fee**: a mint that withholds costs more beside its
//!   extension, much more on a standard pool, whose program takes back
//!   what was withheld: 9,406 more at most with its extension on a
//!   standard pool, 2,744 on a Pro pool, measured at 3 %
//!   ([`STANDARD_TRANSFER_FEE`], [`PRO_TRANSFER_FEE`]).
//! - **The mint's length**: a unit for every [`MINT_BYTES_A_UNIT`] of its
//!   bytes, which the calls that carry the mint are charged for: 240 more
//!   for 30,000 bytes more on a standard pool with a transfer fee, whose
//!   program carries it twice.
//! - **The trader's token account of the coin**: each extension past the
//!   ones the associated token program makes it with costs at most
//!   [`ACCOUNT_EXTENSION`], each off (a CPI guard on a sale's source). An
//!   account that is not there yet is made with none more; one the
//!   caller does not hold is declared with every extension an account can
//!   carry.
//!
//! The most extensions measured, on the Pro pool: a coin of sixteen and
//! a transfer fee of 3 %, the trader's account with three more (a memo, a
//! CPI guard, confidential transfers), a buy of 5·10¹³ lamports burnt
//! 46,085 units, and its leg declares 53,465.
//!
//! What is not in the number: the creation of a token account, which a
//! transaction's assembler counts.

use dad_token::mint::{self as token_mint, MintError};

use crate::accounts::PoolKind;

/// A standard pool's buy and sale, a Pro pool's buy and sale: a tenth over
/// the most measured, rounded up.
pub const STANDARD_BUY: u32 = 48_901;
pub const STANDARD_SELL: u32 = 43_102;
pub const PRO_BUY: u32 = 43_603;
pub const PRO_SELL: u32 = 43_070;
/// A mint with extensions, before its extensions: the most a mint of one
/// burnt more (1,506) less a Pro pool's extension and the unit its length
/// adds.
pub const EXTENDED: u32 = 1_087;
/// Each extension of the mint.
pub const STANDARD_EXTENSION: u32 = 526;
pub const PRO_EXTENSION: u32 = 418;
/// A transfer fee, beside its extension: what the fee burnt more at the
/// most, less its extension and the units of its bytes.
pub const STANDARD_TRANSFER_FEE: u32 = 7_791;
pub const PRO_TRANSFER_FEE: u32 = 1_237;
/// The bytes of the mint a unit is declared for.
pub const MINT_BYTES_A_UNIT: u32 = 125;
/// Each extension of the trader's token account of the coin past those
/// it is made with.
pub const ACCOUNT_EXTENSION: u32 = 140;

/// The type of a mint's extension that withholds a part of a transfer.
const TRANSFER_FEE_CONFIG: u16 = 1;
/// The extensions of a mint that make each of its token accounts carry
/// one of its own: a transfer fee, non-transferable, a transfer hook, a
/// pause.
const OBLIGING: [u16; 4] = [TRANSFER_FEE_CONFIG, 9, 14, 26];
/// The types of extension a token account can carry.
const ACCOUNT_EXTENSION_TYPES: u32 = 9;
/// A token account's length without extensions, and the byte after it
/// that says an account with extensions is an account.
const TOKEN_ACCOUNT_LEN: usize = 165;
const ACCOUNT_TYPE_ACCOUNT: u8 = 2;

/// **What a leg's coin is, as its compute goes**, read off its mint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Coin {
    /// How many extensions the mint carries.
    pub extensions: u32,
    /// One of them withholds a part of each transfer.
    pub transfer_fee: bool,
    /// The extensions a token account of the coin is made with by the
    /// associated token program: none under the token program; under
    /// Token-2022, `ImmutableOwner` and one for each of the mint's that
    /// obliges one.
    pub account_made_with: u32,
    /// The mint's length.
    pub len: u32,
}

impl Coin {
    /// The coin of a mint of `token_2022` or of the token program, from
    /// its bytes.
    pub fn of(mint: &[u8], token_2022: bool) -> Result<Coin, MintError> {
        let mut coin = Coin {
            account_made_with: u32::from(token_2022),
            // A mint's account is ten megabytes at most.
            len: u32::try_from(mint.len()).unwrap_or(u32::MAX),
            ..Coin::default()
        };
        for extension in token_mint::extensions(mint)? {
            let (kind, _) = extension?;
            coin.extensions = coin.extensions.saturating_add(1);
            coin.transfer_fee |= kind == TRANSFER_FEE_CONFIG;
            if OBLIGING.contains(&kind) {
                coin.account_made_with = coin.account_made_with.saturating_add(1);
            }
        }
        Ok(coin)
    }

    /// The extensions a token account of the coin carries past those it
    /// is made with, from what the caller holds of it: `Some(bytes)` an
    /// account, `None` one it does not hold. An account that is not there
    /// is made with none more; bytes that do not read as an account's
    /// are taken for the most there can be.
    pub fn account_extensions_more(&self, account: Option<Option<&[u8]>>) -> u32 {
        let most = if self.account_made_with == 0 {
            0
        } else {
            ACCOUNT_EXTENSION_TYPES.saturating_sub(self.account_made_with)
        };
        match account {
            Some(None) => 0,
            Some(Some(data)) => extensions_of_account(data).map_or(most, |carried| {
                carried.saturating_sub(self.account_made_with)
            }),
            None => most,
        }
    }
}

/// The extensions of a token account: none for one of 165 bytes; `None`
/// where its bytes do not read as an account's.
fn extensions_of_account(data: &[u8]) -> Option<u32> {
    if data.len() == TOKEN_ACCOUNT_LEN {
        return Some(0);
    }
    if data.get(TOKEN_ACCOUNT_LEN) != Some(&ACCOUNT_TYPE_ACCOUNT) {
        return None;
    }
    let mut rest = data.get(TOKEN_ACCOUNT_LEN + 1..)?;
    let mut count = 0u32;
    // A type of zero, or fewer bytes than a type and a length, is the end.
    while let Some(header) = rest.get(..4) {
        let kind = u16::from_le_bytes([header[0], header[1]]);
        if kind == 0 {
            break;
        }
        let len = usize::from(u16::from_le_bytes([header[2], header[3]]));
        rest = rest.get(4usize.checked_add(len)?..)?;
        count = count.saturating_add(1);
    }
    Some(count)
}

/// **What a leg of a pool of `kind` declares**, the way it goes, for a
/// coin `coin` and a trader's account of it carrying `account_more`
/// extensions past those it is made with.
pub fn units(kind: PoolKind, buy: bool, coin: &Coin, account_more: u32) -> u32 {
    let (swap, extension, fee) = match (kind, buy) {
        (PoolKind::Standard, true) => (STANDARD_BUY, STANDARD_EXTENSION, STANDARD_TRANSFER_FEE),
        (PoolKind::Standard, false) => (STANDARD_SELL, STANDARD_EXTENSION, STANDARD_TRANSFER_FEE),
        (PoolKind::Pro, true) => (PRO_BUY, PRO_EXTENSION, PRO_TRANSFER_FEE),
        (PoolKind::Pro, false) => (PRO_SELL, PRO_EXTENSION, PRO_TRANSFER_FEE),
    };
    let extended = if coin.extensions > 0 {
        EXTENDED.saturating_add(extension.saturating_mul(coin.extensions))
    } else {
        0
    };
    swap.saturating_add(extended)
        .saturating_add(if coin.transfer_fee { fee } else { 0 })
        .saturating_add(coin.len / MINT_BYTES_A_UNIT)
        .saturating_add(ACCOUNT_EXTENSION.saturating_mul(account_more))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tlv(kind: u16, value: &[u8]) -> Vec<u8> {
        [
            &kind.to_le_bytes(),
            &(value.len() as u16).to_le_bytes(),
            value,
        ]
        .concat()
    }

    /// A mint's extensions are counted, its transfer fee seen, and what
    /// its accounts are made with is `ImmutableOwner` and one for each
    /// that obliges one; an SPL Token mint has none.
    #[test]
    fn a_coin_is_its_mints_extensions_and_length() {
        let mut mint = vec![0u8; 165];
        mint[45] = 1;
        mint.push(1);
        mint.extend(tlv(3, &[7; 32]));
        mint.extend(tlv(1, &[0; 108]));
        mint.extend(tlv(26, &[0; 33]));
        let coin = Coin::of(&mint, true).unwrap();
        assert_eq!(
            coin,
            Coin {
                extensions: 3,
                transfer_fee: true,
                account_made_with: 3,
                len: 351,
            }
        );
        let plain = Coin::of(&mint[..82], false).unwrap();
        assert_eq!((plain.extensions, plain.account_made_with), (0, 0));
        assert_eq!(plain.account_extensions_more(None), 0);
    }

    /// A trader's account carries what it is made with and more: what is
    /// counted is the more; nothing for one not there yet, the most for
    /// one not held or of bytes that do not read.
    #[test]
    fn a_trader_account_counts_the_extensions_past_those_it_is_made_with() {
        let coin = Coin {
            extensions: 1,
            transfer_fee: true,
            account_made_with: 2,
            len: 278,
        };
        let mut account = vec![0u8; 165];
        account.push(2);
        account.extend(tlv(7, &[]));
        account.extend(tlv(2, &[0; 8]));
        assert_eq!(coin.account_extensions_more(Some(Some(&account))), 0);
        account.extend(tlv(8, &[0]));
        account.extend(tlv(11, &[0]));
        assert_eq!(coin.account_extensions_more(Some(Some(&account))), 2);
        assert_eq!(coin.account_extensions_more(Some(None)), 0);
        assert_eq!(coin.account_extensions_more(None), 7);
        // Cut inside the value of its second extension.
        assert_eq!(coin.account_extensions_more(Some(Some(&account[..175]))), 7);
        assert_eq!(extensions_of_account(&account[..170]), Some(1));
        assert_eq!(coin.account_extensions_more(Some(Some(&[]))), 7);
        assert_eq!(extensions_of_account(&account[..165]), Some(0));
    }

    /// The parts add up: a Pro pool's buy of a bare coin, and with every
    /// part.
    #[test]
    fn the_parts_add_up() {
        let bare = Coin {
            len: 82,
            account_made_with: 1,
            ..Coin::default()
        };
        assert_eq!(units(PoolKind::Pro, true, &bare, 0), PRO_BUY);
        let rich = Coin {
            extensions: 2,
            transfer_fee: true,
            account_made_with: 2,
            len: 1_000,
        };
        assert_eq!(
            units(PoolKind::Standard, false, &rich, 3),
            STANDARD_SELL + EXTENDED + 2 * STANDARD_EXTENSION + STANDARD_TRANSFER_FEE + 8 + 420
        );
    }
}
