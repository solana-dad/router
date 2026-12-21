//! **The pair and its bin arrays**, decoded from their bytes: what a swap
//! reads of them. No decoder panics, on any bytes.
//!
//! A pair is one account of [`PairState::LEN`] bytes: its configuration,
//! bin step, mints, static fee parameters, active bin, volatility state,
//! protocol fees and hook. A bin array is one account of [`BIN_ARRAY_LEN`]
//! bytes: its pair, [`BINS_PER_ARRAY`] bins of 32 bytes (the bin's shares,
//! then its reserves of X and of Y), and its index. Bin `id` is in array
//! `id / 256`, at place `id % 256`.

use dad_venue::Address;

use crate::program::account;

/// The bins of an array.
pub const BINS_PER_ARRAY: u32 = 256;
/// The length of every bin array's account.
pub const BIN_ARRAY_LEN: usize = 8 + 32 + 256 * BIN_LEN + 4 + 12;
const BIN_LEN: usize = 32;
const BINS_AT: usize = 40;
const INDEX_AT: usize = BINS_AT + 256 * BIN_LEN;

fn u16_at(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        d.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn u32_at(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        d.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn u64_at(d: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        d.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

fn key_at(d: &[u8], at: usize) -> Option<Address> {
    Address::try_from(d.get(at..at.checked_add(32)?)?).ok()
}

/// **The fee parameters a pair states**: the static ones its bin step
/// gives it, and the volatility state its last swap left.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FeeState {
    pub base_factor: u16,
    pub filter_period: u16,
    pub decay_period: u16,
    pub reduction_factor: u16,
    pub variable_fee_control: u32,
    pub max_volatility_accumulator: u32,
    /// What the program keeps of each fee, in basis points: it moves no
    /// amount a trader sees.
    pub protocol_share: u16,
    /// The unix time of the last swap.
    pub time_last_updated: u64,
    pub volatility_accumulator: u32,
    pub volatility_reference: u32,
    pub id_reference: u32,
}

/// A pair's account, decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PairState {
    /// The price ratio of two bins side by side, in basis points.
    pub bin_step: u8,
    pub mint_x: Address,
    pub mint_y: Address,
    pub fee: FeeState,
    /// The bin a swap starts from.
    pub active_id: u32,
    /// The hook the pair calls on each swap, if it has one.
    pub hook: Option<Address>,
}

impl PairState {
    pub const BIN_STEP_AT: usize = 41;
    pub const MINT_X_AT: usize = 43;
    pub const MINT_Y_AT: usize = 75;
    pub const STATIC_FEE_AT: usize = 107;
    pub const ACTIVE_ID_AT: usize = 127;
    pub const DYNAMIC_FEE_AT: usize = 131;
    pub const HOOK_FLAG_AT: usize = 171;
    pub const HOOK_AT: usize = 172;
    /// The length of every pair's account.
    pub const LEN: usize = 204;

    /// The pair in `data`, or `None` for bytes that are not a pair's: of
    /// another length or discriminator, or a hook flag that is neither
    /// none (0) nor some (1).
    pub fn decode(data: &[u8]) -> Option<PairState> {
        if data.len() != Self::LEN || data.get(..8)? != account::PAIR {
            return None;
        }
        let s = Self::STATIC_FEE_AT;
        let d = Self::DYNAMIC_FEE_AT;
        Some(PairState {
            bin_step: *data.get(Self::BIN_STEP_AT)?,
            mint_x: key_at(data, Self::MINT_X_AT)?,
            mint_y: key_at(data, Self::MINT_Y_AT)?,
            fee: FeeState {
                base_factor: u16_at(data, s)?,
                filter_period: u16_at(data, s + 2)?,
                decay_period: u16_at(data, s + 4)?,
                reduction_factor: u16_at(data, s + 6)?,
                variable_fee_control: u32_at(data, s + 8)?,
                max_volatility_accumulator: u32_at(data, s + 12)?,
                protocol_share: u16_at(data, s + 16)?,
                time_last_updated: u64_at(data, d)?,
                volatility_accumulator: u32_at(data, d + 8)?,
                volatility_reference: u32_at(data, d + 12)?,
                id_reference: u32_at(data, d + 16)?,
            },
            active_id: u32_at(data, Self::ACTIVE_ID_AT)?,
            hook: match *data.get(Self::HOOK_FLAG_AT)? {
                0 => None,
                1 => Some(key_at(data, Self::HOOK_AT)?),
                _ => return None,
            },
        })
    }
}

/// **The pair and index of the bin array in `data`**, or `None` for bytes
/// that are not a bin array's.
pub fn array_of(data: &[u8]) -> Option<(Address, u32)> {
    if data.len() != BIN_ARRAY_LEN || data.get(..8)? != account::BIN_ARRAY {
        return None;
    }
    Some((key_at(data, 8)?, u32_at(data, INDEX_AT)?))
}

/// **What a bin holds**: its reserve of X and of Y.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Bin {
    pub x: u64,
    pub y: u64,
}

