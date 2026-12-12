//! **The two accounts a swap is priced on**, decoded from their bytes:
//! the curve's own (`VirtualPool`) and the config it was made under
//! (`PoolConfig`).
//!
//! A curve is one account of 424 bytes: its price, what it tracks of the
//! two tokens, the fees it holds for the protocol, the partner and the
//! creator, the point its fee schedule counts from, and the tracker of
//! its dynamic fee. Everything that does not move is in the config, one
//! account of 1,048 bytes many curves share and the program writes once:
//! the quote mint, the fee and how it moves, which token it is taken in,
//! the segments of the curve, and the threshold at which the curve is
//! complete and migrates.
//!
//! The program maps both onto memory at their exact lengths, and so does
//! this module: an account of another length is not one of them.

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

/// The tracker of a curve's dynamic fee, which every swap moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Volatility {
    pub last_update_timestamp: u64,
    pub sqrt_price_reference: u128,
    pub volatility_accumulator: u128,
    pub volatility_reference: u128,
}

/// What a curve holds of one token for those its fees are shared
/// between, and the two totals it has ever charged in that token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fees {
    pub protocol: u64,
    pub partner: u64,
    pub creator: u64,
    /// Every protocol fee ever charged in this token.
    pub total_protocol: u64,
    /// Every trading fee ever charged in this token: the partner's and
    /// the creator's together.
    pub total_trading: u64,
}

/// A curve's account, as far as a swap reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VirtualPool {
    /// `true` for a `TransferHookPool`: the same layout under another
    /// name, traded through an instruction of its own.
    pub transfer_hook: bool,
    pub volatility: Volatility,
    pub config: Address,
    pub base_mint: Address,
    pub base_vault: Address,
    pub quote_vault: Address,
    /// What the curve tracks of each token: what a swap is paid out of
    /// and the threshold is measured on. Not the vaults' balances, which
    /// hold the fees too.
    pub base_reserve: u64,
    pub quote_reserve: u64,
    pub base_fees: Fees,
    pub quote_fees: Fees,
    /// The curve's price, a square root in Q64.64.
    pub sqrt_price: u128,
    /// The point the fee schedule counts from, in the unit the config
    /// says.
    pub activation_point: u64,
    /// Not zero once the migration has created the next pool.
    pub is_migrated: u8,
    /// How far the migration is ([`MigrationProgress`]).
    pub migration_progress: u8,
    /// Not zero once a swap has run on the curve.
    pub has_swap: u8,
}

impl VirtualPool {
    /// The length of a curve's account.
    pub const LEN: usize = 424;
    /// Where the account keeps the curve's base mint.
    pub const BASE_MINT_AT: usize = 136;

    /// The curve from its account's bytes. `None` when they are not a
    /// curve's: another discriminator or another length.
    pub fn decode(d: &[u8]) -> Option<VirtualPool> {
        if d.len() != Self::LEN {
            return None;
        }
        let name = d.get(..8)?;
        let transfer_hook = if name == account::VIRTUAL_POOL {
            false
        } else if name == account::TRANSFER_HOOK_POOL {
            true
        } else {
            return None;
        };
        Some(VirtualPool {
            transfer_hook,
            volatility: Volatility {
                last_update_timestamp: u64_at(d, 8)?,
                sqrt_price_reference: u128_at(d, 24)?,
                volatility_accumulator: u128_at(d, 40)?,
                volatility_reference: u128_at(d, 56)?,
            },
            config: key_at(d, 72)?,
            base_mint: key_at(d, Self::BASE_MINT_AT)?,
            base_vault: key_at(d, 168)?,
            quote_vault: key_at(d, 200)?,
            base_reserve: u64_at(d, 232)?,
            quote_reserve: u64_at(d, 240)?,
            base_fees: Fees {
                protocol: u64_at(d, 248)?,
                partner: u64_at(d, 264)?,
                creator: u64_at(d, 352)?,
                total_protocol: u64_at(d, 312)?,
                total_trading: u64_at(d, 328)?,
            },
            quote_fees: Fees {
                protocol: u64_at(d, 256)?,
                partner: u64_at(d, 272)?,
                creator: u64_at(d, 360)?,
                total_protocol: u64_at(d, 320)?,
                total_trading: u64_at(d, 336)?,
            },
            sqrt_price: u128_at(d, 280)?,
            activation_point: u64_at(d, 296)?,
            is_migrated: *d.get(305)?,
            migration_progress: *d.get(308)?,
            has_swap: *d.get(370)?,
        })
    }
}

