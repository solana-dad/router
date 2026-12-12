//! **The three accounts a swap is priced on**, decoded from their bytes:
//! the curve's own (`PoolState`), the global config it was made under
//! (`GlobalConfig`) and its platform's config (`PlatformConfig`).
//!
//! A curve is one account of 429 bytes: its status, what it sells and
//! raises, its virtual and real reserves, the protocol's fee it holds, its
//! two configs, its mints and vaults, and its creator. The global config,
//! one a quote mint, a curve kind and an index, holds the kind of the
//! curve and the protocol's fee rate; the platform's config, the
//! platform's rate and the creator's, and the config of the pool a curve
//! of the platform migrates into. The program writes each at its length and
//! reads each by its layout, and so does this module: an account of
//! another length is not one of them.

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

/// What a curve locks of its coin for its creator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vesting {
    pub total_locked_amount: u64,
    pub cliff_period: u64,
    pub unlock_period: u64,
    pub start_time: u64,
    pub allocated_share_amount: u64,
}

/// A curve's account, as far as a swap reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolState {
    /// How far the curve is ([`Status`]).
    pub status: u8,
    pub base_decimals: u8,
    pub quote_decimals: u8,
    /// Which program the curve migrates to ([`MigrateType`]).
    pub migrate_type: u8,
    pub supply: u64,
    /// The coin the curve sells before it is complete.
    pub total_base_sell: u64,
    /// The reserves the curve prices on: the virtual ones it was made
    /// with, and the real ones its swaps moved. The coin's side is the
    /// virtual less the real, the quote's the virtual and the real.
    pub virtual_base: u64,
    pub virtual_quote: u64,
    pub real_base: u64,
    pub real_quote: u64,
    /// The quote the curve raises selling all it sells.
    pub total_quote_fund_raising: u64,
    /// The protocol's fees the curve holds in its quote vault.
    pub quote_protocol_fee: u64,
    pub platform_fee: u64,
    pub migrate_fee: u64,
    pub vesting: Vesting,
    pub global_config: Address,
    pub platform_config: Address,
    pub base_mint: Address,
    pub quote_mint: Address,
    pub base_vault: Address,
    pub quote_vault: Address,
    /// Whose fee vault the creator's fee is paid into.
    pub creator: Address,
    /// Which mints are under Token-2022: bit 0 the coin, bit 1 the quote.
    pub token_program_flag: u8,
}

impl PoolState {
    /// The length of a curve's account.
    pub const LEN: usize = 429;
    /// Where its coin's mint and its quote's are.
    pub const BASE_MINT_AT: usize = 205;
    pub const QUOTE_MINT_AT: usize = 237;

    /// The curve from its account's bytes. `None` when they are not a
    /// curve's: another discriminator or another length.
    pub fn decode(d: &[u8]) -> Option<PoolState> {
        if d.len() != Self::LEN || d.get(..8)? != account::POOL_STATE {
            return None;
        }
        Some(PoolState {
            status: *d.get(17)?,
            base_decimals: *d.get(18)?,
            quote_decimals: *d.get(19)?,
            migrate_type: *d.get(20)?,
            supply: u64_at(d, 21)?,
            total_base_sell: u64_at(d, 29)?,
            virtual_base: u64_at(d, 37)?,
            virtual_quote: u64_at(d, 45)?,
            real_base: u64_at(d, 53)?,
            real_quote: u64_at(d, 61)?,
            total_quote_fund_raising: u64_at(d, 69)?,
            quote_protocol_fee: u64_at(d, 77)?,
            platform_fee: u64_at(d, 85)?,
            migrate_fee: u64_at(d, 93)?,
            vesting: Vesting {
                total_locked_amount: u64_at(d, 101)?,
                cliff_period: u64_at(d, 109)?,
                unlock_period: u64_at(d, 117)?,
                start_time: u64_at(d, 125)?,
                allocated_share_amount: u64_at(d, 133)?,
            },
            global_config: key_at(d, 141)?,
            platform_config: key_at(d, 173)?,
            base_mint: key_at(d, Self::BASE_MINT_AT)?,
            quote_mint: key_at(d, Self::QUOTE_MINT_AT)?,
            base_vault: key_at(d, 269)?,
            quote_vault: key_at(d, 301)?,
            creator: key_at(d, 333)?,
            token_program_flag: *d.get(365)?,
        })
    }
}

