//! **The curve and the config**, decoded from their bytes: what a trade
//! reads of them.
//!
//! A curve is one account of [`CurveState::LEN`] bytes at an address of its
//! coin: the coin's creator and mint, the curve's two virtual reserves, its
//! graduation target and fee, the lamports and the tokens it holds, the
//! selector of its formula, its fee and its status. The config is the
//! program's one account; a trade reads its pause, its first field.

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

/// What a curve's status lets it do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// It trades.
    Trading,
    /// It reached its graduation target, and every later step of its
    /// migration: the program refuses every trade.
    Graduated,
}

impl Status {
    /// The status the program writes as `byte` (`Trading`, then
    /// `Graduated`, `PoolPriceCorrected`, `LiquidityProvisioned` and
    /// `LiquidityLocked`), or `None` for one it does not have.
    pub const fn of(byte: u8) -> Option<Status> {
        match byte {
            0 => Some(Status::Trading),
            1..=4 => Some(Status::Graduated),
            _ => None,
        }
    }
}

/// A curve's account, decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurveState {
    pub creator: Address,
    pub mint: Address,
    /// The lamports the curve is priced as holding before its first buy.
    pub virtual_sol_reserves: u64,
    /// The tokens the curve is priced as holding before its first buy:
    /// with the virtual lamports, the curve's constant product.
    pub virtual_token_reserves: u64,
    /// The lamports at which the curve stops selling.
    pub graduation_target: u64,
    pub graduation_fee: u64,
    /// The lamports the curve holds, its SOL vault's balance over rent.
    pub sol_reserves: u64,
    /// The tokens the curve holds.
    pub token_reserves: u64,
    /// The program's selector of its formula: 30 and 31 the two it has
    /// written, which price a buy from different tokens ([`crate::price`]).
    pub damping_term: u8,
    /// The fee a trade is charged, in basis points of its lamports.
    pub swap_fee_bps: u8,
    pub token_for_stakers_bps: u16,
    /// The byte of the status, as written: [`Status::of`] reads it.
    pub status: u8,
}

impl CurveState {
    /// The first status with the coin's pool on chain:
    /// `LiquidityProvisioned`.
    pub const PROVISIONED: u8 = 3;

    pub const MINT_AT: usize = 40;
    pub const VIRTUAL_SOL_AT: usize = 72;
    pub const VIRTUAL_TOKEN_AT: usize = 80;
    pub const GRADUATION_TARGET_AT: usize = 88;
    pub const GRADUATION_FEE_AT: usize = 96;
    pub const SOL_RESERVES_AT: usize = 104;
    pub const TOKEN_RESERVES_AT: usize = 112;
    pub const DAMPING_AT: usize = 120;
    pub const FEE_AT: usize = 121;
    pub const STAKERS_AT: usize = 122;
    pub const STATUS_AT: usize = 124;
    /// The length of every curve's account.
    pub const LEN: usize = 125;

    /// The curve in `data`, or `None` for bytes that are not a curve's: of
    /// another length or another discriminator.
    pub fn decode(data: &[u8]) -> Option<CurveState> {
        if data.len() != Self::LEN || data.get(..8)? != account::BONDING_CURVE {
            return None;
        }
        Some(CurveState {
            creator: key_at(data, 8)?,
            mint: key_at(data, Self::MINT_AT)?,
            virtual_sol_reserves: u64_at(data, Self::VIRTUAL_SOL_AT)?,
            virtual_token_reserves: u64_at(data, Self::VIRTUAL_TOKEN_AT)?,
            graduation_target: u64_at(data, Self::GRADUATION_TARGET_AT)?,
            graduation_fee: u64_at(data, Self::GRADUATION_FEE_AT)?,
            sol_reserves: u64_at(data, Self::SOL_RESERVES_AT)?,
            token_reserves: u64_at(data, Self::TOKEN_RESERVES_AT)?,
            damping_term: *data.get(Self::DAMPING_AT)?,
            swap_fee_bps: *data.get(Self::FEE_AT)?,
            token_for_stakers_bps: u16::from_le_bytes(
                data.get(Self::STAKERS_AT..Self::STAKERS_AT + 2)?
                    .try_into()
                    .ok()?,
            ),
            status: *data.get(Self::STATUS_AT)?,
        })
    }
}

/// The program's config, as far as a trade reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    /// Every trade of every curve is refused while it is set.
    pub is_paused: bool,
}

impl Config {
    /// Where the pause sits: the first field.
    pub const PAUSED_AT: usize = 8;

    /// The config in `data`, or `None` for bytes that are not the
    /// config's: another discriminator, or a pause that is no boolean.
    pub fn decode(data: &[u8]) -> Option<Config> {
        if data.get(..8)? != account::CONFIG {
            return None;
        }
        let is_paused = match *data.get(Self::PAUSED_AT)? {
            0 => false,
            1 => true,
            _ => return None,
        };
        Some(Config { is_paused })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No length and no byte makes a decoder panic; only a curve's length
    /// with its discriminator decodes as a curve, and only the config's
    /// discriminator and a boolean as the config.
    #[test]
    fn any_bytes_decode_or_are_refused_without_a_panic() {
        let mut curve = vec![0u8; CurveState::LEN];
        curve[..8].copy_from_slice(&account::BONDING_CURVE);
        assert!(CurveState::decode(&curve).is_some());
        for len in 0..CurveState::LEN + 9 {
            let bytes: Vec<u8> = (0..len).map(|i| i as u8).collect();
            assert_eq!(CurveState::decode(&bytes), None, "{len}");
            assert_eq!(Config::decode(&bytes), None, "{len}");
        }
        for at in 0..8 {
            let mut other = curve.clone();
            other[at] ^= 1;
            assert_eq!(CurveState::decode(&other), None, "{at}");
        }
        let mut config = vec![0u8; 9];
        config[..8].copy_from_slice(&account::CONFIG);
        assert_eq!(Config::decode(&config), Some(Config { is_paused: false }));
        config[8] = 1;
        assert_eq!(Config::decode(&config), Some(Config { is_paused: true }));
        config[8] = 2;
        assert_eq!(Config::decode(&config), None);
    }

    /// Every status the program writes reads, and no other.
    #[test]
    fn the_statuses_are_the_programs() {
        assert_eq!(Status::of(0), Some(Status::Trading));
        for byte in 1..=4 {
            assert_eq!(Status::of(byte), Some(Status::Graduated));
        }
        assert_eq!(Status::of(5), None);
    }
}
