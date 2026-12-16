//! **The accounts a pool's quote and leg read**, decoded from their bytes:
//! the pool, the fee config it names, its tick arrays and its bitmap
//! extension.
//!
//! Every decoder checks the account's discriminator: the program's pools
//! share theirs with other programs of the same family, and a tick array is
//! ten thousand bytes that read as anything. Whoever calls a decoder checks
//! the owner.

use dad_venue::Address;

use crate::program::account;

fn u16_at(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        d.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn u32_at(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        d.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn i32_at(d: &[u8], at: usize) -> Option<i32> {
    Some(i32::from_le_bytes(
        d.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn u64_at(d: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        d.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

fn u128_at(d: &[u8], at: usize) -> Option<u128> {
    Some(u128::from_le_bytes(
        d.get(at..at.checked_add(16)?)?.try_into().ok()?,
    ))
}

fn i128_at(d: &[u8], at: usize) -> Option<i128> {
    Some(i128::from_le_bytes(
        d.get(at..at.checked_add(16)?)?.try_into().ok()?,
    ))
}

fn key_at(d: &[u8], at: usize) -> Option<Address> {
    Address::try_from(d.get(at..at.checked_add(32)?)?).ok()
}

/// The ticks of one tick array.
pub const TICKS_PER_ARRAY: i32 = 60;

/// Which side of a swap the pool takes its trade fee from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeeOn {
    /// From what goes in, whichever token that is.
    Input,
    /// Always from token 0: from the input of a swap that gives it, from
    /// the output of one that receives it.
    Token0,
    /// Always from token 1.
    Token1,
}

impl FeeOn {
    /// `true` when a swap in this direction pays its fee out of its input.
    pub const fn input(self, zero_for_one: bool) -> bool {
        match self {
            FeeOn::Input => true,
            FeeOn::Token0 => zero_for_one,
            FeeOn::Token1 => !zero_for_one,
        }
    }
}

/// A pool's account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolState {
    pub amm_config: Address,
    pub token_mint_0: Address,
    pub token_mint_1: Address,
    pub token_vault_0: Address,
    pub token_vault_1: Address,
    pub observation_key: Address,
    pub mint_decimals_0: u8,
    pub mint_decimals_1: u8,
    pub tick_spacing: u16,
    /// The liquidity in range at the current price.
    pub liquidity: u128,
    /// The square root of the price of token 0 in token 1, Q64.64.
    pub sqrt_price: u128,
    pub tick_current: i32,
    /// Bit flags; zero is a pool with everything open.
    pub status: u8,
    /// `None` for a value this module does not know.
    pub fee_on: Option<FeeOn>,
    /// Which tick arrays are initialized, for the 1,024 arrays around tick
    /// zero: bit `k` of word `w` is the array of index `64·w + k − 512`.
    pub tick_array_bitmap: [u64; 16],
    /// No swap until the chain's clock is past it.
    pub open_time: u64,
    /// `None` on a pool without a dynamic fee, and on a pool of the
    /// [`FeeLayout::Own`] layout, which has none.
    pub dynamic_fee: Option<DynamicFee>,
    /// The pool's own trade fee, in millionths: zero where the config's
    /// is the pool's, which it always is in the [`FeeLayout::Config`]
    /// layout.
    pub fee_rate: u32,
    /// The decay fee is on ([`FeeLayout::Own`]). Such a pool is not
    /// quoted.
    pub decay_fee: bool,
    /// The dynamic fee is on ([`FeeLayout::Own`], bit 4 of byte 1,096).
    /// The program's `swap_v2` refuses such a pool
    /// (`SwapDynamicFeeEnabled`, 6048): it trades only through an
    /// instruction this module does not price. Not quoted.
    pub dynamic_fee_on: bool,
}

/// **Where a pool's account says how it charges its trade fee**: a
/// program built from this one's source may lay it out its own way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeeLayout {
    /// The config's rate, taken from the side byte 390 names (the input,
    /// token 0 or token 1), and the dynamic fee in the eighty bytes at
    /// 1,096.
    Config,
    /// Taken from the input, byte 390 padding: at the pool's own rate
    /// (byte 393) where it sets one, otherwise the config's. Byte 1,096
    /// holds flags: bit 0 a decay fee, bit 3 the quote token, which
    /// `swap_v2` does not read, bit 4 a dynamic fee. A pool with either
    /// fee on is not quoted.
    Own,
    /// The config's rate, taken from the input: bytes 390 and 1,096 on are
    /// padding.
    Plain,
}

/// A pool's dynamic fee: a volatility accumulator over the groups of
/// `tick_spacing` ticks a swap crosses, whose rate adds to the config's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DynamicFee {
    /// Seconds: under it since the last update, the references stay.
    pub filter_period: u16,
    /// Seconds: past it, the volatility reference falls to zero.
    pub decay_period: u16,
    /// What of the accumulator the reference keeps between the two, in
    /// parts of 10,000.
    pub reduction_factor: u16,
    pub dynamic_fee_control: u32,
    pub max_volatility_accumulator: u32,
    pub tick_spacing_index_reference: i32,
    pub volatility_reference: u32,
    pub volatility_accumulator: u32,
    pub last_update_timestamp: u64,
}

impl DynamicFee {
    pub(crate) const LEN: usize = 80;

    /// The field's eighty bytes: `None` when all of them are zero, which is
    /// a pool without the feature.
    fn decode(b: &[u8]) -> Option<DynamicFee> {
        if b.iter().all(|byte| *byte == 0) {
            return None;
        }
        Some(DynamicFee {
            filter_period: u16_at(b, 0)?,
            decay_period: u16_at(b, 2)?,
            reduction_factor: u16_at(b, 4)?,
            dynamic_fee_control: u32_at(b, 6)?,
            max_volatility_accumulator: u32_at(b, 10)?,
            tick_spacing_index_reference: i32_at(b, 14)?,
            volatility_reference: u32_at(b, 18)?,
            volatility_accumulator: u32_at(b, 22)?,
            last_update_timestamp: u64_at(b, 26)?,
        })
    }
}

/// **One of a pool's three rewards**, as its account holds it: whether it
/// is initialized, when it opens and ends, when it was last brought up to
/// the clock, and what it emits a second (Q64.64).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reward {
    pub state: u8,
    pub open_time: u64,
    pub end_time: u64,
    pub last_update_time: u64,
    pub emissions_per_second_x64: u128,
}

impl Reward {
    /// The bytes of one reward in a pool's account.
    pub const LEN: usize = 169;

    /// Whether the program counts it at all: one initialized. Every swap
    /// that crosses a tick carries its growth over the tick.
    pub const fn is_initialized(&self) -> bool {
        self.state != 0
    }

    /// **Whether a swap may still bring it up to the clock**: initialized
    /// and not brought up to its end yet. The swap then computes what it
    /// emitted since its last update, whatever it emits a second, where
    /// the clock is past its opening; one of a later opening may be open
    /// when the swap lands.
    pub const fn may_be_brought_up(&self) -> bool {
        self.is_initialized() && self.last_update_time < self.end_time
    }
}

impl PoolState {
    /// The bytes a pool's account has.
    pub const LEN: usize = 1_544;
    /// Where it keeps the liquidity in range and `√P`, each a `u128` LE.
    pub const LIQUIDITY_AT: u16 = 237;
    pub const SQRT_PRICE_AT: u16 = 253;
    /// Where its three rewards are.
    pub const REWARDS_AT: usize = 397;

    /// **The pool's three rewards**, from its account's bytes. `None` for
    /// bytes too short to hold them.
    pub fn rewards(d: &[u8]) -> Option<[Reward; 3]> {
        let reward = |i: usize| -> Option<Reward> {
            let at = Self::REWARDS_AT + i * Reward::LEN;
            Some(Reward {
                state: *d.get(at)?,
                open_time: u64_at(d, at + 1)?,
                end_time: u64_at(d, at + 9)?,
                last_update_time: u64_at(d, at + 17)?,
                emissions_per_second_x64: u128_at(d, at + 25)?,
            })
        };
        Some([reward(0)?, reward(1)?, reward(2)?])
    }
    /// The bytes read: through the dynamic fee.
    pub const READ_LEN: usize = 1_176;
    const BITMAP_AT: usize = 904;
    pub(crate) const DYNAMIC_FEE_AT: usize = 1_096;
    /// The bit of `status` that disables swaps.
    pub const SWAP_DISABLED: u8 = 1 << 4;
    /// In the [`FeeLayout::Own`] layout, the bits of byte 1,096 that turn
    /// the decay fee and the dynamic fee on.
    pub const DECAY_FEE_ON: u8 = 1;
    pub const DYNAMIC_FEE_ON: u8 = 1 << 4;
    /// Where the account keeps its two mints: token 0's, then token 1's.
    pub const MINT_0_AT: usize = 73;
    pub const MINT_1_AT: usize = 105;

    /// The pool from its account's bytes, its fee laid out as this
    /// program lays it out ([`FeeLayout::Config`]). `None` when they are
    /// not a pool's: another discriminator, or shorter than what is read.
    pub fn decode(d: &[u8]) -> Option<PoolState> {
        Self::decode_as(d, FeeLayout::Config)
    }

    /// The pool from its account's bytes, its fee laid out as `fee` says.
    pub fn decode_as(d: &[u8], fee: FeeLayout) -> Option<PoolState> {
        if d.get(..8)? != account::POOL_STATE || d.len() < Self::READ_LEN {
            return None;
        }
        let mut tick_array_bitmap = [0u64; 16];
        for (i, word) in tick_array_bitmap.iter_mut().enumerate() {
            *word = u64_at(d, Self::BITMAP_AT + 8 * i)?;
        }
        Some(PoolState {
            amm_config: key_at(d, 9)?,
            token_mint_0: key_at(d, Self::MINT_0_AT)?,
            token_mint_1: key_at(d, Self::MINT_1_AT)?,
            token_vault_0: key_at(d, 137)?,
            token_vault_1: key_at(d, 169)?,
            observation_key: key_at(d, 201)?,
            mint_decimals_0: *d.get(233)?,
            mint_decimals_1: *d.get(234)?,
            tick_spacing: u16_at(d, 235)?,
            liquidity: u128_at(d, 237)?,
            sqrt_price: u128_at(d, 253)?,
            tick_current: i32_at(d, 269)?,
            status: *d.get(389)?,
            fee_on: match (fee, *d.get(390)?) {
                (FeeLayout::Own | FeeLayout::Plain, _) | (FeeLayout::Config, 0) => {
                    Some(FeeOn::Input)
                }
                (FeeLayout::Config, 1) => Some(FeeOn::Token0),
                (FeeLayout::Config, 2) => Some(FeeOn::Token1),
                (FeeLayout::Config, _) => None,
            },
            tick_array_bitmap,
            open_time: u64_at(d, 1_080)?,
            dynamic_fee: match fee {
                FeeLayout::Config => DynamicFee::decode(
                    d.get(Self::DYNAMIC_FEE_AT..Self::DYNAMIC_FEE_AT + DynamicFee::LEN)?,
                ),
                FeeLayout::Own | FeeLayout::Plain => None,
            },
            fee_rate: match fee {
                FeeLayout::Config | FeeLayout::Plain => 0,
                FeeLayout::Own => u32_at(d, 393)?,
            },
            decay_fee: fee == FeeLayout::Own
                && d.get(Self::DYNAMIC_FEE_AT)
                    .is_some_and(|b| b & Self::DECAY_FEE_ON != 0),
            dynamic_fee_on: fee == FeeLayout::Own
                && d.get(Self::DYNAMIC_FEE_AT)
                    .is_some_and(|b| b & Self::DYNAMIC_FEE_ON != 0),
        })
    }

    /// The ticks one tick array of this pool spans. Zero on a pool without
    /// a tick spacing, which is not one.
    pub fn array_span(&self) -> i32 {
        TICKS_PER_ARRAY * i32::from(self.tick_spacing)
    }

    /// `true` when the array of the current tick is outside the 1,024
    /// arrays the pool's own bitmap covers: its bit, and every array
    /// further out, is in the bitmap extension. `false` on a pool without
    /// a tick spacing.
    pub fn priced_past_its_own_bitmap(&self) -> bool {
        let span = self.array_span();
        span != 0 && !(-OWN_REACH..OWN_REACH).contains(&self.tick_current.div_euclid(span))
    }
}

/// The fee config a pool names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AmmConfig {
    /// What a swap is charged, in millionths of what it trades.
    pub trade_fee_rate: u32,
    pub tick_spacing: u16,
}

