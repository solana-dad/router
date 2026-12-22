//! **A market of the program and the rewards paid on it**, decoded without
//! panicking.

use dad_venue::Address;

use crate::program::account;

/// What a swap reads of a market (`Lending`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lending {
    /// The token lent, and the interest-bearing one issued for it.
    pub mint: Address,
    pub share: Address,
    /// Its rewards, its token's reserve at the lending market, and what it
    /// supplied there.
    pub rewards: Address,
    pub reserve: Address,
    pub position: Address,
    /// What a unit supplied to the lending market and one of the token
    /// issued were worth at `updated`, in millionths of millionths.
    pub unit: u64,
    pub price: u64,
    pub updated: u64,
}

fn word(data: &[u8], at: usize) -> Option<u64> {
    data.get(at..)?
        .first_chunk()
        .map(|bytes| u64::from_le_bytes(*bytes))
}

fn address(data: &[u8], at: usize) -> Option<Address> {
    data.get(at..)?
        .first_chunk()
        .map(|bytes| Address::new_from_array(*bytes))
}

impl Lending {
    /// The length of every market's account.
    pub const LEN: usize = 196;
    pub const MINT_AT: usize = 8;
    pub const SHARE_AT: usize = 40;

    /// `None` for an account of another shape.
    pub fn decode(data: &[u8]) -> Option<Lending> {
        if data.len() != Lending::LEN || !data.starts_with(&account::LENDING) {
            return None;
        }
        Some(Lending {
            mint: address(data, Lending::MINT_AT)?,
            share: address(data, Lending::SHARE_AT)?,
            rewards: address(data, 75)?,
            unit: word(data, 107)?,
            price: word(data, 115)?,
            updated: word(data, 123)?,
            reserve: address(data, 131)?,
            position: address(data, 163)?,
        })
    }
}

/// **The rewards of a market** (`LendingRewardsRateModel`): a period, and
/// the one that follows it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rewards {
    /// Under it, what is lent earns no reward.
    pub least_lent: u64,
    /// The period's seconds and start, and what it pays in a year.
    pub seconds: u64,
    pub start: u64,
    pub a_year: u64,
    /// The next period's seconds, and all it pays.
    pub next_seconds: u64,
    pub next_pays: u64,
}

impl Rewards {
    /// `None` for an account of another shape.
    pub fn decode(data: &[u8]) -> Option<Rewards> {
        let data = Some(data).filter(|data| data.starts_with(&account::REWARDS))?;
        Some(Rewards {
            least_lent: word(data, 40)?,
            seconds: word(data, 48)?,
            start: word(data, 56)?,
            a_year: word(data, 64)?,
            next_seconds: word(data, 72)?,
            next_pays: word(data, 80)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every field is where the program writes it; another shape is
    /// nothing.
    #[test]
    fn an_account_is_read_where_it_is_written() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let mut d = vec![0u8; Lending::LEN];
        assert_eq!(Lending::decode(&d), None);
        d[..8].copy_from_slice(&account::LENDING);
        for (at, n) in [(8, 1), (40, 2), (75, 3), (131, 4), (163, 5)] {
            d[at..at + 32].fill(n);
        }
        for (at, n) in [(107, 6u64), (115, 7), (123, 8)] {
            d[at..at + 8].copy_from_slice(&n.to_le_bytes());
        }
        let read = Lending {
            mint: key(1),
            share: key(2),
            rewards: key(3),
            reserve: key(4),
            position: key(5),
            unit: 6,
            price: 7,
            updated: 8,
        };
        assert_eq!(Lending::decode(&d), Some(read));
        assert_eq!(Lending::decode(&d[..Lending::LEN - 1]), None);

        let mut d = vec![0u8; 89];
        assert_eq!(Rewards::decode(&d), None);
        d[..8].copy_from_slice(&account::REWARDS);
        for n in 1..=6u64 {
            let at = 32 + 8 * n as usize;
            d[at..at + 8].copy_from_slice(&n.to_le_bytes());
        }
        let read = Rewards {
            least_lent: 1,
            seconds: 2,
            start: 3,
            a_year: 4,
            next_seconds: 5,
            next_pays: 6,
        };
        assert_eq!(Rewards::decode(&d), Some(read));
        assert_eq!(Rewards::decode(&d[..87]), None);
    }
}
