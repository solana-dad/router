//! OpenBook V2's accounts, read at fixed offsets. A short account, or one
//! whose discriminator is not the program's, is refused; nothing here
//! panics.

use dad_venue::Address;

pub const MARKET_DISC: [u8; 8] = [219, 190, 213, 55, 0, 227, 198, 154];
pub const SIDE_DISC: [u8; 8] = [72, 44, 225, 141, 178, 130, 97, 57];
pub const HEAP_DISC: [u8; 8] = [119, 59, 61, 19, 165, 84, 57, 175];

pub const MARKET_LEN: usize = 848;
/// One side of the book: two roots, and an arena of [`NODES`] nodes.
pub const SIDE_LEN: usize = 90_952;
pub const HEAP_LEN: usize = 91_288;

/// The events a heap holds: a take that would push one more fails.
pub const MAX_EVENTS: u16 = 600;
/// The nodes of one side.
pub const NODES: u32 = 1024;
const NODES_AT: usize = 840;
const NODE_LEN: usize = 88;
const INNER: u8 = 1;
const LEAF: u8 = 2;
/// The depth of a tree on 128-bit keys: an inner node splits on one bit.
const DEPTH: usize = 128;

fn bytes<const N: usize>(data: &[u8], at: usize) -> Option<[u8; N]> {
    data.get(at..at.checked_add(N)?)?.try_into().ok()
}

fn i64_at(data: &[u8], at: usize) -> Option<i64> {
    bytes(data, at).map(i64::from_le_bytes)
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    bytes(data, at).map(u32::from_le_bytes)
}

fn key_at(data: &[u8], at: usize) -> Option<Address> {
    bytes(data, at).map(Address::new_from_array)
}

/// A key the program stores as "none" when it is zero.
fn option_at(data: &[u8], at: usize) -> Option<Option<Address>> {
    let key = key_at(data, at)?;
    Some((key != Address::default()).then_some(key))
}

/// What a take reads of a market's account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Market {
    pub authority: Address,
    /// The second after which nothing trades. 0: never.
    pub expiry: i64,
    /// Who has to sign every order, where the market has one.
    pub open_orders_admin: Option<Address>,
    pub bids: Address,
    pub asks: Address,
    pub event_heap: Address,
    pub oracle_a: Option<Address>,
    pub quote_lot: i64,
    pub base_lot: i64,
    /// Millionths of the quote. Below zero it is a rebate to the makers.
    pub maker_fee: i64,
    /// Millionths of the quote.
    pub taker_fee: i64,
    pub base_mint: Address,
    pub quote_mint: Address,
    pub base_vault: Address,
    pub quote_vault: Address,
}

impl Market {
    pub const BASE_MINT_AT: usize = 576;
    pub const QUOTE_MINT_AT: usize = 608;

    pub fn decode(data: &[u8]) -> Option<Market> {
        if data.len() < MARKET_LEN || data[..8] != MARKET_DISC {
            return None;
        }
        let market = Market {
            authority: key_at(data, 16)?,
            expiry: i64_at(data, 48)?,
            open_orders_admin: option_at(data, 88)?,
            bids: key_at(data, 200)?,
            asks: key_at(data, 232)?,
            event_heap: key_at(data, 264)?,
            oracle_a: option_at(data, 296)?,
            quote_lot: i64_at(data, 448)?,
            base_lot: i64_at(data, 456)?,
            maker_fee: i64_at(data, 480)?,
            taker_fee: i64_at(data, 488)?,
            base_mint: key_at(data, Market::BASE_MINT_AT)?,
            quote_mint: key_at(data, Market::QUOTE_MINT_AT)?,
            base_vault: key_at(data, 640)?,
            quote_vault: key_at(data, 680)?,
        };
        (market.base_mint != market.quote_mint).then_some(market)
    }

    /// Whether the market is past its last second at `now`.
    pub const fn expired(&self, now: i64) -> bool {
        self.expiry != 0 && self.expiry < now
    }
}

/// The events waiting in a market's heap.
pub fn events(data: &[u8]) -> Option<u16> {
    if data.len() < HEAP_LEN || data[..8] != HEAP_DISC {
        return None;
    }
    bytes(data, 12).map(u16::from_le_bytes)
}

/// A resting order at a fixed price.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Order {
    /// Quote lots for a base lot.
    pub price: i64,
    /// Base lots.
    pub quantity: i64,
    pub expired: bool,
}

/// **The fixed-price orders of one side, best first**, expired ones
/// included. A side whose tree does not read ends with an error, once.
///
/// The side's other tree, of orders pegged to an oracle, is not walked:
/// the program skips it where the market has no oracle, and a market with
/// one is not quoted.
pub struct Orders<'a> {
    data: &'a [u8],
    /// The child taken first: the higher keys of the bids, the lower of
    /// the asks.
    first: usize,
    now: u64,
    waiting: [u32; DEPTH],
    n: usize,
    /// The nodes left to visit: a tree that loops runs out of them.
    left: u32,
}

/// A side of the book whose account does not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unreadable;

impl<'a> Orders<'a> {
    /// The orders of the side in `data` at the second `now`. `bids` says
    /// which side it is.
    pub fn of(data: &'a [u8], bids: bool, now: i64) -> Result<Orders<'a>, Unreadable> {
        if data.len() < SIDE_LEN || data[..8] != SIDE_DISC || data[312] != u8::from(!bids) {
            return Err(Unreadable);
        }
        let root = u32_at(data, 8).ok_or(Unreadable)?;
        let count = u32_at(data, 12).ok_or(Unreadable)?;
        let mut waiting = [0; DEPTH];
        waiting[0] = root;
        Ok(Orders {
            data,
            first: usize::from(bids),
            now: u64::try_from(now).map_err(|_| Unreadable)?,
            waiting,
            n: usize::from(count > 0),
            left: NODES,
        })
    }

    fn leaf(&mut self) -> Option<Order> {
        let mut node = self.waiting[self.n - 1];
        self.n -= 1;
        loop {
            self.left = self.left.checked_sub(1)?;
            if node >= NODES {
                return None;
            }
            let at = NODES_AT + node as usize * NODE_LEN;
            let node_bytes = self.data.get(at..at + NODE_LEN)?;
            match node_bytes[0] {
                INNER => {
                    let child = |i: usize| u32_at(node_bytes, 24 + 4 * i);
                    *self.waiting.get_mut(self.n)? = child(1 - self.first)?;
                    self.n += 1;
                    node = child(self.first)?;
                }
                LEAF => {
                    let lives = u64::from(u16::from_le_bytes(bytes(node_bytes, 2)?));
                    let placed = u64::from_le_bytes(bytes(node_bytes, 64)?);
                    let order = Order {
                        price: i64_at(node_bytes, 16)?,
                        quantity: i64_at(node_bytes, 56)?,
                        expired: lives > 0 && self.now >= placed.checked_add(lives)?,
                    };
                    return (order.price > 0 && order.quantity > 0).then_some(order);
                }
                _ => return None,
            }
        }
    }
}

impl Iterator for Orders<'_> {
    type Item = Result<Order, Unreadable>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.n == 0 {
            return None;
        }
        let order = self.leaf().ok_or(Unreadable);
        if order.is_err() {
            self.n = 0;
        }
        Some(order)
    }
}
