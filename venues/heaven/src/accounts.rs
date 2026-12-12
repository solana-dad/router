//! **The accounts a swap reads**, decoded from their bytes: the pool, the
//! config it names, and the price feed of SOL in dollars.
//!
//! A pool (`LiquidityPoolState`, 2,304 bytes) names its config, its two
//! vaults and its two mints with their decimals, and holds the reserves a
//! swap is priced on, the time it opens at, the slot it was created in,
//! whether its swaps are enabled, its kind (a standard pool or a Pro
//! pool, each with instructions of its own), the side its fees are taken
//! on, and whose groups of fees it is charged: its config's or its own,
//! whatever its kind. A standard pool's own groups are a copy of its
//! config's as they were when it was created.
//!
//! A config (`ProtocolConfig`, 1,792 bytes) is shared by every pool made
//! on it: the fees of its standard pools, by market cap, the SOL its
//! pools' sales can draw on, and the most a wallet may hold of a coin
//! bought on it.
//!
//! The feed is the account the feed program keeps a round of answers in:
//! the program asks that program for the latest, and this reads it where
//! that program does.
//!
//! The program reads a pool and a config in place, as structs of fixed
//! length: a shorter account is not one, a longer one reads the same. The
//! bytes a swap of the deployed build reads were found by writing each
//! word of a pool and of a config over, on the bench, and seeing which
//! changed what a swap paid or whether it ran.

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

fn key_at(d: &[u8], at: usize) -> Option<Address> {
    Address::try_from(d.get(at..at.checked_add(32)?)?).ok()
}

/// The groups of fees a pool is charged by, each of up to four tiers of
/// market cap.
pub const GROUPS: usize = 5;
/// The tiers a group has room for. A group that counts more and is asked
/// past them makes the program fail.
pub const TIERS: usize = 4;
const TIER_LEN: usize = 16;
/// A group: its four tiers and their count.
const GROUP_LEN: usize = TIERS * TIER_LEN + 8;

/// **One tier of a group**: up to which market cap, in whole dollars, it
/// applies, and the rate of a buy and of a sale, in basis points.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Tier {
    pub cap: u64,
    pub buy_bps: u32,
    pub sell_bps: u32,
}

/// **A group of fees**: its tiers as written, and how many of them count.
/// The count is the program's: a count past [`TIERS`] is kept as it is,
/// because the program reads it so ([`crate::price::bps`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Group {
    pub tiers: [Tier; TIERS],
    pub count: u64,
}

/// **The five groups of fees**, from `GROUPS · 72` bytes at `at`.
pub type Groups = [Group; GROUPS];

fn groups_at(d: &[u8], at: usize) -> Option<Groups> {
    let mut groups = [Group::default(); GROUPS];
    for (g, group) in groups.iter_mut().enumerate() {
        let base = at.checked_add(g.checked_mul(GROUP_LEN)?)?;
        for (i, tier) in group.tiers.iter_mut().enumerate() {
            let t = base.checked_add(i.checked_mul(TIER_LEN)?)?;
            *tier = Tier {
                cap: u64_at(d, t)?,
                buy_bps: u32_at(d, t.checked_add(8)?)?,
                sell_bps: u32_at(d, t.checked_add(12)?)?,
            };
        }
        group.count = u64_at(d, base.checked_add(TIERS * TIER_LEN)?)?;
    }
    Some(groups)
}

/// **The kind of a pool**, by the byte the program keeps it in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoolKind {
    /// A coin the program launched: `buy` and `sell`, which take back
    /// what the coin's transfers withhold; on the chain, the config's
    /// fees.
    Standard,
    /// A pool its creator stocked: `pro_buy` and `pro_sell`, which take
    /// back nothing; on the chain, the pool's own fees.
    Pro,
}

impl PoolKind {
    /// The kind a pool's byte says; `None` for one the program does not
    /// have, on which it fails every swap.
    pub const fn of(byte: u8) -> Option<PoolKind> {
        match byte {
            1 => Some(PoolKind::Pro),
            2 => Some(PoolKind::Standard),
            _ => None,
        }
    }
}

