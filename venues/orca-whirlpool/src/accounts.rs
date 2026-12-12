//! **The accounts a pool's quote and leg read**, decoded from their bytes:
//! the pool, its oracle where it has an adaptive fee, and its tick arrays
//! in both of their layouts.
//!
//! Every decoder checks the account's discriminator and its length, and
//! none reads a default for bytes that do not read. Whoever calls a
//! decoder checks the owner.

use dad_venue::Address;

use crate::program::account;
use crate::tick::TICKS_PER_ARRAY;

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

fn i32_at(d: &[u8], at: usize) -> Option<i32> {
    Some(i32::from_le_bytes(
        d.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn u64_at(d: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        d.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

fn u128_at(d: &[u8], at: usize) -> Option<u128> {
    Some(u128::from_le_bytes(
        d.get(at..at.checked_add(16)?)?.try_into().ok()?,
    ))
}

fn i128_at(d: &[u8], at: usize) -> Option<i128> {
    Some(i128::from_le_bytes(
        d.get(at..at.checked_add(16)?)?.try_into().ok()?,
    ))
}

fn key_at(d: &[u8], at: usize) -> Option<Address> {
    Address::try_from(d.get(at..at.checked_add(32)?)?).ok()
}

/// A pool's account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolState {
    /// The config the pool was made under: a seed of its address.
    pub whirlpools_config: Address,
    pub tick_spacing: u16,
    /// The index of the fee tier the pool was made with, a seed of its
    /// address: the tick spacing on a pool of a fixed fee.
    pub fee_tier_index: u16,
    /// The trade fee in millionths of the input. On a pool with an
    /// adaptive fee, the part of it that does not move.
    pub fee_rate: u16,
    /// The protocol's share of the trade fee, in ten-thousandths.
    pub protocol_fee_rate: u16,
    /// The liquidity in range at the current price.
    pub liquidity: u128,
    /// The square root of the price of token A in token B, Q64.64.
    pub sqrt_price: u128,
    pub tick_current: i32,
    /// The protocol's fees nobody collected yet, in each token.
    pub protocol_fee_owed_a: u64,
    pub protocol_fee_owed_b: u64,
    pub token_mint_a: Address,
    pub token_vault_a: Address,
    pub token_mint_b: Address,
    pub token_vault_b: Address,
    /// The chain's time when the pool's rewards were last counted: no swap
    /// at a clock before it.
    pub reward_last_updated_timestamp: u64,
    /// How many of the pool's three rewards have a mint: a swap counts
    /// each of them forward to the clock.
    pub rewards: u8,
}

impl PoolState {
    /// The bytes a pool's account has.
    pub const LEN: usize = 653;
    /// Where it keeps the liquidity in range and `√P`, each a `u128` LE.
    pub const LIQUIDITY_AT: u16 = 49;
    pub const SQRT_PRICE_AT: u16 = 65;
    /// Where the account keeps its two mints: token A's, then token B's.
    pub const MINT_A_AT: usize = 101;
    pub const MINT_B_AT: usize = 181;
    /// The pool's three rewards: where they start, and the bytes of each,
    /// which begin with its mint.
    const REWARDS: usize = 3;
    const REWARDS_AT: usize = 269;
    const REWARD_LEN: usize = 128;

    /// The pool from its account's bytes. `None` when they are not a
    /// pool's: another discriminator, or fewer bytes than a pool has.
    pub fn decode(d: &[u8]) -> Option<PoolState> {
        if d.get(..8)? != account::WHIRLPOOL || d.len() < Self::LEN {
            return None;
        }
        Some(PoolState {
            whirlpools_config: key_at(d, 8)?,
            tick_spacing: u16_at(d, 41)?,
            fee_tier_index: u16_at(d, 43)?,
            fee_rate: u16_at(d, 45)?,
            protocol_fee_rate: u16_at(d, 47)?,
            liquidity: u128_at(d, 49)?,
            sqrt_price: u128_at(d, 65)?,
            tick_current: i32_at(d, 81)?,
            protocol_fee_owed_a: u64_at(d, 85)?,
            protocol_fee_owed_b: u64_at(d, 93)?,
            token_mint_a: key_at(d, Self::MINT_A_AT)?,
            token_vault_a: key_at(d, 133)?,
            token_mint_b: key_at(d, Self::MINT_B_AT)?,
            token_vault_b: key_at(d, 213)?,
            reward_last_updated_timestamp: u64_at(d, 261)?,
            rewards: {
                let mut rewards = 0;
                for reward in 0..Self::REWARDS {
                    let mint = key_at(d, Self::REWARDS_AT + reward * Self::REWARD_LEN)?;
                    rewards += u8::from(mint != Address::default());
                }
                rewards
            },
        })
    }
}

/// What an adaptive fee is made of: the constants of its tier, and what
/// every swap leaves of the pool's recent movement.
///
/// The fee adds, to the pool's own rate, a rate that grows with the square
/// of a volatility accumulator: how many groups of `tick_group_size` ticks
/// the price is from a reference, on top of what is left of earlier
/// movement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdaptiveFee {
    /// Seconds: under it since the last update, the references stay.
    pub filter_period: u16,
    /// Seconds: past it, the volatility reference falls to zero.
    pub decay_period: u16,
    /// What of the accumulator the reference keeps between the two, in
    /// ten-thousandths.
    pub reduction_factor: u16,
    pub adaptive_fee_control_factor: u32,
    pub max_volatility_accumulator: u32,
    pub tick_group_size: u16,
    /// How many ticks a swap moves the price by to count as a major one.
    pub major_swap_threshold_ticks: u16,
    pub last_reference_update_timestamp: u64,
    pub last_major_swap_timestamp: u64,
    pub volatility_reference: u32,
    pub tick_group_index_reference: i32,
    pub volatility_accumulator: u32,
}

/// A pool's oracle: the account of a pool with an adaptive fee.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Oracle {
    /// The pool it belongs to.
    pub whirlpool: Address,
    /// No swap before the chain's clock reaches it.
    pub trade_enable_timestamp: u64,
    pub fee: AdaptiveFee,
}

impl Oracle {
    /// The bytes an oracle's account has.
    pub const LEN: usize = 254;

    /// The oracle from its account's bytes. `None` when they are not one:
    /// another discriminator, fewer bytes than an oracle has, or groups of
    /// no ticks, which no oracle the program made has.
    pub fn decode(d: &[u8]) -> Option<Oracle> {
        if d.get(..8)? != account::ORACLE || d.len() < Self::LEN {
            return None;
        }
        let fee = AdaptiveFee {
            filter_period: u16_at(d, 48)?,
            decay_period: u16_at(d, 50)?,
            reduction_factor: u16_at(d, 52)?,
            adaptive_fee_control_factor: u32_at(d, 54)?,
            max_volatility_accumulator: u32_at(d, 58)?,
            tick_group_size: u16_at(d, 62)?,
            major_swap_threshold_ticks: u16_at(d, 64)?,
            last_reference_update_timestamp: u64_at(d, 82)?,
            last_major_swap_timestamp: u64_at(d, 90)?,
            volatility_reference: u32_at(d, 98)?,
            tick_group_index_reference: i32_at(d, 102)?,
            volatility_accumulator: u32_at(d, 106)?,
        };
        if fee.tick_group_size == 0 {
            return None;
        }
        Some(Oracle {
            whirlpool: key_at(d, 8)?,
            trade_enable_timestamp: u64_at(d, 40)?,
            fee,
        })
    }
}

/// The bytes of a tick in an array of fixed length, and of an initialized
/// tick in a dynamic one: a byte that says whether it is initialized, its
/// net and gross liquidity, and five counters a quote does not read.
const TICK_LEN: usize = 113;

/// How a tick array lays its ticks out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// Eighty-eight ticks of [`TICK_LEN`] bytes, initialized or not.
    Fixed,
    /// A bit a tick says which are initialized: those are [`TICK_LEN`]
    /// bytes, the others one.
    Dynamic { bitmap: u128 },
}