/// The base fee of a config: the numerator it starts from, over 10⁹, and
/// how it moves. The three factors mean what the mode says:
///
/// - `0`, `1` (a schedule in time, linear or exponential): the number of
///   periods, the length of a period, the reduction a period;
/// - `2` (the rate limiter): the fee increment in basis points, how long
///   the limiter lasts, and the reference amount.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BaseFee {
    pub cliff_fee_numerator: u64,
    pub mode: u8,
    pub first_factor: u16,
    pub second_factor: u64,
    pub third_factor: u64,
}

/// The dynamic fee of a config that has one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DynamicFee {
    pub max_volatility_accumulator: u32,
    pub variable_fee_control: u32,
    pub bin_step: u16,
    pub filter_period: u16,
    pub decay_period: u16,
    pub reduction_factor: u16,
    pub bin_step_u128: u128,
}

/// What a config locks of the coin for its creator after the migration:
/// the curve must still hold it when it completes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LockedVesting {
    pub amount_per_period: u64,
    pub cliff_duration_from_migration_time: u64,
    pub frequency: u64,
    pub number_of_period: u64,
    pub cliff_unlock_amount: u64,
}

impl LockedVesting {
    /// All of it: `cliff + per period · periods`. `None` past a u64,
    /// where the program's own sum stops.
    pub fn total(&self) -> Option<u64> {
        self.cliff_unlock_amount
            .checked_add(self.amount_per_period.checked_mul(self.number_of_period)?)
    }

    /// Whether the config locks anything at all: one field that is not
    /// zero, as the program asks it.
    pub const fn any(&self) -> bool {
        self.amount_per_period != 0
            || self.cliff_duration_from_migration_time != 0
            || self.frequency != 0
            || self.number_of_period != 0
            || self.cliff_unlock_amount != 0
    }
}

/// One segment of a curve: the price it ends at and its liquidity. The
/// first starts at the config's start price, every other where the one
/// before it ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Segment {
    pub sqrt_price: u128,
    pub liquidity: u128,
}

/// The most segments a config holds.
pub const SEGMENTS: usize = 20;

/// A config's account, as far as a swap reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolConfig {
    pub quote_mint: Address,
    pub base_fee: BaseFee,
    /// `None` on a config with no dynamic fee.
    pub dynamic_fee: Option<DynamicFee>,
    /// Which token a swap's fee is taken in ([`CollectFeeMode`]).
    pub collect_fee_mode: u8,
    /// Which program the curve migrates to ([`MigrationOption`]).
    pub migration_option: u8,
    /// `0`: slots. `1`: seconds of unix time.
    pub activation_type: u8,
    /// Which config of the other program the migration uses, `0..=6`.
    pub migration_fee_option: u8,
    /// The creator's share of a trading fee, in hundredths; the partner
    /// has the rest.
    pub creator_trading_fee_percentage: u8,
    /// The quote the curve must track to be complete.
    pub migration_quote_threshold: u64,
    /// The coin the curve must still hold for the migration when it
    /// completes, besides the fees it holds and what it locks.
    pub migration_base_threshold: u64,
    /// The price a buy stops at: the curve's at the threshold.
    pub migration_sqrt_price: u128,
    pub locked_vesting: LockedVesting,
    /// `1` where the first swap of a curve, in the transaction that makes
    /// it, is charged the lowest base fee.
    pub enable_first_swap_with_min_fee: u8,
    /// The price the first segment starts at, and no sale goes below.
    pub sqrt_start_price: u128,
    pub curve: [Segment; SEGMENTS],
    /// Whether the program gives a coin made under the config a transfer
    /// fee: a config written by `create_config2` with one.
    pub base_transfer_fee: bool,
}

