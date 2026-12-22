//! **The wrapper's account**, decoded from its bytes.
//!
//! A wrapper (`WrappedToken`) is one Anchor account of [`Wrapper::LEN`]
//! bytes, written once, when it is made: the decimals of the wrapped
//! token, the multiplier (a power of ten), the token wrapped, the token
//! account that holds it, the wrapped token's mint, and the nonce of its
//! own address. No instruction of the program writes it again.

use dad_venue::Address;

use crate::program::WRAPPER;

fn key_at(d: &[u8], at: usize) -> Option<Address> {
    Address::try_from(d.get(at..at.checked_add(32)?)?).ok()
}

/// A wrapper's account, decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wrapper {
    /// The decimals of the wrapped token.
    pub decimals: u8,
    /// The wrapped atoms an atom of the underlying token is.
    pub multiplier: u64,
    /// The token wrapped, and the wrapper's account that holds it.
    pub underlying: Address,
    pub vault: Address,
    /// The wrapped token.
    pub wrapped: Address,
    /// The nonce of the wrapper's address ([`crate::program::wrapper`]).
    pub nonce: u8,
}

impl Wrapper {
    /// The length of every wrapper's account.
    pub const LEN: usize = 114;
    pub const DECIMALS_AT: usize = 8;
    pub const MULTIPLIER_AT: usize = 9;
    pub const UNDERLYING_AT: usize = 17;
    pub const VAULT_AT: usize = 49;
    pub const WRAPPED_AT: usize = 81;
    pub const NONCE_AT: usize = 113;

    /// The wrapper in `d`. `None` for bytes that are not one: another
    /// length or discriminator, a multiplier of nothing.
    pub fn decode(d: &[u8]) -> Option<Wrapper> {
        if d.len() != Wrapper::LEN || !d.starts_with(&WRAPPER) {
            return None;
        }
        let multiplier = d.get(Wrapper::MULTIPLIER_AT..Wrapper::UNDERLYING_AT)?;
        Some(Wrapper {
            decimals: *d.get(Wrapper::DECIMALS_AT)?,
            multiplier: u64::from_le_bytes(multiplier.try_into().ok()?),
            underlying: key_at(d, Wrapper::UNDERLYING_AT)?,
            vault: key_at(d, Wrapper::VAULT_AT)?,
            wrapped: key_at(d, Wrapper::WRAPPED_AT)?,
            nonce: *d.get(Wrapper::NONCE_AT)?,
        })
        .filter(|wrapper| wrapper.multiplier != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes() -> Vec<u8> {
        let mut d = vec![0u8; Wrapper::LEN];
        d[..8].copy_from_slice(&WRAPPER);
        d[Wrapper::DECIMALS_AT] = 9;
        d[Wrapper::MULTIPLIER_AT..][..8].copy_from_slice(&1_000u64.to_le_bytes());
        d[Wrapper::UNDERLYING_AT..][..32].copy_from_slice(&[1; 32]);
        d[Wrapper::VAULT_AT..][..32].copy_from_slice(&[2; 32]);
        d[Wrapper::WRAPPED_AT..][..32].copy_from_slice(&[3; 32]);
        d[Wrapper::NONCE_AT] = 254;
        d
    }

    /// Each field is read where the program writes it.
    #[test]
    fn a_wrapper_reads_each_field_at_its_place() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        assert_eq!(
            Wrapper::decode(&bytes()),
            Some(Wrapper {
                decimals: 9,
                multiplier: 1_000,
                underlying: key(1),
                vault: key(2),
                wrapped: key(3),
                nonce: 254,
            })
        );
    }

    /// Bytes of another length, another account or no multiplier are no
    /// wrapper.
    #[test]
    fn other_bytes_are_no_wrapper() {
        let good = bytes();
        for len in 0..good.len() {
            assert_eq!(Wrapper::decode(&good[..len]), None, "{len}");
        }
        let mut longer = good.clone();
        longer.push(0);
        assert_eq!(Wrapper::decode(&longer), None);
        let mut other = good.clone();
        other[0] ^= 1;
        assert_eq!(Wrapper::decode(&other), None);
        let mut nothing = good;
        nothing[Wrapper::MULTIPLIER_AT..][..8].fill(0);
        assert_eq!(Wrapper::decode(&nothing), None);
    }
}
