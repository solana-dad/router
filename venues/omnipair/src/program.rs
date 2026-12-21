//! **The program**: its address, its accounts' discriminators, the seeds
//! of a pair's vaults and the discriminator of its swap.

use dad_token::pda;
use dad_venue::Address;

/// The program.
pub const PROGRAM: Address = Address::from_str_const("omnixgS8fnqHfCcTGKWj6JtKjzpJZ1Y5y9pyFkQDkYE");

/// The program's one account of the shares it keeps: the address of
/// [`AUTHORITY_SEED`].
pub const AUTHORITY: Address =
    Address::from_str_const("2SMS1Y4EAyL2dQLpXD6VJCrNbQJ2eQ2pN3qYcX1vim3E");
/// The seed of [`AUTHORITY`].
pub const AUTHORITY_SEED: &[u8] = b"futarchy_authority";

/// The account the program signs its events with: the address of
/// [`EVENT_AUTHORITY_SEED`].
pub const EVENT_AUTHORITY: Address =
    Address::from_str_const("FWdP9yTogKbuXvEqQNNHYw2TYm38MbinAZ2iTHeZWX8H");
/// The seed of [`EVENT_AUTHORITY`].
pub const EVENT_AUTHORITY_SEED: &[u8] = b"__event_authority";

/// The first seed of a vault of a pair's reserves; the pair and the mint
/// follow.
pub const VAULT_SEED: &[u8] = b"reserve_vault";

/// The vault of `mint` in `pair`, with the bump the pair states of it:
/// `None` for a bump that gives no address.
pub fn vault(pair: &Address, mint: &Address, bump: u8) -> Option<Address> {
    pda::create(
        &[VAULT_SEED, pair.as_ref(), mint.as_ref(), &[bump]],
        &PROGRAM,
    )
}

/// The discriminators of its accounts: `sha256("account:<name>")[..8]`.
pub mod account {
    pub const PAIR: [u8; 8] = [85, 72, 49, 176, 182, 228, 141, 82];
    pub const RATE_MODEL: [u8; 8] = [94, 3, 203, 219, 107, 137, 4, 162];
    pub const FUTARCHY_AUTHORITY: [u8; 8] = [175, 247, 160, 182, 140, 128, 211, 226];
}

/// Its instructions.
pub mod instruction {
    /// `swap`: `sha256("global:swap")[..8]`.
    pub const SWAP: [u8; 8] = [248, 198, 158, 145, 225, 117, 135, 200];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_two_accounts_are_the_addresses_of_their_seeds() {
        for (seed, address) in [
            (AUTHORITY_SEED, AUTHORITY),
            (EVENT_AUTHORITY_SEED, EVENT_AUTHORITY),
        ] {
            assert_eq!(
                pda::find(&[seed], &PROGRAM).map(|(found, _)| found),
                Some(address)
            );
        }
    }
}