impl PoolConfig {
    /// The length of a config's account.
    pub const LEN: usize = 1_048;
    /// The length of a config with a transfer hook: a config, the hook's
    /// program and a reserve.
    pub const LEN_WITH_TRANSFER_HOOK: usize = 1_128;

    /// The config from its account's bytes. `None` when they are not a
    /// config's: another discriminator, or another length than the one
    /// that discriminator has.
    pub fn decode(d: &[u8]) -> Option<PoolConfig> {
        let name = d.get(..8)?;
        let len = if name == account::POOL_CONFIG {
            Self::LEN
        } else if name == account::CONFIG_WITH_TRANSFER_HOOK {
            Self::LEN_WITH_TRANSFER_HOOK
        } else {
            return None;
        };
        if d.len() != len {
            return None;
        }
        let dynamic_fee = match *d.get(136)? {
            0 => None,
            _ => Some(DynamicFee {
                max_volatility_accumulator: u32_at(d, 144)?,
                variable_fee_control: u32_at(d, 148)?,
                bin_step: u16_at(d, 152)?,
                filter_period: u16_at(d, 154)?,
                decay_period: u16_at(d, 156)?,
                reduction_factor: u16_at(d, 158)?,
                bin_step_u128: u128_at(d, 168)?,
            }),
        };
        let mut curve = [Segment {
            sqrt_price: 0,
            liquidity: 0,
        }; SEGMENTS];
        for (i, segment) in curve.iter_mut().enumerate() {
            let at = 408 + 32 * i;
            *segment = Segment {
                sqrt_price: u128_at(d, at)?,
                liquidity: u128_at(d, at + 16)?,
            };
        }
        Some(PoolConfig {
            quote_mint: key_at(d, 8)?,
            base_fee: BaseFee {
                cliff_fee_numerator: u64_at(d, 104)?,
                mode: *d.get(130)?,
                first_factor: u16_at(d, 128)?,
                second_factor: u64_at(d, 112)?,
                third_factor: u64_at(d, 120)?,
            },
            dynamic_fee,
            collect_fee_mode: *d.get(232)?,
            migration_option: *d.get(233)?,
            activation_type: *d.get(234)?,
            migration_fee_option: *d.get(243)?,
            creator_trading_fee_percentage: *d.get(245)?,
            migration_quote_threshold: u64_at(d, 264)?,
            migration_base_threshold: u64_at(d, 272)?,
            migration_sqrt_price: u128_at(d, 280)?,
            locked_vesting: LockedVesting {
                amount_per_period: u64_at(d, 296)?,
                cliff_duration_from_migration_time: u64_at(d, 304)?,
                frequency: u64_at(d, 312)?,
                number_of_period: u64_at(d, 320)?,
                cliff_unlock_amount: u64_at(d, 328)?,
            },
            enable_first_swap_with_min_fee: *d.get(365)?,
            sqrt_start_price: u128_at(d, 392)?,
            curve,
            base_transfer_fee: *d.get(220)? == 1,
        })
    }
}

/// Which token a swap's fee is taken in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectFeeMode {
    /// In the quote: from what a buy brings, and from what a sale pays.
    QuoteToken,
    /// In what the swap pays out, whichever token that is.
    OutputToken,
}

impl CollectFeeMode {
    /// The mode a config's byte says; `None` for one this module does not
    /// know.
    pub const fn of(byte: u8) -> Option<CollectFeeMode> {
        match byte {
            0 => Some(CollectFeeMode::QuoteToken),
            1 => Some(CollectFeeMode::OutputToken),
            _ => None,
        }
    }

    /// `true` where a buy or a sale is charged on its input: a buy, on a
    /// config that takes its fee in the quote.
    pub const fn fee_on_input(self, buy: bool) -> bool {
        match self {
            CollectFeeMode::QuoteToken => buy,
            CollectFeeMode::OutputToken => false,
        }
    }

