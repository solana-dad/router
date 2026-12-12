//! **The program's two accounts a swap reads**, decoded from their bytes:
//! the pool, and the config its fees are stated in.
//!
//! A pool (`PoolState`, 637 bytes) names its config, its two vaults and
//! their mints with the token program of each, and the account its swaps
//! write a price to. It holds what a swap is refused by (a status, the
//! time the pool opens at), whether a creator fee is taken and on which
//! side, and the fees the pool owes out of each vault: the protocol's, the
//! fund's and the creator's, kept in the vault until each is collected.
//!
//! A config (`AmmConfig`, 236 bytes) is shared by every pool made on it
//! and states the rates, per million.
//!
//! Each is told by its first eight bytes and read from as many bytes as
//! the program itself reads: the pool where its bytes sit (a struct read
//! in place), the config field after field. A longer account reads the
//! same, as the program reads it; a shorter one is not the account.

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

/// **Which token of a pool its creator's fee is taken in.** The fee is
/// taken from a swap's input where that token goes in, and from its
/// output where it comes out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreatorFeeOn {
    /// In whichever token goes in: always from the input.
    BothTokens,
    /// In token 0 only.
    Token0,
    /// In token 1 only.
    Token1,
}

impl CreatorFeeOn {
    /// The side a pool's byte says; `None` for one the program does not
    /// have, on which it refuses every swap.
    pub const fn of(byte: u8) -> Option<CreatorFeeOn> {
        match byte {
            0 => Some(CreatorFeeOn::BothTokens),
            1 => Some(CreatorFeeOn::Token0),
            2 => Some(CreatorFeeOn::Token1),
            _ => None,
        }
    }

    /// `true` where a swap that gives token 0 (`zero_for_one`), or token
    /// 1, is charged the creator's fee on its input.
    pub const fn on_input(self, zero_for_one: bool) -> bool {
        match self {
            CreatorFeeOn::BothTokens => true,
            CreatorFeeOn::Token0 => zero_for_one,
            CreatorFeeOn::Token1 => !zero_for_one,
        }
    }
}

/// The bit of a pool's status that disables its swaps. The two below it
/// disable deposits and withdrawals, and no swap reads them, nor any bit
/// above it.
pub const STATUS_SWAP_DISABLED: u8 = 1 << 2;

/// A pool's account, as far as a swap reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolState {
    /// The config the pool's fees are stated in.
    pub amm_config: Address,
    /// The pool's two vaults, their mints, and the token program of each.
    pub token_0_vault: Address,
    pub token_1_vault: Address,
    pub token_0_mint: Address,
    pub token_1_mint: Address,
    pub token_0_program: Address,
    pub token_1_program: Address,
    /// The account every swap writes the pool's price to.
    pub observation_key: Address,
    /// The bump the program signs for the pool's vaults with.
    pub auth_bump: u8,
    /// The pool's status: a bit a thing it does not do
    /// ([`STATUS_SWAP_DISABLED`]).
    pub status: u8,
    /// The fees the pool owes out of each vault and has not paid out.
    pub protocol_fees_token_0: u64,
    pub protocol_fees_token_1: u64,
    pub fund_fees_token_0: u64,
    pub fund_fees_token_1: u64,
    /// When the pool opens, in seconds of unix time.
    pub open_time: u64,
    /// The side the creator's fee is taken on, as the program numbers it
    /// ([`CreatorFeeOn`]).
    pub creator_fee_on: u8,
    /// Whether a creator's fee is taken at all: the byte, 0 or 1 on every
    /// pool the program made.
    pub enable_creator_fee: u8,
    pub creator_fees_token_0: u64,
    pub creator_fees_token_1: u64,
}

impl PoolState {
    /// The length of a pool's account as the program creates it, and the
    /// fewest bytes it reads one from.
    pub const LEN: usize = 637;
    /// Where the account keeps its two mints: token 0's, then token 1's.
    pub const MINT_0_AT: usize = 168;
    pub const MINT_1_AT: usize = 200;
    /// Where it counts what it owes out of each vault: the protocol's,
    /// the fund's and the creator's fees of token 0, then of token 1
    /// ([`PoolState::owed`]).
    pub const OWED_0_AT: [u16; 3] = [341, 357, 397];
    pub const OWED_1_AT: [u16; 3] = [349, 365, 405];

