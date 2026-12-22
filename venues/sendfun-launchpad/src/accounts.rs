//! **The curve's account**, decoded from its bytes: what a trade reads of
//! it.
//!
//! ```text
//! discriminator @0, version @8, bump @9, status @10, coin's mint @11,
//! coin's decimals @43, supply @44, opening virtual coins @52, opening
//! virtual quote @60, opening real coins @68, quote mint @76, quote
//! decimals @108, creator @109, padding @141, partner @173, coin vault
//! @205, quote vault @237, virtual coins @269, virtual quote @277, real
//! coins @285, real quote @293, created at @301, protocol owed @309,
//! creator owed @317, platform config @325, creator fee mode @357, creator
//! fee bps @358, the pool's creator fee bps @360, reserved @362 (256 bytes)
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

/// A curve's account, decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurveState {
    /// `0` while the curve trades; `1` paused, `2` moved to its pool.
    pub status: u8,
    pub base_mint: Address,
    pub base_decimals: u8,
    pub quote_mint: Address,
    pub partner: Address,
    pub base_vault: Address,
    pub quote_vault: Address,
    /// The reserves a trade is priced on.
    pub virtual_base: u64,
    pub virtual_quote: u64,
    /// The coins left to sell, and the quote raised: what a trade can take
    /// out.
    pub real_base: u64,
    pub real_quote: u64,
    pub platform_config: Address,
    pub creator_fee_mode: u8,
    pub creator_fee_bps: u16,
}

impl CurveState {
    /// The length of every curve's account.
    pub const LEN: usize = 618;
    pub const STATUS_AT: usize = 10;
    pub const BASE_MINT_AT: usize = 11;
    pub const QUOTE_MINT_AT: usize = 76;
    pub const REAL_BASE_AT: usize = 285;

    /// The curve in `data`, or `None` for bytes that are not one's: of
    /// another length or discriminator.
    pub fn decode(data: &[u8]) -> Option<CurveState> {
        if data.len() != Self::LEN || data.get(..8)? != account::BONDING_CURVE {
            return None;
        }
        Some(CurveState {
            status: data[Self::STATUS_AT],
            base_mint: key_at(data, Self::BASE_MINT_AT)?,
            base_decimals: data[43],
            quote_mint: key_at(data, Self::QUOTE_MINT_AT)?,
            partner: key_at(data, 173)?,
            base_vault: key_at(data, 205)?,
            quote_vault: key_at(data, 237)?,
            virtual_base: u64_at(data, 269)?,
            virtual_quote: u64_at(data, 277)?,
            real_base: u64_at(data, Self::REAL_BASE_AT)?,
            real_quote: u64_at(data, 293)?,
            platform_config: key_at(data, 325)?,
            creator_fee_mode: data[357],
            creator_fee_bps: u16_at(data, 358)?,
        })
    }

    /// Whether the curve trades: not paused nor moved, and coins left.
    pub const fn trades(&self) -> bool {
        self.status == 0 && self.real_base > 0
    }
}

/// **A platform's default partner config**, decoded from its bytes: the rate
/// a trade that names no partner pays beside the creator's, which send.fun
/// sets for each platform.
///
/// ```text
/// discriminator @0, partner @10, protocol fee bps @83 (399 bytes)
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartnerConfig {
    /// The program's fee, in basis points.
    pub protocol_fee_bps: u16,
}

impl PartnerConfig {
    pub const LEN: usize = 399;
    pub const PROTOCOL_FEE_AT: usize = 83;

    /// `None` for bytes that are not a partner config's.
    pub fn decode(d: &[u8]) -> Option<PartnerConfig> {
        if d.len() != Self::LEN || !d.starts_with(&account::PARTNER_CONFIG) {
            return None;
        }
        Some(PartnerConfig {
            protocol_fee_bps: u16_at(d, Self::PROTOCOL_FEE_AT)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No length and no byte makes the decoder panic; only a curve's length
    /// with its discriminator decodes.
    #[test]
    fn any_bytes_decode_or_are_refused_without_a_panic() {
        let mut curve = vec![0u8; CurveState::LEN];
        curve[..8].copy_from_slice(&account::BONDING_CURVE);
        assert!(CurveState::decode(&curve).is_some());
        for len in 0..CurveState::LEN + 9 {
            let bytes: Vec<u8> = (0..len).map(|i| i as u8).collect();
            assert_eq!(CurveState::decode(&bytes), None, "{len}");
        }
        for at in 0..8 {
            let mut other = curve.clone();
            other[at] ^= 1;
            assert_eq!(CurveState::decode(&other), None, "{at}");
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