/// **The side a pool's fees are taken on**, by the byte the program keeps
/// it in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeeSide {
    /// SOL (2, on every pool recorded): a buy's fee from its input before
    /// the curve, a sale's from what the curve gives.
    Sol,
    /// The coin (1): a buy's fee from what its curve gives, a sale's from
    /// its input before the curve, each group at its first counted tier
    /// whatever the market cap.
    Coin,
}

impl FeeSide {
    /// The side a pool's byte says; `None` for another value, which the
    /// program reads as SOL and the module declines.
    pub const fn of(byte: u8) -> Option<FeeSide> {
        match byte {
            1 => Some(FeeSide::Coin),
            2 => Some(FeeSide::Sol),
            _ => None,
        }
    }
}

/// **Whose groups of fees a pool is charged**, by the byte the program
/// keeps it in, whatever the pool's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeeGroups {
    /// Its config's (0, on the standard pools recorded).
    Config,
    /// Its own (1, on the Pro pool recorded).
    Own,
}

impl FeeGroups {
    /// Whose groups a pool's byte says; `None` for another value, which
    /// the program reads as the config's and the module declines.
    pub const fn of(byte: u8) -> Option<FeeGroups> {
        match byte {
            0 => Some(FeeGroups::Config),
            1 => Some(FeeGroups::Own),
            _ => None,
        }
    }
}

/// A pool's account, as far as a swap reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolState {
    /// When the pool opens, in seconds of unix time.
    pub open_time: u64,
    /// The version of the config the pool was made on: part of what the
    /// program signs for the vaults with.
    pub version: u8,
    pub kind: u8,
    /// The pool's own fees, charged where [`PoolState::fee_groups`] says.
    pub own_fees: Groups,
    /// The reserves a swap is priced on: the coin's, and SOL's, a virtual
    /// part included.
    pub base_reserve: u64,
    pub quote_reserve: u64,
    /// A number the program divides by on every swap, and that is 1 on
    /// every pool read from the chain: a swap of a pool where it is zero
    /// fails, and its value moves nothing a swap pays.
    pub divisor: u64,
    /// The slot the pool was created in: no swap trades in it.
    pub created_slot: u64,
    pub base_vault: Address,
    pub quote_vault: Address,
    pub config: Address,
    pub base_mint: Address,
    pub base_decimals: u8,
    pub base_token_program: Address,
    pub quote_mint: Address,
    pub quote_decimals: u8,
    pub quote_token_program: Address,
    /// Whether the pool's swaps are enabled: any byte but 0.
    pub swaps_enabled: u8,
    /// The side the pool's fees are taken on ([`FeeSide::of`]).
    pub fee_side: u8,
    /// Whose groups of fees the pool is charged ([`FeeGroups::of`]).
    pub fee_groups: u8,
}

impl PoolState {
    /// The length of a pool's account as the program creates it, and the
    /// fewest bytes it reads one from.
    pub const LEN: usize = 2_304;
    /// Where the coin's mint sits in a pool's account.
    pub const BASE_MINT_AT: usize = 792;
    /// Where the quote's mint sits in a pool's account.
    pub const QUOTE_MINT_AT: usize = 857;

    /// The pool from its account's bytes. `None` when they are not a
    /// pool's: another discriminator, or fewer bytes than the program
    /// reads.
    pub fn decode(d: &[u8]) -> Option<PoolState> {
        if d.len() < Self::LEN || d.get(..8)? != account::POOL {
            return None;
        }
        Some(PoolState {
            open_time: u64_at(d, 72)?,
            version: *d.get(88)?,
            kind: *d.get(90)?,
            own_fees: groups_at(d, 96)?,
            base_reserve: u64_at(d, 456)?,
            quote_reserve: u64_at(d, 464)?,
            divisor: u64_at(d, 520)?,
            created_slot: u64_at(d, 632)?,
            base_vault: key_at(d, 664)?,
            quote_vault: key_at(d, 696)?,
            config: key_at(d, 728)?,
            base_mint: key_at(d, Self::BASE_MINT_AT)?,
            base_decimals: *d.get(824)?,
            base_token_program: key_at(d, 825)?,
            quote_mint: key_at(d, Self::QUOTE_MINT_AT)?,
            quote_decimals: *d.get(889)?,
            quote_token_program: key_at(d, 890)?,
            swaps_enabled: *d.get(922)?,
            fee_side: *d.get(937)?,
            fee_groups: *d.get(941)?,
        })
    }
}

