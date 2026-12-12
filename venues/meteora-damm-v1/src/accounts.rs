//! **The pool and its two vaults**, decoded from their bytes.
//!
//! A pool's account is Borsh after its eight first bytes: it names its two
//! mints, the vault of each, its own token account of each vault's shares,
//! the account the protocol's part of a fee goes to on each side, its fees,
//! when it opens, and its curve. A vault is an account of Meteora's vault
//! program, one per mint: what it holds in all, the profit it still keeps
//! locked, its token account and the mint of its shares.
//!
//! A decoder reads only bytes that are there, and answers `None` for bytes
//! the program would not deserialize: a flag that is neither 0 nor 1, a
//! kind of pool, of curve or of depeg it does not have.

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

/// A Borsh `bool`: one byte, 0 or 1, and nothing else.
fn bool_at(d: &[u8], at: usize) -> Option<bool> {
    match d.get(at)? {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

/// A pool's fees: of every input the trade fee, `trade_numerator /
/// trade_denominator`, and of that fee the protocol's part, `protocol_numerator
/// / protocol_denominator`. The rest of the trade fee stays with the
/// pool's liquidity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fees {
    pub trade_numerator: u64,
    pub trade_denominator: u64,
    pub protocol_numerator: u64,
    pub protocol_denominator: u64,
}

/// Which stake pool a depeg pool's token B is a share of, and so how the
/// program refreshes the price it caches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DepegKind {
    /// No depeg: both tokens are priced as they are.
    None,
    Marinade,
    Lido,
    SplStake,
}

impl DepegKind {
    pub const fn of(byte: u8) -> Option<DepegKind> {
        match byte {
            0 => Some(DepegKind::None),
            1 => Some(DepegKind::Marinade),
            2 => Some(DepegKind::Lido),
            3 => Some(DepegKind::SplStake),
            _ => None,
        }
    }
}

/// What a stable pool caches of its token B's stake pool: the price of a
/// share in its token A, scaled by 10⁶, and when it was cached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Depeg {
    pub base_virtual_price: u64,
    /// The chain's seconds at the cache.
    pub base_cache_updated: u64,
    pub kind: DepegKind,
}

/// A stable curve: its amplification, the factors that bring both
/// tokens to one scale, and its depeg.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stable {
    pub amp: u64,
    pub multiplier_a: u64,
    pub multiplier_b: u64,
    pub precision_factor: u8,
    pub depeg: Depeg,
    pub last_amp_updated_timestamp: u64,
}

/// The curve a pool swaps on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Curve {
    ConstantProduct,
    Stable(Stable),
}

/// A pool's account, as a swap reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolState {
    pub lp_mint: Address,
    pub token_a_mint: Address,
    pub token_b_mint: Address,
    pub a_vault: Address,
    pub b_vault: Address,
    /// The pool's token accounts of each vault's shares.
    pub a_vault_lp: Address,
    pub b_vault_lp: Address,
    pub enabled: bool,
    /// The token accounts the protocol's part of a fee goes to, on each
    /// side.
    pub protocol_token_a_fee: Address,
    pub protocol_token_b_fee: Address,
    pub fees: Fees,
    /// 0 permissioned, 1 permissionless.
    pub pool_type: u8,
    /// The stake pool a depeg pool refreshes its cached price from.
    pub stake: Address,
    /// The slot or the second from which the pool swaps
    /// ([`PoolState::activation_type`]).
    pub activation_point: u64,
    /// 0: [`PoolState::activation_point`] is a slot; 1: a second of the
    /// chain's clock.
    pub activation_type: u8,
    pub curve: Curve,
}

/// Where each field sits in a pool's account.
pub(crate) mod at {
    pub const LP_MINT: usize = 8;
    pub const TOKEN_A_MINT: usize = 40;
    pub const TOKEN_B_MINT: usize = 72;
    pub const A_VAULT: usize = 104;
    pub const B_VAULT: usize = 136;
    pub const A_VAULT_LP: usize = 168;
    pub const B_VAULT_LP: usize = 200;
    pub const ENABLED: usize = 233;
    pub const PROTOCOL_TOKEN_A_FEE: usize = 234;
    pub const PROTOCOL_TOKEN_B_FEE: usize = 266;
    pub const FEES: usize = 330;
    pub const POOL_TYPE: usize = 362;
    pub const STAKE: usize = 363;
    pub const ACTIVATION_POINT: usize = 403;
    pub const ACTIVATION_TYPE: usize = 475;
    pub const CURVE: usize = 874;
    pub const AMP: usize = 875;
    pub const MULTIPLIER_A: usize = 883;
    pub const MULTIPLIER_B: usize = 891;
    pub const PRECISION_FACTOR: usize = 899;
    pub const BASE_VIRTUAL_PRICE: usize = 900;
    pub const BASE_CACHE_UPDATED: usize = 908;
    pub const DEPEG_TYPE: usize = 916;
    pub const LAST_AMP_UPDATED: usize = 917;
}

