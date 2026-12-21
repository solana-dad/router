//! **The curve**, decoded from its bytes: what a trade reads of it.
//!
//! A curve is one account of [`CurveState::LEN`] bytes at an address of its
//! coin: its creator, the coin's mint, its two vaults, its real and virtual
//! reserves, the fees it owes and whether it has moved to its pool. Past
//! those fields it is padding.

use dad_venue::Address;

use crate::price::TARGET;
use crate::program::account;

fn u64_at(d: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        d.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

fn key_at(d: &[u8], at: usize) -> Option<Address> {
    Address::try_from(d.get(at..at.checked_add(32)?)?).ok()
}

/// A curve's account, decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurveState {
    pub creator: Address,
    pub base_mint: Address,
    pub base_vault: Address,
    pub quote_vault: Address,
    /// The coins the curve holds.
    pub base_reserve: u64,
    /// The lamports the curve raised, the fees it owes apart.
    pub quote_reserve: u64,
    /// The coins the curve is priced as holding.
    pub virtual_base: u64,
    /// The lamports the curve is priced as holding.
    pub virtual_quote: u64,
    pub creator_fee: u64,
    pub protocol_fee: u64,
    pub is_migrated: bool,
}

impl CurveState {
    pub const BASE_RESERVE_AT: usize = 136;
    pub const QUOTE_RESERVE_AT: usize = 144;
    pub const VIRTUAL_BASE_AT: usize = 152;
    pub const VIRTUAL_QUOTE_AT: usize = 160;
    pub const MIGRATED_AT: usize = 184;
    /// The length of every curve's account.
    pub const LEN: usize = 312;

    /// The curve in `data`, or `None` for bytes that are not a curve's: of
    /// another length or another discriminator.
    pub fn decode(data: &[u8]) -> Option<CurveState> {
        if data.len() != Self::LEN || data.get(..8)? != account::POOL {
            return None;
        }
        Some(CurveState {
            creator: key_at(data, 8)?,
            base_mint: key_at(data, 40)?,
            base_vault: key_at(data, 72)?,
            quote_vault: key_at(data, 104)?,
            base_reserve: u64_at(data, Self::BASE_RESERVE_AT)?,
            quote_reserve: u64_at(data, Self::QUOTE_RESERVE_AT)?,
            virtual_base: u64_at(data, Self::VIRTUAL_BASE_AT)?,
            virtual_quote: u64_at(data, Self::VIRTUAL_QUOTE_AT)?,
            creator_fee: u64_at(data, 168)?,
            protocol_fee: u64_at(data, 176)?,
            is_migrated: *data.get(Self::MIGRATED_AT)? != 0,
        })
    }

    /// `true` while the program trades the curve: until it raised its
    /// target, and never once it moved.
    pub const fn trades(&self) -> bool {
        !self.is_migrated && self.quote_reserve < TARGET
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No length and no byte makes the decoder panic; only a curve's length
    /// with its discriminator decodes as a curve.
    #[test]
    fn any_bytes_decode_or_are_refused_without_a_panic() {
        let mut curve = vec![0u8; CurveState::LEN];
        curve[..8].copy_from_slice(&account::POOL);
        assert!(CurveState::decode(&curve).is_some_and(|c| c.trades()));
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
}
