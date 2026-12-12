//! The instrument header and the addresses a swap names.

use dad_token::pda;
use dad_venue::Address;

use crate::program::{tag, PROGRAM, VERSION};

/// The header the program reads. What follows it (candles) is not priced.
pub const HEADER_LEN: usize = 1064;

pub const MASK: usize = 28;
pub const LAST_PX: usize = 32;
pub const BEST_BID: usize = 48;
pub const BEST_ASK: usize = 56;
pub const ASSET_TOKENS: usize = 144;
pub const CRNCY_TOKENS: usize = 152;
pub const DAY_VOL: usize = 344;
pub const MAPS: usize = 352;
pub const ASSET_MINT: usize = 416;
pub const CRNCY_MINT: usize = 448;
pub const BID_BEGIN: usize = 596;
pub const BID_COUNT: usize = 604;
pub const ASK_BEGIN: usize = 608;
pub const ASK_COUNT: usize = 616;
pub const DEC_FACTOR: usize = 800;
pub const FIXED_FEE: usize = 1024;
pub const SPOT_FEE: usize = 1058;

pub const INSTR_ID: usize = 8;
pub const ASSET_ID: usize = 12;
pub const CRNCY_ID: usize = 16;

/// Suspended markets do not trade.
const SUSPENDED: u32 = 0x20;
/// A market whose candles still grow is not quoted by the router.
const EXPANDABLE: u32 = 0x100;

/// The bytes before the lines and the orders.
pub const BOOK_HEADER: usize = 24;

/// One price line.
pub const LINE: usize = 40;
/// One resting order.
pub const ORDER: usize = 64;
/// No line and no order, the program's empty link.
pub const NULL: u32 = 0xFFFF;

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

fn i64_at(data: &[u8], at: usize) -> Option<i64> {
    Some(i64::from_le_bytes(data.get(at..at + 8)?.try_into().ok()?))
}

fn address_at(data: &[u8], at: usize) -> Option<Address> {
    let bytes: [u8; 32] = data.get(at..at + 32)?.try_into().ok()?;
    Some(Address::new_from_array(bytes))
}

/// What a quote reads off an instrument, and the accounts a swap names.
#[derive(Clone, Copy)]
pub struct Instrument {
    pub instr_id: u32,
    pub asset_id: u32,
    pub crncy_id: u32,
    pub asset_mint: Address,
    pub crncy_mint: Address,
    pub maps: Address,
    pub lines: Address,
    pub bid_orders: Address,
    pub ask_orders: Address,
    pub bids_tree: Address,
    pub asks_tree: Address,
    pub clients: Address,
    pub asset_state: Address,
    pub crncy_state: Address,
    pub trading: bool,
}

impl Instrument {
    pub fn decode(data: &[u8]) -> Option<Self> {
        if data.len() < HEADER_LEN {
            return None;
        }
        let asset_id = u32_at(data, ASSET_ID)?;
        let crncy_id = u32_at(data, CRNCY_ID)?;
        let asset_mint = address_at(data, ASSET_MINT)?;
        let crncy_mint = address_at(data, CRNCY_MINT)?;
        let auth = authority()?;
        let mask = u32_at(data, MASK)?;
        Some(Self {
            instr_id: u32_at(data, INSTR_ID)?,
            asset_id,
            crncy_id,
            asset_mint,
            crncy_mint,
            maps: address_at(data, MAPS)?,
            lines: spot(tag::LINES, asset_id, crncy_id, &auth)?,
            bid_orders: spot(tag::BID_ORDERS, asset_id, crncy_id, &auth)?,
            ask_orders: spot(tag::ASK_ORDERS, asset_id, crncy_id, &auth)?,
            bids_tree: spot(tag::BIDS_TREE, asset_id, crncy_id, &auth)?,
            asks_tree: spot(tag::ASKS_TREE, asset_id, crncy_id, &auth)?,
            clients: spot(tag::CLIENTS, asset_id, crncy_id, &auth)?,
            asset_state: token_state(&asset_mint, &auth)?,
            crncy_state: token_state(&crncy_mint, &auth)?,
            trading: mask & (SUSPENDED | EXPANDABLE) == 0,
        })
    }
}

/// The numbers the quote reads. They move with the account, so a quote
/// reads them from the bytes it was given rather than from what open saw.
pub struct State {
    pub mask: u32,
    pub last_px: i64,
    pub best_bid: i64,
    pub best_ask: i64,
    pub asset_tokens: i64,
    pub crncy_tokens: i64,
    pub day_vol: f64,
    pub fixed_fee: f64,
    pub spot_fee: u8,
    pub dec: i64,
    pub bid_begin: u32,
    pub bid_count: u32,
    pub ask_begin: u32,
    pub ask_count: u32,
}

impl State {
    pub fn read(data: &[u8]) -> Option<Self> {
        if data.len() < HEADER_LEN {
            return None;
        }
        Some(Self {
            mask: u32_at(data, MASK)?,
            last_px: i64_at(data, LAST_PX)?,
            best_bid: i64_at(data, BEST_BID)?,
            best_ask: i64_at(data, BEST_ASK)?,
            asset_tokens: i64_at(data, ASSET_TOKENS)?,
            crncy_tokens: i64_at(data, CRNCY_TOKENS)?,
            day_vol: f64::from_le_bytes(data.get(DAY_VOL..DAY_VOL + 8)?.try_into().ok()?),
            fixed_fee: f64::from_le_bytes(data.get(FIXED_FEE..FIXED_FEE + 8)?.try_into().ok()?),
            spot_fee: *data.get(SPOT_FEE)?,
            dec: i64_at(data, DEC_FACTOR)?,
            bid_begin: u32_at(data, BID_BEGIN)?,
            bid_count: u32_at(data, BID_COUNT)?,
            ask_begin: u32_at(data, ASK_BEGIN)?,
            ask_count: u32_at(data, ASK_COUNT)?,
        })
    }

    /// The price the program calls the market's: the crossed side, or the last trade.
    pub fn market_px(&self) -> i64 {
        if self.best_ask < self.last_px {
            self.best_ask
        } else if self.best_bid > self.last_px {
            self.best_bid
        } else {
            self.last_px
        }
    }
}

fn authority() -> Option<Address> {
    pda::find(&[b"ndxnt"], &PROGRAM).map(|(address, _)| address)
}

fn spot(tag: u32, asset: u32, crncy: u32, auth: &Address) -> Option<Address> {
    let mut seed = [0u8; 16];
    seed[0..4].copy_from_slice(&VERSION.to_le_bytes());
    seed[4..8].copy_from_slice(&tag.to_le_bytes());
    seed[8..12].copy_from_slice(&asset.to_le_bytes());
    seed[12..16].copy_from_slice(&crncy.to_le_bytes());
    pda::find(&[&seed, auth.as_ref()], &PROGRAM).map(|(address, _)| address)
}

fn token_state(mint: &Address, auth: &Address) -> Option<Address> {
    let mut seed = [0u8; 32];
    let bytes = mint.as_ref();
    seed[..28].copy_from_slice(&bytes[..28]);
    seed[28..32].copy_from_slice(&VERSION.to_le_bytes());
    pda::find(&[&seed, auth.as_ref()], &PROGRAM).map(|(address, _)| address)
}

/// The token account a token-state account names, at the field the program stores.
pub fn vault_of(data: &[u8]) -> Option<Address> {
    let bytes: [u8; 32] = data.get(40..72)?.try_into().ok()?;
    Some(Address::new_from_array(bytes))
}
