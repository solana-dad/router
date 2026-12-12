//! A market account: the fixed header and the resting orders in its trees.
//!
//! The dynamic half is a red-black tree of 80-byte blocks. An index is a
//! byte offset into that half. The best order of a side is the header's,
//! and the next worse order is the next lower node, so a quote walks
//! without a stack.

use dad_venue::Address;

/// `MarketFixed` discriminant.
pub const DISCRIMINANT: [u8; 8] = [0xf0, 0xaf, 0x61, 0x8f, 0x93, 0x9f, 0x71, 0x43];
pub const HEADER_LEN: usize = 256;
/// A tree node: 16 bytes of links, then a 64-byte order or seat.
pub const BLOCK: usize = 80;
const HEADER: usize = 16;
pub const NIL: u32 = u32::MAX;

pub const BASE_MINT_AT: usize = 16;
pub const QUOTE_MINT_AT: usize = 48;
const BASE_VAULT_AT: usize = 80;
const QUOTE_VAULT_AT: usize = 112;
const BIDS_BEST_AT: usize = 160;
const ASKS_BEST_AT: usize = 168;
const FREE_LIST_HEAD_AT: usize = 176;

/// **The free blocks a swap needs**: one for the trader's seat, one for
/// its order. The program grows the market by a block, at the payer's
/// rent, for each it lacks.
pub const BLOCKS_A_SWAP_NEEDS: u32 = 2;

/// **How many free blocks the market holds**, counted up to `most`:
/// each free block names the next in its first four bytes.
pub fn free_blocks(data: &[u8], most: u32) -> Option<u32> {
    let dynamic = data.get(HEADER_LEN..)?;
    let mut index = u32_at(data, FREE_LIST_HEAD_AT)?;
    let mut n = 0;
    while index != NIL && n < most {
        n += 1;
        index = u32_at(dynamic, index as usize)?;
    }
    Some(n)
}

/// A global order. Without the global accounts the program stops the walk
/// here rather than fill past it.
const GLOBAL: u8 = 3;

#[derive(Clone, Copy)]
pub struct Market {
    pub base_mint: Address,
    pub quote_mint: Address,
    pub base_vault: Address,
    pub quote_vault: Address,
    pub bids_best: u32,
    pub asks_best: u32,
}

impl Market {
    /// The header, or nothing where the bytes are not a market.
    pub fn decode(data: &[u8]) -> Option<Self> {
        if data.len() < HEADER_LEN || data.get(..8) != Some(&DISCRIMINANT) {
            return None;
        }
        if data[BASE_MINT_AT..BASE_MINT_AT + 32] == data[QUOTE_MINT_AT..QUOTE_MINT_AT + 32] {
            return None;
        }
        Some(Self {
            base_mint: address_at(data, BASE_MINT_AT)?,
            quote_mint: address_at(data, QUOTE_MINT_AT)?,
            base_vault: address_at(data, BASE_VAULT_AT)?,
            quote_vault: address_at(data, QUOTE_VAULT_AT)?,
            bids_best: u32_at(data, BIDS_BEST_AT)?,
            asks_best: u32_at(data, ASKS_BEST_AT)?,
        })
    }
}

/// One resting order, read from its block.
#[derive(Clone, Copy)]
pub struct Order {
    pub price: u128,
    pub base_atoms: u64,
    pub last_valid_slot: u32,
    pub order_type: u8,
}

impl Order {
    pub fn is_global(self) -> bool {
        self.order_type == GLOBAL
    }

    /// `last_valid_slot` of 0 does not expire.
    pub fn is_expired(self, slot: u64) -> bool {
        self.last_valid_slot != 0 && u64::from(self.last_valid_slot) < slot
    }
}

/// The order at `index`, and the index of the next worse one.
pub fn order_at(dynamic: &[u8], index: u32) -> Option<(Order, u32)> {
    if index == NIL {
        return None;
    }
    let at = index as usize;
    let block = dynamic.get(at..at + BLOCK)?;
    let left = u32::from_le_bytes(block[0..4].try_into().ok()?);
    let right = u32::from_le_bytes(block[4..8].try_into().ok()?);
    let parent = u32::from_le_bytes(block[8..12].try_into().ok()?);
    let body = block.get(HEADER..HEADER + 64)?;
    let price = u128::from_le_bytes(body[0..16].try_into().ok()?);
    let base_atoms = u64::from_le_bytes(body[16..24].try_into().ok()?);
    let last_valid_slot = u32::from_le_bytes(body[36..40].try_into().ok()?);
    let order = Order {
        price,
        base_atoms,
        last_valid_slot,
        order_type: body[41],
    };
    Some((order, next_lower(dynamic, index, left, right, parent)?))
}

/// The next lower node: the rightmost of the left child, else the first
/// ancestor this node is not the left child of.
fn next_lower(dynamic: &[u8], index: u32, left: u32, _right: u32, parent: u32) -> Option<u32> {
    if left != NIL {
        let mut at = left;
        loop {
            let right = child(dynamic, at, 4)?;
            if right == NIL {
                return Some(at);
            }
            at = right;
        }
    }
    let mut child_index = index;
    let mut parent = parent;
    while parent != NIL {
        let right = child(dynamic, parent, 4)?;
        if right == child_index {
            return Some(parent);
        }
        child_index = parent;
        parent = child(dynamic, parent, 8)?;
    }
    Some(NIL)
}

fn child(dynamic: &[u8], index: u32, at: usize) -> Option<u32> {
    if index == NIL {
        return Some(NIL);
    }
    let start = (index as usize).checked_add(at)?;
    let bytes = dynamic.get(start..start + 4)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

fn address_at(data: &[u8], at: usize) -> Option<Address> {
    let bytes: [u8; 32] = data.get(at..at + 32)?.try_into().ok()?;
    Some(Address::new_from_array(bytes))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?))
}