    /// The pool from its account's bytes. `None` when they are not a
    /// pool's: another discriminator, or fewer bytes than the program
    /// reads.
    pub fn decode(d: &[u8]) -> Option<PoolState> {
        if d.len() < Self::LEN || d.get(..8)? != account::POOL_STATE {
            return None;
        }
        Some(PoolState {
            amm_config: key_at(d, 8)?,
            token_0_vault: key_at(d, 72)?,
            token_1_vault: key_at(d, 104)?,
            token_0_mint: key_at(d, Self::MINT_0_AT)?,
            token_1_mint: key_at(d, Self::MINT_1_AT)?,
            token_0_program: key_at(d, 232)?,
            token_1_program: key_at(d, 264)?,
            observation_key: key_at(d, 296)?,
            auth_bump: *d.get(328)?,
            status: *d.get(329)?,
            protocol_fees_token_0: u64_at(d, 341)?,
            protocol_fees_token_1: u64_at(d, 349)?,
            fund_fees_token_0: u64_at(d, 357)?,
            fund_fees_token_1: u64_at(d, 365)?,
            open_time: u64_at(d, 373)?,
            creator_fee_on: *d.get(389)?,
            enable_creator_fee: *d.get(390)?,
            creator_fees_token_0: u64_at(d, 397)?,
            creator_fees_token_1: u64_at(d, 405)?,
        })
    }

    /// **What the pool owes out of each vault**: the protocol's, the
    /// fund's and the creator's fees together, of token 0 and of token 1.
    /// `None` where a sum is past an amount, which the program refuses.
    pub fn owed(&self) -> Option<(u64, u64)> {
        let sum = |protocol: u64, fund: u64, creator: u64| {
            protocol.checked_add(fund)?.checked_add(creator)
        };
        Some((
            sum(
                self.protocol_fees_token_0,
                self.fund_fees_token_0,
                self.creator_fees_token_0,
            )?,
            sum(
                self.protocol_fees_token_1,
                self.fund_fees_token_1,
                self.creator_fees_token_1,
            )?,
        ))
    }
}

/// A config's rates, per million ([`crate::price::RATE_DENOMINATOR`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AmmConfig {
    /// Of a swap's input: the trade fee.
    pub trade_fee_rate: u64,
    /// Of the trade fee: the protocol's share, owed out of the vault
    /// until it is collected.
    pub protocol_fee_rate: u64,
    /// Of the trade fee: the fund's share, likewise.
    pub fund_fee_rate: u64,
    /// Of a swap's input or of its output, by the pool's side: the
    /// creator's fee, on a pool that takes one.
    pub creator_fee_rate: u64,
}

impl AmmConfig {
    /// The length of a config's account as the program creates it, and
    /// the fewest bytes it reads one from.
    pub const LEN: usize = 236;

