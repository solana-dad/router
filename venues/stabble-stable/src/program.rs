//! **The programs' addresses, the address a vault signs as, and the
//! discriminator of the swap.**
//!
//! stabble's stable-swap program publishes its Anchor IDL on chain; its
//! pools keep their tokens in the token accounts of a vault of stabble's
//! vault program, which the pool program withdraws from as an address the
//! vault names.

use std::sync::{Arc, OnceLock};

use dad_token::pda;
use dad_venue::Address;

/// The program: stabble's Stable Swap.
pub const PROGRAM: Address = Address::from_str_const("swapNyd8XiQwJ6ianp9snpu4brUqFxadzvHebnAXjJZ");

/// stabble's vault program: it keeps the pools' tokens and pays out of
/// them when the pool program asks.
pub const VAULT_PROGRAM: Address =
    Address::from_str_const("vo1tWgqZMjG61Z2T9qUaMYKqZ75CYzMuaZ2LZP1n7HV");

/// **The address the vault at `vault` signs its token accounts as**, with
/// the bump the vault states (seeds `"vault_authority"` and the vault).
/// `None` where the bump gives no address.
pub fn vault_authority(vault: &Address, bump: u8) -> Option<Address> {
    pda::create(
        &[b"vault_authority", vault.as_ref(), &[bump]],
        &VAULT_PROGRAM,
    )
}

/// **The vault's authority, kept**: derived at a pool's first leg, and
/// again only where the vault states another bump. A pool opened again
/// shares its clone.
#[derive(Debug, Clone, Default)]
pub struct Authority(Arc<OnceLock<(Address, u8, Address)>>);

impl Authority {
    /// The authority of `vault` with `bump`, derived once.
    pub fn of(&self, vault: &Address, bump: u8) -> Option<Address> {
        match self.0.get() {
            Some(&(at, kept, authority)) if at == *vault && kept == bump => Some(authority),
            _ => {
                let authority = vault_authority(vault, bump)?;
                let _ = self.0.set((*vault, bump, authority));
                Some(authority)
            }
        }
    }
}

/// The Anchor discriminators of the instructions the module builds or
/// reads.
pub mod instruction {
    /// `swap_v2`: an optional exact input, the least output accepted, the
    /// two mints and both token programs named.
    pub const SWAP_V2: [u8; 8] = [43, 4, 237, 11, 26, 201, 30, 98];
    /// `swap`: the same, of the token program alone.
    pub const SWAP: [u8; 8] = [248, 198, 158, 145, 225, 117, 135, 200];
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The vault's authority is the address the vault program finds for
    /// the vault, with the bump it found.
    #[test]
    fn the_vault_authority_is_derived_from_the_vault_and_its_bump() {
        let vault = Address::new_from_array([7; 32]);
        let (found, bump) =
            pda::find(&[b"vault_authority", vault.as_ref()], &VAULT_PROGRAM).unwrap();
        assert_eq!(vault_authority(&vault, bump), Some(found));
    }
}
