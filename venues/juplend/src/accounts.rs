//! **The accounts a swap is priced on**: the pool, and what the lending
//! market keeps of each of its tokens and of the pool's positions in them,
//! decoded without panicking. Every account is a packed layout,
//! little-endian.

use dad_venue::Address;

use crate::program::account;

/// Where each mint sits in a pool.
pub const MINT_0_AT: usize = 11;
pub const MINT_1_AT: usize = 43;
/// The length of a pool.
pub const POOL_LEN: usize = 329;

fn bytes<const N: usize>(data: &[u8], at: usize) -> Option<[u8; N]> {
    data.get(at..at.checked_add(N)?)?.try_into().ok()
}

fn u16_at(data: &[u8], at: usize) -> Option<u128> {
    bytes(data, at).map(|b| u128::from(u16::from_le_bytes(b)))
}

fn u32_at(data: &[u8], at: usize) -> Option<u128> {
    bytes(data, at).map(|b| u128::from(u32::from_le_bytes(b)))
}

fn u64_at(data: &[u8], at: usize) -> Option<u128> {
    bytes(data, at).map(|b| u128::from(u64::from_le_bytes(b)))
}

fn key_at(data: &[u8], at: usize) -> Option<Address> {
    bytes(data, at).map(Address::new_from_array)
}

/// The data of an account of the kind `of`.
fn kind(data: &[u8], of: [u8; 8]) -> Option<&[u8]> {
    (data.get(..8)? == of).then_some(data)
}

/// A pool, decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolState {
    pub mints: [Address; 2],
    pub decimals: [u8; 2],
    /// The price its last swap left, and the one before that slot's.
    pub last_prices: [u128; 2],
    pub center_price: u128,
    pub center_bounds: [u128; 2],
    /// What the pool supplied trades, and what it owes does.
    pub supplies: bool,
    pub owes: bool,
    /// In millionths of the input, and how much of it, in hundredths, does
    /// not go to the pool.
    pub fee: u128,
    pub revenue_cut: u128,
    /// How far over the center price and under it the pool trades, in
    /// millionths.
    pub upper: u128,
    pub lower: u128,
    /// The center price is an oracle's, or something of the range is on its
    /// way to another value.
    pub moves: bool,
    /// The market's use of a token stops its swaps short of the whole.
    pub capped: bool,
    pub paused: bool,
}

impl PoolState {
    pub fn decode(data: &[u8]) -> Option<PoolState> {
        let data = kind(data, account::POOL)?;
        let set = |at: usize| data.get(at).map(|byte| *byte != 0);
        let nothing = Address::default();
        Some(PoolState {
            mints: [key_at(data, MINT_0_AT)?, key_at(data, MINT_1_AT)?],
            decimals: [*data.get(75)?, *data.get(76)?],
            last_prices: [
                bytes(data, 93).map(u128::from_le_bytes)?,
                bytes(data, 77).map(u128::from_le_bytes)?,
            ],
            center_price: bytes(data, 109).map(u128::from_le_bytes)?,
            center_bounds: [u64_at(data, 206)?, u64_at(data, 198)?],
            supplies: set(141)?,
            owes: set(142)?,
            fee: u32_at(data, 143)?,
            revenue_cut: u128::from(*data.get(147)?),
            upper: u32_at(data, 149)?,
            lower: u32_at(data, 153)?,
            moves: set(148)?
                || set(157)?
                || u16_at(data, 158)? != 0
                || u16_at(data, 160)? != 0
                || key_at(data, 166)? != nothing
                || set(218)?,
            capped: u16_at(data, 214)? != 1_000 || u16_at(data, 216)? != 1_000,
            paused: set(219)?,
        })
    }
}

/// What the market keeps of a token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reserve {
    pub mint: Address,
    pub vault: Address,
    /// In ten-thousandths, as are the two below.
    pub borrow_rate: u128,
    pub fee_on_interest: u128,
    pub utilization: u128,
    pub updated: u128,
    /// What a unit supplied and a unit owed with interest are worth, in
    /// millionths of millionths.
    pub supply_price: u128,
    pub borrow_price: u128,
    pub most_utilization: u128,
    /// With interest, in those units, and without.
    pub supplied: [u128; 2],
    pub borrowed: [u128; 2],
}

impl Reserve {
    pub fn decode(data: &[u8]) -> Option<Reserve> {
        let data = kind(data, account::RESERVE)?;
        Some(Reserve {
            mint: key_at(data, 8)?,
            vault: key_at(data, 40)?,
            borrow_rate: u16_at(data, 72)?,
            fee_on_interest: u16_at(data, 74)?,
            utilization: u16_at(data, 76)?,
            updated: u64_at(data, 78)?,
            supply_price: u64_at(data, 86)?,
            borrow_price: u64_at(data, 94)?,
            most_utilization: u16_at(data, 102)?,
            supplied: [u64_at(data, 104)?, u64_at(data, 112)?],
            borrowed: [u64_at(data, 120)?, u64_at(data, 128)?],
        })
    }
}

/// What a pool supplied of a token, or what it owes of it, and how far the
/// market lets it go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    pub pool: Address,
    pub mint: Address,
    pub with_interest: bool,
    pub amount: u128,
    /// The least it may keep supplied, or the most it may owe, when it was
    /// last moved.
    pub limit: u128,
    pub updated: u128,
    pub expand_bps: u128,
    pub expand_seconds: u128,
    /// The most it may owe whatever it owes, and the most it ever may: of
    /// a position that owes.
    pub base: u128,
    pub most: u128,
    pub active: bool,
}

impl Position {
    pub fn supplied(data: &[u8]) -> Option<Position> {
        let data = kind(data, account::SUPPLY_POSITION)?;
        Some(Position {
            pool: key_at(data, 8)?,
            mint: key_at(data, 40)?,
            with_interest: *data.get(72)? == 1,
            amount: u64_at(data, 73)?,
            // The eight bytes after it, and the four after the seconds it
            // opens over, are what a later withdrawal's limit is counted
            // from: this one's is not.
            limit: u64_at(data, 81)?,
            updated: u64_at(data, 97)?,
            expand_bps: u16_at(data, 105)?,
            expand_seconds: u32_at(data, 107)?,
            base: 0,
            most: 0,
            active: *data.get(123)? == 0,
        })
    }

    pub fn owed(data: &[u8]) -> Option<Position> {
        let data = kind(data, account::BORROW_POSITION)?;
        Some(Position {
            pool: key_at(data, 8)?,
            mint: key_at(data, 40)?,
            with_interest: *data.get(72)? == 1,
            amount: u64_at(data, 73)?,
            limit: u64_at(data, 81)?,
            updated: u64_at(data, 89)?,
            expand_bps: u16_at(data, 97)?,
            expand_seconds: u32_at(data, 99)?,
            base: u64_at(data, 103)?,
            most: u64_at(data, 111)?,
            active: *data.get(119)? == 0,
        })
    }
}