impl AmmConfig {
    /// `None` when the bytes are not an `AmmConfig` that reaches its tick
    /// spacing.
    pub fn decode(d: &[u8]) -> Option<AmmConfig> {
        if d.get(..8)? != account::AMM_CONFIG {
            return None;
        }
        Some(AmmConfig {
            trade_fee_rate: u32_at(d, 47)?,
            tick_spacing: u16_at(d, 51)?,
        })
    }
}

/// One tick of a tick array.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tick {
    pub tick: i32,
    /// What the liquidity in range changes by when the price crosses the
    /// tick upward.
    pub liquidity_net: i128,
    pub liquidity_gross: u128,
    /// The limit orders still to fill at this tick, in the token they
    /// deliver: the orders placed and what is left of the ones partly
    /// filled. `None` where the two do not fit a u64 together.
    pub unfilled_orders: Option<u64>,
}

impl Tick {
    /// A tick a swap stops at: liquidity on it, or orders.
    pub fn is_initialized(&self) -> bool {
        self.liquidity_gross != 0 || self.unfilled_orders != Some(0)
    }
}

/// **A tick array, read in place.**
///
/// ```text
/// discriminator 8 | pool 32 | first tick i32 | 60 ticks of 168 bytes each
/// ```
///
/// A program built from this one's source may also keep an array in a
/// dynamic layout, under a discriminator of its own: a header that names
/// the place of each tick it has allocated, then those ticks alone
/// ([`TickArray::decode_as`]).
#[derive(Debug, Clone, Copy)]
pub struct TickArray<'a> {
    data: &'a [u8],
    pub pool: Address,
    pub start_tick: i32,
    /// The ticks sit in an index after the header, not sixty in a row.
    dynamic: bool,
}