    /// `true` where the fee of a buy or a sale is in the coin: a buy, on
    /// a config that takes its fee in what the swap pays out.
    pub const fn fee_in_base(self, buy: bool) -> bool {
        match self {
            CollectFeeMode::QuoteToken => false,
            CollectFeeMode::OutputToken => buy,
        }
    }
}

/// How a config's base fee moves ([`BaseFee::mode`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaseFeeMode {
    /// Down a step every period since the curve was made, by a fixed
    /// amount.
    SchedulerLinear,
    /// Down a step every period, by a fixed share of itself.
    SchedulerExponential,
    /// Up with the size of a buy, for a while after the curve is made.
    RateLimiter,
}

impl BaseFeeMode {
    pub const fn of(byte: u8) -> Option<BaseFeeMode> {
        match byte {
            0 => Some(BaseFeeMode::SchedulerLinear),
            1 => Some(BaseFeeMode::SchedulerExponential),
            2 => Some(BaseFeeMode::RateLimiter),
            _ => None,
        }
    }
}

/// What a config counts its fee schedule in
/// ([`PoolConfig::activation_type`]).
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

/// Which program a complete curve migrates to
/// ([`PoolConfig::migration_option`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrationOption {
    /// Meteora's first constant-product program.
    DammV1,
    DammV2,
}

impl MigrationOption {
    pub const fn of(byte: u8) -> Option<MigrationOption> {
        match byte {
            0 => Some(MigrationOption::DammV1),
            1 => Some(MigrationOption::DammV2),
            _ => None,
        }
    }
}

/// How far a curve's migration is ([`VirtualPool::migration_progress`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrationProgress {
    /// The curve trades.
    PreBondingCurve,
    /// Complete; what the config locks is not locked yet.
    PostBondingCurve,
    /// Complete, and ready for the migration.
    LockedVesting,
    /// The next pool is made.
    CreatedPool,
}

impl MigrationProgress {
    pub const fn of(byte: u8) -> Option<MigrationProgress> {
        match byte {
            0 => Some(MigrationProgress::PreBondingCurve),
            1 => Some(MigrationProgress::PostBondingCurve),
            2 => Some(MigrationProgress::LockedVesting),
            3 => Some(MigrationProgress::CreatedPool),
            _ => None,
        }
    }
}

/// **The kinds a config's bytes name**, each read once: a byte this
/// module does not know is a curve it does not price, never a kind it
/// guesses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Terms {
    pub collect: CollectFeeMode,
    pub base_fee: BaseFeeMode,
    pub activation: Activation,
}