/// A global config's account, as far as a swap reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlobalConfig {
    /// The kind of curve of every pool made under it ([`CurveType`]).
    pub curve_type: u8,
    pub index: u16,
    /// The protocol's fee, per million of the quote side of a swap.
    pub trade_fee_rate: u64,
    pub quote_mint: Address,
}

impl GlobalConfig {
    /// The length of a global config's account.
    pub const LEN: usize = 371;

    /// The config from its account's bytes. `None` when they are not a
    /// global config's.
    pub fn decode(d: &[u8]) -> Option<GlobalConfig> {
        if d.len() != Self::LEN || d.get(..8)? != account::GLOBAL_CONFIG {
            return None;
        }
        Some(GlobalConfig {
            curve_type: *d.get(16)?,
            index: u16::from_le_bytes(d.get(17..19)?.try_into().ok()?),
            trade_fee_rate: u64_at(d, 27)?,
            quote_mint: key_at(d, 83)?,
        })
    }
}

/// A platform's config, as far as a swap reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlatformConfig {
    /// The platform's fee, per million of the quote side of a swap.
    pub fee_rate: u64,
    /// The config the pool a curve of the platform migrates into is made
    /// under.
    pub cpswap_config: Address,
    /// The creator's fee, per million of the quote side of a swap.
    pub creator_fee_rate: u64,
}

impl PlatformConfig {
    /// The length of a platform's config.
    pub const LEN: usize = 944;

    /// The config from its account's bytes. `None` when they are not a
    /// platform's config.
    pub fn decode(d: &[u8]) -> Option<PlatformConfig> {
        if d.len() != Self::LEN || d.get(..8)? != account::PLATFORM_CONFIG {
            return None;
        }
        Some(PlatformConfig {
            fee_rate: u64_at(d, 104)?,
            cpswap_config: key_at(d, 688)?,
            creator_fee_rate: u64_at(d, 720)?,
        })
    }
}

/// How far a curve is ([`PoolState::status`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// The curve trades: it raises its quote.
    Fund,
    /// Complete: it has sold all it sells and waits for its migration.
    Migrate,
    /// Migrated: the pool it migrated into trades.
    Trade,
}

impl Status {
    pub const fn of(byte: u8) -> Option<Status> {
        match byte {
            0 => Some(Status::Fund),
            1 => Some(Status::Migrate),
            2 => Some(Status::Trade),
            _ => None,
        }
    }
}

/// The kind of a curve ([`GlobalConfig::curve_type`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CurveType {
    /// A constant product of the virtual and real reserves.
    ConstantProduct,
    /// One price for every atom.
    FixedPrice,
    /// A price that grows in a line with what the curve sold.
    Linear,
}

impl CurveType {
    pub const fn of(byte: u8) -> Option<CurveType> {
        match byte {
            0 => Some(CurveType::ConstantProduct),
            1 => Some(CurveType::FixedPrice),
            2 => Some(CurveType::Linear),
            _ => None,
        }
    }
}

/// Which program a complete curve migrates to
/// ([`PoolState::migrate_type`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrateType {
    /// Raydium's first AMM, on an order-book market the migration names.
    AmmV4,
    /// Raydium's constant-product program, under the config of the
    /// curve's platform.
    Cpmm,
}

