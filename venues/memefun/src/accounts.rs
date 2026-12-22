//! **The curve**, decoded from its bytes: what a trade reads of it.
//!
//! A curve is one account of [`CurveState::LEN`] bytes at an address of its
//! coin: the coin's mint and creator, the curve's two vaults, its virtual
//! and real reserves, the fees it owes, and the prices and fees it was
//! opened with, copied from the program's settings and frozen for its life.
//! So a trade reads this account and no other. Two of its fields, a time and
//! a flag of a removed design, are written by nothing and read by nothing.

use dad_venue::Address;

use crate::program::account;

fn u64_at(d: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        d.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

fn u16_at(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        d.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn key_at(d: &[u8], at: usize) -> Option<Address> {
    Address::try_from(d.get(at..at.checked_add(32)?)?).ok()
}

/// The fees of a trade, each in basis points of its SOL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rates {
    /// The coin's creator's, which the curve keeps until it is claimed.
    pub creator: u16,
    /// The program's, kept the same way.
    pub protocol: u16,
    /// The share that stays in the curve's reserves.
    pub liquidity: u16,
}

/// A curve's account, decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurveState {
    pub mint: Address,
    pub creator: Address,
    /// The token account the curve sells the coin from.
    pub token_vault: Address,
    /// The wrapped-SOL account that holds what the curve raised and the
    /// fees it owes.
    pub sol_vault: Address,
    /// The lamports the curve is priced as holding: [`crate::price`] works
    /// them out from the real ones.
    pub virtual_sol: u64,
    /// The coins the curve is priced as holding, which are those it holds.
    pub virtual_token: u64,
    /// The lamports the curve raised, the fees it owes apart.
    pub real_sol: u64,
    /// The coins the curve holds.
    pub real_token: u64,
    pub creator_fees_owed: u64,
    pub protocol_fees_owed: u64,
    /// The virtual lamports the curve opened with.
    pub initial_virtual_sol: u64,
    /// How much of the opening's virtual lamports a raised lamport retires,
    /// in ten-thousandths of a lamport.
    pub drain_bps: u16,
    /// The lamports raised from which the second fees are charged.
    pub fee_threshold: u64,
    /// The number of the formula the virtual lamports drain by.
    pub shape: i64,
    /// The fees under the threshold, and from it on.
    pub rates: [Rates; 2],
}

impl CurveState {
    pub const MINT_AT: usize = 8;
    pub const CREATOR_AT: usize = 40;
    pub const TOKEN_VAULT_AT: usize = 72;
    pub const SOL_VAULT_AT: usize = 104;
    pub const VIRTUAL_SOL_AT: usize = 136;
    pub const VIRTUAL_TOKEN_AT: usize = 144;
    pub const REAL_SOL_AT: usize = 152;
    pub const REAL_TOKEN_AT: usize = 160;
    pub const CREATOR_FEES_AT: usize = 194;
    pub const PROTOCOL_FEES_AT: usize = 202;
    pub const INITIAL_VIRTUAL_SOL_AT: usize = 210;
    pub const DRAIN_AT: usize = 218;
    pub const FEE_THRESHOLD_AT: usize = 220;
    pub const SHAPE_AT: usize = 228;
    pub const RATES_AT: usize = 236;
    /// The length of every curve's account.
    pub const LEN: usize = 248;

    /// The curve in `data`, or `None` for bytes that are not a curve's: of
    /// another length or another discriminator.
    pub fn decode(data: &[u8]) -> Option<CurveState> {
        if data.len() != Self::LEN || data.get(..8)? != account::BONDING_CURVE {
            return None;
        }
        let rates = |at: usize| {
            Some(Rates {
                creator: u16_at(data, at)?,
                protocol: u16_at(data, at + 2)?,
                liquidity: u16_at(data, at + 4)?,
            })
        };
        Some(CurveState {
            mint: key_at(data, Self::MINT_AT)?,
            creator: key_at(data, Self::CREATOR_AT)?,
            token_vault: key_at(data, Self::TOKEN_VAULT_AT)?,
            sol_vault: key_at(data, Self::SOL_VAULT_AT)?,
            virtual_sol: u64_at(data, Self::VIRTUAL_SOL_AT)?,
            virtual_token: u64_at(data, Self::VIRTUAL_TOKEN_AT)?,
            real_sol: u64_at(data, Self::REAL_SOL_AT)?,
            real_token: u64_at(data, Self::REAL_TOKEN_AT)?,
            creator_fees_owed: u64_at(data, Self::CREATOR_FEES_AT)?,
            protocol_fees_owed: u64_at(data, Self::PROTOCOL_FEES_AT)?,
            initial_virtual_sol: u64_at(data, Self::INITIAL_VIRTUAL_SOL_AT)?,
            drain_bps: u16_at(data, Self::DRAIN_AT)?,
            fee_threshold: u64_at(data, Self::FEE_THRESHOLD_AT)?,
            shape: u64_at(data, Self::SHAPE_AT)? as i64,
            rates: [rates(Self::RATES_AT)?, rates(Self::RATES_AT + 6)?],
        })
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
}