impl<'a> TickArray<'a> {
    const TICKS_AT: usize = 44;
    const TICK_LEN: usize = 168;
    /// The bytes read: the header and the sixty ticks.
    pub const READ_LEN: usize = Self::TICKS_AT + Self::TICK_LEN * TICKS_PER_ARRAY as usize;

    /// The header of a dynamic tick array, then one tick of
    /// [`TickArray::TICK_LEN`] for each tick it has allocated.
    const DYN_HEADER: usize = 216;
    const DYN_INDEX_AT: usize = 48;

    /// `None` when the bytes are not a tick array that holds its sixty
    /// ticks.
    pub fn decode(data: &'a [u8]) -> Option<TickArray<'a>> {
        Self::decode_as(data, None)
    }

    /// `None` when the bytes are not a tick array. A fixed array holds its
    /// sixty ticks in a row. A dynamic one, where the program has them
    /// under the discriminator `dynamic`, holds a header and only the
    /// ticks it has allocated, named by the index in the header.
    pub fn decode_as(data: &'a [u8], dynamic: Option<[u8; 8]>) -> Option<TickArray<'a>> {
        let disc = data.get(..8)?;
        let dynamic = if disc == account::TICK_ARRAY_STATE {
            if data.len() < Self::READ_LEN {
                return None;
            }
            false
        } else if dynamic.is_some_and(|dynamic| disc == dynamic) {
            let alloc = *data.get(108)? as usize;
            if data.len() < Self::DYN_HEADER + alloc * Self::TICK_LEN {
                return None;
            }
            true
        } else {
            return None;
        };
        Some(TickArray {
            data,
            pool: key_at(data, 8)?,
            start_tick: i32_at(data, 40)?,
            dynamic,
        })
    }

    /// Whether the array is in the dynamic layout.
    pub(crate) fn is_dynamic(&self) -> bool {
        self.dynamic
    }

    /// The tick at position `i`, from the lowest. `None` past the sixtieth.
    /// A dynamic array that has not allocated the position is an
    /// uninitialized tick.
    pub fn tick(&self, i: usize) -> Option<Tick> {
        if i >= TICKS_PER_ARRAY as usize {
            return None;
        }
        let at = if self.dynamic {
            let slot = *self.data.get(Self::DYN_INDEX_AT + i)?;
            if slot == 0 {
                return Some(Tick {
                    tick: 0,
                    liquidity_net: 0,
                    liquidity_gross: 0,
                    unfilled_orders: Some(0),
                });
            }
            Self::DYN_HEADER + (slot as usize - 1) * Self::TICK_LEN
        } else {
            Self::TICKS_AT + i * Self::TICK_LEN
        };
        Some(Tick {
            tick: i32_at(self.data, at)?,
            liquidity_net: i128_at(self.data, at + 4)?,
            liquidity_gross: u128_at(self.data, at + 20)?,
            unfilled_orders: u64_at(self.data, at + 124)?.checked_add(u64_at(self.data, at + 132)?),
        })
    }
}

/// The pool an account names right after its discriminator: a tick array's
/// and a bitmap extension's.
pub fn pool_of(data: &[u8]) -> Option<Address> {
    key_at(data, 8)
}

// --- which arrays are initialized -----------------------------------------------

/// The bitmap extension of a pool: the arrays past the 1,024 the pool's own
/// bitmap covers.
///
/// ```text
/// discriminator 8 | pool 32 | 14 groups of 512 bits upward | 14 downward
/// ```
#[derive(Debug, Clone, Copy)]
pub struct BitmapExtension<'a>(&'a [u8]);

impl<'a> BitmapExtension<'a> {
    const BITMAP_AT: usize = 40;
    const GROUPS: i32 = 14;
    const GROUP: i32 = 512;
    const NEGATIVE_AT: usize = Self::BITMAP_AT + (Self::GROUPS as usize) * 64;
    /// The bytes of the account.
    pub const LEN: usize = Self::NEGATIVE_AT + (Self::GROUPS as usize) * 64;

