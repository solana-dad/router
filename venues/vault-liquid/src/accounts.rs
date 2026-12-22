//! **The accounts of a market**, decoded without panicking: the token's
//! entry in the pool, the pool, its inventory's count, and the stake pool
//! behind the token.

use dad_venue::Address;

/// The Anchor discriminator of a token's entry (`LstInfo`), which is the
/// market.
pub const ENTRY_PREFIX: [u8; 8] = [79, 113, 226, 60, 171, 8, 142, 33];
/// Of the pool (`Pool`).
pub const POOL_PREFIX: [u8; 8] = [241, 154, 109, 4, 17, 177, 109, 188];
/// Of its inventory's count (`InventorySummary`).
pub const INVENTORY_PREFIX: [u8; 8] = [157, 77, 59, 213, 161, 246, 95, 57];

fn bytes<const N: usize>(data: &[u8], at: usize) -> Option<[u8; N]> {
    data.get(at..)?.first_chunk().copied()
}

fn word(data: &[u8], at: usize) -> Option<u64> {
    bytes(data, at).map(u64::from_le_bytes)
}

fn half(data: &[u8], at: usize) -> Option<u32> {
    bytes(data, at).map(u32::from_le_bytes)
}

fn address(data: &[u8], at: usize) -> Option<Address> {
    bytes(data, at).map(Address::new_from_array)
}

/// **A token's entry in a pool**: the market of the token and SOL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub pool: Address,
    pub mint: Address,
    pub stake_pool: Address,
    pub stake_program: Address,
    /// Whether the pool trades it.
    pub enabled: bool,
    /// What the token was worth when last recorded, in billionths.
    pub recorded: Option<u64>,
}

impl Entry {
    pub const MINT_AT: usize = 40;
    pub const ENABLED_AT: usize = 142;
    /// An entry that never recorded a rate ends here.
    const BARE_LEN: usize = 144;
    const RATES: usize = 5;
    const RATES_LEN_AT: usize = Entry::BARE_LEN + 2 * 8 * Entry::RATES;

    /// `None` for an account of another shape.
    pub fn decode(data: &[u8]) -> Option<Entry> {
        if !data.starts_with(&ENTRY_PREFIX) || data.len() < Entry::BARE_LEN {
            return None;
        }
        // The rate of the latest epoch recorded, the first of equals.
        let kept = data.get(Entry::RATES_LEN_AT).copied().unwrap_or(0);
        let kept = usize::from(kept).min(Entry::RATES);
        let recorded = (0..kept)
            .filter_map(|n| {
                let at = Entry::BARE_LEN + 8 * n;
                Some((word(data, at)?, word(data, at + 8 * Entry::RATES)?))
            })
            .reduce(|last, next| if next.0 > last.0 { next } else { last })
            .map(|(_, rate)| rate);
        Some(Entry {
            pool: address(data, 8)?,
            mint: address(data, Entry::MINT_AT)?,
            stake_pool: address(data, 72)?,
            stake_program: address(data, 104)?,
            enabled: data[Entry::ENABLED_AT] != 0,
            recorded,
        })
    }
}

/// What a swap reads of the pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolState {
    pub sol_vault: Address,
    pub fee_account: Address,
    /// A sale's fee, in hundred-thousandths: the least, and the most, as
    /// the SOL left falls under `full`.
    pub fee_max: u32,
    pub fee_min: u32,
    pub full: u64,
    /// The SOL it counts in its vault.
    pub sol: u64,
    /// What a stake earns in an epoch, in hundred-thousandths.
    pub inflation: u32,
    /// What a sale pays besides, and a purchase, in hundred-thousandths.
    pub sale_fee: u32,
    pub purchase_fee: u32,
    /// The most a purchase's fee grows to with the pool's `activity`.
    pub purchase_fee_max: u32,
    pub activity: u64,
    /// The hundredths of an epoch it trades in.
    pub trades_until: u8,
    /// The least lamports a purchase may cost.
    pub least_purchase: u64,
    /// How far a token's worth may be from the last recorded, in
    /// hundred-thousandths.
    pub drift_max: u16,
    /// The epoch its keeper stopped it in, where it did.
    pub halted: Option<u64>,
}

impl PoolState {
    /// `None` for an account of another shape.
    pub fn decode(data: &[u8]) -> Option<PoolState> {
        if !data.starts_with(&POOL_PREFIX) {
            return None;
        }
        Some(PoolState {
            sol_vault: address(data, 40)?,
            fee_account: address(data, 104)?,
            fee_max: half(data, 160)?,
            fee_min: half(data, 164)?,
            full: word(data, 168)?,
            sol: word(data, 179)?,
            inflation: half(data, 224)?,
            sale_fee: half(data, 228)?,
            purchase_fee: half(data, 232)?,
            purchase_fee_max: half(data, 236)?,
            activity: word(data, 240)?,
            trades_until: *data.get(256)?,
            least_purchase: word(data, 265)?,
            drift_max: bytes(data, 273).map(u16::from_le_bytes)?,
            halted: match data.get(275)? {
                0 => None,
                _ => Some(word(data, 276)?),
            },
        })
    }
}

