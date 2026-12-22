//! **The program's accounts**, decoded from their bytes: the pool (its
//! coins, each with its reserves and its curve; the fee; whether it is
//! paused) and the config (the coins' rates).

use dad_venue::Address;

/// The pool account's Anchor discriminator.
pub const PREFIX: [u8; 8] = [239, 91, 93, 162, 171, 14, 42, 66];
/// The config account's Anchor discriminator.
pub const CONFIG_PREFIX: [u8; 8] = [230, 62, 124, 43, 102, 101, 88, 63];

fn bytes<const N: usize>(d: &[u8], at: usize) -> Option<[u8; N]> {
    d.get(at..at.checked_add(N)?)?.try_into().ok()
}

fn u32_at(d: &[u8], at: usize) -> Option<u32> {
    bytes(d, at).map(u32::from_le_bytes)
}

fn u64_at(d: &[u8], at: usize) -> Option<u64> {
    bytes(d, at).map(u64::from_le_bytes)
}

/// A `u128` of the account that is a `u64` in every pool: a curve's
/// number past one is a curve the module does not price.
fn narrow_at(d: &[u8], at: usize) -> Option<u64> {
    bytes(d, at)
        .map(u128::from_le_bytes)
        .and_then(|n| u64::try_from(n).ok())
}

fn key_at(d: &[u8], at: usize) -> Option<Address> {
    bytes(d, at).map(Address::new_from_array)
}

/// **A coin of a pool**: its reserve, the unit's reserve beside it, and
/// the curve the two trade on ([`crate::price`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Coin {
    /// The coin's reserve, and the unit's.
    pub x: u64,
    pub y: u64,
    /// The curve's amplitude and its two offsets, in millionths.
    pub amp: u64,
    pub a: u64,
    pub b: u64,
    /// What each side holds where the coin is worth one unit.
    pub liquidity: u64,
    pub mint: Address,
    pub vault: Address,
    /// The units a coin is worth, as the pool last read it.
    pub rate: (u32, u32),
    pub decimals: u8,
}

impl Coin {
    const LEN: usize = 368;

    fn at(d: &[u8], at: usize) -> Option<Coin> {
        let d = d.get(at..at.checked_add(Coin::LEN)?)?;
        Some(Coin {
            x: u64_at(d, 32)?,
            y: u64_at(d, 40)?,
            amp: narrow_at(d, 48)?,
            a: narrow_at(d, 64)?,
            b: narrow_at(d, 80)?,
            liquidity: narrow_at(d, 96)?,
            mint: key_at(d, 144)?,
            vault: key_at(d, 176)?,
            rate: (u32_at(d, 224)?, u32_at(d, 228)?),
            decimals: *d.get(232)?,
        })
    }
}

/// A pool's account, decoded for two of its coins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolState {
    pub coins: [Coin; 2],
    /// Their places among the pool's coins.
    pub places: [u8; 2],
    pub paused: bool,
    /// The part of an input that trades, a numerator and a denominator:
    /// the rest is the fee.
    pub kept: (u32, u32),
    /// The decimals the reserves are kept in.
    pub decimals: u8,
}

impl PoolState {
    pub const LEN: usize = 4024;
    pub const COINS_AT: usize = 152;
    /// The most coins a pool on chain has, and where one names their mints.
    pub const MOST: u8 = 3;
    pub const MINTS_AT: [usize; 3] = [
        PoolState::COINS_AT + 144,
        PoolState::COINS_AT + 144 + Coin::LEN,
        PoolState::COINS_AT + 144 + 2 * Coin::LEN,
    ];
    /// Its first bit pauses the pool's swaps.
    pub const STATUS_AT: usize = 3880;
    pub const FEE_AT: usize = 3884;
    pub const COUNT_AT: usize = 3893;

    /// How many pairs the coins make: one of two, three of three. `None`
    /// where the bytes are no pool, or one of another number of coins.
    pub fn pairs(d: &[u8]) -> Option<u16> {
        let pool = d.len() == PoolState::LEN && d.starts_with(&PREFIX);
        let coins = *d.get(PoolState::COUNT_AT).filter(|_| pool)?;
        (2..=PoolState::MOST)
            .contains(&coins)
            .then(|| u16::from(coins) * (u16::from(coins) - 1) / 2)
    }

    /// The pool an account's bytes say, on one of its pairs: the first two
    /// coins, then the first and the third, then the last two. `None` where
    /// the bytes are no pool the module knows, or it has no such pair.
    pub fn decode(d: &[u8], pair: u16) -> Option<PoolState> {
        if pair >= PoolState::pairs(d)? {
            return None;
        }
        let places = [[0u8, 1], [0, 2], [1, 2]][usize::from(pair)];
        let coin = |place: u8| Coin::at(d, PoolState::COINS_AT + Coin::LEN * usize::from(place));
        Some(PoolState {
            coins: [coin(places[0])?, coin(places[1])?],
            places,
            paused: u32_at(d, PoolState::STATUS_AT)? & 1 != 0,
            kept: (
                u32_at(d, PoolState::FEE_AT)?,
                u32_at(d, PoolState::FEE_AT + 4)?,
            ),
            decimals: *d.get(PoolState::COUNT_AT - 1)?,
        })
    }
}

