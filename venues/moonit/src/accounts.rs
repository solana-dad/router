//! **The two accounts a trade reads**, decoded from their bytes: a coin's
//! curve and the program's config.
//!
//! Both are the program's own, written in its framework's layout: eight
//! bytes of name and the fields in order. A decoder reads the fields the
//! program reads and nothing past them; bytes that are not an account of
//! that name, or that do not reach a field, are not one, and a field that
//! names a kind the program has no word for (a currency, a curve, a
//! migration) is not read as any of the known ones.

use dad_venue::Address;

use crate::program::account;

fn u64_at(d: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        d.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

fn u32_at(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        d.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn u16_at(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        d.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn key_at(d: &[u8], at: usize) -> Option<Address> {
    Address::try_from(d.get(at..at.checked_add(32)?)?).ok()
}

/// **The shape of a curve**: how the price moves with what the curve has
/// sold. The program's own numbering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CurveType {
    /// The price per token rises in a line (0).
    Linear,
    /// A constant product on reserves the program fixes (1).
    ConstantProductV1,
    /// The same on other reserves (2).
    ConstantProductV2,
    /// One price per token until the curve completes (3).
    Flat,
    /// The flat curve, whose buys the program takes only signed by its
    /// own backend (4).
    FlatAntiSnipe,
}

impl CurveType {
    pub const fn of(byte: u8) -> Option<CurveType> {
        match byte {
            0 => Some(CurveType::Linear),
            1 => Some(CurveType::ConstantProductV1),
            2 => Some(CurveType::ConstantProductV2),
            3 => Some(CurveType::Flat),
            4 => Some(CurveType::FlatAntiSnipe),
            _ => None,
        }
    }
}

/// **Where a complete curve's funds go**, as the curve names it: the
/// venue the program's migration authority opens the coin's pool on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MigrationTarget {
    Raydium,
    Meteora,
}

impl MigrationTarget {
    pub const fn of(byte: u8) -> Option<MigrationTarget> {
        match byte {
            0 => Some(MigrationTarget::Raydium),
            1 => Some(MigrationTarget::Meteora),
            _ => None,
        }
    }
}

/// **A coin's curve** (`CurveAccount`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurveAccount {
    /// The coin's supply, in atoms: the curve's price is a function of
    /// what of it the curve has sold.
    pub total_supply: u64,
    /// What the curve has not sold. The price is computed from this field
    /// and not from the curve's token account, which can hold more:
    /// tokens sent to it outside a trade do not move the price.
    pub curve_amount: u64,
    pub mint: Address,
    pub decimals: u8,
    /// What the curve is paid in: SOL, the one currency the program has.
    pub collateral_currency: u8,
    pub curve_type: CurveType,
    /// The market cap, in lamports, at which the curve trades no more.
    pub marketcap_threshold: u64,
    pub marketcap_currency: u8,
    pub migration_fee: u64,
    /// The line's price at an empty curve, in lamports a token.
    pub coef_b: u32,
    pub bump: u8,
    pub migration_target: MigrationTarget,
}

impl CurveAccount {
    /// The bytes the program reads of a curve: the name, the fields to the
    /// migration's target, and two more, whose value no trade was seen to
    /// depend on. It refuses a shorter account.
    pub const FIELDS_LEN: usize = 84;

    /// The curve from its account's bytes. `None` where they are not a
    /// curve: another name, too short, or a currency, a curve or a
    /// migration the program has no word for.
    pub fn decode(d: &[u8]) -> Option<CurveAccount> {
        if d.len() < Self::FIELDS_LEN || d.get(..8)? != account::CURVE_ACCOUNT {
            return None;
        }
        Some(CurveAccount {
            total_supply: u64_at(d, 8)?,
            curve_amount: u64_at(d, 16)?,
            mint: key_at(d, 24)?,
            decimals: *d.get(56)?,
            collateral_currency: *d.get(57)?,
            curve_type: CurveType::of(*d.get(58)?)?,
            marketcap_threshold: u64_at(d, 59)?,
            marketcap_currency: *d.get(67)?,
            migration_fee: u64_at(d, 68)?,
            coef_b: u32_at(d, 76)?,
            bump: *d.get(80)?,
            migration_target: MigrationTarget::of(*d.get(81)?)?,
        })
    }
}

/// **The program's config** (`ConfigAccount`): what every trade is charged
/// and who is paid it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    /// The two wallets a trade pays its fee to, which its instruction
    /// names and the program holds to these.
    pub helio_fee: Address,
    pub dex_fee: Address,
    /// The fee of every trade, in basis points of the SOL it moves.
    pub fee_bps: u16,
    /// The share of the fee the second wallet is paid, in percent.
    pub dex_fee_share: u8,
}