/// **When a pool's tokens were last counted.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Inventory {
    pub epoch: u64,
    /// Whether a count is under way.
    pub counting: bool,
}

impl Inventory {
    /// `None` for an account of another shape.
    pub fn decode(data: &[u8]) -> Option<Inventory> {
        if !data.starts_with(&INVENTORY_PREFIX) {
            return None;
        }
        Some(Inventory {
            epoch: word(data, 48)?,
            counting: *data.get(73)? != 0,
        })
    }
}

/// What a swap reads of the stake pool behind a token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stake {
    pub mint: Address,
    pub lamports: u64,
    pub supply: u64,
    /// The epoch those two were last counted in.
    pub epoch: u64,
    /// The part it takes of a stake withdrawn; nothing where the
    /// denominator is zero.
    pub fee: (u64, u64),
}

impl Stake {
    /// The first byte of a stake pool's account.
    const KIND: u8 = 1;

    /// `None` for an account that is no stake pool, or one with no token.
    pub fn decode(data: &[u8]) -> Option<Stake> {
        if data.first() != Some(&Stake::KIND) {
            return None;
        }
        // Past the lockup and the fee on rewards, fields that are there or
        // not: the next such fee, two preferred validators.
        let mut at = 346;
        at += match data.get(at)? {
            0 => 1,
            1 | 2 => 17,
            _ => return None,
        };
        for _ in 0..2 {
            at += match data.get(at)? {
                0 => 1,
                1 => 33,
                _ => return None,
            };
        }
        // The fee on deposits of stake, then the one on withdrawals, each
        // its denominator first.
        at += 16;
        let supply = word(data, 266).filter(|supply| *supply != 0)?;
        Some(Stake {
            mint: address(data, 162)?,
            lamports: word(data, 258)?,
            supply,
            epoch: word(data, 274)?,
            fee: (word(data, at + 8)?, word(data, at)?),
        })
    }

    /// What a token is worth, in billionths.
    pub fn rate(&self) -> u64 {
        let rate = u128::from(self.lamports) * 1_000_000_000 / u128::from(self.supply);
        u64::try_from(rate).unwrap_or(u64::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(data: &mut [u8], at: usize, bytes: &[u8]) {
        data[at..at + bytes.len()].copy_from_slice(bytes);
    }

    /// An entry's fields are where the program writes them, with its rates
    /// or without; the rate is the latest epoch's.
    #[test]
    fn an_entry_is_read_where_it_is_written() {
        let mut d = vec![0u8; 225];
        assert_eq!(Entry::decode(&d), None);
        put(&mut d, 0, &ENTRY_PREFIX);
        for (n, at) in [8, 40, 72, 104].into_iter().enumerate() {
            put(&mut d, at, &[n as u8 + 1; 32]);
        }
        d[142] = 1;
        for (n, (epoch, rate)) in [(7u64, 70u64), (9, 90), (8, 80), (9, 91), (0, 5)]
            .into_iter()
            .enumerate()
        {
            put(&mut d, 144 + 8 * n, &epoch.to_le_bytes());
            put(&mut d, 184 + 8 * n, &rate.to_le_bytes());
        }
        let key = |n| Address::new_from_array([n; 32]);
        let entry = Entry {
            pool: key(1),
            mint: key(2),
            stake_pool: key(3),
            stake_program: key(4),
            enabled: true,
            recorded: None,
        };
        assert_eq!(Entry::decode(&d), Some(entry));
        assert_eq!(Entry::decode(&d[..144]), Some(entry));
        assert_eq!(Entry::decode(&d[..143]), None);
        for (kept, recorded) in [(1, 70), (2, 90), (5, 90)] {
            d[224] = kept;
            let recorded = Some(recorded);
            assert_eq!(Entry::decode(&d), Some(Entry { recorded, ..entry }));
        }
    }

    /// The fee on withdrawals is where the fields before it put it.
    #[test]
    fn a_stake_pools_fee_is_found_past_what_may_be_missing() {
        for (next, validators, at) in [(0u8, 0u8, 365), (1, 0, 381), (2, 1, 445)] {
            let mut d = vec![0u8; 611];
            assert_eq!(Stake::decode(&d), None);
            d[0] = 1;
            assert_eq!(Stake::decode(&d), None, "no token");
            put(&mut d, 258, &3u64.to_le_bytes());
            put(&mut d, 266, &2u64.to_le_bytes());
            put(&mut d, 274, &9u64.to_le_bytes());
            d[346] = next;
            let first = if next == 0 { 347 } else { 363 };
            d[first] = validators;
            d[first + if validators == 0 { 1 } else { 33 }] = validators;
            put(&mut d, at, &1_000u64.to_le_bytes());
            put(&mut d, at + 8, &1u64.to_le_bytes());
            let stake = Stake::decode(&d).unwrap();
            assert_eq!((stake.fee, stake.epoch), ((1, 1_000), 9));
            assert_eq!(stake.rate(), 1_500_000_000);
        }
    }
}
