//! **The pool's account**, decoded from its bytes: what a trade reads of
//! it.
//!
//! ```text
//! discriminator @0, version @8, bump @9, status @10, base mint @11,
//! base decimals @43, quote mint @44, quote decimals @76, creator @77,
//! padding @109, base vault @141, quote vault @173, LP mint @205,
//! LP supply @237, base reserves @245, quote reserves @253,
//! quote ledger @261, created at @269, protocol owed @277,
//! creator owed @285, platform config @293, creator fee mode @325,
//! creator fee bps @326, reserved @328 (256 bytes)
//! ```

use dad_venue::Address;

use crate::program::account;

fn u16_at(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(at..at + 2)?.try_into().ok()?))
}

fn u64_at(d: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(d.get(at..at + 8)?.try_into().ok()?))
}

fn key_at(d: &[u8], at: usize) -> Option<Address> {
    Address::try_from(d.get(at..at + 32)?).ok()
}

/// A pool's account, decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolState {
    /// `0` while the pool trades; anything else is a pause.
    pub status: u8,
    pub base_mint: Address,
    pub base_decimals: u8,
    pub quote_mint: Address,
    pub quote_decimals: u8,
    pub creator: Address,
    pub base_vault: Address,
    pub quote_vault: Address,
    /// The reserves a trade is priced on: the pool's own count, not its
    /// vaults' balances, which also hold the fees it owes.
    pub base_reserves: u64,
    pub quote_reserves: u64,
    pub platform_config: Address,
    pub creator_fee_mode: u8,
    pub creator_fee_bps: u16,
}

impl PoolState {
    /// The length of every pool's account.
    pub const LEN: usize = 584;
    pub const STATUS_AT: usize = 10;
    pub const BASE_MINT_AT: usize = 11;
    pub const QUOTE_MINT_AT: usize = 44;
    pub const BASE_RESERVES_AT: usize = 245;
    pub const QUOTE_RESERVES_AT: usize = 253;

    /// The pool in `data`, or `None` for bytes that are not one's: of
    /// another length or discriminator.
    pub fn decode(data: &[u8]) -> Option<PoolState> {
        if data.len() != Self::LEN || data.get(..8)? != account::POOL {
            return None;
        }
        Some(PoolState {
            status: data[Self::STATUS_AT],
            base_mint: key_at(data, Self::BASE_MINT_AT)?,
            base_decimals: data[43],
            quote_mint: key_at(data, Self::QUOTE_MINT_AT)?,
            quote_decimals: data[76],
            creator: key_at(data, 77)?,
            base_vault: key_at(data, 141)?,
            quote_vault: key_at(data, 173)?,
            base_reserves: u64_at(data, Self::BASE_RESERVES_AT)?,
            quote_reserves: u64_at(data, Self::QUOTE_RESERVES_AT)?,
            platform_config: key_at(data, 293)?,
            creator_fee_mode: data[325],
            creator_fee_bps: u16::from_le_bytes([data[326], data[327]]),
        })
    }

    /// Whether the pool trades: not paused.
    pub const fn trades(&self) -> bool {
        self.status == 0
    }
}

/// **A platform's default partner config**, decoded from its bytes: the rates
/// a trade that names no partner pays beside the creator's, which send.fun
/// sets for each platform.
///
/// ```text
/// discriminator @0, partner @10, protocol fee bps @99,
/// LP fee bps @101 (399 bytes)
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartnerConfig {
    /// The program's fee, in basis points.
    pub protocol_fee_bps: u16,
    /// The fee left to the pool's LPs, in basis points.
    pub lp_fee_bps: u16,
}

impl PartnerConfig {
    pub const LEN: usize = 399;
    pub const PROTOCOL_FEE_AT: usize = 99;
    pub const LP_FEE_AT: usize = 101;

    /// `None` for bytes that are not a partner config's.
    pub fn decode(d: &[u8]) -> Option<PartnerConfig> {
        if d.len() != Self::LEN || !d.starts_with(&account::PARTNER_CONFIG) {
            return None;
        }
        Some(PartnerConfig {
            protocol_fee_bps: u16_at(d, Self::PROTOCOL_FEE_AT)?,
            lp_fee_bps: u16_at(d, Self::LP_FEE_AT)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No length and no byte makes the decoder panic; only a pool's length
    /// with its discriminator decodes.
    #[test]
    fn any_bytes_decode_or_are_refused_without_a_panic() {
        let mut pool = vec![0u8; PoolState::LEN];
        pool[..8].copy_from_slice(&account::POOL);
        assert!(PoolState::decode(&pool).is_some());
        for len in 0..PoolState::LEN + 9 {
            let bytes: Vec<u8> = (0..len).map(|i| i as u8).collect();
            assert_eq!(PoolState::decode(&bytes), None, "{len}");
        }
        for at in 0..8 {
            let mut other = pool.clone();
            other[at] ^= 1;
            assert_eq!(PoolState::decode(&other), None, "{at}");
        }
    }

    /// Only a partner config's length with its discriminator decodes.
    #[test]
    fn a_partner_config_is_told_from_other_bytes() {
        let mut config = vec![0u8; PartnerConfig::LEN];
        config[..8].copy_from_slice(&account::PARTNER_CONFIG);
        config[PartnerConfig::PROTOCOL_FEE_AT] = 200;
        assert_eq!(
            PartnerConfig::decode(&config).unwrap().protocol_fee_bps,
            200
        );
        assert_eq!(PartnerConfig::decode(&config[1..]), None);
        config[0] ^= 1;
        assert_eq!(PartnerConfig::decode(&config), None);
    }
}