/// **A tick array, read in place**, in either of the program's layouts. A
/// tick does not carry its index: its place does, the array's first tick
/// and so many tick spacings.
#[derive(Debug, Clone, Copy)]
pub struct TickArray<'a> {
    data: &'a [u8],
    pub start_tick: i32,
    /// The pool it belongs to.
    pub whirlpool: Address,
    layout: Layout,
}

impl<'a> TickArray<'a> {
    /// The bytes of an array of fixed length.
    pub const FIXED_LEN: usize = 8 + 4 + TICKS_PER_ARRAY as usize * TICK_LEN + 32;
    /// Where the ticks of an array of fixed length start.
    const FIXED_TICKS_AT: usize = 12;
    /// Where the bitmap of a dynamic array is, and where its ticks start.
    const DYNAMIC_BITMAP_AT: usize = 44;
    const DYNAMIC_TICKS_AT: usize = 60;
    /// The bits of a bitmap that stand for a tick.
    const BITMAP_MASK: u128 = (1 << TICKS_PER_ARRAY) - 1;

    /// The bytes of a dynamic array with `initialized` ticks initialized.
    pub const fn dynamic_len(initialized: usize) -> usize {
        Self::DYNAMIC_TICKS_AT + TICKS_PER_ARRAY as usize + (TICK_LEN - 1) * initialized
    }

