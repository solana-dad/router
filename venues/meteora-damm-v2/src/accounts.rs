//! **The pool account**, decoded from its bytes: all a swap is priced on.
//!
//! A pool is one account of 1,112 bytes, in the layout the program maps
//! onto memory. Its fees, its price, its liquidity, its range and the
//! amounts it tracks of each token are all in it: a quote reads no vault.
//! The vaults hold more than the pool tracks, by the fees nobody has
//! collected yet.

use dad_venue::Address;

use crate::program::account;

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

fn u128_at(d: &[u8], at: usize) -> Option<u128> {
    Some(u128::from_le_bytes(
        d.get(at..at.checked_add(16)?)?.try_into().ok()?,
    ))
}

fn key_at(d: &[u8], at: usize) -> Option<Address> {
    Address::try_from(d.get(at..at.checked_add(32)?)?).ok()
}

/// The base fee of a pool: the numerator it starts from, over 10⁹, and how
/// it moves. The three factors mean what the mode says:
///
/// - `0`, `1` (a schedule in time, linear or exponential): the number of
///   periods, the length of a period, the reduction a period;
/// - `2` (the rate limiter): the fee increment in basis points, then two
///   32-bit numbers in the second factor, the limiter's duration and its
///   highest fee in basis points, and the reference amount;
/// - `3`, `4` (a schedule in price, linear or exponential): the number of
///   periods, then two 32-bit numbers in the second factor, the step of
///   the square-root price in basis points and how long the schedule
///   lasts, and the reduction a period.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BaseFee {
    pub cliff_fee_numerator: u64,
    pub mode: u8,
    pub first_factor: u16,
    pub second_factor: u64,
    pub third_factor: u64,
}

impl BaseFee {
    /// The two 32-bit numbers the second factor holds in modes 2, 3 and 4:
    /// the low one, then the high one.
    pub const fn second_factor_halves(&self) -> (u32, u32) {
        (self.second_factor as u32, (self.second_factor >> 32) as u32)
    }
}

/// The dynamic fee of a pool that has one: its parameters, and the
/// tracker every swap moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DynamicFee {
    pub variable_fee_control: u32,
    pub bin_step: u16,
    pub filter_period: u16,
    /// From the filter period to this one the accumulator a swap finds
    /// decays into the volatility reference; past it the reference is
    /// nothing.
    pub decay_period: u16,
    /// What of the accumulator the reference keeps in between, in basis
    /// points.
    pub reduction_factor: u16,
    pub last_update_timestamp: u64,
    pub bin_step_u128: u128,
    pub sqrt_price_reference: u128,
    pub volatility_accumulator: u128,
    /// What the bins a swap counts are added to.
    pub volatility_reference: u128,
}

/// A pool's account, as far as a swap reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolState {
    pub base_fee: BaseFee,
    /// The protocol's share of a swap's fee, in hundredths.
    pub protocol_fee_percent: u8,
    /// The share of the trading fee a compounding pool leaves in its
    /// reserves, in basis points.
    pub compounding_fee_bps: u16,
    /// `None` on a pool with no dynamic fee.
    pub dynamic_fee: Option<DynamicFee>,
    /// The price a schedule in price counts its steps from.
    pub init_sqrt_price: u128,
    pub token_a_mint: Address,
    pub token_b_mint: Address,
    pub token_a_vault: Address,
    pub token_b_vault: Address,
    pub liquidity: u128,
    /// The protocol's part of the fees charged so far that nobody has
    /// collected, in each token. A swap adds its own to the one of the
    /// token its fee is taken in.
    pub protocol_a_fee: u64,
    pub protocol_b_fee: u64,
    /// The range of the pool's one position, as square-root prices in
    /// Q64.64.
    pub sqrt_min_price: u128,
    pub sqrt_max_price: u128,
    pub sqrt_price: u128,
    /// When the pool opens, in the unit [`PoolState::activation_type`]
    /// says.
    pub activation_point: u64,
    /// `0`: slots. `1`: seconds of unix time.
    pub activation_type: u8,
    /// `0`: enabled. Anything else: the pool does not trade.
    pub pool_status: u8,
    /// Which token a swap's fee is taken in, and which curve the pool
    /// prices on ([`CollectFeeMode`]).
    pub collect_fee_mode: u8,
    /// `0`: the whole fee is capped at 50%. `1`: at 99%.
    pub fee_version: u8,
    /// What the pool tracks of each token: what a swap is priced on and
    /// paid out of. Not the vaults' balances.
    pub token_a_amount: u64,
    pub token_b_amount: u64,
    /// Which layout the account is of ([`Layout`]): `0`, a pool from
    /// before the tracked amounts, which the program rewrites from the
    /// curve before a swap; `1`, a pool that has them.
    pub layout_version: u8,
}

