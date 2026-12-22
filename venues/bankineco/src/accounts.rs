//! **The accounts a quote is priced on**, decoded without panicking: the
//! vault and the state of its two tranches. The layouts are the ones of
//! the program's IDL; every field is at a fixed place.

use dad_venue::Address;

/// The first eight bytes of a vault's account, and of its tranches'.
pub const VAULT_PREFIX: [u8; 8] = [211, 8, 232, 43, 2, 152, 117, 119];
pub const TRANCHES_PREFIX: [u8; 8] = [58, 61, 35, 146, 194, 219, 153, 37];

/// The decimals of every value the program keeps, of a price and of the
/// assets and shares the module opens.
pub const DECIMALS: u8 = 6;

fn bytes<const N: usize>(data: &[u8], at: usize) -> Option<[u8; N]> {
    data.get(at..)?.first_chunk().copied()
}

fn word(data: &[u8], at: usize) -> Option<u64> {
    bytes(data, at).map(u64::from_le_bytes)
}

fn when(data: &[u8], at: usize) -> Option<i64> {
    bytes(data, at).map(i64::from_le_bytes)
}

fn address(data: &[u8], at: usize) -> Option<Address> {
    bytes(data, at).map(Address::new_from_array)
}

fn fee(data: &[u8], at: usize) -> Option<u16> {
    bytes(data, at).map(u16::from_le_bytes)
}

/// **What the vault lets out in a while**: `most` in every `seconds`, of
/// which `used` since `start`. No limit where `most` is zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Limit {
    pub start: i64,
    pub seconds: u64,
    pub used: u64,
    pub most: u64,
}

/// A vault's account: the share it mints, the asset it mints it for, and
/// what both are worth.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vault {
    /// Whether its circuit breaker has stopped it.
    pub halted: bool,
    /// Whether two tranches hold a part of its value.
    pub tranched: bool,
    pub share: Address,
    pub share_decimals: u8,
    /// The fees of a deposit and of a withdrawal, in basis points.
    pub mint_fee_bps: u16,
    pub burn_fee_bps: u16,
    /// The most value a deposit may leave in it; none where zero.
    pub most_value: u64,
    /// How old the asset's price may be, in seconds; a day where it is not
    /// over zero.
    pub stale_after: i64,
    /// What it holds, in the program's dollars, and the shares there are.
    pub value: u64,
    pub shares: u64,
    pub limit: Limit,
    /// The base asset: the only one a swap takes or gives.
    pub asset: Address,
    pub asset_decimals: u8,
    /// Its price in the program's dollars, and when it was written.
    pub price: u64,
    pub priced_at: i64,
}

impl Vault {
    pub const LEN: usize = 10_016;
    pub const SHARE_AT: usize = 16;
    /// The first of its twelve holdings, which is the base asset's on
    /// every vault there is.
    pub const HOLDINGS_AT: usize = 2_256;
    const HOLDING_LEN: usize = 184;
    const HOLDINGS: usize = 12;

    /// `None` for an account of another shape, or a vault with no base
    /// asset.
    pub fn decode(data: &[u8]) -> Option<Vault> {
        if data.len() != Vault::LEN || !data.starts_with(&VAULT_PREFIX) {
            return None;
        }
        let base = (0..Vault::HOLDINGS)
            .map(|place| Vault::HOLDINGS_AT + place * Vault::HOLDING_LEN)
            .find(|at| data[at + 51] != 0)?;
        Some(Vault {
            share_decimals: data[9],
            halted: data[12] != 0,
            tranched: data[13] != 0,
            share: address(data, Vault::SHARE_AT)?,
            mint_fee_bps: fee(data, 96)?,
            burn_fee_bps: fee(data, 98)?,
            most_value: word(data, 656)?,
            stale_after: when(data, 664)?,
            value: word(data, 1_568)?,
            shares: word(data, 1_576)?,
            limit: Limit {
                start: when(data, 1_616)?,
                seconds: word(data, 1_624)?,
                used: word(data, 1_632)?,
                most: word(data, 1_640)?,
            },
            asset: address(data, base)?,
            price: word(data, base + 32)?,
            priced_at: when(data, base + 40)?,
            asset_decimals: data[base + 48],
        })
    }
}

/// The state of a vault's two tranches: the value each holds of the
/// vault's, which its shares have no part of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tranches {
    pub vault: Address,
    pub junior: u64,
    pub senior: u64,
}

impl Tranches {
    pub const LEN: usize = 816;
    pub const JUNIOR_AT: usize = 240;
    pub const SENIOR_AT: usize = 400;

    pub fn decode(data: &[u8]) -> Option<Tranches> {
        if data.len() != Tranches::LEN || !data.starts_with(&TRANCHES_PREFIX) {
            return None;
        }
        Some(Tranches {
            vault: address(data, 16)?,
            junior: word(data, Tranches::JUNIOR_AT)?,
            senior: word(data, Tranches::SENIOR_AT)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An account cut short, longer, or of another kind is refused, and so
    /// is a vault with no base asset.
    #[test]
    fn another_shape_is_no_vault_and_no_tranches() {
        let mut vault = vec![0; Vault::LEN];
        vault[..8].copy_from_slice(&VAULT_PREFIX);
        assert_eq!(Vault::decode(&vault), None);
        vault[Vault::HOLDINGS_AT + Vault::HOLDING_LEN + 51] = 1;
        assert!(Vault::decode(&vault).is_some());
        assert_eq!(Vault::decode(&vault[..Vault::LEN - 1]), None);
        vault[0] ^= 1;
        assert_eq!(Vault::decode(&vault), None);

        let mut tranches = vec![0; Tranches::LEN];
        assert_eq!(Tranches::decode(&tranches), None);
        tranches[..8].copy_from_slice(&TRANCHES_PREFIX);
        assert!(Tranches::decode(&tranches).is_some());
        assert_eq!(Tranches::decode(&tranches[1..]), None);
    }
}
