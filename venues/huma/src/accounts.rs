//! **The pool's settings, its state, a mode and where its money is lent**,
//! decoded without panicking.

use dad_venue::Address;

use crate::program::account;

fn bytes<const N: usize>(data: &[u8], at: usize) -> Option<[u8; N]> {
    data.get(at..)?.first_chunk().copied()
}

fn half(data: &[u8], at: usize) -> Option<u16> {
    bytes(data, at).map(u16::from_le_bytes)
}

fn word(data: &[u8], at: usize) -> Option<u64> {
    bytes(data, at).map(u64::from_le_bytes)
}

fn wide(data: &[u8], at: usize) -> Option<u128> {
    bytes(data, at).map(u128::from_le_bytes)
}

fn address(data: &[u8], at: usize) -> Option<Address> {
    bytes(data, at).map(Address::new_from_array)
}

/// The length a string or a list is written with.
fn count(data: &[u8], at: usize) -> Option<usize> {
    let count = u32::from_le_bytes(bytes(data, at)?);
    usize::try_from(count).ok()
}

/// Where Huma's own settings say that every pool is paused.
pub const PAUSED_AT: usize = 139;

/// **A mode** (`ModeConfig`): what it is derived from, and the interest it
/// earns in a year, in basis points, compounded every second.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModeConfig {
    pub id: Address,
    pub a_year_bps: f64,
}

impl ModeConfig {
    pub const LEN: usize = 266;
    pub const ID_AT: usize = 10;

    pub fn decode(data: &[u8]) -> Option<ModeConfig> {
        if data.len() != Self::LEN || !data.starts_with(&account::MODE_CONFIG) {
            return None;
        }
        let name = count(data, 42)?;
        let a_year_bps = f64::from_le_bytes(bytes(data, name.checked_add(48)?)?);
        (a_year_bps.is_finite() && a_year_bps >= 0.0).then_some(ModeConfig {
            id: address(data, Self::ID_AT)?,
            a_year_bps,
        })
    }
}

/// The most steps of the withdrawal fee the module reads.
pub const MOST_FEES: usize = 10;

/// **What a withdrawal pays while what is liquid is under a share of the
/// pool**, both in basis points.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FeeStep {
    pub under_bps: u16,
    pub fee_bps: u16,
}

/// **The pool's settings** (`PoolConfig`), as a swap reads them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolConfig {
    /// The wallet whose account a withdrawal's fee is paid into.
    pub treasury: Address,
    pub mint: Address,
    /// The most all the modes hold, and the least deposited at once.
    pub cap: u128,
    pub least_deposit: u64,
    /// The most tokens given back in a day: at once and in turn, and at
    /// once alone.
    pub most_a_day: u128,
    pub most_at_once_a_day: u128,
    /// What a withdrawal leaves in the pool's own account.
    pub kept: u64,
    /// The fee's steps, by the share of the pool they are under.
    fees: ([FeeStep; MOST_FEES], usize),
    /// Where what the pool's account lacks is taken from.
    pub source: Option<Address>,
}

impl PoolConfig {
    /// `None` also where the fee has more steps than [`MOST_FEES`], or
    /// they are not in their order.
    pub fn decode(data: &[u8]) -> Option<PoolConfig> {
        if !data.starts_with(&account::POOL_CONFIG) {
            return None;
        }
        // After the pool's name.
        let limits = count(data, 170)?.checked_add(174)?;
        let instant = limits.checked_add(208)?;
        let steps = count(data, instant + 8)?;
        let mut fees = [FeeStep::default(); MOST_FEES];
        for (at, step) in fees.get_mut(..steps)?.iter_mut().enumerate() {
            let at = instant + 12 + 164 * at;
            *step = FeeStep {
                under_bps: half(data, at)?,
                fee_bps: half(data, at + 2)?,
            };
        }
        let ordered = fees[..steps]
            .windows(2)
            .all(|pair| pair[0].under_bps < pair[1].under_bps);
        let whole = fees[..steps].iter().all(|step| step.fee_bps <= 10_000);
        if !ordered || !whole {
            return None;
        }
        let source = instant + 12 + 164 * steps;
        Some(PoolConfig {
            treasury: address(data, 73)?,
            mint: address(data, 105)?,
            cap: wide(data, limits)?,
            least_deposit: word(data, limits + 16)?,
            most_a_day: wide(data, limits + 32)?,
            most_at_once_a_day: wide(data, limits + 48)?,
            kept: word(data, instant)?,
            fees: (fees, steps),
            source: match *data.get(source)? {
                0 => None,
                _ => Some(address(data, source + 1)?),
            },
        })
    }

    pub fn fees(&self) -> &[FeeStep] {
        &self.fees.0[..self.fees.1]
    }
}

/// **What was given back in a window**, and the second it started at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub shares: u128,
    pub since: u64,
}

/// **The pool's state** (`PoolState`), as a swap of one of its modes reads
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolState {
    /// Whether the pool is on: not off, closing or closed.
    pub on: bool,
    /// What of the pool's account is owed to lenders already.
    pub owed: u128,
    /// What the mode holds, and the second its interest was counted at.
    pub assets: u128,
    pub counted: u64,
    /// What the other modes hold, as last counted, and the second the one
    /// counted longest ago was.
    pub others: u128,
    pub others_counted: u64,
    /// What was given back today: at once and in turn, and at once alone.
    pub returned: Window,
    pub at_once: Window,
    /// What is lent where it can be taken back at once.
    pub lent: u64,
}

impl PoolState {
    /// The state as `mode` finds it; `None` where the pool has no such
    /// mode.
    pub fn decode(data: &[u8], mode: &Address) -> Option<PoolState> {
        if !data.starts_with(&account::POOL_STATE) {
            return None;
        }
        let modes = count(data, 26)?.min(data.len() / 216);
        let keys = 30 + 216 * modes;
        if count(data, keys)? != modes {
            return None;
        }
        let (mut own, mut others, mut others_counted) = (None, 0u128, u64::MAX);
        for n in 0..modes {
            let at = 30 + 216 * n;
            let (assets, counted) = (wide(data, at)?, word(data, at + 48)?);
            if address(data, keys + 4 + 32 * n)? == *mode {
                own = Some((assets, counted));
            } else {
                others = others.checked_add(assets)?;
                others_counted = others_counted.min(counted);
            }
        }
        let (assets, counted) = own?;
        let redeemed = keys + 4 + 32 * modes;
        let window = |at| {
            Some(Window {
                shares: wide(data, at)?,
                since: word(data, at + 16)?,
            })
        };
        Some(PoolState {
            on: *data.get(9)? == 1,
            owed: wide(data, 10)?,
            assets,
            counted,
            others,
            others_counted,
            returned: window(redeemed + 32)?,
            at_once: window(redeemed + 136)?,
            lent: word(data, redeemed + 568)?,
        })
    }
}

/// **Where a part of the pool's money is lent** (`DeploymentConfig`): the
/// market's address, where it is one of Jupiter Lend Earn's.
pub fn lent_on_jupiter(data: &[u8]) -> Option<Address> {
    if !data.starts_with(&account::DEPLOYMENT_CONFIG) || *data.get(9)? != 1 {
        return None;
    }
    address(data, 10)
}