/// A config's account, as far as a swap reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProtocolConfig {
    /// The SOL the config's pools hold and have not lent out, in
    /// lamports: a buy adds what enters its curve, a sale takes what
    /// leaves it, and the program fails a sale that would take more.
    pub unstaked_sol: u64,
    /// The most of a coin a wallet may hold after a buy on a standard
    /// pool, [`u64::MAX`] for no limit.
    pub wallet_cap: u64,
    /// The fees of the config's pools that are charged its groups.
    pub fees: Groups,
}

impl ProtocolConfig {
    /// The length of a config's account as the program creates it, and
    /// the fewest bytes it reads one from.
    pub const LEN: usize = 1_792;

    /// The config from its account's bytes. `None` when they are not a
    /// config's.
    pub fn decode(d: &[u8]) -> Option<ProtocolConfig> {
        if d.len() < Self::LEN || d.get(..8)? != account::PROTOCOL_CONFIG {
            return None;
        }
        Some(ProtocolConfig {
            unstaked_sol: u64_at(d, 32)?,
            wallet_cap: u64_at(d, 72)?,
            fees: groups_at(d, 88)?,
        })
    }
}

/// The first eight bytes of the feed program's account of rounds.
pub const FEED_ACCOUNT: [u8; 8] = [0x60, 0xb3, 0x45, 0x42, 0x80, 0x81, 0x49, 0x75];
/// The version of that account the feed program reads; it refuses
/// another.
const FEED_VERSION: u8 = 2;
const FEED_DECIMALS_AT: usize = 138;
const FEED_ROUND_AT: usize = 143;
const FEED_LENGTH_AT: usize = 148;
const FEED_CURSOR_AT: usize = 152;
const FEED_ROUNDS_AT: usize = 200;
const FEED_ROUND_LEN: usize = 48;
const FEED_ANSWER_AT: usize = 16;

/// **The latest answer of the feed**, as the feed program answers it: the
/// price, and how many decimals it is written with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeedAnswer {
    pub answer: i128,
    pub decimals: u8,
}

