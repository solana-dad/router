//! **The curve**, decoded from its bytes: what a trade reads of it.
//!
//! A curve is one account of [`CurveState::LEN`] bytes at an address of its
//! coin: its creator, the coin's mint, the virtual VIRTUAL it is priced on
//! beside what it holds, the coins left at which it graduates, and where it
//! stands. What it holds of each side is in its two vaults.

use dad_venue::Address;

use crate::program::account;

fn u64_at(d: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        d.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

fn key_at(d: &[u8], at: usize) -> Option<Address> {
    Address::try_from(d.get(at..at.checked_add(32)?)?).ok()
}

/// Where a curve stands, as the program writes it: only an active one
/// trades.
pub mod state {
    /// Made, its launch not finished.
    pub const INITIALIZED: u8 = 0;
    pub const ACTIVE: u8 = 1;
    /// Sold down to its last coins: it waits for its pool.
    pub const GRADUATED: u8 = 2;
    /// Moved to its pool.
    pub const MIGRATED: u8 = 3;
}

/// A curve's account, decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurveState {
    pub creator: Address,
    pub mint: Address,
    /// The VIRTUAL the curve is priced as holding beside its own.
    pub virtual_quote: u64,
    /// The coins left at which a buy graduates the curve.
    pub graduates_at: u64,
    pub state: u8,
}

impl CurveState {
    pub const STATE_AT: usize = 88;
    /// The length of every curve's account.
    pub const LEN: usize = 90;

    /// The curve in `data`, or `None` for bytes that are not a curve's: of
    /// another length or another discriminator.
    pub fn decode(data: &[u8]) -> Option<CurveState> {
        if data.len() != Self::LEN || data.get(..8)? != account::VIRTUALS_POOL {
            return None;
        }
        Some(CurveState {
            creator: key_at(data, 8)?,
            mint: key_at(data, 40)?,
            virtual_quote: u64_at(data, 72)?,
            graduates_at: u64_at(data, 80)?,
            state: *data.get(Self::STATE_AT)?,
        })
    }

    /// `true` while the program trades the curve.
    pub const fn trades(&self) -> bool {
        self.state == state::ACTIVE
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
        curve[..8].copy_from_slice(&account::VIRTUALS_POOL);
        for byte in 0..=u8::MAX {
            curve[CurveState::STATE_AT] = byte;
            let decoded = CurveState::decode(&curve).unwrap();
            assert_eq!(decoded.trades(), byte == state::ACTIVE);
        }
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
