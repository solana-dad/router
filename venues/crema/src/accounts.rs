//! **Crema's accounts**: the pool, a tick array, and the map of the arrays
//! that hold a tick. All are packed, so a field is read at its byte.

use dad_num::cl::MAX_TICK;
use dad_venue::Address;

use crate::program::account;

/// The ticks of one array.
pub const TICKS_PER_ARRAY: u32 = 64;
/// A tick array's length.
pub const TICK_ARRAY_LEN: usize = TICKS_AT + TICKS_PER_ARRAY as usize * TICK_LEN;
/// The map's length: a bit an array, 6,944 of them.
pub const MAP_LEN: usize = MAP_AT + MAP_BYTES;

const MAP_AT: usize = 8;
const MAP_BYTES: usize = 868;
const TICKS_AT: usize = 44;
const TICK_LEN: usize = 133;

fn take<const N: usize>(data: &[u8], at: usize) -> Option<[u8; N]> {
    data.get(at..at.checked_add(N)?)?.try_into().ok()
}

fn address(data: &[u8], at: usize) -> Option<Address> {
    take::<32>(data, at).map(Address::new_from_array)
}

/// **A pool**, what a swap reads of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolState {
    pub config: Address,
    pub mint_a: Address,
    pub mint_b: Address,
    pub vault_a: Address,
    pub vault_b: Address,
    pub tick_spacing: u16,
    /// In hundredths of a basis point, taken from the input.
    pub fee_rate: u16,
    pub liquidity: u128,
    /// `√P` in Q64.64, B per A.
    pub sqrt_price: u128,
    pub tick: i32,
    /// `true` where the program's authority stopped the pool.
    pub paused: bool,
}

impl PoolState {
    /// The account's length.
    pub const LEN: usize = 748;
    /// Where the two mints sit, for a scan.
    pub const MINT_A_AT: usize = 40;
    pub const MINT_B_AT: usize = 72;

    /// The pool, `None` where the bytes are not one.
    pub fn decode(data: &[u8]) -> Option<PoolState> {
        if data.len() != PoolState::LEN || data.get(..8)? != account::POOL {
            return None;
        }
        let tick_spacing = u16::from_le_bytes(take(data, 168)?);
        if tick_spacing == 0 {
            return None;
        }
        Some(PoolState {
            config: address(data, 8)?,
            mint_a: address(data, PoolState::MINT_A_AT)?,
            mint_b: address(data, PoolState::MINT_B_AT)?,
            vault_a: address(data, 104)?,
            vault_b: address(data, 136)?,
            tick_spacing,
            fee_rate: u16::from_le_bytes(take(data, 172)?),
            liquidity: u128::from_le_bytes(take(data, 174)?),
            sqrt_price: u128::from_le_bytes(take(data, 190)?),
            tick: i32::from_le_bytes(take(data, 206)?),
            paused: *data.get(747)? != 0,
        })
    }

    /// **The place of `tick` among the ticks a position can end on**: how
    /// many spacings it is above the lowest, counted toward −∞. `None`
    /// under it.
    pub fn place(&self, tick: i32) -> Option<u32> {
        let spacing = i32::from(self.tick_spacing);
        u32::try_from(tick.div_euclid(spacing) + MAX_TICK / spacing).ok()
    }
}

/// The pool, the index and the tick spacing a tick array names, `None`
/// where the bytes are not one.
pub fn array_of(data: &[u8]) -> Option<(Address, u16, u16)> {
    if data.len() != TICK_ARRAY_LEN || data.get(..8)? != account::TICK_ARRAY {
        return None;
    }
    Some((
        address(data, 12)?,
        u16::from_le_bytes(take(data, 8)?),
        u16::from_le_bytes(take(data, 10)?),
    ))
}

/// **An initialized tick**: its `√P`, and the liquidity that starts there
/// (ends, where negative) as the price rises.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tick {
    pub index: i32,
    pub sqrt_price: u128,
    pub net: i128,
}

impl Tick {
    /// The tick at place `at` of an array, `None` where no position ends
    /// on it.
    pub fn read(array: &[u8], at: u32) -> Option<Tick> {
        if at >= TICKS_PER_ARRAY {
            return None;
        }
        let at = TICKS_AT + at as usize * TICK_LEN;
        let tick = array.get(at..at + TICK_LEN)?;
        if tick[0] == 0 {
            return None;
        }
        Some(Tick {
            index: i32::from_le_bytes(take(tick, 1)?),
            sqrt_price: u128::from_le_bytes(take(tick, 5)?),
            net: i128::from_le_bytes(take(tick, 21)?),
        })
    }
}

/// `true` where the bytes are a map.
pub fn is_map(data: &[u8]) -> bool {
    data.len() == MAP_LEN && data.get(..8) == Some(&account::TICK_ARRAY_MAP[..])
}

/// **The first array that holds a tick, from `index` on, itself
/// included**: downward where `down`, upward otherwise. `None` past the
/// last.
pub fn next_array(map: &[u8], index: u16, down: bool) -> Option<u16> {
    let bits = map.get(MAP_AT..)?;
    let mut byte = usize::from(index / 8);
    let mut held = if down {
        bits.get(byte)? & (0xff >> (7 - index % 8))
    } else {
        bits.get(byte)? & (0xff << (index % 8))
    };
    while held == 0 {
        byte = if down { byte.checked_sub(1)? } else { byte + 1 };
        held = *bits.get(byte)?;
    }
    let bit = if down {
        7 - held.leading_zeros()
    } else {
        held.trailing_zeros()
    };
    u16::try_from(byte * 8 + bit as usize).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The next array each way, itself first, across bytes and to the ends.
    #[test]
    fn the_map_says_the_next_array_each_way() {
        let mut map = vec![0u8; MAP_LEN];
        map[..8].copy_from_slice(&account::TICK_ARRAY_MAP);
        assert!(is_map(&map));
        let set = [0u16, 7, 8, 129, 6_943];
        for index in set {
            map[8 + usize::from(index / 8)] |= 1 << (index % 8);
        }
        for from in 0..6_944u16 {
            let down = set.iter().rev().find(|i| **i <= from).copied();
            let up = set.iter().find(|i| **i >= from).copied();
            assert_eq!(next_array(&map, from, true), down, "{from} down");
            assert_eq!(next_array(&map, from, false), up, "{from} up");
        }
        assert_eq!(next_array(&map, 6_944, false), None);
    }

    /// Bytes that are not a pool, an array or a map are none.
    #[test]
    fn other_bytes_are_no_account_of_the_program() {
        assert_eq!(PoolState::decode(&[0; PoolState::LEN]), None);
        assert_eq!(array_of(&[0; TICK_ARRAY_LEN]), None);
        assert!(!is_map(&[0; MAP_LEN]));
        assert_eq!(Tick::read(&[0; TICK_ARRAY_LEN], 0), None);
        let mut data = vec![0u8; PoolState::LEN];
        data[..8].copy_from_slice(&account::POOL);
        // No tick spacing: no pool.
        assert_eq!(PoolState::decode(&data), None);
        data[168] = 50;
        let state = PoolState::decode(&data).unwrap();
        assert_eq!((state.tick_spacing, state.paused), (50, false));
        assert_eq!(state.place(-443_600), Some(0));
        assert_eq!(state.place(-443_636), None);
        assert_eq!(state.place(-1), Some(8_871));
        assert!(PoolState::decode(&data[..PoolState::LEN - 1]).is_none());
    }
}