    /// `None` when the bytes are not a bitmap extension's: another
    /// discriminator, or another length. The program makes an extension
    /// of exactly [`BitmapExtension::LEN`] bytes, and takes an account of
    /// any other length at the extension's address for no extension: a
    /// longer one is not read as one here either.
    pub fn decode(data: &'a [u8]) -> Option<BitmapExtension<'a>> {
        if data.get(..8)? != account::TICK_ARRAY_BITMAP_EXTENSION || data.len() != Self::LEN {
            return None;
        }
        Some(BitmapExtension(data))
    }

    /// The pool the extension is of.
    pub fn pool(&self) -> Option<Address> {
        pool_of(self.0)
    }
}

/// What a caller holds of a pool's bitmap extension.
#[derive(Debug, Clone, Copy)]
pub enum Extension<'a> {
    /// The account.
    Held(BitmapExtension<'a>),
    /// The pool has none: no array past its own bitmap.
    None,
    /// Not held: what is past the pool's own bitmap is not known.
    NotHeld,
}

/// The furthest array index the pool's own bitmap covers, on each side.
const OWN_REACH: i32 = 512;

/// The 64-bit word that holds the bit of array `index`, and the index its
/// bit 0 stands for: bit `k` is index `low + k`, in every region.
///
/// Downward, group `g` of the extension covers the indices from
/// `−512·(g + 2)`, at its bit 0, to `−512·(g + 1) − 1`, at its bit 511:
/// inside a group the index rises with the bit, as everywhere else, and
/// it is the groups that go outward.
fn word_at(bitmap: &[u64; 16], extension: Option<&BitmapExtension<'_>>, index: i32) -> Word {
    if (-OWN_REACH..OWN_REACH).contains(&index) {
        let w = ((index + OWN_REACH) / 64) as usize;
        return Word::At(bitmap[w], w as i32 * 64 - OWN_REACH);
    }
    let Some(ext) = extension else {
        return Word::Beyond;
    };
    let positive = index >= OWN_REACH;
    let offset = if positive {
        index - OWN_REACH
    } else {
        -index - OWN_REACH - 1
    };
    if !(0..BitmapExtension::GROUPS * BitmapExtension::GROUP).contains(&offset) {
        return Word::Beyond;
    }
    let (at, low) = if positive {
        let w = offset / 64;
        (
            BitmapExtension::BITMAP_AT + w as usize * 8,
            OWN_REACH + w * 64,
        )
    } else {
        let group = offset / BitmapExtension::GROUP;
        let bit_in_group = (BitmapExtension::GROUP - 1) - offset % BitmapExtension::GROUP;
        let w = group * (BitmapExtension::GROUP / 64) + bit_in_group / 64;
        (
            BitmapExtension::NEGATIVE_AT + w as usize * 8,
            -BitmapExtension::GROUP * group - 2 * OWN_REACH + (bit_in_group / 64) * 64,
        )
    };
    match u64_at(ext.0, at) {
        Some(word) => Word::At(word, low),
        // `decode` checked the length: every word is there.
        None => Word::Beyond,
    }
}

enum Word {
    /// The word, and the index of its bit 0.
    At(u64, i32),
    /// Outside what the bitmaps held cover.
    Beyond,
}

/// One answer of an [`ArrayScan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scanned {
    /// The index of the next initialized array.
    Array(i32),
    /// The scan reached the end of the pool's own bitmap and the caller
    /// does not hold the extension: there may be more arrays, and which is
    /// not known.
    ExtensionNotHeld,
}

/// **The initialized tick arrays of a pool, in a swap's order**: their
/// indices from the array of the current tick (included) in the swap's
/// direction, reading one bitmap word a turn and skipping the empty ones
/// whole. A leg names the arrays it yields and a quote walks the same ones.
#[derive(Debug, Clone)]
pub struct ArrayScan<'a> {
    bitmap: &'a [u64; 16],
    extension: Extension<'a>,
    index: i32,
    /// `+1` upward, `−1` downward.
    step: i32,
    done: bool,
}

impl<'a> ArrayScan<'a> {
    /// The scan of a swap on `pool` that gives token 0 (`zero_for_one`: the
    /// price and the tick fall) or token 1. `None` on a pool without a tick
    /// spacing.
    ///
    /// A pool priced past its own bitmap has an extension, and the array
    /// its price is in is the extension's: with [`Extension::None`] there
    /// the scan finds nothing, and whoever holds the pool says it is not
    /// one of the program's ([`PoolState::priced_past_its_own_bitmap`]).
    pub fn of(
        pool: &'a PoolState,
        zero_for_one: bool,
        extension: Extension<'a>,
    ) -> Option<ArrayScan<'a>> {
        let span = pool.array_span();
        if span == 0 {
            return None;
        }
        Some(ArrayScan::from(
            &pool.tick_array_bitmap,
            extension,
            pool.tick_current.div_euclid(span),
            if zero_for_one { -1 } else { 1 },
        ))
    }

    fn from(
        bitmap: &'a [u64; 16],
        extension: Extension<'a>,
        from: i32,
        step: i32,
    ) -> ArrayScan<'a> {
        ArrayScan {
            bitmap,
            extension,
            index: from,
            step,
            done: false,
        }
    }

    /// The scan leaves what is held where the extension would say more.
    fn ends(&mut self) -> Option<Scanned> {
        self.done = true;
        matches!(self.extension, Extension::NotHeld).then_some(Scanned::ExtensionNotHeld)
    }
}