impl PoolState {
    /// The length of a pool's account.
    pub const LEN: usize = 1_112;
    /// Where the account keeps its two mints: token A's, then token B's.
    pub const MINT_A_AT: usize = 168;
    pub const MINT_B_AT: usize = 200;

    /// The pool from its account's bytes. `None` when they are not a
    /// pool's: another discriminator or another length.
    pub fn decode(d: &[u8]) -> Option<PoolState> {
        if d.len() != Self::LEN || d.get(..8)? != account::POOL {
            return None;
        }
        let dynamic_fee = match *d.get(56)? {
            0 => None,
            _ => Some(DynamicFee {
                variable_fee_control: u32_at(d, 68)?,
                bin_step: u16_at(d, 72)?,
                filter_period: u16_at(d, 74)?,
                decay_period: u16_at(d, 76)?,
                reduction_factor: u16_at(d, 78)?,
                last_update_timestamp: u64_at(d, 80)?,
                bin_step_u128: u128_at(d, 88)?,
                sqrt_price_reference: u128_at(d, 104)?,
                volatility_accumulator: u128_at(d, 120)?,
                volatility_reference: u128_at(d, 136)?,
            }),
        };
        Some(PoolState {
            base_fee: BaseFee {
                cliff_fee_numerator: u64_at(d, 8)?,
                mode: *d.get(16)?,
                first_factor: u16_at(d, 22)?,
                second_factor: u64_at(d, 24)?,
                third_factor: u64_at(d, 32)?,
            },
            protocol_fee_percent: *d.get(48)?,
            compounding_fee_bps: u16_at(d, 54)?,
            dynamic_fee,
            init_sqrt_price: u128_at(d, 152)?,
            token_a_mint: key_at(d, Self::MINT_A_AT)?,
            token_b_mint: key_at(d, Self::MINT_B_AT)?,
            token_a_vault: key_at(d, 232)?,
            token_b_vault: key_at(d, 264)?,
            liquidity: u128_at(d, 360)?,
            protocol_a_fee: u64_at(d, 392)?,
            protocol_b_fee: u64_at(d, 400)?,
            sqrt_min_price: u128_at(d, 424)?,
            sqrt_max_price: u128_at(d, 440)?,
            sqrt_price: u128_at(d, 456)?,
            activation_point: u64_at(d, 472)?,
            activation_type: *d.get(480)?,
            pool_status: *d.get(481)?,
            collect_fee_mode: *d.get(484)?,
            fee_version: *d.get(486)?,
            token_a_amount: u64_at(d, 680)?,
            token_b_amount: u64_at(d, 688)?,
            layout_version: *d.get(696)?,
        })
    }
}

/// Which token a swap's fee is taken in, and the curve the pool prices on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectFeeMode {
    /// The fee is taken from what the swap pays out, whichever token that
    /// is. One position between two prices.
    BothToken,
    /// The fee is taken in token b: from the output of a swap that pays
    /// b, from the input of one that takes it. One position between two
    /// prices.
    OnlyB,
    /// The fee is taken in token b, and a share of it stays in the
    /// reserves. A constant product on the tracked amounts.
    Compounding,
}

impl CollectFeeMode {
    /// The mode a pool's byte says; `None` for one this module does not
    /// know.
    pub const fn of(byte: u8) -> Option<CollectFeeMode> {
        match byte {
            0 => Some(CollectFeeMode::BothToken),
            1 => Some(CollectFeeMode::OnlyB),
            2 => Some(CollectFeeMode::Compounding),
            _ => None,
        }
    }

    /// `true` where a swap that gives token a (`a_to_b`) or token b is
    /// charged on its input: the swaps that give token b, on a pool that
    /// takes its fee in token b.
    pub const fn fee_on_input(self, a_to_b: bool) -> bool {
        match self {
            CollectFeeMode::BothToken => false,
            CollectFeeMode::OnlyB | CollectFeeMode::Compounding => !a_to_b,
        }
    }
}

