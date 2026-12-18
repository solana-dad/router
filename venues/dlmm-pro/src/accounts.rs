//! **The accounts a swap is priced on**: the pool, its tick arrays, its
//! bitmap extension and the program's circuit breaker, decoded without
//! panicking.
//! Every account is a packed layout, little-endian.

use dad_venue::Address;

use crate::program::account;

/// The length of a pool with no extension of its account.
pub const POOL_LEN: usize = 648;
/// What the two extensions add: the rewards, and after them who may trade
/// before the pool opens and when it does.
const REWARDS_LEN: usize = 352;
const ACTIVATION_LEN: usize = 128;
/// Where each mint sits in a pool.
pub const MINT_X_AT: usize = 8;
pub const MINT_Y_AT: usize = 40;
/// The length of a bitmap extension.
pub const EXTENSION_LEN: usize = 808;
/// The usable ticks an array spans.
pub const TICKS: i32 = 128;
/// Where an array's first tick sits, and a tick's length on a pool without
/// rewards and on one with them.
const TICKS_AT: usize = 64;
const TICK_LEN: usize = 160;
const REWARDED_TICK_LEN: usize = 192;

fn bytes<const N: usize>(data: &[u8], at: usize) -> Option<[u8; N]> {
    data.get(at..at.checked_add(N)?)?.try_into().ok()
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    bytes(data, at).map(u16::from_le_bytes)
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    bytes(data, at).map(u32::from_le_bytes)
}

fn i32_at(data: &[u8], at: usize) -> Option<i32> {
    bytes(data, at).map(i32::from_le_bytes)
}

fn u64_at(data: &[u8], at: usize) -> Option<u64> {
    bytes(data, at).map(u64::from_le_bytes)
}

fn u128_at(data: &[u8], at: usize) -> Option<u128> {
    bytes(data, at).map(u128::from_le_bytes)
}

fn key_at(data: &[u8], at: usize) -> Option<Address> {
    bytes(data, at).map(Address::new_from_array)
}

/// The fee every swap pays, as the pool states it: a rate that stands, or
/// one that falls with time or with the price.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaseFee {
    Fixed {
        rate: u64,
    },
    /// Falls a step every `every` points after the pool opens.
    Timed {
        rate: u64,
        every: u64,
        cut: u64,
        steps: u16,
        compound: bool,
    },
    /// Falls a step every `step_bps` the square root of the price rises
    /// over the first one, until `lasts` points after the pool opens.
    Priced {
        rate: u64,
        cut: u64,
        step_bps: u32,
        lasts: u32,
        steps: u16,
        compound: bool,
    },
}

impl BaseFee {
    fn decode(data: &[u8]) -> Option<BaseFee> {
        let rate = u64_at(data, 169)?;
        Some(match *data.get(168)? {
            0 => BaseFee::Fixed { rate },
            mode @ (1 | 2) => BaseFee::Timed {
                rate,
                every: u64_at(data, 177)?,
                cut: u64_at(data, 185)?,
                steps: u16_at(data, 193)?,
                compound: mode == 2,
            },
            mode @ (3 | 4) => BaseFee::Priced {
                rate,
                cut: u64_at(data, 177)?,
                step_bps: u32_at(data, 185)?,
                lasts: u32_at(data, 189)?,
                steps: u16_at(data, 193)?,
                compound: mode == 4,
            },
            _ => return None,
        })
    }
}

/// The fee that grows with how far the price moved: its parameters and
/// where the last swaps left it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DynamicFee {
    pub most_volatility: u32,
    pub control: u32,
    pub filter_period: u16,
    pub decay_period: u16,
    pub reduction_factor: u16,
    pub reference_sqrt_price: u128,
    pub last_significant_swap: u64,
    pub last_reference: u64,
    pub accumulator: u32,
    /// What the accumulator started from at the reference.
    pub reference_volatility: u32,
}

/// When a pool that opens at a point opens to everyone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opens {
    Always,
    /// At this slot or second.
    At(u64),
    /// By a rule this module does not know, which the program refuses too.
    Unknown,
}

