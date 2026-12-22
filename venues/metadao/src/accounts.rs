//! **The DAO's account**, decoded from its bytes: what a swap reads of it.
//!
//! The pool is in the account, one of two shapes by its first byte: the
//! spot market alone, or, while a proposal is decided, the spot market and
//! the two conditional ones, pass and fail. A market is 132 bytes: its
//! oracle, its two reserves and the fees it owes. After the markets come
//! the liquidity, the two mints and the two vaults, so where they sit
//! depends on the shape.

use dad_venue::Address;

use crate::price::{Markets, Reserves};
use crate::program::account;

/// A market's bytes, and where its reserves sit in them, the quote's first.
const MARKET_LEN: usize = 132;
const RESERVES_AT: usize = 100;
/// The byte that says the pool's shape, and where its first market starts.
pub const SHAPE_AT: usize = 8;
const MARKETS_AT: usize = SHAPE_AT + 1;

/// The shapes: no proposal decided, and one being decided.
pub mod shape {
    pub const SPOT: u8 = 0;
    pub const FUTARCHY: u8 = 1;
}

fn u64_at(d: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        d.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

fn key_at(d: &[u8], at: usize) -> Option<Address> {
    Address::try_from(d.get(at..at.checked_add(32)?)?).ok()
}

/// A DAO's account, decoded: its markets, mints and vaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dao {
    pub markets: Markets,
    pub base_mint: Address,
    pub quote_mint: Address,
    pub base_vault: Address,
    pub quote_vault: Address,
}

impl Dao {
    /// The length of every DAO's account.
    pub const LEN: usize = 1_264;
    /// Where the base's mint sits with no proposal decided, and with one;
    /// the quote's is the next 32 bytes.
    pub const BASE_MINT_AT: [usize; 2] = [Self::base_mint_at(1), Self::base_mint_at(3)];

    /// After the markets and the pool's liquidity, a u128.
    const fn base_mint_at(markets: usize) -> usize {
        MARKETS_AT + markets * MARKET_LEN + 16
    }

    /// The DAO in `data`, or `None` for bytes that are not one's: of another
    /// length, another discriminator or a shape the program does not have.
    pub fn decode(data: &[u8]) -> Option<Dao> {
        if data.len() != Self::LEN || data.get(..8)? != account::DAO {
            return None;
        }
        let market = |n: usize| -> Option<Reserves> {
            let at = MARKETS_AT + n * MARKET_LEN + RESERVES_AT;
            Some(Reserves {
                quote: u64_at(data, at)?,
                base: u64_at(data, at + 8)?,
            })
        };
        let (conditional, mints_at) = match *data.get(SHAPE_AT)? {
            shape::SPOT => (None, Self::base_mint_at(1)),
            shape::FUTARCHY => (Some([market(1)?, market(2)?]), Self::base_mint_at(3)),
            _ => return None,
        };
        let key = |n: usize| key_at(data, mints_at + n * 32);
        Some(Dao {
            markets: Markets {
                spot: market(0)?,
                conditional,
            },
            base_mint: key(0)?,
            quote_mint: key(1)?,
            base_vault: key(2)?,
            quote_vault: key(3)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No length and no byte makes the decoder panic; only a DAO's length
    /// with its discriminator and one of the two shapes decodes.
    #[test]
    fn any_bytes_decode_or_are_refused_without_a_panic() {
        let mut dao = vec![0u8; Dao::LEN];
        dao[..8].copy_from_slice(&account::DAO);
        for byte in 0..=u8::MAX {
            dao[SHAPE_AT] = byte;
            assert_eq!(
                Dao::decode(&dao).is_some(),
                byte == shape::SPOT || byte == shape::FUTARCHY,
                "{byte}"
            );
        }
        for len in 0..Dao::LEN + 9 {
            let bytes: Vec<u8> = (0..len).map(|i| i as u8).collect();
            assert_eq!(Dao::decode(&bytes), None, "{len}");
        }
        dao[SHAPE_AT] = shape::SPOT;
        for at in 0..8 {
            let mut other = dao.clone();
            other[at] ^= 1;
            assert_eq!(Dao::decode(&other), None, "{at}");
        }
    }

    /// The mints are read where a scan looks for them, in both shapes.
    #[test]
    fn the_mints_are_where_a_scan_looks() {
        for (byte, at) in [shape::SPOT, shape::FUTARCHY]
            .into_iter()
            .zip(Dao::BASE_MINT_AT)
        {
            let mut dao = vec![0u8; Dao::LEN];
            dao[..8].copy_from_slice(&account::DAO);
            dao[SHAPE_AT] = byte;
            dao[at..at + 32].fill(3);
            dao[at + 32..at + 64].fill(4);
            let read = Dao::decode(&dao).unwrap();
            assert_eq!(read.base_mint, Address::new_from_array([3; 32]));
            assert_eq!(read.quote_mint, Address::new_from_array([4; 32]));
        }
        assert_eq!(Dao::BASE_MINT_AT, [157, 421]);
    }
}