/// How a pool's base fee moves ([`BaseFee::mode`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaseFeeMode {
    /// Down a step every period of time since the pool opened, by a fixed
    /// amount.
    TimeLinear,
    /// Down a step every period of time, by a fixed share of itself.
    TimeExponential,
    /// Up with the size of a swap that gives token b, for a while after
    /// the pool opens.
    RateLimiter,
    /// Down a step every time the price has risen by a fixed share since
    /// the pool was made, by a fixed amount, until the schedule expires.
    PriceLinear,
    /// The same, by a fixed share of itself.
    PriceExponential,
}

impl BaseFeeMode {
    pub const fn of(byte: u8) -> Option<BaseFeeMode> {
        match byte {
            0 => Some(BaseFeeMode::TimeLinear),
            1 => Some(BaseFeeMode::TimeExponential),
            2 => Some(BaseFeeMode::RateLimiter),
            3 => Some(BaseFeeMode::PriceLinear),
            4 => Some(BaseFeeMode::PriceExponential),
            _ => None,
        }
    }
}

/// What a pool counts its opening and its fee schedule in
/// ([`PoolState::activation_type`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activation {
    Slot,
    Timestamp,
}

impl Activation {
    pub const fn of(byte: u8) -> Option<Activation> {
        match byte {
            0 => Some(Activation::Slot),
            1 => Some(Activation::Timestamp),
            _ => None,
        }
    }
}

/// The layout of a pool's account ([`PoolState::layout_version`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// From before the tracked amounts: the program writes them from the
    /// pool's one position before a swap, and the account is of the next
    /// layout after it.
    BeforeTrackedAmounts,
    /// With the amount the pool tracks of each token.
    TrackedAmounts,
}

impl Layout {
    /// The layout a pool's byte says; `None` for one this module does not
    /// know, which the program takes no swap on.
    pub const fn of(byte: u8) -> Option<Layout> {
        match byte {
            0 => Some(Layout::BeforeTrackedAmounts),
            1 => Some(Layout::TrackedAmounts),
            _ => None,
        }
    }
}

/// The most a swap's whole fee can be, over 10⁹, by the pool's
/// [`PoolState::fee_version`]: half, or 99%.
pub const fn max_fee_numerator(fee_version: u8) -> Option<u64> {
    match fee_version {
        0 => Some(500_000_000),
        1 => Some(990_000_000),
        _ => None,
    }
}

/// **The kinds a pool's bytes name**, each read once: a byte this module
/// does not know is a pool it does not price, never a kind it guesses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Terms {
    pub collect: CollectFeeMode,
    pub base_fee: BaseFeeMode,
    pub activation: Activation,
    pub max_fee_numerator: u64,
    pub layout: Layout,
}