    /// The array from its account's bytes. `None` when they are not a tick
    /// array's: neither discriminator, or a length that is not the
    /// layout's: 9,988 bytes for the fixed one; for the dynamic one, what
    /// its bitmap says of initialized ticks, a bitmap that names no tick
    /// past the eighty-eighth.
    ///
    /// That is not "no tick is initialized": a walk that took such bytes
    /// for an empty array would keep the liquidity where it changes.
    pub fn decode(data: &'a [u8]) -> Option<TickArray<'a>> {
        let discriminator = data.get(..8)?;
        let start_tick = i32_at(data, 8)?;
        let (layout, whirlpool) = if discriminator == account::TICK_ARRAY {
            if data.len() != Self::FIXED_LEN {
                return None;
            }
            (Layout::Fixed, key_at(data, Self::FIXED_LEN - 32)?)
        } else if discriminator == account::DYNAMIC_TICK_ARRAY {
            let bitmap = u128_at(data, Self::DYNAMIC_BITMAP_AT)?;
            if bitmap & !Self::BITMAP_MASK != 0
                || data.len() != Self::dynamic_len(bitmap.count_ones() as usize)
            {
                return None;
            }
            (Layout::Dynamic { bitmap }, key_at(data, 12)?)
        } else {
            return None;
        };
        Some(TickArray {
            data,
            start_tick,
            whirlpool,
            layout,
        })
    }

    /// `true` for an array as long as its initialized ticks make it.
    pub fn is_dynamic(&self) -> bool {
        matches!(self.layout, Layout::Dynamic { .. })
    }

    /// **Where the net liquidity of the tick at place `at` is**, an `i128`
    /// in the array's bytes: `None` where the tick is not initialized or
    /// the bytes do not say ([`TickArray::tick`]).
    pub fn net_at(&self, at: usize) -> Option<usize> {
        self.tick(at)??;
        let byte_at = match self.layout {
            Layout::Fixed => Self::FIXED_TICKS_AT + at * TICK_LEN,
            Layout::Dynamic { bitmap } => {
                let before = (bitmap & ((1 << at) - 1)).count_ones() as usize;
                Self::DYNAMIC_TICKS_AT + at + (TICK_LEN - 1) * before
            }
        };
        Some(byte_at + 1)
    }

    /// **The tick at place `at`** (0 to 87): `Some(None)` where it is not
    /// initialized, `Some(Some(net))` with its net liquidity where it is.
    /// `None` where the bytes do not say: a place past the array, a byte
    /// that is neither of the two a tick's state has, or, in a dynamic
    /// array, a tick whose own byte disagrees with the bitmap.
    pub fn tick(&self, at: usize) -> Option<Option<i128>> {
        if at >= TICKS_PER_ARRAY as usize {
            return None;
        }
        let (byte_at, initialized) = match self.layout {
            Layout::Fixed => {
                let byte_at = Self::FIXED_TICKS_AT + at * TICK_LEN;
                match *self.data.get(byte_at)? {
                    0 => (byte_at, false),
                    1 => (byte_at, true),
                    _ => return None,
                }
            }
            Layout::Dynamic { bitmap } => {
                // The ticks before this one: an initialized one is as long
                // as a fixed array's, the others a byte.
                let before = (bitmap & ((1 << at) - 1)).count_ones() as usize;
                let byte_at = Self::DYNAMIC_TICKS_AT + at + (TICK_LEN - 1) * before;
                let initialized = bitmap >> at & 1 == 1;
                if *self.data.get(byte_at)? != u8::from(initialized) {
                    return None;
                }
                (byte_at, initialized)
            }
        };
        if initialized {
            Some(Some(i128_at(self.data, byte_at + 1)?))
        } else {
            Some(None)
        }
    }
}

/// The bytes of a token account before its extensions, and the byte after
/// them that says "account".
const TOKEN_ACCOUNT_LEN: usize = 165;
const ACCOUNT_TYPE_ACCOUNT: u8 = 2;
/// The extension by which an account requires a memo on what it receives:
/// its type, and its one byte.
const MEMO_TRANSFER: u16 = 8;

/// **Whether a token account requires a memo on what it receives**: its
/// memo-transfer extension, set. `None` for bytes that are not a token
/// account's with its extensions well laid out: what they require is not
/// known.
pub fn requires_memo(data: &[u8]) -> Option<bool> {
    if data.len() == TOKEN_ACCOUNT_LEN {
        return Some(false);
    }
    if data.len() < TOKEN_ACCOUNT_LEN || data.get(TOKEN_ACCOUNT_LEN) != Some(&ACCOUNT_TYPE_ACCOUNT)
    {
        return None;
    }
    let mut rest = data.get(TOKEN_ACCOUNT_LEN + 1..)?;
    // An extension is its type, its length and its value; a type of zero,
    // or fewer bytes than a type and a length, is the end.
    while rest.len() >= 4 {
        let kind = u16_at(rest, 0)?;
        if kind == 0 {
            break;
        }
        let len = usize::from(u16_at(rest, 2)?);
        let value = rest.get(4..4usize.checked_add(len)?)?;
        if kind == MEMO_TRANSFER {
            return match value {
                [0] => Some(false),
                [1] => Some(true),
                _ => None,
            };
        }
        rest = rest.get(4 + len..)?;
    }
    Some(false)
}

/// The pool a tick array or an oracle names: what
/// [`Venue::pool_of`](dad_venue::Venue::pool_of) answers. `None` for bytes
/// that are neither.
pub fn pool_of(data: &[u8]) -> Option<Address> {
    if let Some(array) = TickArray::decode(data) {
        return Some(array.whirlpool);
    }
    Oracle::decode(data).map(|oracle| oracle.whirlpool)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    /// A pool's account with every field the decoder reads set to a value
    /// of its own.
    pub(crate) fn pool_bytes() -> Vec<u8> {
        let mut d = vec![0u8; PoolState::LEN];
        d[..8].copy_from_slice(&account::WHIRLPOOL);
        d[8..40].copy_from_slice(key(1).as_ref());
        d[40] = 254;
        d[41..43].copy_from_slice(&64u16.to_le_bytes());
        d[43..45].copy_from_slice(&1_025u16.to_le_bytes());
        d[45..47].copy_from_slice(&3_000u16.to_le_bytes());
        d[47..49].copy_from_slice(&1_300u16.to_le_bytes());
        d[49..65].copy_from_slice(&0x0102_0304_0506_0708_090a_0b0c_0d0e_0f10u128.to_le_bytes());
        d[65..81].copy_from_slice(&0x1112_1314_1516_1718_191a_1b1c_1d1e_1f20u128.to_le_bytes());
        d[81..85].copy_from_slice(&(-12_345i32).to_le_bytes());
        d[85..93].copy_from_slice(&0x2122_2324_2526_2728u64.to_le_bytes());
        d[93..101].copy_from_slice(&0x3132_3334_3536_3738u64.to_le_bytes());
        d[101..133].copy_from_slice(key(2).as_ref());
        d[133..165].copy_from_slice(key(3).as_ref());
        d[181..213].copy_from_slice(key(4).as_ref());
        d[213..245].copy_from_slice(key(5).as_ref());
        d[261..269].copy_from_slice(&0x4142_4344_4546_4748u64.to_le_bytes());
        // Two of the three rewards have a mint: the first and the last.
        d[269..301].copy_from_slice(key(6).as_ref());
        d[269 + 2 * 128..301 + 2 * 128].copy_from_slice(key(7).as_ref());
        d
    }

    /// Every field is read from its own bytes.
    #[test]
    fn a_pool_reads_each_field_from_its_own_bytes() {
        let pool = PoolState::decode(&pool_bytes()).unwrap();
        assert_eq!(
            pool,
            PoolState {
                whirlpools_config: key(1),
                tick_spacing: 64,
                fee_tier_index: 1_025,
                fee_rate: 3_000,
                protocol_fee_rate: 1_300,
                liquidity: 0x0102_0304_0506_0708_090a_0b0c_0d0e_0f10,
                sqrt_price: 0x1112_1314_1516_1718_191a_1b1c_1d1e_1f20,
                tick_current: -12_345,
                protocol_fee_owed_a: 0x2122_2324_2526_2728,
                protocol_fee_owed_b: 0x3132_3334_3536_3738,
                token_mint_a: key(2),
                token_vault_a: key(3),
                token_mint_b: key(4),
                token_vault_b: key(5),
                reward_last_updated_timestamp: 0x4142_4344_4546_4748,
                rewards: 2,
            }
        );
        // A byte between two fields belongs to neither: every byte the
        // decoder reads changes the pool, and no other does. A reward's
        // mint is read for whether it is one: its bytes are held below.
        let read: Vec<std::ops::Range<usize>> = vec![
            8..40,
            41..49,
            49..65,
            65..81,
            81..85,
            85..101,
            101..133,
            133..165,
            181..213,
            213..245,
            261..269,
        ];
        let reward_mints = [269..301usize, 397..429, 525..557];
        for at in 8..PoolState::LEN {
            if reward_mints.iter().any(|r| r.contains(&at)) {
                continue;
            }
            let mut d = pool_bytes();
            d[at] ^= 0x80;
            let changed = PoolState::decode(&d).unwrap() != pool;
            assert_eq!(changed, read.iter().any(|r| r.contains(&at)), "byte {at}");
        }
        // A reward counts where any byte of its mint is set, and the three
        // are counted each from its own mint.
        for (reward, mint) in reward_mints.iter().enumerate() {
            for at in mint.clone() {
                let mut d = pool_bytes();
                d[mint.clone()].fill(0);
                let without = PoolState::decode(&d).unwrap().rewards;
                assert_eq!(without, if reward == 1 { 2 } else { 1 }, "reward {reward}");
                d[at] = 1;
                assert_eq!(
                    PoolState::decode(&d).unwrap().rewards,
                    without + 1,
                    "byte {at}"
                );
            }
        }
        let mut none = pool_bytes();
        none[269..PoolState::LEN].fill(0);
        assert_eq!(PoolState::decode(&none).unwrap().rewards, 0);
    }

    /// Another discriminator is not a pool, and neither are fewer bytes
    /// than a pool has; more are, as the program reads them.
    #[test]
    fn a_pool_is_its_discriminator_and_its_length() {
        let d = pool_bytes();
        assert!(PoolState::decode(&d).is_some());
        for len in [0, 7, 8, 100, PoolState::LEN - 1] {
            assert!(PoolState::decode(&d[..len]).is_none(), "{len} bytes");
        }
        let mut longer = d.clone();
        longer.extend_from_slice(&[7; 40]);
        assert_eq!(PoolState::decode(&longer), PoolState::decode(&d));
        for at in 0..8 {
            let mut other = d.clone();
            other[at] ^= 1;
            assert!(PoolState::decode(&other).is_none(), "byte {at}");
        }
        let mut oracle = d.clone();
        oracle[..8].copy_from_slice(&account::ORACLE);
        assert!(PoolState::decode(&oracle).is_none());
    }

    pub(crate) fn oracle_bytes(pool: Address, fee: &AdaptiveFee, trade_enable: u64) -> Vec<u8> {
        let mut d = vec![0u8; Oracle::LEN];
        d[..8].copy_from_slice(&account::ORACLE);
        d[8..40].copy_from_slice(pool.as_ref());
        d[40..48].copy_from_slice(&trade_enable.to_le_bytes());
        d[48..50].copy_from_slice(&fee.filter_period.to_le_bytes());
        d[50..52].copy_from_slice(&fee.decay_period.to_le_bytes());
        d[52..54].copy_from_slice(&fee.reduction_factor.to_le_bytes());
        d[54..58].copy_from_slice(&fee.adaptive_fee_control_factor.to_le_bytes());
        d[58..62].copy_from_slice(&fee.max_volatility_accumulator.to_le_bytes());
        d[62..64].copy_from_slice(&fee.tick_group_size.to_le_bytes());
        d[64..66].copy_from_slice(&fee.major_swap_threshold_ticks.to_le_bytes());
        d[82..90].copy_from_slice(&fee.last_reference_update_timestamp.to_le_bytes());
        d[90..98].copy_from_slice(&fee.last_major_swap_timestamp.to_le_bytes());
        d[98..102].copy_from_slice(&fee.volatility_reference.to_le_bytes());
        d[102..106].copy_from_slice(&fee.tick_group_index_reference.to_le_bytes());
        d[106..110].copy_from_slice(&fee.volatility_accumulator.to_le_bytes());
        d
    }

    const FEE: AdaptiveFee = AdaptiveFee {
        filter_period: 0x0102,
        decay_period: 0x0304,
        reduction_factor: 0x0506,
        adaptive_fee_control_factor: 0x0708_090a,
        max_volatility_accumulator: 0x0b0c_0d0e,
        tick_group_size: 0x0f10,
        major_swap_threshold_ticks: 0x3d3e,
        last_reference_update_timestamp: 0x1112_1314_1516_1718,
        last_major_swap_timestamp: 0x191a_1b1c_1d1e_1f20,
        volatility_reference: 0x2122_2324,
        tick_group_index_reference: -0x2526_2728,
        volatility_accumulator: 0x292a_2b2c,
    };

    /// Every field of an oracle is read from its own bytes, and the bytes
    /// between them and after them are nobody's.
    #[test]
    fn an_oracle_reads_each_field_from_its_own_bytes() {
        let d = oracle_bytes(key(9), &FEE, 0x3132_3334_3536_3738);
        let oracle = Oracle::decode(&d).unwrap();
        assert_eq!(
            oracle,
            Oracle {
                whirlpool: key(9),
                trade_enable_timestamp: 0x3132_3334_3536_3738,
                fee: FEE,
            }
        );
        let read = [8..48usize, 48..66, 82..110];
        for at in 8..Oracle::LEN {
            let mut other = d.clone();
            other[at] ^= 0x80;
            let changed = Oracle::decode(&other) != Some(oracle);
            assert_eq!(changed, read.iter().any(|r| r.contains(&at)), "byte {at}");
        }
    }

    /// Another discriminator is not an oracle, nor fewer bytes than one
    /// has, nor one whose groups are of no ticks.
    #[test]
    fn an_oracle_is_its_discriminator_its_length_and_groups_of_some_ticks() {
        let d = oracle_bytes(key(9), &FEE, 0);
        assert!(Oracle::decode(&d).is_some());
        for len in [0, 7, 8, 110, Oracle::LEN - 1] {
            assert!(Oracle::decode(&d[..len]).is_none(), "{len} bytes");
        }
        let mut longer = d.clone();
        longer.push(1);
        assert_eq!(Oracle::decode(&longer), Oracle::decode(&d));
        for at in 0..8 {
            let mut other = d.clone();
            other[at] ^= 1;
            assert!(Oracle::decode(&other).is_none(), "byte {at}");
        }
        let no_groups = AdaptiveFee {
            tick_group_size: 0,
            ..FEE
        };
        assert!(Oracle::decode(&oracle_bytes(key(9), &no_groups, 0)).is_none());
        let one = AdaptiveFee {
            tick_group_size: 1,
            ..FEE
        };
        assert!(Oracle::decode(&oracle_bytes(key(9), &one, 0)).is_some());
    }

    /// An array of fixed length with the ticks at `initialized` places
    /// initialized, each with a net liquidity of its place plus one,
    /// negative at odd places.
    pub(crate) fn fixed_array(pool: Address, start_tick: i32, initialized: &[usize]) -> Vec<u8> {
        let mut d = vec![0u8; TickArray::FIXED_LEN];
        d[..8].copy_from_slice(&account::TICK_ARRAY);
        d[8..12].copy_from_slice(&start_tick.to_le_bytes());
        for &at in initialized {
            let byte_at = 12 + at * TICK_LEN;
            d[byte_at] = 1;
            d[byte_at + 1..byte_at + 17].copy_from_slice(&net_of(at).to_le_bytes());
        }
        d[TickArray::FIXED_LEN - 32..].copy_from_slice(pool.as_ref());
        d
    }

    /// The same array in the dynamic layout.
    pub(crate) fn dynamic_array(pool: Address, start_tick: i32, initialized: &[usize]) -> Vec<u8> {
        let mut d = Vec::new();
        d.extend_from_slice(&account::DYNAMIC_TICK_ARRAY);
        d.extend_from_slice(&start_tick.to_le_bytes());
        d.extend_from_slice(pool.as_ref());
        let bitmap = initialized.iter().fold(0u128, |bits, at| bits | 1 << at);
        d.extend_from_slice(&bitmap.to_le_bytes());
        for at in 0..TICKS_PER_ARRAY as usize {
            if initialized.contains(&at) {
                d.push(1);
                d.extend_from_slice(&net_of(at).to_le_bytes());
                d.extend_from_slice(&[0xEE; TICK_LEN - 17]);
            } else {
                d.push(0);
            }
        }
        d
    }

    pub(crate) fn net_of(at: usize) -> i128 {
        let net = (at as i128 + 1) << 70;
        if at % 2 == 1 {
            -net
        } else {
            net
        }
    }

    /// The two layouts say the same ticks, at every place, for arrays with
    /// no tick initialized, a few, and all of them.
    #[test]
    fn the_two_layouts_read_alike() {
        let some = [0, 1, 7, 40, 41, 86, 87];
        let all: Vec<usize> = (0..88).collect();
        for initialized in [&[][..], &some[..], &[87][..], &[0][..], &all[..]] {
            let fixed = fixed_array(key(7), -9_600, initialized);
            let dynamic = dynamic_array(key(7), -9_600, initialized);
            assert_eq!(dynamic.len(), TickArray::dynamic_len(initialized.len()));
            for bytes in [&fixed, &dynamic] {
                let array = TickArray::decode(bytes).unwrap();
                assert_eq!((array.start_tick, array.whirlpool), (-9_600, key(7)));
                for at in 0..88 {
                    let want = initialized.contains(&at).then(|| net_of(at));
                    assert_eq!(array.tick(at), Some(want), "place {at}");
                }
                assert_eq!(array.tick(88), None);
                assert_eq!(array.tick(usize::MAX), None);
            }
        }
        assert_eq!(TickArray::FIXED_LEN, 9_988);
        assert_eq!(TickArray::dynamic_len(0), 148);
        assert_eq!(TickArray::dynamic_len(88), 10_004);
    }

    /// Bytes that are not a tick array's are not an empty one: another
    /// discriminator, a length that is not the layout's, a bitmap that
    /// names a tick the array does not have.
    #[test]
    fn bytes_that_are_not_an_array_are_not_an_empty_one() {
        let fixed = fixed_array(key(7), 0, &[3]);
        let dynamic = dynamic_array(key(7), 0, &[3]);
        for len in [0, 8, 11, 12, 147, 9_987] {
            assert!(TickArray::decode(&fixed[..len]).is_none(), "{len}");
        }
        let mut longer = fixed.clone();
        longer.push(0);
        assert!(TickArray::decode(&longer).is_none());
        // A dynamic array is as long as its bitmap says, to the byte.
        assert!(TickArray::decode(&dynamic[..dynamic.len() - 1]).is_none());
        let mut longer = dynamic.clone();
        longer.push(0);
        assert!(TickArray::decode(&longer).is_none());
        assert!(TickArray::decode(&dynamic[..59]).is_none());
        // A bit past the eighty-eighth tick, with the bytes it would take.
        let mut past = dynamic.clone();
        past[44 + 11] |= 1;
        past.extend_from_slice(&[0; TICK_LEN - 1]);
        assert!(TickArray::decode(&past).is_none());
        let mut other = fixed.clone();
        other[..8].copy_from_slice(&account::WHIRLPOOL);
        assert!(TickArray::decode(&other).is_none());
        // A dynamic array under the fixed discriminator is too short for
        // it, and the other way round too long.
        let mut swapped = dynamic.clone();
        swapped[..8].copy_from_slice(&account::TICK_ARRAY);
        assert!(TickArray::decode(&swapped).is_none());
        let mut swapped = fixed.clone();
        swapped[..8].copy_from_slice(&account::DYNAMIC_TICK_ARRAY);
        assert!(TickArray::decode(&swapped).is_none());
    }

    /// A tick whose bytes do not say whether it is initialized has no
    /// answer: a state byte that is neither, and in a dynamic array a
    /// tick's own byte against the bitmap.
    #[test]
    fn a_tick_that_does_not_read_is_not_an_uninitialized_one() {
        let mut fixed = fixed_array(key(7), 0, &[3]);
        fixed[12 + 5 * TICK_LEN] = 2;
        let array = TickArray::decode(&fixed).unwrap();
        assert_eq!(array.tick(5), None);
        assert_eq!(array.tick(3), Some(Some(net_of(3))));
        assert_eq!(array.tick(4), Some(None));
        // Place 3 is at byte 60 + 3; the next place follows its 113 bytes.
        let mut dynamic = dynamic_array(key(7), 0, &[3]);
        dynamic[63] = 0;
        assert_eq!(TickArray::decode(&dynamic).unwrap().tick(3), None);
        let mut dynamic = dynamic_array(key(7), 0, &[3]);
        dynamic[62] = 1;
        let array = TickArray::decode(&dynamic).unwrap();
        assert_eq!(array.tick(2), None);
        assert_eq!(array.tick(3), Some(Some(net_of(3))));
        dynamic[62] = 0;
        dynamic[63 + TICK_LEN] = 1;
        assert_eq!(TickArray::decode(&dynamic).unwrap().tick(4), None);
    }

    /// A tick array and an oracle name their pool; nothing else does.
    #[test]
    fn an_array_and_an_oracle_name_their_pool() {
        assert_eq!(pool_of(&fixed_array(key(7), 0, &[])), Some(key(7)));
        assert_eq!(pool_of(&dynamic_array(key(8), 0, &[1])), Some(key(8)));
        assert_eq!(pool_of(&oracle_bytes(key(9), &FEE, 0)), Some(key(9)));
        assert_eq!(pool_of(&pool_bytes()), None);
        assert_eq!(pool_of(&[]), None);
    }

    /// A token account says whether it requires a memo on what it
    /// receives by one extension, wherever it is among the others; bytes
    /// that are no token account's, or whose extensions do not read, do
    /// not say.
    #[test]
    fn an_account_requires_a_memo_by_its_extension() {
        let base = vec![0u8; 165];
        assert_eq!(requires_memo(&base), Some(false));
        let with = |extensions: &[u8]| {
            let mut d = base.clone();
            d.push(2);
            d.extend_from_slice(extensions);
            d
        };
        // The owner cannot change, and nothing else.
        assert_eq!(requires_memo(&with(&[7, 0, 0, 0])), Some(false));
        // A memo required, not required, and after two other extensions.
        assert_eq!(requires_memo(&with(&[8, 0, 1, 0, 1])), Some(true));
        assert_eq!(requires_memo(&with(&[8, 0, 1, 0, 0])), Some(false));
        let after = with(&[
            7, 0, 0, 0, 2, 0, 8, 0, 9, 9, 9, 9, 9, 9, 9, 9, 8, 0, 1, 0, 1,
        ]);
        assert_eq!(requires_memo(&after), Some(true));
        // The end of the extensions: a type of zero, or too few bytes.
        assert_eq!(
            requires_memo(&with(&[0, 0, 0, 0, 8, 0, 1, 0, 1])),
            Some(false)
        );
        assert_eq!(requires_memo(&with(&[7, 0, 0, 0, 8, 0, 1])), Some(false));
        assert_eq!(requires_memo(&with(&[])), Some(false));
        // What does not read: a byte that is neither, a value of another
        // length, a value that runs past the account, another kind of
        // account, fewer bytes than one.
        assert_eq!(requires_memo(&with(&[8, 0, 1, 0, 2])), None);
        assert_eq!(requires_memo(&with(&[8, 0, 2, 0, 1, 0])), None);
        assert_eq!(requires_memo(&with(&[8, 0, 0, 0])), None);
        assert_eq!(requires_memo(&with(&[7, 0, 9, 0, 1])), None);
        let mut mint = with(&[8, 0, 1, 0, 1]);
        mint[165] = 1;
        assert_eq!(requires_memo(&mint), None);
        assert_eq!(requires_memo(&base[..164]), None);
        assert_eq!(requires_memo(&[]), None);
    }
}