/// A pool, decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolState {
    pub mint_x: Address,
    pub mint_y: Address,
    pub reserve_x: Address,
    pub reserve_y: Address,
    pub base_fee: BaseFee,
    pub dynamic_fee: Option<DynamicFee>,
    pub liquidity: u128,
    pub first_sqrt_price: u128,
    pub sqrt_price: u128,
    pub bitmap: [u64; 16],
    pub activation_point: u64,
    pub tick: i32,
    pub tick_spacing: u16,
    /// Swaps are on.
    pub enabled: bool,
    pub x_2022: bool,
    pub y_2022: bool,
    /// The pool's points are seconds, not slots.
    pub in_seconds: bool,
    /// The fee is always token Y's: the input's where a swap gives Y.
    pub fee_only_y: bool,
    pub rewarded: bool,
    pub has_extension: bool,
    pub opens: Opens,
}

impl PoolState {
    /// `None` for bytes that are not a pool, and for one with a kind of
    /// fee, of token program or of clock the program does not have.
    pub fn decode(data: &[u8]) -> Option<PoolState> {
        if data.get(..8)? != account::POOL {
            return None;
        }
        let flag = |at: usize| match data.get(at) {
            Some(0) => Some(false),
            Some(1) => Some(true),
            _ => None,
        };
        let extensions = *data.get(575)?;
        let (rewarded, opens_at_a_point) = (extensions & 1 != 0, extensions & 2 != 0);
        let opens = if opens_at_a_point {
            let at = POOL_LEN + if rewarded { REWARDS_LEN } else { 0 };
            opens(data.get(at..at + ACTIVATION_LEN)?)?
        } else {
            Opens::Always
        };
        let dynamic_fee = if *data.get(216)? != 0 {
            Some(DynamicFee {
                most_volatility: u32_at(data, 200)?,
                control: u32_at(data, 204)?,
                filter_period: u16_at(data, 208)?,
                decay_period: u16_at(data, 210)?,
                reduction_factor: u16_at(data, 212)?,
                reference_sqrt_price: u128_at(data, 232)?,
                last_significant_swap: u64_at(data, 248)?,
                last_reference: u64_at(data, 256)?,
                accumulator: u32_at(data, 264)?,
                reference_volatility: u32_at(data, 268)?,
            })
        } else {
            None
        };
        let mut bitmap = [0u64; 16];
        for (at, word) in bitmap.iter_mut().enumerate() {
            *word = u64_at(data, 408 + at * 8)?;
        }
        Some(PoolState {
            mint_x: key_at(data, MINT_X_AT)?,
            mint_y: key_at(data, MINT_Y_AT)?,
            reserve_x: key_at(data, 72)?,
            reserve_y: key_at(data, 104)?,
            base_fee: BaseFee::decode(data)?,
            dynamic_fee,
            liquidity: u128_at(data, 328)?,
            first_sqrt_price: u128_at(data, 344)?,
            sqrt_price: u128_at(data, 360)?,
            bitmap,
            activation_point: u64_at(data, 536)?,
            tick: i32_at(data, 560)?,
            tick_spacing: u16_at(data, 564).filter(|spacing| *spacing != 0)?,
            enabled: u16_at(data, 566)? & 1 == 0,
            x_2022: flag(571)?,
            y_2022: flag(572)?,
            in_seconds: flag(573)?,
            fee_only_y: flag(574)?,
            rewarded,
            has_extension: *data.get(576)? == 1,
            opens,
        })
    }

    /// The index of the array that holds the pool's tick.
    pub fn array(&self) -> i32 {
        self.tick
            .div_euclid(i32::from(self.tick_spacing))
            .div_euclid(TICKS)
    }
}

/// When a pool with this activation opens: the later of its two rules.
fn opens(data: &[u8]) -> Option<Opens> {
    let mut opens = Opens::Always;
    for at in [96, 112] {
        match *data.get(at)? {
            // Open from the first, or on a curve everyone trades on.
            0 | 1 => {}
            2 => {
                let mut point = [0u8; 8];
                point[..5].copy_from_slice(data.get(at + 1..at + 6)?);
                let point = u64::from_le_bytes(point);
                opens = match opens {
                    Opens::Always => Opens::At(point),
                    Opens::At(other) => Opens::At(point.max(other)),
                    Opens::Unknown => Opens::Unknown,
                };
            }
            _ => opens = Opens::Unknown,
        }
    }
    Some(opens)
}

/// A tick that holds something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tick {
    pub id: i32,
    pub sqrt_price: u128,
    /// What its liquidity adds to the pool's when the price rises past it.
    pub liquidity_net: i128,
    /// What is left of the limit orders a swap has begun to fill, and the
    /// orders none has.
    pub begun_orders: u64,
    pub open_orders: u64,
    /// The orders sell X, for Y; they sell Y where it is not set.
    pub orders_sell_x: bool,
}

