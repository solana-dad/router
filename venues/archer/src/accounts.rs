//! Archer's accounts, read at fixed offsets. A short account, or one whose
//! discriminator is not the venue's, is refused; nothing here panics.

use dad_venue::Address;

/// `ACHRMKT1`. A market is 272 bytes.
pub const MARKET_DISC: &[u8] = b"ACHRMKT1";
/// `ACHRREG1`. A maker registry is 2,128 bytes.
pub const REGISTRY_DISC: &[u8] = b"ACHRREG1";
/// `ACHRMKR1`. A maker book is 776 bytes.
pub const BOOK_DISC: &[u8] = b"ACHRMKR1";

pub const MARKET_LEN: usize = 272;
pub const REGISTRY_LEN: usize = 2128;
pub const BOOK_LEN: usize = 776;

/// The most books one swap names. The registry seats no more.
pub const MAX_BOOKS: usize = 48;
pub const MAX_LEVELS: usize = 16;

const BASE_MINT_AT: usize = 40;
const QUOTE_MINT_AT: usize = 72;
const BASE_VAULT_AT: usize = 104;
const QUOTE_VAULT_AT: usize = 136;
const BASE_LOT_AT: usize = 200;
const QUOTE_LOT_AT: usize = 208;
const TICK_AT: usize = 216;
const RAW_AT: usize = 224;
const MAKER_FEE_AT: usize = 248;
const TAKER_FEE_AT: usize = 252;
const BASE_DECIMALS_AT: usize = 256;
const STATUS_AT: usize = 258;

const REGISTRY_COUNT_AT: usize = 72;
const REGISTRY_MAKERS_AT: usize = 80;

pub const BOOK_MID_AT: usize = 104;
pub const BOOK_QUOTE_LOCKED_AT: usize = 128;
pub const BOOK_QUOTE_FREE_AT: usize = 136;
pub const BOOK_STATUS_AT: usize = 160;
pub const BOOK_TICK_NUM_AT: usize = 184;
pub const BOOK_TICK_DEN_AT: usize = 192;
pub const BOOK_BIDS_AT: usize = 200;
pub const BOOK_ASKS_AT: usize = 456;
pub const BOOK_UPDATED_AT: usize = 712;
pub const BOOK_EXPIRY_AT: usize = 720;
pub const BOOK_SYNC_AT: usize = 728;
const BOOK_MARKET_AT: usize = 40;
const LEVEL_LEN: usize = 16;

/// Active, the only status a swap trades.
pub const MARKET_ACTIVE: u8 = 0;
/// A book the auction will fill.
pub const BOOK_ACTIVE: u8 = 1;

fn u64_at(data: &[u8], at: usize) -> Option<u64> {
    let b = data.get(at..at + 8)?;
    Some(u64::from_le_bytes(b.try_into().ok()?))
}

fn i64_at(data: &[u8], at: usize) -> Option<i64> {
    let b = data.get(at..at + 8)?;
    Some(i64::from_le_bytes(b.try_into().ok()?))
}

fn i32_at(data: &[u8], at: usize) -> Option<i32> {
    let b = data.get(at..at + 4)?;
    Some(i32::from_le_bytes(b.try_into().ok()?))
}

fn key_at(data: &[u8], at: usize) -> Option<Address> {
    let b: [u8; 32] = data.get(at..at + 32)?.try_into().ok()?;
    Some(Address::new_from_array(b))
}

/// A market's header: the numbers a swap prices with, and the accounts it
/// names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Market {
    pub base_mint: Address,
    pub quote_mint: Address,
    pub base_vault: Address,
    pub quote_vault: Address,
    pub base_atoms_per_base_lot: u64,
    pub quote_atoms_per_quote_lot: u64,
    pub tick_size: u64,
    pub raw_base_units: u64,
    pub maker_fee_ppm: i32,
    pub taker_fee_ppm: i32,
    pub base_decimals: u8,
    pub status: u8,
}

impl Market {
    pub const BASE_MINT_AT: usize = BASE_MINT_AT;
    pub const QUOTE_MINT_AT: usize = QUOTE_MINT_AT;

    pub fn decode(data: &[u8]) -> Option<Market> {
        if data.len() < MARKET_LEN || &data[..8] != MARKET_DISC {
            return None;
        }
        let base_mint = key_at(data, BASE_MINT_AT)?;
        let quote_mint = key_at(data, QUOTE_MINT_AT)?;
        if base_mint == quote_mint {
            return None;
        }
        Some(Market {
            base_mint,
            quote_mint,
            base_vault: key_at(data, BASE_VAULT_AT)?,
            quote_vault: key_at(data, QUOTE_VAULT_AT)?,
            base_atoms_per_base_lot: u64_at(data, BASE_LOT_AT)?,
            quote_atoms_per_quote_lot: u64_at(data, QUOTE_LOT_AT)?,
            tick_size: u64_at(data, TICK_AT)?,
            raw_base_units: u64_at(data, RAW_AT)?,
            maker_fee_ppm: i32_at(data, MAKER_FEE_AT)?,
            taker_fee_ppm: i32_at(data, TAKER_FEE_AT)?,
            base_decimals: *data.get(BASE_DECIMALS_AT)?,
            status: *data.get(STATUS_AT)?,
        })
    }

    /// Base atoms in one base unit: `10^decimals * raw_base_units`.
    pub fn base_atoms_per_unit(&self) -> Option<u128> {
        let mut unit = 1u128;
        for _ in 0..self.base_decimals {
            unit = unit.checked_mul(10)?;
        }
        unit.checked_mul(u128::from(self.raw_base_units))
    }
}

/// The seated maker books, in the registry's order, at most [`MAX_BOOKS`].
pub fn registry_books(data: &[u8]) -> Option<([Address; MAX_BOOKS], usize)> {
    if data.len() < REGISTRY_LEN || &data[..8] != REGISTRY_DISC {
        return None;
    }
    let n = (*data.get(REGISTRY_COUNT_AT)? as usize).min(MAX_BOOKS);
    let mut books = [Address::new_from_array([0; 32]); MAX_BOOKS];
    for (i, book) in books.iter_mut().enumerate().take(n) {
        *book = key_at(data, REGISTRY_MAKERS_AT + i * 32)?;
    }
    Some((books, n))
}

/// Whether `data` is a maker book of `market`.
pub fn book_of(data: &[u8], market: &Address) -> bool {
    data.len() >= BOOK_LEN
        && &data[..8] == BOOK_DISC
        && key_at(data, BOOK_MARKET_AT).as_ref() == Some(market)
}

/// The first resting level at or after `from` on a side: its index, its
/// absolute price in ticks, and its size in base lots. Levels are stored
/// best-first. An empty slot is skipped.
pub fn next_level(data: &[u8], bids: bool, from: usize, mid: u64) -> Option<(usize, u64, u64)> {
    let mid = i64::try_from(mid).ok()?;
    let base = if bids { BOOK_BIDS_AT } else { BOOK_ASKS_AT };
    for i in from..MAX_LEVELS {
        let at = base + i * LEVEL_LEN;
        let size = u64_at(data, at)?;
        if size == 0 {
            continue;
        }
        let price = mid.checked_add(i64_at(data, at + 8)?)?;
        if price <= 0 {
            continue;
        }
        return Some((i, price as u64, size));
    }
    None
}

pub fn book_u64(data: &[u8], at: usize) -> Option<u64> {
    u64_at(data, at)
}