impl Terms {
    /// `None` where one of the config's kinds is not one of the known
    /// ones.
    pub const fn of(config: &PoolConfig) -> Option<Terms> {
        let (Some(collect), Some(base_fee), Some(activation)) = (
            CollectFeeMode::of(config.collect_fee_mode),
            BaseFeeMode::of(config.base_fee.mode),
            Activation::of(config.activation_type),
        ) else {
            return None;
        };
        Some(Terms {
            collect,
            base_fee,
            activation,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An account of `len` bytes whose every byte says where it is, under
    /// `name`.
    fn written(len: usize, name: [u8; 8]) -> Vec<u8> {
        let mut d: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
        d[..8].copy_from_slice(&name);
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
    fn every_field_of_a_curve_is_read_where_the_program_keeps_it() {
        let pool = VirtualPool::decode(&written(VirtualPool::LEN, account::VIRTUAL_POOL)).unwrap();
        assert_eq!(
            pool,
            VirtualPool {
                transfer_hook: false,
                volatility: Volatility {
                    last_update_timestamp: number(8, 8) as u64,
                    sqrt_price_reference: number(24, 16),
                    volatility_accumulator: number(40, 16),
                    volatility_reference: number(56, 16),
                },
                config: key(72),
                base_mint: key(136),
                base_vault: key(168),
                quote_vault: key(200),
                base_reserve: number(232, 8) as u64,
                quote_reserve: number(240, 8) as u64,
                base_fees: Fees {
                    protocol: number(248, 8) as u64,
                    partner: number(264, 8) as u64,
                    creator: number(352, 8) as u64,
                    total_protocol: number(312, 8) as u64,
                    total_trading: number(328, 8) as u64,
                },
                quote_fees: Fees {
                    protocol: number(256, 8) as u64,
                    partner: number(272, 8) as u64,
                    creator: number(360, 8) as u64,
                    total_protocol: number(320, 8) as u64,
                    total_trading: number(336, 8) as u64,
                },
                sqrt_price: number(280, 16),
                activation_point: number(296, 8) as u64,
                is_migrated: (305 % 251) as u8,
                migration_progress: (308 % 251) as u8,
                has_swap: (370 % 251) as u8,
            }
        );
    }

    #[test]
    fn every_field_of_a_config_is_read_where_the_program_keeps_it() {
        let config = PoolConfig::decode(&written(PoolConfig::LEN, account::POOL_CONFIG)).unwrap();
        assert_eq!(config.quote_mint, key(8));
        assert_eq!(
            config.base_fee,
            BaseFee {
                cliff_fee_numerator: number(104, 8) as u64,
                mode: 130,
                first_factor: number(128, 2) as u16,
                second_factor: number(112, 8) as u64,
                third_factor: number(120, 8) as u64,
            }
        );
        assert_eq!(
            config.dynamic_fee,
            Some(DynamicFee {
                max_volatility_accumulator: number(144, 4) as u32,
                variable_fee_control: number(148, 4) as u32,
                bin_step: number(152, 2) as u16,
                filter_period: number(154, 2) as u16,
                decay_period: number(156, 2) as u16,
                reduction_factor: number(158, 2) as u16,
                bin_step_u128: number(168, 16),
            })
        );
        assert_eq!(config.collect_fee_mode, 232);
        assert_eq!(config.migration_option, 233);
        assert_eq!(config.activation_type, 234);
        assert_eq!(config.migration_fee_option, 243);
        assert_eq!(config.creator_trading_fee_percentage, 245);
        assert_eq!(config.migration_quote_threshold, number(264, 8) as u64);
        assert_eq!(config.migration_base_threshold, number(272, 8) as u64);
        assert_eq!(config.migration_sqrt_price, number(280, 16));
        assert_eq!(
            config.locked_vesting,
            LockedVesting {
                amount_per_period: number(296, 8) as u64,
                cliff_duration_from_migration_time: number(304, 8) as u64,
                frequency: number(312, 8) as u64,
                number_of_period: number(320, 8) as u64,
                cliff_unlock_amount: number(328, 8) as u64,
            }
        );
        assert_eq!(config.enable_first_swap_with_min_fee, (365 % 251) as u8);
        assert_eq!(config.sqrt_start_price, number(392, 16));
        for (i, segment) in config.curve.iter().enumerate() {
            assert_eq!(
                *segment,
                Segment {
                    sqrt_price: number(408 + 32 * i, 16),
                    liquidity: number(424 + 32 * i, 16),
                },
                "segment {i}"
            );
        }
        // The last segment ends where the account does.
        assert_eq!(408 + 32 * SEGMENTS, PoolConfig::LEN);
    }

    #[test]
    fn a_config_with_no_dynamic_fee_has_none_whatever_its_bytes_hold() {
        let mut d = written(PoolConfig::LEN, account::POOL_CONFIG);
        d[136] = 0;
        assert_eq!(PoolConfig::decode(&d).unwrap().dynamic_fee, None);
        for on in [1, 2, 255] {
            d[136] = on;
            assert!(PoolConfig::decode(&d).unwrap().dynamic_fee.is_some());
        }
    }

    #[test]
    fn only_an_account_of_a_curves_length_and_name_is_a_curve() {
        let d = written(VirtualPool::LEN, account::VIRTUAL_POOL);
        assert!(VirtualPool::decode(&d).is_some());
        assert_eq!(VirtualPool::decode(&d[..VirtualPool::LEN - 1]), None);
        let mut longer = d.clone();
        longer.push(0);
        assert_eq!(VirtualPool::decode(&longer), None);
        assert_eq!(VirtualPool::decode(&[]), None);
        assert_eq!(VirtualPool::decode(&account::VIRTUAL_POOL), None);
        for at in 0..8 {
            let mut other = d.clone();
            other[at] ^= 1;
            assert_eq!(VirtualPool::decode(&other), None, "byte {at}");
        }
        // The other name of the same layout is a curve of the other kind.
        let hook = written(VirtualPool::LEN, account::TRANSFER_HOOK_POOL);
        let read = VirtualPool::decode(&hook).unwrap();
        assert!(read.transfer_hook);
        assert_eq!(
            VirtualPool {
                transfer_hook: false,
                ..read
            },
            VirtualPool::decode(&d).unwrap()
        );
        // A config is not a curve, at any length.
        assert_eq!(
            VirtualPool::decode(&written(VirtualPool::LEN, account::POOL_CONFIG)),
            None
        );
    }

    #[test]
    fn only_an_account_of_a_configs_name_and_of_that_names_length_is_a_config() {
        let plain = written(PoolConfig::LEN, account::POOL_CONFIG);
        let hook = written(
            PoolConfig::LEN_WITH_TRANSFER_HOOK,
            account::CONFIG_WITH_TRANSFER_HOOK,
        );
        let read = PoolConfig::decode(&plain).unwrap();
        // The longer kind reads the same fields from the same places.
        assert_eq!(PoolConfig::decode(&hook), Some(read));
        // Each name at the other's length is no config.
        assert_eq!(
            PoolConfig::decode(&written(
                PoolConfig::LEN_WITH_TRANSFER_HOOK,
                account::POOL_CONFIG
            )),
            None
        );
        assert_eq!(
            PoolConfig::decode(&written(
                PoolConfig::LEN,
                account::CONFIG_WITH_TRANSFER_HOOK
            )),
            None
        );
        for d in [&plain, &hook] {
            assert_eq!(PoolConfig::decode(&d[..d.len() - 1]), None);
            let mut longer = d.clone();
            longer.push(0);
            assert_eq!(PoolConfig::decode(&longer), None);
            for at in 0..8 {
                let mut other = d.clone();
                other[at] ^= 1;
                assert_eq!(PoolConfig::decode(&other), None, "byte {at}");
            }
        }
        assert_eq!(PoolConfig::decode(&[]), None);
        assert_eq!(PoolConfig::decode(&account::POOL_CONFIG), None);
        assert_eq!(
            PoolConfig::decode(&written(PoolConfig::LEN, account::VIRTUAL_POOL)),
            None
        );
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
    fn a_kind_is_one_of_the_known_ones_or_none() {
        assert_eq!(CollectFeeMode::of(0), Some(CollectFeeMode::QuoteToken));
        assert_eq!(CollectFeeMode::of(1), Some(CollectFeeMode::OutputToken));
        assert_eq!(BaseFeeMode::of(0), Some(BaseFeeMode::SchedulerLinear));
        assert_eq!(BaseFeeMode::of(1), Some(BaseFeeMode::SchedulerExponential));
        assert_eq!(BaseFeeMode::of(2), Some(BaseFeeMode::RateLimiter));
        assert_eq!(Activation::of(0), Some(Activation::Slot));
        assert_eq!(Activation::of(1), Some(Activation::Timestamp));
        assert_eq!(MigrationOption::of(0), Some(MigrationOption::DammV1));
        assert_eq!(MigrationOption::of(1), Some(MigrationOption::DammV2));
        assert_eq!(
            MigrationProgress::of(0),
            Some(MigrationProgress::PreBondingCurve)
        );
        assert_eq!(
            MigrationProgress::of(1),
            Some(MigrationProgress::PostBondingCurve)
        );
        assert_eq!(
            MigrationProgress::of(2),
            Some(MigrationProgress::LockedVesting)
        );
        assert_eq!(
            MigrationProgress::of(3),
            Some(MigrationProgress::CreatedPool)
        );
        assert_eq!(CollectFeeMode::of(2), None);
        assert_eq!(BaseFeeMode::of(3), None);
        assert_eq!(Activation::of(2), None);
        assert_eq!(MigrationOption::of(2), None);
        assert_eq!(MigrationProgress::of(4), None);
        for byte in [5, 99, 255] {
            assert_eq!(CollectFeeMode::of(byte), None);
            assert_eq!(BaseFeeMode::of(byte), None);
            assert_eq!(Activation::of(byte), None);
            assert_eq!(MigrationOption::of(byte), None);
            assert_eq!(MigrationProgress::of(byte), None);
        }
    }

    #[test]
    fn the_fee_is_on_the_input_of_a_buy_that_pays_it_in_the_quote_only() {
        assert!(CollectFeeMode::QuoteToken.fee_on_input(true));
        assert!(!CollectFeeMode::QuoteToken.fee_on_input(false));
        assert!(!CollectFeeMode::OutputToken.fee_on_input(true));
        assert!(!CollectFeeMode::OutputToken.fee_on_input(false));
        // In the coin: a buy charged on what it pays out.
        assert!(CollectFeeMode::OutputToken.fee_in_base(true));
        assert!(!CollectFeeMode::OutputToken.fee_in_base(false));
        assert!(!CollectFeeMode::QuoteToken.fee_in_base(true));
        assert!(!CollectFeeMode::QuoteToken.fee_in_base(false));
    }

    #[test]
    fn a_config_of_a_kind_nobody_knows_has_no_terms() {
        let mut d = written(PoolConfig::LEN, account::POOL_CONFIG);
        for (at, byte) in [(130, 2), (232, 1), (234, 1)] {
            d[at] = byte;
        }
        assert_eq!(
            Terms::of(&PoolConfig::decode(&d).unwrap()),
            Some(Terms {
                collect: CollectFeeMode::OutputToken,
                base_fee: BaseFeeMode::RateLimiter,
                activation: Activation::Timestamp,
            })
        );
        for (at, unknown) in [(130, 3), (232, 2), (234, 2)] {
            let mut other = d.clone();
            other[at] = unknown;
            assert_eq!(
                Terms::of(&PoolConfig::decode(&other).unwrap()),
                None,
                "{at}"
            );
        }
    }

    #[test]
    fn what_a_config_locks_is_its_cliff_and_its_periods_or_nothing_past_a_u64() {
        let none = LockedVesting {
            amount_per_period: 0,
            cliff_duration_from_migration_time: 0,
            frequency: 0,
            number_of_period: 0,
            cliff_unlock_amount: 0,
        };
        assert_eq!(none.total(), Some(0));
        assert!(!none.any());
        let some = LockedVesting {
            amount_per_period: 5,
            number_of_period: 4,
            cliff_unlock_amount: 1,
            ..none
        };
        assert_eq!(some.total(), Some(21));
        assert!(some.any());
        // Each field alone is a lock the config has.
        for locked in [
            LockedVesting {
                amount_per_period: 1,
                ..none
            },
            LockedVesting {
                cliff_duration_from_migration_time: 1,
                ..none
            },
            LockedVesting {
                frequency: 1,
                ..none
            },
            LockedVesting {
                number_of_period: 1,
                ..none
            },
            LockedVesting {
                cliff_unlock_amount: 1,
                ..none
            },
        ] {
            assert!(locked.any());
        }
        // The product and the sum each stop on their own.
        assert_eq!(
            LockedVesting {
                amount_per_period: u64::MAX,
                number_of_period: 2,
                ..none
            }
            .total(),
            None
        );
        assert_eq!(
            LockedVesting {
                amount_per_period: u64::MAX,
                number_of_period: 1,
                cliff_unlock_amount: 1,
                ..none
            }
            .total(),
            None
        );
        assert_eq!(
            LockedVesting {
                amount_per_period: u64::MAX - 1,
                number_of_period: 1,
                cliff_unlock_amount: 1,
                ..none
            }
            .total(),
            Some(u64::MAX)
        );
    }
}