impl FeedAnswer {
    /// The latest answer from the feed account's bytes. `None` where the
    /// feed program does not answer: another first eight bytes or another
    /// version, no round yet, an empty ring of rounds, or a ring whose
    /// latest round is past the account.
    ///
    /// The ring holds `length` rounds of 48 bytes from byte 200, the
    /// answer sixteen bytes into each; the latest is at
    /// `(cursor + length − 1) mod length`.
    pub fn decode(d: &[u8]) -> Option<FeedAnswer> {
        if d.get(..8)? != FEED_ACCOUNT || *d.get(8)? != FEED_VERSION {
            return None;
        }
        if u32_at(d, FEED_ROUND_AT)? == 0 {
            return None;
        }
        let length = u64::from(u32_at(d, FEED_LENGTH_AT)?);
        let cursor = u64::from(u32_at(d, FEED_CURSOR_AT)?);
        let latest = cursor
            .checked_add(length)?
            .checked_sub(1)?
            .checked_rem(length)?;
        let at = usize::try_from(latest)
            .ok()?
            .checked_mul(FEED_ROUND_LEN)?
            .checked_add(FEED_ROUNDS_AT + FEED_ANSWER_AT)?;
        let answer = i128::from_le_bytes(d.get(at..at.checked_add(16)?)?.try_into().ok()?);
        Some(FeedAnswer {
            answer,
            decimals: *d.get(FEED_DECIMALS_AT)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool_bytes() -> Vec<u8> {
        let mut d = vec![0u8; PoolState::LEN];
        d[..8].copy_from_slice(&account::POOL);
        d[90] = 2;
        d[456..464].copy_from_slice(&7u64.to_le_bytes());
        d[464..472].copy_from_slice(&9u64.to_le_bytes());
        d
    }

    /// A pool is read from as many bytes as the program reads, behind its
    /// own first eight: a byte shorter, or another discriminator, is no
    /// pool, and a longer account reads the same.
    #[test]
    fn a_pool_is_its_discriminator_and_its_length() {
        let d = pool_bytes();
        let pool = PoolState::decode(&d).unwrap();
        assert_eq!(
            (pool.base_reserve, pool.quote_reserve, pool.kind),
            (7, 9, 2)
        );
        assert_eq!(PoolState::decode(&d[..PoolState::LEN - 1]), None);
        let mut longer = d.clone();
        longer.push(1);
        assert_eq!(PoolState::decode(&longer), Some(pool));
        let mut other = d;
        other[0] ^= 1;
        assert_eq!(PoolState::decode(&other), None);
        assert_eq!(PoolKind::of(0), None);
        assert_eq!(PoolKind::of(3), None);
    }

    /// The fees of a group are its four tiers and their count, a group
    /// every 72 bytes.
    #[test]
    fn the_groups_are_read_tier_after_tier() {
        let mut d = vec![0u8; ProtocolConfig::LEN];
        d[..8].copy_from_slice(&account::PROTOCOL_CONFIG);
        let at = 88 + 72 * 2 + 16;
        d[at..at + 8].copy_from_slice(&99_999u64.to_le_bytes());
        d[at + 8..at + 12].copy_from_slice(&100u32.to_le_bytes());
        d[at + 12..at + 16].copy_from_slice(&25u32.to_le_bytes());
        d[88 + 72 * 2 + 64..88 + 72 * 2 + 72].copy_from_slice(&2u64.to_le_bytes());
        let config = ProtocolConfig::decode(&d).unwrap();
        assert_eq!(
            config.fees[2].tiers[1],
            Tier {
                cap: 99_999,
                buy_bps: 100,
                sell_bps: 25
            }
        );
        assert_eq!(config.fees[2].count, 2);
        assert_eq!(config.fees[1], Group::default());
        assert_eq!(ProtocolConfig::decode(&d[..ProtocolConfig::LEN - 1]), None);
    }

    fn feed(length: u32, cursor: u32, answers: &[i128]) -> Vec<u8> {
        let mut d = vec![0u8; FEED_ROUNDS_AT + FEED_ROUND_LEN * answers.len()];
        d[..8].copy_from_slice(&FEED_ACCOUNT);
        d[8] = FEED_VERSION;
        d[FEED_DECIMALS_AT] = 8;
        d[FEED_ROUND_AT..FEED_ROUND_AT + 4].copy_from_slice(&7u32.to_le_bytes());
        d[FEED_LENGTH_AT..FEED_LENGTH_AT + 4].copy_from_slice(&length.to_le_bytes());
        d[FEED_CURSOR_AT..FEED_CURSOR_AT + 4].copy_from_slice(&cursor.to_le_bytes());
        for (i, a) in answers.iter().enumerate() {
            let at = FEED_ROUNDS_AT + i * FEED_ROUND_LEN + FEED_ANSWER_AT;
            d[at..at + 16].copy_from_slice(&a.to_le_bytes());
        }
        d
    }

    /// The latest answer is the round before the cursor, around the ring;
    /// a feed with no round, an empty ring, another version or a ring
    /// past its account answers nothing.
    #[test]
    fn the_latest_answer_is_the_round_before_the_cursor() {
        let at = |length, cursor| FeedAnswer::decode(&feed(length, cursor, &[11, 22, 33]));
        assert_eq!(at(3, 0).map(|f| f.answer), Some(33));
        assert_eq!(at(3, 1).map(|f| f.answer), Some(11));
        assert_eq!(at(3, 2).map(|f| f.answer), Some(22));
        assert_eq!(at(1, 5).map(|f| f.answer), Some(11));
        assert_eq!(at(3, 0).map(|f| f.decimals), Some(8));
        assert_eq!(at(0, 0), None);
        assert_eq!(at(4, 0), None, "the latest round is past the account");
        let mut no_round = feed(1, 0, &[11]);
        no_round[FEED_ROUND_AT..FEED_ROUND_AT + 4].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(FeedAnswer::decode(&no_round), None);
        let mut version = feed(1, 0, &[11]);
        version[8] = 1;
        assert_eq!(FeedAnswer::decode(&version), None);
        let mut other = feed(1, 0, &[11]);
        other[0] ^= 1;
        assert_eq!(FeedAnswer::decode(&other), None);
        assert_eq!(FeedAnswer::decode(&feed(1, 0, &[11])[..215]), None);
    }
}
