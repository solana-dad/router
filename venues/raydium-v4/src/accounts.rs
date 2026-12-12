//! **The pool account**, decoded from its bytes: what a swap reads of it.
//!
//! A pool is one account of 752 bytes with no discriminator: the program
//! predates them, and tells its accounts by their owner and length. It
//! holds the pool's status, the fee a swap is charged, the part of each
//! vault that is fees the pool owes and not its reserves, when the pool
//! opens, and the addresses of its two vaults and their mints. The
//! reserves themselves are the balances of the two vaults.

use dad_venue::Address;

fn u64_at(d: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        d.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

fn key_at(d: &[u8], at: usize) -> Option<Address> {
    Address::try_from(d.get(at..at.checked_add(32)?)?).ok()
}

/// What a pool's status lets it do, as far as a swap goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// The account was never made a pool.
    Uninitialized,
    /// The pool swaps.
    Swaps,
    /// The pool swaps from the time it opens at; its first swap makes it
    /// one that swaps.
    WaitingTrade,
    /// The pool is disabled, or open to withdrawals, to liquidity or to
    /// its order book only: no swap.
    NoSwap,
}

impl Status {
    /// The status a pool's number says; `None` for one this module does
    /// not know.
    pub const fn of(status: u64) -> Option<Status> {
        match status {
            0 => Some(Status::Uninitialized),
            // `Initialized` and `SwapOnly`.
            1 | 6 => Some(Status::Swaps),
            7 => Some(Status::WaitingTrade),
            // `Disabled`, `WithdrawOnly`, `LiquidityOnly`, `OrderBookOnly`.
            2..=5 => Some(Status::NoSwap),
            _ => None,
        }
    }
}

/// A pool's account, as far as a swap reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AmmInfo {
    /// The pool's status, as the program numbers it ([`Status`]).
    pub status: u64,
    /// The nonce the pool's authority is derived with.
    pub nonce: u64,
    /// The fee a swap is charged on its input, as a fraction.
    pub swap_fee_numerator: u64,
    pub swap_fee_denominator: u64,
    /// The part of each vault that is not the pool's reserve: fees the
    /// pool owes and has not paid out.
    pub need_take_pnl_coin: u64,
    pub need_take_pnl_pc: u64,
    /// When a pool that waits for its first trade opens, in seconds of
    /// unix time.
    pub pool_open_time: u64,
    /// The pool's two vaults and their mints: the coin, which is the
    /// pool's base, and the pc, its quote.
    pub coin_vault: Address,
    pub pc_vault: Address,
    pub coin_mint: Address,
    pub pc_mint: Address,
}

impl AmmInfo {
    /// The length of a pool's account.
    pub const LEN: usize = 752;
    /// Where the account keeps its two mints: the coin's, then the pc's.
    pub const COIN_MINT_AT: usize = 400;
    pub const PC_MINT_AT: usize = 432;
    /// Where it counts the profit owed out of each vault: the coin's, then
    /// the pc's.
    pub const NEED_TAKE_PNL_COIN_AT: u16 = 192;
    pub const NEED_TAKE_PNL_PC_AT: u16 = 200;

    /// The pool from its account's bytes. `None` when they are not a
    /// pool's: another length.
    pub fn decode(d: &[u8]) -> Option<AmmInfo> {
        if d.len() != Self::LEN {
            return None;
        }
        Some(AmmInfo {
            status: u64_at(d, 0)?,
            nonce: u64_at(d, 8)?,
            swap_fee_numerator: u64_at(d, 176)?,
            swap_fee_denominator: u64_at(d, 184)?,
            need_take_pnl_coin: u64_at(d, 192)?,
            need_take_pnl_pc: u64_at(d, 200)?,
            pool_open_time: u64_at(d, 224)?,
            coin_vault: key_at(d, 336)?,
            pc_vault: key_at(d, 368)?,
            coin_mint: key_at(d, Self::COIN_MINT_AT)?,
            pc_mint: key_at(d, Self::PC_MINT_AT)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An account of a pool's length whose every byte says where it is.
    fn written() -> Vec<u8> {
        (0..AmmInfo::LEN).map(|i| (i % 251) as u8).collect()
    }

    fn number(at: usize) -> u64 {
        (0..8).fold(0, |n, i| n | ((((at + i) % 251) as u64) << (8 * i)))
    }

    fn key(at: usize) -> Address {
        Address::new_from_array(core::array::from_fn(|i| ((at + i) % 251) as u8))
    }

    #[test]
    fn every_field_is_read_where_the_program_keeps_it() {
        assert_eq!(
            AmmInfo::decode(&written()),
            Some(AmmInfo {
                status: number(0),
                nonce: number(8),
                swap_fee_numerator: number(176),
                swap_fee_denominator: number(184),
                need_take_pnl_coin: number(192),
                need_take_pnl_pc: number(200),
                pool_open_time: number(224),
                coin_vault: key(336),
                pc_vault: key(368),
                coin_mint: key(400),
                pc_mint: key(432),
            })
        );
    }

    #[test]
    fn only_an_account_of_a_pools_length_is_a_pool() {
        let d = written();
        assert!(AmmInfo::decode(&d).is_some());
        assert_eq!(AmmInfo::decode(&d[..AmmInfo::LEN - 1]), None);
        let mut longer = d.clone();
        longer.push(0);
        assert_eq!(AmmInfo::decode(&longer), None);
        assert_eq!(AmmInfo::decode(&[]), None);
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
    fn a_status_is_one_of_the_programs_or_none() {
        assert_eq!(Status::of(0), Some(Status::Uninitialized));
        assert_eq!(Status::of(1), Some(Status::Swaps));
        assert_eq!(Status::of(6), Some(Status::Swaps));
        assert_eq!(Status::of(7), Some(Status::WaitingTrade));
        for status in 2..=5 {
            assert_eq!(Status::of(status), Some(Status::NoSwap), "{status}");
        }
        for status in [8, 9, 255, 256, u64::MAX] {
            assert_eq!(Status::of(status), None, "{status}");
        }
    }
}