impl Config {
    /// The bytes the fields reach.
    pub const FIELDS_LEN: usize = 171;

    /// The config from its account's bytes. `None` where they are not the
    /// config, or where its fee is the whole of a trade or more.
    pub fn decode(d: &[u8]) -> Option<Config> {
        if d.len() < Self::FIELDS_LEN || d.get(..8)? != account::CONFIG_ACCOUNT {
            return None;
        }
        let config = Config {
            helio_fee: key_at(d, 104)?,
            dex_fee: key_at(d, 136)?,
            fee_bps: u16_at(d, 168)?,
            dex_fee_share: *d.get(170)?,
        };
        (config.fee_bps < 10_000 && config.dex_fee_share <= 100).then_some(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn curve() -> Vec<u8> {
        let mut d = vec![0u8; 409];
        d[..8].copy_from_slice(&account::CURVE_ACCOUNT);
        d[8..16].copy_from_slice(&1_000_000_000_000_000_000u64.to_le_bytes());
        d[16..24].copy_from_slice(&600_000_000_000_000_000u64.to_le_bytes());
        d[24..56].copy_from_slice(&[7; 32]);
        d[56] = 9;
        d[58] = 1;
        d[59..67].copy_from_slice(&345_000_000_000u64.to_le_bytes());
        d[68..76].copy_from_slice(&2u64.to_le_bytes());
        d[76..80].copy_from_slice(&25u32.to_le_bytes());
        d[80] = 255;
        d[81] = 1;
        d
    }

    #[test]
    fn a_curve_reads_its_fields() {
        let c = CurveAccount::decode(&curve()).unwrap();
        assert_eq!(
            (c.total_supply, c.curve_amount, c.decimals, c.curve_type),
            (
                1_000_000_000_000_000_000,
                600_000_000_000_000_000,
                9,
                CurveType::ConstantProductV1
            )
        );
        assert_eq!(c.mint, Address::new_from_array([7; 32]));
        assert_eq!(
            (c.marketcap_threshold, c.migration_fee, c.coef_b, c.bump),
            (345_000_000_000, 2, 25, 255)
        );
        assert_eq!(c.migration_target, MigrationTarget::Meteora);
        // The program reads 84 bytes: shorter is no curve.
        assert!(CurveAccount::decode(&curve()[..CurveAccount::FIELDS_LEN]).is_some());
        assert!(CurveAccount::decode(&curve()[..CurveAccount::FIELDS_LEN - 1]).is_none());
    }

    #[test]
    fn a_kind_the_program_has_no_word_for_is_no_curve() {
        for (at, byte) in [(58, 5u8), (81, 2)] {
            let mut d = curve();
            d[at] = byte;
            assert_eq!(CurveAccount::decode(&d), None, "{at}");
        }
        let mut d = curve();
        d[0] ^= 1;
        assert_eq!(CurveAccount::decode(&d), None);
        for t in 0..=4 {
            let mut d = curve();
            d[58] = t;
            assert!(CurveAccount::decode(&d).is_some(), "{t}");
        }
    }

    #[test]
    fn the_config_reads_its_fee_and_its_wallets() {
        let mut d = vec![0u8; 403];
        d[..8].copy_from_slice(&account::CONFIG_ACCOUNT);
        d[104..136].copy_from_slice(&[4; 32]);
        d[136..168].copy_from_slice(&[5; 32]);
        d[168..170].copy_from_slice(&100u16.to_le_bytes());
        d[170] = 50;
        let c = Config::decode(&d).unwrap();
        assert_eq!(c.helio_fee, Address::new_from_array([4; 32]));
        assert_eq!(c.dex_fee, Address::new_from_array([5; 32]));
        assert_eq!((c.fee_bps, c.dex_fee_share), (100, 50));
        assert!(Config::decode(&d[..Config::FIELDS_LEN]).is_some());
        assert!(Config::decode(&d[..Config::FIELDS_LEN - 1]).is_none());
        // A fee of the whole trade, or a share past the whole fee, is no
        // config a trade can be priced on.
        let mut whole = d.clone();
        whole[168..170].copy_from_slice(&10_000u16.to_le_bytes());
        assert!(Config::decode(&whole).is_none());
        let mut share = d;
        share[170] = 101;
        assert!(Config::decode(&share).is_none());
    }
}