    /// The config from its account's bytes. `None` when they are not a
    /// config's: another discriminator, fewer bytes than the program
    /// reads, or a flag that is neither set nor clear, which the program
    /// does not read.
    pub fn decode(d: &[u8]) -> Option<AmmConfig> {
        if d.len() < Self::LEN || d.get(..8)? != account::AMM_CONFIG {
            return None;
        }
        // `disable_create_pool`: the program reads the account field
        // after field, and a flag that is neither 0 nor 1 stops it.
        if *d.get(9)? > 1 {
            return None;
        }
        Some(AmmConfig {
            trade_fee_rate: u64_at(d, 12)?,
            protocol_fee_rate: u64_at(d, 20)?,
            fund_fee_rate: u64_at(d, 28)?,
            creator_fee_rate: u64_at(d, 108)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An account of `len` bytes whose every byte says where it is, under
    /// `discriminator`.
    fn written(discriminator: [u8; 8], len: usize) -> Vec<u8> {
        let mut d: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
        d[..8].copy_from_slice(&discriminator);
        d
    }

    fn number(at: usize) -> u64 {
        (0..8).fold(0, |n, i| n | ((((at + i) % 251) as u64) << (8 * i)))
    }

    fn key(at: usize) -> Address {
        Address::new_from_array(core::array::from_fn(|i| ((at + i) % 251) as u8))
    }

    #[test]
    fn every_field_of_a_pool_is_read_where_the_program_keeps_it() {
        assert_eq!(
            PoolState::decode(&written(account::POOL_STATE, PoolState::LEN)),
            Some(PoolState {
                amm_config: key(8),
                token_0_vault: key(72),
                token_1_vault: key(104),
                token_0_mint: key(168),
                token_1_mint: key(200),
                token_0_program: key(232),
                token_1_program: key(264),
                observation_key: key(296),
                auth_bump: (328 % 251) as u8,
                status: (329 % 251) as u8,
                protocol_fees_token_0: number(341),
                protocol_fees_token_1: number(349),
                fund_fees_token_0: number(357),
                fund_fees_token_1: number(365),
                open_time: number(373),
                creator_fee_on: (389 % 251) as u8,
                enable_creator_fee: (390 % 251) as u8,
                creator_fees_token_0: number(397),
                creator_fees_token_1: number(405),
            })
        );
    }

    #[test]
    fn every_rate_of_a_config_is_read_where_the_program_keeps_it() {
        let mut d = written(account::AMM_CONFIG, AmmConfig::LEN);
        d[9] = 1;
        assert_eq!(
            AmmConfig::decode(&d),
            Some(AmmConfig {
                trade_fee_rate: number(12),
                protocol_fee_rate: number(20),
                fund_fee_rate: number(28),
                creator_fee_rate: number(108),
            })
        );
        d[9] = 0;
        assert!(AmmConfig::decode(&d).is_some());
        // A flag the program cannot read: no config.
        for flag in [2, 9, 255] {
            d[9] = flag;
            assert_eq!(AmmConfig::decode(&d), None, "{flag}");
        }
    }

    /// An account is read from the bytes the program reads: a byte short
    /// it is not the account, a byte long it is the same account, and
    /// under another discriminator it is another account.
    #[test]
    fn an_account_is_told_by_its_discriminator_and_its_length() {
        let pool = written(account::POOL_STATE, PoolState::LEN);
        let read = PoolState::decode(&pool);
        assert!(read.is_some());
        assert_eq!(PoolState::decode(&pool[..PoolState::LEN - 1]), None);
        let mut longer = pool.clone();
        longer.extend_from_slice(&[0xee; 3]);
        assert_eq!(PoolState::decode(&longer), read);
        assert_eq!(PoolState::decode(&[]), None);
        assert_eq!(PoolState::decode(&account::POOL_STATE), None);
        // Every byte of the discriminator is read.
        for at in 0..8 {
            let mut other = pool.clone();
            other[at] ^= 1;
            assert_eq!(PoolState::decode(&other), None, "{at}");
        }
        // A config is no pool, and a pool no config, at either length.
        assert_eq!(
            PoolState::decode(&written(account::AMM_CONFIG, PoolState::LEN)),
            None
        );

        let mut config = written(account::AMM_CONFIG, AmmConfig::LEN);
        config[9] = 0;
        let read = AmmConfig::decode(&config);
        assert!(read.is_some());
        assert_eq!(AmmConfig::decode(&config[..AmmConfig::LEN - 1]), None);
        let mut longer = config.clone();
        longer.push(7);
        assert_eq!(AmmConfig::decode(&longer), read);
        assert_eq!(AmmConfig::decode(&[]), None);
        for at in 0..8 {
            let mut other = config.clone();
            other[at] ^= 1;
            assert_eq!(AmmConfig::decode(&other), None, "{at}");
        }
        assert_eq!(AmmConfig::decode(&pool), None);
    }

    #[test]
    fn a_number_is_read_only_from_bytes_that_are_there() {
        let d: Vec<u8> = (1..=40).collect();
        assert_eq!(u64_at(&d, 32), Some(0x2827_2625_2423_2221));
        assert_eq!(u64_at(&d, 33), None);
        assert_eq!(key_at(&d, 8), Some(key(9)));
        assert_eq!(key_at(&d, 9), None);
        for at in [usize::MAX, usize::MAX - 7] {
            assert_eq!(u64_at(&d, at), None);
            assert_eq!(key_at(&d, at), None);
        }
    }

    #[test]
    fn the_creators_side_is_one_of_three_or_none() {
        assert_eq!(CreatorFeeOn::of(0), Some(CreatorFeeOn::BothTokens));
        assert_eq!(CreatorFeeOn::of(1), Some(CreatorFeeOn::Token0));
        assert_eq!(CreatorFeeOn::of(2), Some(CreatorFeeOn::Token1));
        for byte in [3, 4, 128, 255] {
            assert_eq!(CreatorFeeOn::of(byte), None, "{byte}");
        }
        // From the input where its token goes in, from the output where
        // it comes out.
        for (side, token_0_in, token_1_in) in [
            (CreatorFeeOn::BothTokens, true, true),
            (CreatorFeeOn::Token0, true, false),
            (CreatorFeeOn::Token1, false, true),
        ] {
            assert_eq!(side.on_input(true), token_0_in, "{side:?}");
            assert_eq!(side.on_input(false), token_1_in, "{side:?}");
        }
    }

    #[test]
    fn what_a_pool_owes_is_its_three_fees_of_each_token() {
        let mut pool = PoolState::decode(&written(account::POOL_STATE, PoolState::LEN)).unwrap();
        (pool.protocol_fees_token_0, pool.protocol_fees_token_1) = (1, 20);
        (pool.fund_fees_token_0, pool.fund_fees_token_1) = (300, 4_000);
        (pool.creator_fees_token_0, pool.creator_fees_token_1) = (50_000, 600_000);
        assert_eq!(pool.owed(), Some((50_301, 604_020)));
        // A sum past an amount is no amount, on either token and at
        // either addition.
        for at in 0..4 {
            let mut past = pool;
            match at {
                0 => past.protocol_fees_token_0 = u64::MAX - 299,
                1 => past.creator_fees_token_0 = u64::MAX - 300,
                2 => past.fund_fees_token_1 = u64::MAX - 19,
                _ => past.creator_fees_token_1 = u64::MAX - 4_019,
            }
            assert_eq!(past.owed(), None, "{at}");
        }
        // And one atom under it is the most an amount can be.
        pool.creator_fees_token_0 = u64::MAX - 301;
        pool.creator_fees_token_1 = u64::MAX - 4_020;
        assert_eq!(pool.owed(), Some((u64::MAX, u64::MAX)));
    }
}