impl MigrateType {
    pub const fn of(byte: u8) -> Option<MigrateType> {
        match byte {
            0 => Some(MigrateType::AmmV4),
            1 => Some(MigrateType::Cpmm),
            _ => None,
        }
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

    fn word(d: &[u8], at: usize) -> u64 {
        u64::from_le_bytes(d[at..at + 8].try_into().unwrap())
    }

    fn key(d: &[u8], at: usize) -> Address {
        Address::try_from(&d[at..at + 32]).unwrap()
    }

    /// Each field is read where the layout puts it: the bytes of a written
    /// account come back at their places.
    #[test]
    fn a_curve_reads_each_field_at_its_place() {
        let d = written(PoolState::LEN, account::POOL_STATE);
        let s = PoolState::decode(&d).unwrap();
        assert_eq!(
            (s.status, s.base_decimals, s.quote_decimals, s.migrate_type),
            (d[17], d[18], d[19], d[20])
        );
        assert_eq!(
            [
                s.supply,
                s.total_base_sell,
                s.virtual_base,
                s.virtual_quote,
                s.real_base,
                s.real_quote,
                s.total_quote_fund_raising,
                s.quote_protocol_fee,
                s.platform_fee,
                s.migrate_fee,
            ],
            core::array::from_fn(|i| word(&d, 21 + 8 * i))
        );
        assert_eq!(
            [
                s.vesting.total_locked_amount,
                s.vesting.cliff_period,
                s.vesting.unlock_period,
                s.vesting.start_time,
                s.vesting.allocated_share_amount,
            ],
            core::array::from_fn(|i| word(&d, 101 + 8 * i))
        );
        assert_eq!(
            [
                s.global_config,
                s.platform_config,
                s.base_mint,
                s.quote_mint,
                s.base_vault,
                s.quote_vault,
                s.creator,
            ],
            core::array::from_fn(|i| key(&d, 141 + 32 * i))
        );
        assert_eq!(s.token_program_flag, d[365]);
    }

    #[test]
    fn a_config_reads_each_field_at_its_place() {
        let d = written(GlobalConfig::LEN, account::GLOBAL_CONFIG);
        let g = GlobalConfig::decode(&d).unwrap();
        assert_eq!(g.curve_type, d[16]);
        assert_eq!(g.index, u16::from_le_bytes([d[17], d[18]]));
        assert_eq!(g.trade_fee_rate, word(&d, 27));
        assert_eq!(g.quote_mint, key(&d, 83));
        let d = written(PlatformConfig::LEN, account::PLATFORM_CONFIG);
        let p = PlatformConfig::decode(&d).unwrap();
        assert_eq!(p.fee_rate, word(&d, 104));
        assert_eq!(p.cpswap_config, key(&d, 688));
        assert_eq!(p.creator_fee_rate, word(&d, 720));
    }

    /// Another name, or a byte more or less, is not the account; and
    /// nothing panics on any length.
    #[test]
    fn another_name_or_length_is_not_the_account() {
        for (len, name, decodes) in [
            (
                PoolState::LEN,
                account::POOL_STATE,
                (|d: &[u8]| PoolState::decode(d).is_some()) as fn(&[u8]) -> bool,
            ),
            (GlobalConfig::LEN, account::GLOBAL_CONFIG, |d: &[u8]| {
                GlobalConfig::decode(d).is_some()
            }),
            (
                PlatformConfig::LEN,
                account::PLATFORM_CONFIG,
                |d: &[u8]| PlatformConfig::decode(d).is_some(),
            ),
        ] {
            let d = written(len, name);
            assert!(decodes(&d));
            assert!(!decodes(&d[..len - 1]));
            let mut longer = d.clone();
            longer.push(0);
            assert!(!decodes(&longer));
            let mut renamed = d.clone();
            renamed[0] ^= 1;
            assert!(!decodes(&renamed));
            for cut in 0..len {
                assert!(!decodes(&d[..cut]));
            }
        }
        // The three names are three.
        assert_ne!(account::POOL_STATE, account::GLOBAL_CONFIG);
        assert_ne!(account::GLOBAL_CONFIG, account::PLATFORM_CONFIG);
    }

    /// Each kind a byte names, and none past the known ones.
    #[test]
    fn a_kind_the_module_does_not_know_is_none() {
        assert_eq!(Status::of(0), Some(Status::Fund));
        assert_eq!(Status::of(1), Some(Status::Migrate));
        assert_eq!(Status::of(2), Some(Status::Trade));
        assert_eq!(CurveType::of(0), Some(CurveType::ConstantProduct));
        assert_eq!(CurveType::of(1), Some(CurveType::FixedPrice));
        assert_eq!(CurveType::of(2), Some(CurveType::Linear));
        assert_eq!(MigrateType::of(0), Some(MigrateType::AmmV4));
        assert_eq!(MigrateType::of(1), Some(MigrateType::Cpmm));
        for byte in 3..=u8::MAX {
            assert_eq!(Status::of(byte), None);
            assert_eq!(CurveType::of(byte), None);
        }
        for byte in 2..=u8::MAX {
            assert_eq!(MigrateType::of(byte), None);
        }
    }
}