impl Bin {
    /// The bin at `place` (`0..256`) of the bin array in `data`, which
    /// [`array_of`] read.
    pub fn read(data: &[u8], place: u32) -> Option<Bin> {
        if place >= BINS_PER_ARRAY {
            return None;
        }
        let at = BINS_AT + place as usize * BIN_LEN + 16;
        Some(Bin {
            x: u64_at(data, at)?,
            y: u64_at(data, at + 8)?,
        })
    }

    /// What the bin sells to a swap: Y where X comes in.
    pub const fn out(&self, swap_for_y: bool) -> u64 {
        if swap_for_y {
            self.y
        } else {
            self.x
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> Vec<u8> {
        let mut pair = vec![0u8; PairState::LEN];
        pair[..8].copy_from_slice(&account::PAIR);
        pair
    }

    /// No length and no byte makes a decoder panic, and only a pair's
    /// length with its discriminator and a hook flag of 0 or 1 decodes.
    #[test]
    fn any_bytes_decode_or_are_refused_without_a_panic() {
        let mut bytes = pair();
        assert_eq!(PairState::decode(&bytes).map(|p| p.hook), Some(None));
        bytes[PairState::HOOK_FLAG_AT] = 1;
        bytes[PairState::HOOK_AT] = 9;
        assert!(PairState::decode(&bytes).unwrap().hook.is_some());
        bytes[PairState::HOOK_FLAG_AT] = 2;
        assert_eq!(PairState::decode(&bytes), None);
        for len in 0..PairState::LEN + 9 {
            let other: Vec<u8> = (0..len).map(|i| i as u8).collect();
            assert_eq!(PairState::decode(&other), None, "{len}");
            assert_eq!(array_of(&other), None, "{len}");
        }
        for at in 0..8 {
            let mut other = pair();
            other[at] ^= 1;
            assert_eq!(PairState::decode(&other), None, "{at}");
        }
        let mut array = vec![0u8; BIN_ARRAY_LEN];
        assert_eq!(array_of(&array), None);
        array[..8].copy_from_slice(&account::BIN_ARRAY);
        array[8] = 3;
        array[INDEX_AT..INDEX_AT + 4].copy_from_slice(&32_767u32.to_le_bytes());
        array[BINS_AT + 255 * 32 + 16] = 5;
        array[BINS_AT + 255 * 32 + 24] = 6;
        assert_eq!(array_of(&array).map(|(_, index)| index), Some(32_767));
        assert_eq!(Bin::read(&array, 255), Some(Bin { x: 5, y: 6 }));
        assert_eq!(Bin::read(&array, 256), None);
        assert_eq!(array_of(&array[..BIN_ARRAY_LEN - 1]), None);
    }

    /// The offsets of a pair, read from the program's layout: 8 bytes of
    /// discriminator, bump 1, configuration 32, step 1, step seed 1, two
    /// mints, 20 bytes of static fee, the active bin, 24 of volatility
    /// state, two protocol fees, then the hook as an option.
    #[test]
    fn a_pair_reads_each_field_at_its_offset() {
        let mut bytes = pair();
        bytes[41] = 100;
        bytes[43] = 1;
        bytes[75] = 2;
        bytes[107..109].copy_from_slice(&8_000u16.to_le_bytes());
        bytes[109..111].copy_from_slice(&120u16.to_le_bytes());
        bytes[111..113].copy_from_slice(&600u16.to_le_bytes());
        bytes[113..115].copy_from_slice(&5_000u16.to_le_bytes());
        bytes[115..119].copy_from_slice(&5_000u32.to_le_bytes());
        bytes[119..123].copy_from_slice(&200_000u32.to_le_bytes());
        bytes[123..125].copy_from_slice(&2_000u16.to_le_bytes());
        bytes[127..131].copy_from_slice(&8_388_382u32.to_le_bytes());
        bytes[131..139].copy_from_slice(&1_794_117_258u64.to_le_bytes());
        bytes[139..143].copy_from_slice(&110_000u32.to_le_bytes());
        bytes[143..147].copy_from_slice(&7u32.to_le_bytes());
        bytes[147..151].copy_from_slice(&8_388_374u32.to_le_bytes());
        let p = PairState::decode(&bytes).unwrap();
        assert_eq!((p.bin_step, p.active_id), (100, 8_388_382));
        assert_eq!((p.mint_x.as_ref()[0], p.mint_y.as_ref()[0]), (1, 2));
        assert_eq!(
            p.fee,
            FeeState {
                base_factor: 8_000,
                filter_period: 120,
                decay_period: 600,
                reduction_factor: 5_000,
                variable_fee_control: 5_000,
                max_volatility_accumulator: 200_000,
                protocol_share: 2_000,
                time_last_updated: 1_794_117_258,
                volatility_accumulator: 110_000,
                volatility_reference: 7,
                id_reference: 8_388_374,
            }
        );
    }
}