impl Tick {
    /// Whether it has orders that sell what a swap buys: Y where it gives X
    /// (`swap_for_y`), X where it gives Y.
    pub fn sells_orders(&self, swap_for_y: bool) -> bool {
        self.orders_sell_x != swap_for_y && (self.begun_orders | self.open_orders) != 0
    }
}

/// An array's account: the pool it is of, its index, and the ticks anyone
/// used, by their id. It grows and shrinks with them.
#[derive(Debug, Clone, Copy)]
pub struct TickArray<'a> {
    pub pool: Address,
    pub index: i32,
    ticks: &'a [u8],
    tick_len: usize,
}

impl<'a> TickArray<'a> {
    /// The array of a pool that pays rewards (`rewarded`) or does not.
    pub fn decode(data: &'a [u8], rewarded: bool) -> Option<TickArray<'a>> {
        if data.get(..8)? != account::TICK_ARRAY {
            return None;
        }
        let tick_len = if rewarded {
            REWARDED_TICK_LEN
        } else {
            TICK_LEN
        };
        let ticks = data.get(TICKS_AT..)?;
        (ticks.len() % tick_len == 0).then_some(())?;
        Some(TickArray {
            pool: key_at(data, 8)?,
            index: i32_at(data, 40)?,
            ticks,
            tick_len,
        })
    }

    /// How many ticks the array holds.
    pub fn len(&self) -> usize {
        self.ticks.len() / self.tick_len
    }

    pub fn is_empty(&self) -> bool {
        self.ticks.is_empty()
    }

    /// The tick at `place` of the array, where it holds something: the
    /// program passes over the others.
    pub fn tick(&self, place: usize) -> Option<Tick> {
        let data = self.ticks.get(place * self.tick_len..)?;
        let (open_orders, begun_orders) = (u64_at(data, 96)?, u64_at(data, 112)?);
        if u128_at(data, 32)? == 0 && open_orders == 0 && begun_orders == 0 {
            return None;
        }
        Some(Tick {
            id: i32_at(data, 88)?,
            sqrt_price: u128_at(data, 0)?,
            liquidity_net: bytes(data, 16).map(i128::from_le_bytes)?,
            begun_orders,
            open_orders,
            orders_sell_x: *data.get(95)? == 1,
        })
    }
}

/// A pool's bitmap extension.
#[derive(Debug, Clone, Copy)]
pub struct Extension<'a> {
    pub pool: Address,
    words: &'a [u8],
}

impl<'a> Extension<'a> {
    pub fn decode(data: &'a [u8]) -> Option<Extension<'a>> {
        if data.get(..8)? != account::BITMAP_EXTENSION {
            return None;
        }
        Some(Extension {
            pool: key_at(data, 8)?,
            words: data.get(40..EXTENSION_LEN)?,
        })
    }

    /// Word `at` of the side over the pool's bitmap (`over`) or of the one
    /// under it, counted from the pool's outward.
    pub fn word(&self, over: bool, at: usize) -> Option<u64> {
        if at >= 48 {
            return None;
        }
        u64_at(self.words, (if over { at } else { at + 48 }) * 8)
    }
}

/// The pool a tick array or a bitmap extension is of.
pub fn pool_of(data: &[u8]) -> Option<Address> {
    let kind: [u8; 8] = bytes(data, 0)?;
    (kind == account::TICK_ARRAY || kind == account::BITMAP_EXTENSION)
        .then(|| key_at(data, 8))
        .flatten()
}

/// The length of the program's circuit breaker: what the pool authority
/// holds once an operator made one.
pub const BREAKER_LEN: usize = 72;
/// The bit of what the breaker turns off that is the swaps', the partial
/// fill's too.
const SWAPS_OFF: u64 = 1;

/// **Whether the program's circuit breaker turns swaps off**, from the
/// pool authority's bytes: `None` for bytes that are no breaker.
pub fn swaps_off(data: &[u8]) -> Option<bool> {
    let kind: [u8; 8] = bytes(data, 0)?;
    (kind == account::CIRCUIT_BREAKER && data.len() >= BREAKER_LEN)
        .then(|| u64_at(data, 8).map(|off| off & SWAPS_OFF != 0))
        .flatten()
}