impl Terms {
    /// `None` where one of the pool's kinds is not one of the known ones.
    pub const fn of(pool: &PoolState) -> Option<Terms> {
        let (
            Some(collect),
            Some(base_fee),
            Some(activation),
            Some(max_fee_numerator),
            Some(layout),
        ) = (
            CollectFeeMode::of(pool.collect_fee_mode),
            BaseFeeMode::of(pool.base_fee.mode),
            Activation::of(pool.activation_type),
            max_fee_numerator(pool.fee_version),
            Layout::of(pool.layout_version),
        )
        else {
            return None;
        };
        Some(Terms {
            collect,
            base_fee,
            activation,
            max_fee_numerator,
            layout,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An account of a pool's length whose every byte says where it is.
    fn written() -> Vec<u8> {
        let mut d: Vec<u8> = (0..PoolState::LEN).map(|i| (i % 251) as u8).collect();
        d[..8].copy_from_slice(&account::POOL);
        d
    }

    /// The little-endian number of `len` bytes that [`written`] has at
    /// `at`.
    fn number(at: usize, len: usize) -> u128 {
        (0..len).fold(0, |n, i| n | ((((at + i) % 251) as u128) << (8 * i)))
    }

    fn key(at: usize) -> Address {
        Address::new_from_array(core::array::from_fn(|i| ((at + i) % 251) as u8))
    }

    #[test]
    fn every_field_is_read_where_the_program_keeps_it() {
        let pool = PoolState::decode(&written()).unwrap();
        assert_eq!(
            pool.base_fee,
            BaseFee {
                cliff_fee_numerator: number(8, 8) as u64,
                mode: 16,
                first_factor: number(22, 2) as u16,
                second_factor: number(24, 8) as u64,
                third_factor: number(32, 8) as u64,
            }
        );
        assert_eq!(pool.protocol_fee_percent, 48);
        assert_eq!(pool.compounding_fee_bps, number(54, 2) as u16);
        assert_eq!(
            pool.dynamic_fee,
            Some(DynamicFee {
                variable_fee_control: number(68, 4) as u32,
                bin_step: number(72, 2) as u16,
                filter_period: number(74, 2) as u16,
                decay_period: number(76, 2) as u16,
                reduction_factor: number(78, 2) as u16,
                last_update_timestamp: number(80, 8) as u64,
                bin_step_u128: number(88, 16),
                sqrt_price_reference: number(104, 16),
                volatility_accumulator: number(120, 16),
                volatility_reference: number(136, 16),
            })
        );
        assert_eq!(pool.init_sqrt_price, number(152, 16));
        assert_eq!(pool.token_a_mint, key(168));
        assert_eq!(pool.token_b_mint, key(200));
        assert_eq!(pool.token_a_vault, key(232));
        assert_eq!(pool.token_b_vault, key(264));
        assert_eq!(pool.liquidity, number(360, 16));
        assert_eq!(pool.protocol_a_fee, number(392, 8) as u64);
        assert_eq!(pool.protocol_b_fee, number(400, 8) as u64);
        assert_eq!(pool.sqrt_min_price, number(424, 16));
        assert_eq!(pool.sqrt_max_price, number(440, 16));
        assert_eq!(pool.sqrt_price, number(456, 16));
        assert_eq!(pool.activation_point, number(472, 8) as u64);
        assert_eq!(pool.activation_type, (480 % 251) as u8);
        assert_eq!(pool.pool_status, (481 % 251) as u8);
        assert_eq!(pool.collect_fee_mode, (484 % 251) as u8);
        assert_eq!(pool.fee_version, (486 % 251) as u8);
        assert_eq!(pool.token_a_amount, number(680, 8) as u64);
        assert_eq!(pool.token_b_amount, number(688, 8) as u64);
        assert_eq!(pool.layout_version, (696 % 251) as u8);
    }

    #[test]
    fn a_pool_with_no_dynamic_fee_has_none_whatever_its_bytes_hold() {
        let mut d = written();
        d[56] = 0;
        let pool = PoolState::decode(&d).unwrap();
        assert_eq!(pool.dynamic_fee, None);
        d[56] = 1;
        assert!(PoolState::decode(&d).unwrap().dynamic_fee.is_some());
        d[56] = 255;
        assert!(PoolState::decode(&d).unwrap().dynamic_fee.is_some());
    }

    #[test]
    fn only_an_account_of_a_pools_length_and_name_is_a_pool() {
        let d = written();
        assert!(PoolState::decode(&d).is_some());
        assert_eq!(PoolState::decode(&d[..PoolState::LEN - 1]), None);
        let mut longer = d.clone();
        longer.push(0);
        assert_eq!(PoolState::decode(&longer), None);
        assert_eq!(PoolState::decode(&[]), None);
        assert_eq!(PoolState::decode(&account::POOL), None);
        for at in 0..8 {
            let mut other = d.clone();
            other[at] ^= 1;
            assert_eq!(PoolState::decode(&other), None, "byte {at}");
        }
    }

    #[test]
    fn a_number_is_read_only_from_bytes_that_are_there() {
        let d = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17];
        assert_eq!(u16_at(&d, 15), Some(0x1110));
        assert_eq!(u16_at(&d, 16), None);
        assert_eq!(u32_at(&d, 13), Some(0x1110_0f0e));
        assert_eq!(u32_at(&d, 14), None);
        assert_eq!(u64_at(&d, 9), Some(0x1110_0f0e_0d0c_0b0a));
        assert_eq!(u64_at(&d, 10), None);
        assert_eq!(
            u128_at(&d, 1),
            Some(0x1110_0f0e_0d0c_0b0a_0908_0706_0504_0302)
        );
        assert_eq!(u128_at(&d, 2), None);
        assert_eq!(key_at(&[7; 40], 8), Some(Address::new_from_array([7; 32])));
        assert_eq!(key_at(&[7; 40], 9), None);
        for at in [usize::MAX, usize::MAX - 1] {
            assert_eq!(u16_at(&d, at), None);
            assert_eq!(u32_at(&d, at), None);
            assert_eq!(u64_at(&d, at), None);
            assert_eq!(u128_at(&d, at), None);
            assert_eq!(key_at(&d, at), None);
        }
    }

    #[test]
    fn the_second_factor_is_two_numbers_the_low_one_first() {
        let fee = BaseFee {
            cliff_fee_numerator: 0,
            mode: 2,
            first_factor: 0,
            second_factor: 0x0000_0007_0000_0003,
            third_factor: 0,
        };
        assert_eq!(fee.second_factor_halves(), (3, 7));
        let fee = BaseFee {
            second_factor: u64::MAX - 1,
            ..fee
        };
        assert_eq!(fee.second_factor_halves(), (u32::MAX - 1, u32::MAX));
    }

    #[test]
    fn a_kind_is_one_of_the_known_ones_or_none() {
        assert_eq!(CollectFeeMode::of(0), Some(CollectFeeMode::BothToken));
        assert_eq!(CollectFeeMode::of(1), Some(CollectFeeMode::OnlyB));
        assert_eq!(CollectFeeMode::of(2), Some(CollectFeeMode::Compounding));
        assert_eq!(CollectFeeMode::of(3), None);
        assert_eq!(BaseFeeMode::of(0), Some(BaseFeeMode::TimeLinear));
        assert_eq!(BaseFeeMode::of(1), Some(BaseFeeMode::TimeExponential));
        assert_eq!(BaseFeeMode::of(2), Some(BaseFeeMode::RateLimiter));
        assert_eq!(BaseFeeMode::of(3), Some(BaseFeeMode::PriceLinear));
        assert_eq!(BaseFeeMode::of(4), Some(BaseFeeMode::PriceExponential));
        assert_eq!(BaseFeeMode::of(5), None);
        assert_eq!(Activation::of(0), Some(Activation::Slot));
        assert_eq!(Activation::of(1), Some(Activation::Timestamp));
        assert_eq!(Activation::of(2), None);
        assert_eq!(max_fee_numerator(0), Some(500_000_000));
        assert_eq!(max_fee_numerator(1), Some(990_000_000));
        assert_eq!(max_fee_numerator(2), None);
        assert_eq!(Layout::of(0), Some(Layout::BeforeTrackedAmounts));
        assert_eq!(Layout::of(1), Some(Layout::TrackedAmounts));
        assert_eq!(Layout::of(2), None);
        for byte in [6, 99, 128, 255] {
            assert_eq!(CollectFeeMode::of(byte), None);
            assert_eq!(BaseFeeMode::of(byte), None);
            assert_eq!(Activation::of(byte), None);
            assert_eq!(max_fee_numerator(byte), None);
            assert_eq!(Layout::of(byte), None);
        }
    }

    #[test]
    fn the_fee_is_on_the_input_only_where_token_b_comes_in_and_pays_it() {
        for a_to_b in [true, false] {
            assert!(!CollectFeeMode::BothToken.fee_on_input(a_to_b));
        }
        for mode in [CollectFeeMode::OnlyB, CollectFeeMode::Compounding] {
            assert!(!mode.fee_on_input(true));
            assert!(mode.fee_on_input(false));
        }
    }

    #[test]
    fn a_pool_of_a_kind_nobody_knows_has_no_terms() {
        let mut d = written();
        for (at, byte) in [(16, 4), (480, 1), (484, 2), (486, 1), (696, 1)] {
            d[at] = byte;
        }
        assert_eq!(
            Terms::of(&PoolState::decode(&d).unwrap()),
            Some(Terms {
                collect: CollectFeeMode::Compounding,
                base_fee: BaseFeeMode::PriceExponential,
                activation: Activation::Timestamp,
                max_fee_numerator: 990_000_000,
                layout: Layout::TrackedAmounts,
            })
        );
        for (at, unknown) in [
            (16, 5),
            (480, 2),
            (484, 3),
            (486, 2),
            (696, 2),
            (696, 0x80),
            (696, 0xFF),
        ] {
            let mut other = d.clone();
            other[at] = unknown;
            assert_eq!(
                Terms::of(&PoolState::decode(&other).unwrap()),
                None,
                "{at}: {unknown}"
            );
        }
        // A pool from before the tracked amounts is one it knows.
        let mut first = d.clone();
        first[696] = 0;
        assert_eq!(
            Terms::of(&PoolState::decode(&first).unwrap()).map(|terms| terms.layout),
            Some(Layout::BeforeTrackedAmounts)
        );
    }
}