impl Iterator for ArrayScan<'_> {
    type Item = Scanned;

    fn next(&mut self) -> Option<Scanned> {
        if self.done {
            return None;
        }
        let step = self.step;
        let held = match &self.extension {
            Extension::Held(ext) => Some(ext),
            Extension::None | Extension::NotHeld => None,
        };
        // Word by word through what the bitmaps held cover: the pool's own
        // 512 arrays on each side, and with the extension its fourteen
        // groups past them. A scan that starts or comes outside them ends:
        // what lies there is the extension's to say, and where the
        // extension is not held the scan says so.
        loop {
            let index = self.index;
            let (word, low) = match word_at(self.bitmap, held, index) {
                Word::At(word, low) => (word, low),
                Word::Beyond => return self.ends(),
            };
            let k = (index - low) as u32;
            let found = if step > 0 {
                let rest = word >> k;
                if rest == 0 {
                    self.index = low + 64;
                    continue;
                }
                index + rest.trailing_zeros() as i32
            } else {
                let rest = word << (63 - k);
                if rest == 0 {
                    self.index = low - 1;
                    continue;
                }
                index - rest.leading_zeros() as i32
            };
            self.index = found + step;
            return Some(Scanned::Array(found));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool_bytes() -> Vec<u8> {
        let mut d = vec![0u8; PoolState::LEN];
        d[..8].copy_from_slice(&account::POOL_STATE);
        d
    }

    fn extension_bytes() -> Vec<u8> {
        let mut d = vec![0u8; BitmapExtension::LEN];
        d[..8].copy_from_slice(&account::TICK_ARRAY_BITMAP_EXTENSION);
        d
    }

    /// Sets the bit of array `index` the way the program lays the bitmaps
    /// out: the pool's own for the 1,024 arrays around zero, the extension
    /// past them, the downward half with its bits in falling order.
    fn set(bitmap: &mut [u64; 16], ext: &mut [u8], index: i32) {
        if (-512..512).contains(&index) {
            let bit = (index + 512) as usize;
            bitmap[bit / 64] |= 1 << (bit % 64);
            return;
        }
        let (base, offset) = if index >= 512 {
            (BitmapExtension::BITMAP_AT, (index - 512) as usize)
        } else {
            (BitmapExtension::NEGATIVE_AT, (-index - 513) as usize)
        };
        let (group, in_group) = (offset / 512, offset % 512);
        let bit = if index >= 512 {
            in_group
        } else {
            511 - in_group
        };
        let at = base + group * 64 + (bit / 64) * 8;
        let mut word = u64::from_le_bytes(ext[at..at + 8].try_into().unwrap());
        word |= 1 << (bit % 64);
        ext[at..at + 8].copy_from_slice(&word.to_le_bytes());
    }

    fn arrays(scan: ArrayScan<'_>) -> Vec<Scanned> {
        scan.collect()
    }

    fn indices(found: &[Scanned]) -> Vec<i32> {
        found
            .iter()
            .map(|s| match s {
                Scanned::Array(i) => *i,
                Scanned::ExtensionNotHeld => panic!("the extension was held"),
            })
            .collect()
    }

    #[test]
    fn a_pool_reads_field_by_field_and_only_under_its_discriminator() {
        let mut d = pool_bytes();
        d[9..41].copy_from_slice(&[3; 32]);
        d[73..105].copy_from_slice(&[4; 32]);
        d[105..137].copy_from_slice(&[5; 32]);
        d[137..169].copy_from_slice(&[6; 32]);
        d[169..201].copy_from_slice(&[7; 32]);
        d[201..233].copy_from_slice(&[8; 32]);
        d[233] = 9;
        d[234] = 6;
        d[235..237].copy_from_slice(&60u16.to_le_bytes());
        d[237..253].copy_from_slice(&0x0102_0304_0506_0708_090a_0b0c_0d0e_0f10u128.to_le_bytes());
        d[253..269].copy_from_slice(&(1u128 << 64).to_le_bytes());
        d[269..273].copy_from_slice(&(-21_018i32).to_le_bytes());
        d[389] = PoolState::SWAP_DISABLED;
        d[390] = 2;
        d[904..912].copy_from_slice(&1u64.to_le_bytes());
        d[1_024..1_032].copy_from_slice(&(1u64 << 63).to_le_bytes());
        d[1_080..1_088].copy_from_slice(&1_790_000_000u64.to_le_bytes());
        let p = PoolState::decode(&d).unwrap();
        let key = |n: u8| Address::new_from_array([n; 32]);
        assert_eq!(p.amm_config, key(3));
        assert_eq!((p.token_mint_0, p.token_mint_1), (key(4), key(5)));
        assert_eq!((p.token_vault_0, p.token_vault_1), (key(6), key(7)));
        assert_eq!(p.observation_key, key(8));
        assert_eq!((p.mint_decimals_0, p.mint_decimals_1), (9, 6));
        assert_eq!(p.tick_spacing, 60);
        assert_eq!(p.liquidity, 0x0102_0304_0506_0708_090a_0b0c_0d0e_0f10);
        assert_eq!(p.sqrt_price, 1 << 64);
        assert_eq!(p.tick_current, -21_018);
        assert_eq!(p.status, PoolState::SWAP_DISABLED);
        assert_eq!(p.fee_on, Some(FeeOn::Token1));
        assert_eq!(p.tick_array_bitmap[0], 1);
        assert_eq!(p.tick_array_bitmap[15], 1 << 63);
        assert_eq!(p.open_time, 1_790_000_000);
        assert_eq!(p.dynamic_fee, None);
        assert_eq!(p.array_span(), 3_600);

        // What is read ends at the dynamic fee: an account cut there still
        // reads, one byte shorter does not.
        assert!(PoolState::decode(&d[..PoolState::READ_LEN]).is_some());
        assert_eq!(PoolState::decode(&d[..PoolState::READ_LEN - 1]), None);
        // Another discriminator is another account.
        let mut other = d.clone();
        other[..8].copy_from_slice(&account::AMM_CONFIG);
        assert_eq!(PoolState::decode(&other), None);
        assert_eq!(PoolState::decode(&[]), None);
        // What is read ends with the dynamic fee, at byte 1,176: an account
        // cut there reads, one byte shorter does not.
        assert_eq!(PoolState::READ_LEN, 1_176);
        assert_eq!(PoolState::decode(&d[..1_176]), PoolState::decode(&d));
        assert_eq!(PoolState::decode(&d[..1_175]), None);
        // A fee mode nobody has seen is not taken for one of the three.
        for (byte, mode) in [
            (0, Some(FeeOn::Input)),
            (1, Some(FeeOn::Token0)),
            (2, Some(FeeOn::Token1)),
            (3, None),
            (255, None),
        ] {
            d[390] = byte;
            assert_eq!(PoolState::decode(&d).unwrap().fee_on, mode, "{byte}");
        }
    }

    #[test]
    fn the_fee_side_follows_the_token_or_the_input() {
        assert!(FeeOn::Input.input(true) && FeeOn::Input.input(false));
        assert!(FeeOn::Token0.input(true) && !FeeOn::Token0.input(false));
        assert!(!FeeOn::Token1.input(true) && FeeOn::Token1.input(false));
    }

    #[test]
    fn a_dynamic_fee_is_there_unless_its_bytes_are_all_zero() {
        let mut d = pool_bytes();
        assert_eq!(PoolState::decode(&d).unwrap().dynamic_fee, None);
        let at = 1_096;
        d[at..at + 2].copy_from_slice(&180u16.to_le_bytes());
        d[at + 2..at + 4].copy_from_slice(&3_600u16.to_le_bytes());
        d[at + 4..at + 6].copy_from_slice(&7_000u16.to_le_bytes());
        d[at + 6..at + 10].copy_from_slice(&25_000u32.to_le_bytes());
        d[at + 10..at + 14].copy_from_slice(&80_000u32.to_le_bytes());
        d[at + 14..at + 18].copy_from_slice(&(-351i32).to_le_bytes());
        d[at + 18..at + 22].copy_from_slice(&10_000u32.to_le_bytes());
        d[at + 22..at + 26].copy_from_slice(&30_000u32.to_le_bytes());
        d[at + 26..at + 34].copy_from_slice(&1_789_607_509u64.to_le_bytes());
        assert_eq!(
            PoolState::decode(&d).unwrap().dynamic_fee,
            Some(DynamicFee {
                filter_period: 180,
                decay_period: 3_600,
                reduction_factor: 7_000,
                dynamic_fee_control: 25_000,
                max_volatility_accumulator: 80_000,
                tick_spacing_index_reference: -351,
                volatility_reference: 10_000,
                volatility_accumulator: 30_000,
                last_update_timestamp: 1_789_607_509,
            })
        );
        // One byte anywhere in the eighty is a feature that is on.
        let mut last = pool_bytes();
        last[at + 79] = 1;
        assert!(PoolState::decode(&last).unwrap().dynamic_fee.is_some());
    }

    /// **The [`FeeLayout::Own`] layout**: the fee is on the input
    /// whatever byte 390 holds, the pool's own rate at byte 393 is read,
    /// and byte 1,096 is flags, not a dynamic fee.
    #[test]
    fn the_own_layout_takes_the_fee_from_the_input_at_the_pools_rate() {
        let mut d = pool_bytes();
        for byte in [0u8, 1, 2, 3, 255] {
            d[390] = byte;
            let p = PoolState::decode_as(&d, FeeLayout::Own).unwrap();
            assert_eq!(p.fee_on, Some(FeeOn::Input), "{byte}");
            assert_eq!(
                (p.fee_rate, p.decay_fee, p.dynamic_fee_on),
                (0, false, false)
            );
        }
        d[393..397].copy_from_slice(&1_500u32.to_le_bytes());
        d[1_096] = 1;
        let p = PoolState::decode_as(&d, FeeLayout::Own).unwrap();
        assert_eq!(p.fee_rate, 1_500);
        assert!(p.decay_fee);
        assert_eq!(p.dynamic_fee, None);
        // The same bytes in this program's layout: no own rate, no flags.
        let p = PoolState::decode(&d).unwrap();
        assert_eq!(
            (p.fee_rate, p.decay_fee, p.dynamic_fee_on),
            (0, false, false)
        );
        assert!(p.dynamic_fee.is_some());
    }

    #[test]
    fn a_decay_fee_is_the_flag_and_not_a_volatility_fee() {
        let mut d = pool_bytes();
        let own = |d: &[u8]| PoolState::decode_as(d, FeeLayout::Own).unwrap();
        assert!(!own(&d).decay_fee);
        assert_eq!(own(&d).dynamic_fee, None);
        d[1_096] = 1;
        assert!(own(&d).decay_fee);
        assert_eq!(own(&d).dynamic_fee, None);
        // Bit 3 names the quote token and bit 4 turns on the dynamic fee.
        // Neither is the decay fee; bit 4 alone is the dynamic fee's.
        for flag in [8u8, 16, 24] {
            d[1_096] = flag;
            let p = own(&d);
            assert!(!p.decay_fee, "{flag}");
            assert_eq!(p.dynamic_fee_on, flag & 16 != 0, "{flag}");
            assert_eq!(p.dynamic_fee, None);
        }
        d[1_096] = 1;
        d[1_097] = 9;
        assert!(own(&d).decay_fee);
        assert_eq!(own(&d).dynamic_fee, None);
    }

    #[test]
    fn a_config_reads_its_rate_and_its_spacing() {
        let mut d = vec![0u8; 117];
        d[..8].copy_from_slice(&account::AMM_CONFIG);
        d[47..51].copy_from_slice(&2_500u32.to_le_bytes());
        d[51..53].copy_from_slice(&10u16.to_le_bytes());
        assert_eq!(
            AmmConfig::decode(&d),
            Some(AmmConfig {
                trade_fee_rate: 2_500,
                tick_spacing: 10
            })
        );
        assert!(AmmConfig::decode(&d[..53]).is_some());
        assert_eq!(AmmConfig::decode(&d[..52]), None);
        d[..8].copy_from_slice(&account::POOL_STATE);
        assert_eq!(AmmConfig::decode(&d), None);
    }

    #[test]
    fn a_tick_array_reads_its_ticks_in_place() {
        let mut d = vec![0u8; 10_240];
        d[..8].copy_from_slice(&account::TICK_ARRAY_STATE);
        d[8..40].copy_from_slice(&[9; 32]);
        d[40..44].copy_from_slice(&(-3_600i32).to_le_bytes());
        // The third tick and the last.
        for (i, tick, net, gross, placed, left) in [
            (2usize, -3_480i32, -7i128, 7u128, 5u64, 4u64),
            (59, -60, 1 << 100, 1 << 100, 0, 0),
        ] {
            let at = 44 + i * 168;
            d[at..at + 4].copy_from_slice(&tick.to_le_bytes());
            d[at + 4..at + 20].copy_from_slice(&net.to_le_bytes());
            d[at + 20..at + 36].copy_from_slice(&gross.to_le_bytes());
            d[at + 124..at + 132].copy_from_slice(&placed.to_le_bytes());
            d[at + 132..at + 140].copy_from_slice(&left.to_le_bytes());
        }
        let a = TickArray::decode(&d).unwrap();
        assert_eq!(a.pool, Address::new_from_array([9; 32]));
        assert_eq!(pool_of(&d), Some(a.pool));
        assert_eq!(a.start_tick, -3_600);
        assert_eq!(
            a.tick(2),
            Some(Tick {
                tick: -3_480,
                liquidity_net: -7,
                liquidity_gross: 7,
                unfilled_orders: Some(9),
            })
        );
        assert_eq!(a.tick(59).unwrap().liquidity_net, 1 << 100);
        assert!(a.tick(2).unwrap().is_initialized());
        assert!(!a.tick(0).unwrap().is_initialized());
        assert_eq!(a.tick(60), None);

        // A tick of orders alone is one a swap stops at, and orders past a
        // u64 are not a number.
        let at = 44;
        d[at + 124..at + 132].copy_from_slice(&42u64.to_le_bytes());
        let orders_only = TickArray::decode(&d).unwrap().tick(0).unwrap();
        assert_eq!(orders_only.liquidity_gross, 0);
        assert!(orders_only.is_initialized());
        d[at + 124..at + 132].copy_from_slice(&u64::MAX.to_le_bytes());
        d[at + 132..at + 140].copy_from_slice(&1u64.to_le_bytes());
        assert_eq!(
            TickArray::decode(&d)
                .unwrap()
                .tick(0)
                .unwrap()
                .unfilled_orders,
            None
        );

        // Sixty ticks and no more, whatever follows them in the bytes.
        d.resize(10_400, 0);
        let array = TickArray::decode(&d).unwrap();
        assert!(array.tick(59).is_some());
        assert_eq!(array.tick(60), None);
        // The sixty ticks must be there, under the array's discriminator.
        assert!(TickArray::decode(&d[..TickArray::READ_LEN]).is_some());
        assert!(TickArray::decode(&d[..TickArray::READ_LEN - 1]).is_none());
        d[..8].copy_from_slice(&account::POOL_STATE);
        assert!(TickArray::decode(&d).is_none());
    }

    /// A dynamic tick array names its allocated ticks in the header and
    /// stores only those. A position it has not allocated is uninitialized.
    /// Only a program that has the layout reads it.
    #[test]
    fn a_dynamic_tick_array_is_read_as_its_ticks() {
        // `sha256("account:DynTickArrayState")`.
        const DYNAMIC: [u8; 8] = [106, 139, 152, 36, 117, 153, 184, 56];
        let mut d = vec![0u8; 216 + 168];
        d[..8].copy_from_slice(&DYNAMIC);
        d[8..40].copy_from_slice(&[9; 32]);
        d[40..44].copy_from_slice(&(-120i32).to_le_bytes());
        d[48 + 3] = 1;
        d[108] = 1;
        d[216..220].copy_from_slice(&(-60i32).to_le_bytes());
        d[216 + 20..216 + 36].copy_from_slice(&5u128.to_le_bytes());
        assert!(TickArray::decode(&d).is_none());
        let a = TickArray::decode_as(&d, Some(DYNAMIC)).unwrap();
        assert!(a.is_dynamic());
        assert_eq!(a.pool, Address::new_from_array([9; 32]));
        assert_eq!(a.start_tick, -120);
        assert_eq!(
            a.tick(3),
            Some(Tick {
                tick: -60,
                liquidity_net: 0,
                liquidity_gross: 5,
                unfilled_orders: Some(0),
            })
        );
        assert!(a.tick(3).unwrap().is_initialized());
        assert!(!a.tick(0).unwrap().is_initialized());
        assert_eq!(a.tick(60), None);
        // One fewer byte than the allocated tick is not the array.
        assert!(TickArray::decode_as(&d[..d.len() - 1], Some(DYNAMIC)).is_none());
    }

    /// The arrays of a pool whose liquidity lies on both sides of its own
    /// bitmap's ends, found in a swap's order in both directions.
    #[test]
    fn the_scan_crosses_from_the_pools_bitmap_into_the_extension() {
        let mut bitmap = [0u64; 16];
        let mut ext = extension_bytes();
        let all = [
            -7_680, -7_000, -1_025, -1_024, -513, -512, -300, -1, 0, 5, 63, 64, 511, 512, 1_023,
            1_024, 7_679,
        ];
        for index in all {
            set(&mut bitmap, &mut ext, index);
        }
        let held = Extension::Held(BitmapExtension::decode(&ext).unwrap());
        // Upward from the lowest index the bitmaps cover: all of them.
        assert_eq!(
            indices(&arrays(ArrayScan::from(&bitmap, held, -7_680, 1))),
            all
        );
        // Downward from the highest: all of them, the other way.
        let mut down = all.to_vec();
        down.reverse();
        assert_eq!(
            indices(&arrays(ArrayScan::from(&bitmap, held, 7_679, -1))),
            down
        );
        // From the middle, the array of the start is included.
        assert_eq!(
            indices(&arrays(ArrayScan::from(&bitmap, held, 5, 1)))[..3],
            [5, 63, 64]
        );
        assert_eq!(
            indices(&arrays(ArrayScan::from(&bitmap, held, 4, -1)))[..3],
            [0, -1, -300]
        );
        // Nothing is past the fourteen groups, and a scan from past them
        // finds nothing either way: no tick of the scale is that far.
        for from in [7_680, 9_999, -7_681, -9_999] {
            for step in [1, -1] {
                assert!(
                    arrays(ArrayScan::from(&bitmap, held, from, step)).is_empty(),
                    "{from} {step}"
                );
            }
        }
    }

    /// Without the extension: a pool that has none ends at its own bitmap;
    /// a caller that does not hold it is told so, after the arrays the
    /// pool's own bitmap names.
    #[test]
    fn the_scan_says_when_the_extension_would_say_more() {
        let mut bitmap = [0u64; 16];
        let mut ext = extension_bytes();
        for index in [-600, -512, 3, 511, 600] {
            set(&mut bitmap, &mut ext, index);
        }
        let up = |extension| arrays(ArrayScan::from(&bitmap, extension, 0, 1));
        let down = |extension| arrays(ArrayScan::from(&bitmap, extension, 0, -1));
        assert_eq!(
            up(Extension::None),
            vec![Scanned::Array(3), Scanned::Array(511)]
        );
        assert_eq!(down(Extension::None), vec![Scanned::Array(-512)]);
        assert_eq!(
            up(Extension::NotHeld),
            vec![
                Scanned::Array(3),
                Scanned::Array(511),
                Scanned::ExtensionNotHeld
            ]
        );
        assert_eq!(
            down(Extension::NotHeld),
            vec![Scanned::Array(-512), Scanned::ExtensionNotHeld]
        );
        // A pool whose price is already past its own bitmap. Not holding
        // the extension, nothing is known that way or back: the arrays
        // between are the extension's.
        for from in [512, 550, 7_679, 7_680, 9_000] {
            for step in [1, -1] {
                assert_eq!(
                    arrays(ArrayScan::from(&bitmap, Extension::NotHeld, from, step)),
                    vec![Scanned::ExtensionNotHeld],
                    "{from} {step}"
                );
                assert_eq!(
                    arrays(ArrayScan::from(
                        &bitmap,
                        Extension::NotHeld,
                        -from - 1,
                        step
                    )),
                    vec![Scanned::ExtensionNotHeld],
                    "-{from} - 1 {step}"
                );
            }
        }
        // A pool that has none, from past its own bitmap: nothing, either
        // way. The array a price is in out there has its bit in the
        // extension, and such a pool has one.
        for from in [512, 550, 9_000, -513, -551, -9_001] {
            for step in [1, -1] {
                assert!(
                    arrays(ArrayScan::from(&bitmap, Extension::None, from, step)).is_empty(),
                    "{from} {step}"
                );
            }
        }
        let held = Extension::Held(BitmapExtension::decode(&ext).unwrap());
        assert_eq!(
            arrays(ArrayScan::from(&bitmap, held, 550, 1)),
            vec![Scanned::Array(600)]
        );
        assert_eq!(
            arrays(ArrayScan::from(&bitmap, held, 550, -1)),
            vec![
                Scanned::Array(511),
                Scanned::Array(3),
                Scanned::Array(-512),
                Scanned::Array(-600)
            ]
        );
        // The scan ends once: nothing after its last answer.
        let mut scan = ArrayScan::from(&bitmap, Extension::NotHeld, 0, 1);
        assert_eq!(scan.by_ref().count(), 3);
        assert_eq!(scan.next(), None);
    }

    /// Every index the bitmaps cover is found alone, at its own place, in
    /// both directions: the layout of the two halves and of the pool's own
    /// words is the one `set` writes.
    #[test]
    fn every_index_is_found_where_it_is_set() {
        for index in (-7_680..7_680)
            .step_by(7)
            .chain([-7_680, -513, -512, 511, 512, 7_679])
        {
            let mut bitmap = [0u64; 16];
            let mut ext = extension_bytes();
            set(&mut bitmap, &mut ext, index);
            let held = Extension::Held(BitmapExtension::decode(&ext).unwrap());
            assert_eq!(
                arrays(ArrayScan::from(&bitmap, held, -7_680, 1)),
                vec![Scanned::Array(index)],
                "{index} upward"
            );
            assert_eq!(
                arrays(ArrayScan::from(&bitmap, held, 7_679, -1)),
                vec![Scanned::Array(index)],
                "{index} downward"
            );
        }
    }

    /// The pool's own bitmap covers the 1,024 arrays around tick zero: a
    /// price in any other array is past it.
    #[test]
    fn a_price_is_past_the_pools_bitmap_from_the_array_512() {
        let at = |tick_spacing: u16, tick_current: i32| {
            let mut d = pool_bytes();
            d[235..237].copy_from_slice(&tick_spacing.to_le_bytes());
            d[269..273].copy_from_slice(&tick_current.to_le_bytes());
            PoolState::decode(&d).unwrap().priced_past_its_own_bitmap()
        };
        for (spacing, tick, past) in [
            (1, 0, false),
            (1, 30_719, false),
            (1, 30_720, true),
            (1, -30_720, false),
            (1, -30_721, true),
            (10, 307_199, false),
            (10, 307_200, true),
            (10, -307_200, false),
            (10, -307_201, true),
            (60, 443_636, false),
            (60, -443_636, false),
            (0, 443_636, false),
        ] {
            assert_eq!(at(spacing, tick), past, "{spacing} {tick}");
        }
    }

    #[test]
    fn an_extension_is_one_only_whole_and_under_its_discriminator() {
        let mut ext = extension_bytes();
        ext[8..40].copy_from_slice(&[9; 32]);
        let decoded = BitmapExtension::decode(&ext).unwrap();
        assert_eq!(decoded.pool(), Some(Address::new_from_array([9; 32])));
        assert_eq!(BitmapExtension::LEN, 1_832);
        assert_eq!(ext.len(), BitmapExtension::LEN);
        assert!(BitmapExtension::decode(&ext[..BitmapExtension::LEN - 1]).is_none());
        // A byte over is no extension either, whatever the byte.
        for byte in [0u8, 0xFF] {
            let mut longer = ext.clone();
            longer.push(byte);
            assert!(BitmapExtension::decode(&longer).is_none(), "{byte}");
        }
        assert!(BitmapExtension::decode(&[]).is_none());
        assert!(BitmapExtension::decode(&ext[..8]).is_none());
        ext[..8].copy_from_slice(&account::TICK_ARRAY_STATE);
        assert!(BitmapExtension::decode(&ext).is_none());
    }

    #[test]
    fn a_scan_starts_at_the_array_of_the_current_tick() {
        let mut d = pool_bytes();
        d[235..237].copy_from_slice(&10u16.to_le_bytes());
        d[269..273].copy_from_slice(&(-1i32).to_le_bytes());
        // Arrays −1 and 0: the bits 511 and 512 of the pool's bitmap.
        d[904 + 56..904 + 64].copy_from_slice(&(1u64 << 63).to_le_bytes());
        d[904 + 64..904 + 72].copy_from_slice(&1u64.to_le_bytes());
        let pool = PoolState::decode(&d).unwrap();
        // Tick −1 with a span of 600 is in array −1.
        assert_eq!(
            arrays(ArrayScan::of(&pool, true, Extension::None).unwrap()),
            vec![Scanned::Array(-1)]
        );
        assert_eq!(
            arrays(ArrayScan::of(&pool, false, Extension::None).unwrap()),
            vec![Scanned::Array(-1), Scanned::Array(0)]
        );
        // No spacing, no arrays.
        d[235..237].copy_from_slice(&0u16.to_le_bytes());
        let flat = PoolState::decode(&d).unwrap();
        assert!(ArrayScan::of(&flat, true, Extension::None).is_none());
    }
}