/// How many coins' rates the config keeps.
const RATES: usize = 10;

/// **The config's rates**: the coins worth more than one unit, each with
/// what it is worth, a numerator and a denominator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rates([(Address, (u32, u32)); RATES]);

impl Rates {
    /// The rates an account's bytes say. `None` where they are no config.
    pub fn decode(d: &[u8]) -> Option<Rates> {
        const MINTS_AT: usize = 44;
        const NUMS_AT: usize = MINTS_AT + 32 * RATES;
        const DENS_AT: usize = NUMS_AT + 4 * RATES;
        if !d.starts_with(&CONFIG_PREFIX) {
            return None;
        }
        let mut rates = [(Address::default(), (1, 1)); RATES];
        for (i, rate) in rates.iter_mut().enumerate() {
            *rate = (
                key_at(d, MINTS_AT + 32 * i)?,
                (u32_at(d, NUMS_AT + 4 * i)?, u32_at(d, DENS_AT + 4 * i)?),
            );
        }
        Some(Rates(rates))
    }

    /// The rate of `mint`, where the config lists it.
    pub fn of(&self, mint: &Address) -> Option<(u32, u32)> {
        let listed = self.0.iter().find(|(listed, _)| listed == mint)?;
        Some(listed.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pool reads its fields where the IDL puts them, on each of its
    /// pairs; one of four coins is not opened.
    #[test]
    fn a_pool_reads_its_fields() {
        let mut d = vec![0u8; PoolState::LEN];
        d[..8].copy_from_slice(&PREFIX);
        for i in 0..3 {
            let at = PoolState::COINS_AT + Coin::LEN * i;
            let n = i as u64 + 1;
            for (field, value) in [(32, 10 * n), (40, 20 * n)] {
                d[at + field..at + field + 8].copy_from_slice(&value.to_le_bytes());
            }
            for (field, value) in [(48, 50_000u128), (64, 3), (80, 4), (96, 5)] {
                d[at + field..at + field + 16].copy_from_slice(&value.to_le_bytes());
            }
            d[at + 144..at + 176].fill(n as u8);
            d[at + 176..at + 208].fill(n as u8 + 10);
            d[at + 224..at + 228].copy_from_slice(&7u32.to_le_bytes());
            d[at + 228..at + 232].copy_from_slice(&8u32.to_le_bytes());
            d[at + 232] = 6;
        }
        d[PoolState::STATUS_AT] = 16;
        d[PoolState::FEE_AT..PoolState::FEE_AT + 4].copy_from_slice(&9_999u32.to_le_bytes());
        d[PoolState::FEE_AT + 4..PoolState::FEE_AT + 8].copy_from_slice(&10_000u32.to_le_bytes());
        d[PoolState::COUNT_AT - 1] = 6;
        d[PoolState::COUNT_AT] = 2;
        let pool = PoolState::decode(&d, 0).unwrap();
        let [first, second] = pool.coins;
        assert_eq!((first.x, first.y, second.x, second.y), (10, 20, 20, 40));
        assert_eq!((first.amp, first.a, first.b), (50_000, 3, 4));
        assert_eq!((first.liquidity, first.rate), (5, (7, 8)));
        assert_eq!(first.mint, Address::new_from_array([1; 32]));
        assert_eq!(second.vault, Address::new_from_array([12; 32]));
        for (at, n) in PoolState::MINTS_AT.into_iter().zip(1..) {
            assert_eq!(d[at..][..32], [n; 32]);
        }
        assert_eq!((pool.paused, pool.kept), (false, (9_999, 10_000)));
        assert_eq!((pool.decimals, second.decimals), (6, 6));
        d[PoolState::STATUS_AT] = 17;
        assert!(PoolState::decode(&d, 0).unwrap().paused);
        assert!(PoolState::decode(&d, 1).is_none());
        d[PoolState::COUNT_AT] = 3;
        assert_eq!(PoolState::pairs(&d), Some(3));
        for (pair, places) in [(0, [0, 1]), (1, [0, 2]), (2, [1, 2])] {
            let pool = PoolState::decode(&d, pair).unwrap();
            assert_eq!(pool.places, places);
            let xs = places.map(|place| 10 * (u64::from(place) + 1));
            assert_eq!(pool.coins.map(|coin| coin.x), xs);
        }
        assert!(PoolState::decode(&d, 3).is_none());
        d[PoolState::COUNT_AT] = 4;
        assert!(PoolState::decode(&d, 0).is_none());
    }

    /// The config's rate of a mint it lists, and none of another.
    #[test]
    fn the_config_states_a_mints_rate() {
        let mint = Address::new_from_array([9; 32]);
        let mut d = vec![0u8; 1480];
        assert_eq!(Rates::decode(&d), None);
        d[..8].copy_from_slice(&CONFIG_PREFIX);
        d[44 + 32..44 + 64].fill(9);
        d[368..372].copy_from_slice(&1_161u32.to_le_bytes());
        d[408..412].copy_from_slice(&1_000u32.to_le_bytes());
        let rates = Rates::decode(&d).unwrap();
        assert_eq!(rates.of(&mint), Some((1_161, 1_000)));
        assert_eq!(rates.of(&Address::new_from_array([8; 32])), None);
    }
}
