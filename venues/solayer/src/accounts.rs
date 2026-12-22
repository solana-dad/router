//! **A vault's account**, decoded without panicking.

use dad_venue::Address;

/// The Anchor discriminator of a vault's account (`EndoAVS`).
pub const VAULT_PREFIX: [u8; 8] = [66, 168, 41, 177, 187, 11, 173, 123];

/// What a swap reads of a vault.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vault {
    /// The token it mints.
    pub token: Address,
    /// The token it holds, and the account it holds it in.
    pub asset: Address,
    pub holding: Address,
}

impl Vault {
    /// The length of every vault's account.
    pub const LEN: usize = 443;
    pub const TOKEN_AT: usize = 41;
    pub const ASSET_AT: usize = 73;
    const HOLDING_AT: usize = 105;

    /// `None` for an account of another shape.
    pub fn decode(data: &[u8]) -> Option<Vault> {
        if data.len() != Vault::LEN || !data.starts_with(&VAULT_PREFIX) {
            return None;
        }
        let address = |at: usize| {
            let bytes = data[at..].first_chunk().copied();
            bytes.map(Address::new_from_array)
        };
        Some(Vault {
            token: address(Vault::TOKEN_AT)?,
            asset: address(Vault::ASSET_AT)?,
            holding: address(Vault::HOLDING_AT)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The addresses are where the program writes them; another shape is
    /// no vault.
    #[test]
    fn a_vault_is_read_where_it_is_written() {
        let mut d = vec![0u8; Vault::LEN];
        assert_eq!(Vault::decode(&d), None);
        d[..8].copy_from_slice(&VAULT_PREFIX);
        d[41..73].fill(1);
        d[73..105].fill(2);
        d[105..137].fill(3);
        let key = |n| Address::new_from_array([n; 32]);
        let read = Vault {
            token: key(1),
            asset: key(2),
            holding: key(3),
        };
        assert_eq!(Vault::decode(&d), Some(read));
        assert_eq!(Vault::decode(&d[1..]), None);
    }
}
