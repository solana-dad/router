//! **The market's account**, decoded from its bytes: what a trade reads of
//! it.
//!
//! ```text
//! discriminator @0, version @9, curve kind @10, flags @12, coin @46,
//! collateral @78, collateral's token program @110, vault @142,
//! creator's claim @206, buy fee @245, sell fee @249, team's share @261,
//! creator's share @263, least trade @267, curve parameters @277,
//! floor price @341, ramp start @357, ramp scalar @365, ramp end @381,
//! price at the ramp's start @389, shift @405, supply @421,
//! floor reserve @429, price reserve @437, debt @445, hinge @629,
//! reflection @637, debt from the price reserve @639, market kind @679
//! (725 bytes)
//! ```

use dad_venue::Address;

use crate::program::account;

fn bytes<const N: usize>(d: &[u8], at: usize) -> Option<[u8; N]> {
    d.get(at..at + N)?.try_into().ok()
}

fn key_at(d: &[u8], at: usize) -> Option<Address> {
    bytes::<32>(d, at).map(Address::from)
}

fn u64_at(d: &[u8], at: usize) -> Option<u64> {
    bytes(d, at).map(u64::from_le_bytes)
}

fn u128_at(d: &[u8], at: usize) -> Option<u128> {
    bytes(d, at).map(u128::from_le_bytes)
}

/// A market's account, decoded. Prices are Q64.64, atoms of the collateral
/// for an atom of the coin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MarketState {
    /// `0` a line, `1` a line and an exponential past a hinge.
    pub curve_kind: u8,
    pub flags: u16,
    pub coin: Address,
    pub collateral: Address,
    pub collateral_program: Address,
    pub vault: Address,
    pub creator_claim: Address,
    /// The two ways' fees, in millionths.
    pub buy_fee: u32,
    pub sell_fee: u32,
    /// The shares of a fee, in basis points of it: the rest is the floor's.
    pub team_share: u16,
    pub creator_share: u16,
    /// The least a trade is taken at, in atoms of the collateral.
    pub min_trade: u64,
    pub params: [i128; 4],
    pub floor_price: u128,
    pub ramp_start: u64,
    pub ramp_scalar: u128,
    pub ramp_end: u64,
    /// The curve's price where the ramp starts.
    pub start_price: u128,
    pub shift: i128,
    /// The coins in circulation: where the market stands on its curve.
    pub supply: u64,
    pub floor_reserve: u64,
    pub price_reserve: u64,
    pub debt: u64,
    pub debt_from_price: u64,
    pub hinge: u64,
    /// The tax of a coin that pays its holders, in basis points of a trade.
    pub reflection_bps: u16,
    /// `0` for a market, another for a launch, traded by instructions of
    /// its own.
    pub market_kind: u8,
}

impl MarketState {
    /// The length of every market's account.
    pub const LEN: usize = 725;
    pub const FLAGS_AT: usize = 12;
    pub const COIN_AT: usize = 46;
    pub const COLLATERAL_AT: usize = 78;
    pub const SUPPLY_AT: usize = 421;
    pub const PRICE_RESERVE_AT: usize = 437;

    /// The bits of [`MarketState::flags`] a trade reads.
    pub const CAN_BUY: u16 = 1;
    pub const CAN_SELL: u16 = 1 << 1;
    pub const SELF_HEALING: u16 = 1 << 8;

    /// The market in `d`, or `None` for bytes that are not one's: of another
    /// length or discriminator.
    pub fn decode(d: &[u8]) -> Option<MarketState> {
        if d.len() != Self::LEN || !d.starts_with(&account::MARKET) {
            return None;
        }
        let param = |i: usize| bytes(d, 277 + 16 * i).map(i128::from_le_bytes);
        Some(MarketState {
            curve_kind: d[10],
            flags: bytes(d, Self::FLAGS_AT).map(u16::from_le_bytes)?,
            coin: key_at(d, Self::COIN_AT)?,
            collateral: key_at(d, Self::COLLATERAL_AT)?,
            collateral_program: key_at(d, 110)?,
            vault: key_at(d, 142)?,
            creator_claim: key_at(d, 206)?,
            buy_fee: bytes(d, 245).map(u32::from_le_bytes)?,
            sell_fee: bytes(d, 249).map(u32::from_le_bytes)?,
            team_share: bytes(d, 261).map(u16::from_le_bytes)?,
            creator_share: bytes(d, 263).map(u16::from_le_bytes)?,
            min_trade: u64_at(d, 267)?,
            params: [param(0)?, param(1)?, param(2)?, param(3)?],
            floor_price: u128_at(d, 341)?,
            ramp_start: u64_at(d, 357)?,
            ramp_scalar: u128_at(d, 365)?,
            ramp_end: u64_at(d, 381)?,
            start_price: u128_at(d, 389)?,
            shift: bytes(d, 405).map(i128::from_le_bytes)?,
            supply: u64_at(d, Self::SUPPLY_AT)?,
            floor_reserve: u64_at(d, 429)?,
            price_reserve: u64_at(d, Self::PRICE_RESERVE_AT)?,
            debt: u64_at(d, 445)?,
            hinge: u64_at(d, 629)?,
            reflection_bps: bytes(d, 637).map(u16::from_le_bytes)?,
            debt_from_price: u64_at(d, 639)?,
            market_kind: d[679],
        })
    }

    pub const fn buys(&self) -> bool {
        self.flags & Self::CAN_BUY != 0
    }

    pub const fn sells(&self) -> bool {
        self.flags & Self::CAN_SELL != 0
    }

    /// Whether a buy is priced on the curve alone, without its floor.
    pub const fn heals(&self) -> bool {
        self.flags & Self::SELF_HEALING != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No length and no byte makes the decoder panic; only a market's length
    /// with its discriminator decodes.
    #[test]
    fn any_bytes_decode_or_are_refused_without_a_panic() {
        let mut market = vec![0u8; MarketState::LEN];
        market[..8].copy_from_slice(&account::MARKET);
        assert!(MarketState::decode(&market).is_some());
        for len in 0..MarketState::LEN + 9 {
            let bytes: Vec<u8> = (0..len).map(|i| i as u8).collect();
            assert_eq!(MarketState::decode(&bytes), None, "{len}");
        }
        for at in 0..8 {
            let mut other = market.clone();
            other[at] ^= 1;
            assert_eq!(MarketState::decode(&other), None, "{at}");
        }
    }
}