impl PoolState {
    /// The least a pool's account holds: through its curve's kind, the
    /// end of a constant-product pool.
    pub const MIN_LEN: usize = at::CURVE + 1;
    /// The end of a stable pool's curve.
    pub const STABLE_LEN: usize = at::LAST_AMP_UPDATED + 8;

    /// The pool, from its account's bytes: `None` for bytes of another
    /// account, too short for what the program reads, or that it would not
    /// deserialize.
    pub fn decode(d: &[u8]) -> Option<PoolState> {
        if !d.starts_with(&account::POOL) || d.len() < Self::MIN_LEN {
            return None;
        }
        let pool_type = *d.get(at::POOL_TYPE)?;
        if pool_type > 1 {
            return None;
        }
        let curve = match *d.get(at::CURVE)? {
            0 => Curve::ConstantProduct,
            1 => Curve::Stable(Stable {
                amp: u64_at(d, at::AMP)?,
                multiplier_a: u64_at(d, at::MULTIPLIER_A)?,
                multiplier_b: u64_at(d, at::MULTIPLIER_B)?,
                precision_factor: *d.get(at::PRECISION_FACTOR)?,
                depeg: Depeg {
                    base_virtual_price: u64_at(d, at::BASE_VIRTUAL_PRICE)?,
                    base_cache_updated: u64_at(d, at::BASE_CACHE_UPDATED)?,
                    kind: DepegKind::of(*d.get(at::DEPEG_TYPE)?)?,
                },
                last_amp_updated_timestamp: u64_at(d, at::LAST_AMP_UPDATED)?,
            }),
            _ => return None,
        };
        Some(PoolState {
            lp_mint: key_at(d, at::LP_MINT)?,
            token_a_mint: key_at(d, at::TOKEN_A_MINT)?,
            token_b_mint: key_at(d, at::TOKEN_B_MINT)?,
            a_vault: key_at(d, at::A_VAULT)?,
            b_vault: key_at(d, at::B_VAULT)?,
            a_vault_lp: key_at(d, at::A_VAULT_LP)?,
            b_vault_lp: key_at(d, at::B_VAULT_LP)?,
            enabled: bool_at(d, at::ENABLED)?,
            protocol_token_a_fee: key_at(d, at::PROTOCOL_TOKEN_A_FEE)?,
            protocol_token_b_fee: key_at(d, at::PROTOCOL_TOKEN_B_FEE)?,
            fees: Fees {
                trade_numerator: u64_at(d, at::FEES)?,
                trade_denominator: u64_at(d, at::FEES + 8)?,
                protocol_numerator: u64_at(d, at::FEES + 16)?,
                protocol_denominator: u64_at(d, at::FEES + 24)?,
            },
            pool_type,
            stake: key_at(d, at::STAKE)?,
            activation_point: u64_at(d, at::ACTIVATION_POINT)?,
            activation_type: *d.get(at::ACTIVATION_TYPE)?,
            curve,
        })
    }
}

/// What a vault keeps of the profit its strategies reported: the amount
/// locked at the last report, when that was, and how fast it unlocks, in
/// 10⁻¹² of it a second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LockedProfit {
    pub last_updated_locked_profit: u64,
    pub last_report: u64,
    pub locked_profit_degradation: u64,
}

/// A vault of Meteora's vault program, as a swap reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vault {
    /// 1 where the vault takes deposits.
    pub enabled: u8,
    /// All the vault holds, in its token vault and lent to its
    /// strategies, the profit still locked included.
    pub total_amount: u64,
    /// The vault's token account: what a withdrawal is paid from.
    pub token_vault: Address,
    pub token_mint: Address,
    /// The mint of the vault's shares.
    pub lp_mint: Address,
    /// How many shares of the vault there are, as the vault counts them:
    /// what its shares are priced over. `None` where the vault does not
    /// count them. The mint's supply is not it: a share burnt outside the
    /// vault leaves the mint and stays in the count.
    pub lp_supply: Option<u64>,
    pub locked_profit: LockedProfit,
}

