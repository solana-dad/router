//! **The pool account and the program's config**: what a swap reads of
//! them. A pool's reserves are its own numbers, not its vaults' balances.

use dad_venue::Address;

use crate::program::account;

/// The most accounts a pool shares its fee with.
pub const BENEFICIARIES: usize = 5;

/// Who a pool shares its fee with, and its part of a swap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Beneficiary {
    pub wallet: Address,
    pub bps: u16,
}

/// A pool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolState {
    pub enabled: bool,
    pub owner: Address,
    pub mint_a: Address,
    pub mint_b: Address,
    pub reserve_a: u64,
    pub reserve_b: u64,
    /// What the curve counts over the reserve of mint A.
    pub shift: u64,
    /// 0 for the constant product, 1 for the exponential curve.
    pub curve: u8,
    pub beneficiaries: Vec<Beneficiary>,
    /// The bump of its own address.
    pub bump: u8,
}

fn key(data: &[u8], at: usize) -> Option<Address> {
    let bytes: [u8; 32] = data.get(at..at + 32)?.try_into().ok()?;
    Some(Address::new_from_array(bytes))
}

fn short(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

impl PoolState {
    pub const LEN: usize = 326;
    pub const MINT_A_AT: usize = 41;
    pub const MINT_B_AT: usize = 73;

    /// The pool in `data`: `None` for bytes that are not one, or whose
    /// amounts are past what a token account holds.
    pub fn decode(data: &[u8]) -> Option<PoolState> {
        if data.len() != Self::LEN || !data.starts_with(&account::POOL) {
            return None;
        }
        let amount = |at: usize| -> Option<u64> {
            u64::try_from(u128::from_le_bytes(data.get(at..at + 16)?.try_into().ok()?)).ok()
        };
        let count = usize::from(*data.get(154)?);
        if count > BENEFICIARIES {
            return None;
        }
        let beneficiary = |i: usize| {
            Some(Beneficiary {
                wallet: key(data, 155 + 34 * i)?,
                bps: short(data, 187 + 34 * i)?,
            })
        };
        Some(PoolState {
            enabled: *data.get(8)? != 0,
            owner: key(data, 9)?,
            mint_a: key(data, Self::MINT_A_AT)?,
            mint_b: key(data, Self::MINT_B_AT)?,
            reserve_a: amount(105)?,
            reserve_b: amount(121)?,
            shift: amount(137)?,
            curve: *data.get(153)?,
            beneficiaries: (0..count).map(beneficiary).collect::<Option<_>>()?,
            bump: *data.get(325)?,
        })
    }
}

/// The program's config: its own part of every swap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlatformConfig {
    pub platform: Beneficiary,
}

impl PlatformConfig {
    pub const LEN: usize = 107;

    /// The config in `data`: `None` for bytes that are not one.
    pub fn decode(data: &[u8]) -> Option<PlatformConfig> {
        if data.len() != Self::LEN || !data.starts_with(&account::PLATFORM_CONFIG) {
            return None;
        }
        Some(PlatformConfig {
            platform: Beneficiary {
                wallet: key(data, 40)?,
                bps: short(data, 104)?,
            },
        })
    }
}