impl Vault {
    /// The end of the last field a swap reads.
    pub const MIN_LEN: usize = 1_227;

    /// Where the vault keeps its count of its shares: a flag, 1 where it
    /// counts them, and the count. In the last of the thirty places the
    /// vault had for its strategies.
    pub const LP_SUPPLY_AT: usize = 1_075;

    /// The vault, from its account's bytes: `None` for bytes of another
    /// account, too short for what the program reads, or whose flag of
    /// its count is neither 0 nor 1.
    pub fn decode(d: &[u8]) -> Option<Vault> {
        if !d.starts_with(&account::VAULT) || d.len() < Self::MIN_LEN {
            return None;
        }
        let lp_supply = match d.get(Self::LP_SUPPLY_AT)? {
            0 => None,
            1 => Some(u64_at(d, Self::LP_SUPPLY_AT + 1)?),
            _ => return None,
        };
        Some(Vault {
            lp_supply,
            enabled: *d.get(8)?,
            total_amount: u64_at(d, 11)?,
            token_vault: key_at(d, 19)?,
            token_mint: key_at(d, 83)?,
            lp_mint: key_at(d, 115)?,
            locked_profit: LockedProfit {
                last_updated_locked_profit: u64_at(d, 1_203)?,
                last_report: u64_at(d, 1_211)?,
                locked_profit_degradation: u64_at(d, 1_219)?,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    /// A stable pool with a depeg, every field written at its place.
    fn written() -> Vec<u8> {
        let mut d = vec![0u8; 944];
        d[..8].copy_from_slice(&account::POOL);
        for (n, place) in [
            at::LP_MINT,
            at::TOKEN_A_MINT,
            at::TOKEN_B_MINT,
            at::A_VAULT,
            at::B_VAULT,
            at::A_VAULT_LP,
            at::B_VAULT_LP,
            at::PROTOCOL_TOKEN_A_FEE,
            at::PROTOCOL_TOKEN_B_FEE,
            at::STAKE,
        ]
        .into_iter()
        .enumerate()
        {
            d[place..place + 32].copy_from_slice(&[n as u8 + 1; 32]);
        }
        d[at::ENABLED] = 1;
        for (n, place) in [
            at::FEES,
            at::FEES + 8,
            at::FEES + 16,
            at::FEES + 24,
            at::ACTIVATION_POINT,
            at::AMP,
            at::MULTIPLIER_A,
            at::MULTIPLIER_B,
            at::BASE_VIRTUAL_PRICE,
            at::BASE_CACHE_UPDATED,
            at::LAST_AMP_UPDATED,
        ]
        .into_iter()
        .enumerate()
        {
            d[place..place + 8].copy_from_slice(&(100 + n as u64).to_le_bytes());
        }
        d[at::POOL_TYPE] = 1;
        d[at::ACTIVATION_TYPE] = 1;
        d[at::CURVE] = 1;
        d[at::PRECISION_FACTOR] = 9;
        d[at::DEPEG_TYPE] = 3;
        d
    }

    #[test]
    fn every_field_is_read_where_the_program_keeps_it() {
        let pool = PoolState::decode(&written()).unwrap();
        assert_eq!(
            [
                pool.lp_mint,
                pool.token_a_mint,
                pool.token_b_mint,
                pool.a_vault,
                pool.b_vault,
                pool.a_vault_lp,
                pool.b_vault_lp,
                pool.protocol_token_a_fee,
                pool.protocol_token_b_fee,
                pool.stake,
            ],
            [
                key(1),
                key(2),
                key(3),
                key(4),
                key(5),
                key(6),
                key(7),
                key(8),
                key(9),
                key(10)
            ]
        );
        assert!(pool.enabled);
        assert_eq!(
            pool.fees,
            Fees {
                trade_numerator: 100,
                trade_denominator: 101,
                protocol_numerator: 102,
                protocol_denominator: 103,
            }
        );
        assert_eq!(pool.activation_point, 104);
        assert_eq!((pool.pool_type, pool.activation_type), (1, 1));
        assert_eq!(
            pool.curve,
            Curve::Stable(Stable {
                amp: 105,
                multiplier_a: 106,
                multiplier_b: 107,
                precision_factor: 9,
                depeg: Depeg {
                    base_virtual_price: 108,
                    base_cache_updated: 109,
                    kind: DepegKind::SplStake,
                },
                last_amp_updated_timestamp: 110,
            })
        );
    }

    /// A constant-product pool reads nothing after its curve's kind: what
    /// is written there is not its curve.
    #[test]
    fn a_constant_product_pool_ends_at_its_curves_kind() {
        let mut d = written();
        d[at::CURVE] = 0;
        assert_eq!(PoolState::decode(&d).unwrap().curve, Curve::ConstantProduct);
        assert_eq!(
            PoolState::decode(&d[..PoolState::MIN_LEN]).unwrap().curve,
            Curve::ConstantProduct
        );
        assert_eq!(PoolState::decode(&d[..PoolState::MIN_LEN - 1]), None);
        // A stable pool needs its curve whole.
        let d = written();
        assert!(PoolState::decode(&d[..PoolState::STABLE_LEN]).is_some());
        assert_eq!(PoolState::decode(&d[..PoolState::STABLE_LEN - 1]), None);
    }

    /// What the program would not deserialize is no pool: another first
    /// eight bytes, a flag past 1, a kind of pool, curve or depeg it does
    /// not have.
    #[test]
    fn bytes_the_program_would_not_read_are_no_pool() {
        let mut d = written();
        d[0] ^= 1;
        assert_eq!(PoolState::decode(&d), None);
        for (place, bad) in [
            (at::ENABLED, 2u8),
            (at::POOL_TYPE, 2),
            (at::CURVE, 2),
            (at::DEPEG_TYPE, 4),
        ] {
            let mut d = written();
            d[place] = bad;
            assert_eq!(PoolState::decode(&d), None, "{place}");
            d[place] = bad - 1;
            assert!(PoolState::decode(&d).is_some(), "{place}");
        }
        let mut d = written();
        d[at::ENABLED] = 0;
        assert!(!PoolState::decode(&d).unwrap().enabled);
    }

    fn vault() -> Vec<u8> {
        let mut d = vec![0u8; 1_232];
        d[..8].copy_from_slice(&account::VAULT);
        d[8] = 1;
        d[11..19].copy_from_slice(&7_000u64.to_le_bytes());
        d[19..51].copy_from_slice(&[1; 32]);
        d[51..83].copy_from_slice(&[9; 32]);
        d[83..115].copy_from_slice(&[2; 32]);
        d[115..147].copy_from_slice(&[3; 32]);
        d[1_075] = 1;
        d[1_076..1_084].copy_from_slice(&5_000u64.to_le_bytes());
        d[1_203..1_211].copy_from_slice(&11u64.to_le_bytes());
        d[1_211..1_219].copy_from_slice(&12u64.to_le_bytes());
        d[1_219..1_227].copy_from_slice(&13u64.to_le_bytes());
        d
    }

    #[test]
    fn a_vault_is_read_where_the_program_keeps_it() {
        assert_eq!(
            Vault::decode(&vault()),
            Some(Vault {
                enabled: 1,
                total_amount: 7_000,
                token_vault: key(1),
                token_mint: key(2),
                lp_mint: key(3),
                lp_supply: Some(5_000),
                locked_profit: LockedProfit {
                    last_updated_locked_profit: 11,
                    last_report: 12,
                    locked_profit_degradation: 13,
                },
            })
        );
        let d = vault();
        assert!(Vault::decode(&d[..Vault::MIN_LEN]).is_some());
        assert_eq!(Vault::decode(&d[..Vault::MIN_LEN - 1]), None);
        let mut d = vault();
        d[7] ^= 1;
        assert_eq!(Vault::decode(&d), None);
        // A vault that does not count its shares, and a flag that says
        // neither.
        let mut d = vault();
        d[Vault::LP_SUPPLY_AT] = 0;
        assert_eq!(Vault::decode(&d).unwrap().lp_supply, None);
        d[Vault::LP_SUPPLY_AT] = 2;
        assert_eq!(Vault::decode(&d), None);
        // A pool is not a vault, nor a vault a pool.
        assert_eq!(Vault::decode(&written()), None);
        assert_eq!(PoolState::decode(&vault()), None);
    }

    /// No length and no byte makes a decoder panic.
    #[test]
    fn a_decoder_reads_only_bytes_that_are_there() {
        let pool = written();
        let vault = vault();
        for len in 0..pool.len() {
            let _ = PoolState::decode(&pool[..len]);
        }
        for len in 0..vault.len() {
            let _ = Vault::decode(&vault[..len]);
        }
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        for _ in 0..2_000 {
            let mut d = pool.clone();
            for _ in 0..8 {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                let at = (state % d.len() as u64) as usize;
                d[at] = (state >> 32) as u8;
            }
            let _ = PoolState::decode(&d);
            let _ = Vault::decode(&d);
        }
    }
}
