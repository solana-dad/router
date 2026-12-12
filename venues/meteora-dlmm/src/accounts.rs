//! **The program's accounts, decoded**: a pair (`LbPair`), a bin array
//! and the bitmap extension. Each decoder takes the account's bytes as
//! the chain has them, discriminator included, never panics, and answers
//! `None` for bytes that do not read as that account: another kind,
//! another length, a value no account of the program carries.
//!
//! The offsets are the program's layout, with the eight bytes of the
//! discriminator in front.

use dad_venue::Address;

use crate::program::account;

/// The bins of one array.
pub const BINS_PER_ARRAY: i32 = 70;

/// The lowest and the highest bin of the program's scale.
pub const MIN_BIN_ID: i32 = -443_636;
pub const MAX_BIN_ID: i32 = 443_636;

/// The pair's own bitmap holds the arrays of these indices; the bitmap
/// extension holds the ones past them, to [`EXTENSION_LOWEST`] and
/// [`EXTENSION_HIGHEST`].
pub const PAIR_LOWEST: i32 = -512;
pub const PAIR_HIGHEST: i32 = 511;
pub const EXTENSION_LOWEST: i32 = -6_656;
pub const EXTENSION_HIGHEST: i32 = 6_655;

/// The kinds of pair the program makes (`PairType`): a pair that anyone
/// made, one made with a key of its creator's that opens at a point, one
/// of a launch that opens at a point, and anyone's of the second
/// generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairType {
    Permissionless,
    Permission,
    CustomizablePermissionless,
    PermissionlessV2,
}

/// What the bins of a pair are for (`FunctionType`): its limit orders are
/// filled on a pair of limit orders, never on one of liquidity mining, and
/// on one of neither while it pays no reward.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FunctionType {
    Undetermined,
    LiquidityMining,
    LimitOrder,
}

/// The token a swap's fee is taken in (`CollectFeeMode`): the input's, or
/// always token Y, so that a sale of X pays it out of its output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectFeeMode {
    Input,
    OnlyY,
}

/// What a pair's opening point is counted in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivationType {
    Slot,
    Timestamp,
}

impl ActivationType {
    /// The kind a pair's byte names: 0 a slot, 1 a time. The program reads
    /// it only where the pair's kind opens at a point, and refuses another
    /// value there.
    pub fn of(byte: u8) -> Option<ActivationType> {
        match byte {
            0 => Some(ActivationType::Slot),
            1 => Some(ActivationType::Timestamp),
            _ => None,
        }
    }
}

/// The parameters of a pair's fee, as its account holds them: the fixed
/// ones and where the volatility stood after the last swap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeeParameters {
    pub base_factor: u16,
    /// Seconds: under it since the last swap, the references stay.
    pub filter_period: u16,
    /// Seconds: past it, the volatility reference is back to zero.
    pub decay_period: u16,
    /// In basis points: what of the accumulator the reference keeps.
    pub reduction_factor: u16,
    pub variable_fee_control: u32,
    pub max_volatility_accumulator: u32,
    pub protocol_share: u16,
    pub base_fee_power_factor: u8,
    pub volatility_accumulator: u32,
    pub volatility_reference: u32,
    pub index_reference: i32,
    pub last_update_timestamp: i64,
}

/// A reward a pair pays, by its mint: the default address where there is
/// none.
pub const NO_REWARD: Address = Address::new_from_array([0; 32]);

/// A pair, as its account has it: what a quote and a leg read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LbPair {
    pub fee: FeeParameters,
    pub min_bin_id: i32,
    pub max_bin_id: i32,
    pub function_type: FunctionType,
    pub collect_fee_mode: CollectFeeMode,
    pub pair_type: PairType,
    pub active_id: i32,
    pub bin_step: u16,
    /// `false` where the pair is disabled: any status but 0, as the program
    /// reads it.
    pub enabled: bool,
    /// What the opening point is counted in, as the account holds it
    /// ([`ActivationType::of`]).
    pub activation_type: u8,
    pub token_x_mint: Address,
    pub token_y_mint: Address,
    pub reserve_x: Address,
    pub reserve_y: Address,
    /// What the pair owes the protocol of each token.
    pub protocol_fee_x: u64,
    pub protocol_fee_y: u64,
    /// The mints of its two rewards.
    pub reward_mints: [Address; 2],
    pub oracle: Address,
    /// The pair's own bitmap of the arrays with liquidity: bit `i` of the
    /// 1,024 is the array of index `i − 512`.
    pub bitmap: [u64; 16],
    pub pre_activation_swap_address: Address,
    pub activation_point: u64,
    pub pre_activation_duration: u64,
    /// Under Token-2022: `true`; under the token program: `false`.
    pub token_x_2022: bool,
    pub token_y_2022: bool,
}

/// A pair's account: 904 bytes.
pub const LB_PAIR_LEN: usize = 904;
/// Where a pair's account keeps its two mints: token X's, then token Y's.
pub const MINT_X_AT: usize = 88;
pub const MINT_Y_AT: usize = 120;
/// The version of a pair whose fields of an older layout the program has
/// reset: the only one there is.
const LB_PAIR_VERSION: u8 = 1;
/// A bin array's account: 10,136 bytes.
pub const BIN_ARRAY_LEN: usize = 10_136;
/// The version of a bin array whose bins carry limit orders.
const BIN_ARRAY_VERSION: u8 = 2;
/// The bitmap extension's account: 1,576 bytes.
pub const EXTENSION_LEN: usize = 1_576;

fn u8_at(d: &[u8], at: usize) -> Option<u8> {
    d.get(at).copied()
}

fn u16_at(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

fn i32_at(d: &[u8], at: usize) -> Option<i32> {
    Some(i32::from_le_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(d: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(d.get(at..at + 8)?.try_into().ok()?))
}

fn i64_at(d: &[u8], at: usize) -> Option<i64> {
    Some(i64::from_le_bytes(d.get(at..at + 8)?.try_into().ok()?))
}

fn u128_at(d: &[u8], at: usize) -> Option<u128> {
    Some(u128::from_le_bytes(d.get(at..at + 16)?.try_into().ok()?))
}

fn key_at(d: &[u8], at: usize) -> Option<Address> {
    Address::try_from(d.get(at..at + 32)?).ok()
}

/// A flag of the program's: 0 or 1, and nothing else.
fn flag_at(d: &[u8], at: usize) -> Option<bool> {
    match u8_at(d, at)? {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

impl LbPair {
    /// The pair, from its account's bytes: the discriminator, a length of
    /// at least a pair's, the version of today's layout, and a known value
    /// in every field that names a kind.
    pub fn decode(d: &[u8]) -> Option<LbPair> {
        if d.len() < LB_PAIR_LEN || d.get(..8)? != account::LB_PAIR {
            return None;
        }
        if u8_at(d, 882)? != LB_PAIR_VERSION {
            return None;
        }
        let function_type = match u8_at(d, 35)? {
            0 => FunctionType::Undetermined,
            1 => FunctionType::LiquidityMining,
            2 => FunctionType::LimitOrder,
            _ => return None,
        };
        let collect_fee_mode = match u8_at(d, 36)? {
            0 => CollectFeeMode::Input,
            1 => CollectFeeMode::OnlyY,
            _ => return None,
        };
        let pair_type = match u8_at(d, 75)? {
            0 => PairType::Permissionless,
            1 => PairType::Permission,
            2 => PairType::CustomizablePermissionless,
            3 => PairType::PermissionlessV2,
            _ => return None,
        };
        let mut bitmap = [0u64; 16];
        for (n, word) in bitmap.iter_mut().enumerate() {
            *word = u64_at(d, 584 + 8 * n)?;
        }
        Some(LbPair {
            fee: FeeParameters {
                base_factor: u16_at(d, 8)?,
                filter_period: u16_at(d, 10)?,
                decay_period: u16_at(d, 12)?,
                reduction_factor: u16_at(d, 14)?,
                variable_fee_control: u32_at(d, 16)?,
                max_volatility_accumulator: u32_at(d, 20)?,
                protocol_share: u16_at(d, 32)?,
                base_fee_power_factor: u8_at(d, 34)?,
                volatility_accumulator: u32_at(d, 40)?,
                volatility_reference: u32_at(d, 44)?,
                index_reference: i32_at(d, 48)?,
                last_update_timestamp: i64_at(d, 56)?,
            },
            min_bin_id: i32_at(d, 24)?,
            max_bin_id: i32_at(d, 28)?,
            function_type,
            collect_fee_mode,
            pair_type,
            active_id: i32_at(d, 76)?,
            bin_step: u16_at(d, 80)?,
            enabled: u8_at(d, 82)? == 0,
            activation_type: u8_at(d, 86)?,
            token_x_mint: key_at(d, MINT_X_AT)?,
            token_y_mint: key_at(d, MINT_Y_AT)?,
            reserve_x: key_at(d, 152)?,
            reserve_y: key_at(d, 184)?,
            protocol_fee_x: u64_at(d, 216)?,
            protocol_fee_y: u64_at(d, 224)?,
            reward_mints: [key_at(d, 264)?, key_at(d, 408)?],
            oracle: key_at(d, 552)?,
            bitmap,
            pre_activation_swap_address: key_at(d, 752)?,
            activation_point: u64_at(d, 816)?,
            pre_activation_duration: u64_at(d, 824)?,
            token_x_2022: flag_at(d, 880)?,
            token_y_2022: flag_at(d, 881)?,
        })
    }

    /// **Whether the pair trades by its own bytes**: it is enabled, and
    /// its opening point is of a kind the program knows, whatever the kind
    /// of pair. The program refuses every swap of a pair that is not, at
    /// any time, until its account is written again; the point itself is
    /// the clock's.
    pub fn trades_by_its_bytes(&self) -> bool {
        self.enabled && ActivationType::of(self.activation_type).is_some()
    }

    /// Whether the pair's kind opens it at a point: the program holds a
    /// swap to the point only there. It reads the point's kind on every
    /// pair, and refuses one it does not know on any.
    pub fn opens_at_a_point(&self) -> bool {
        matches!(
            self.pair_type,
            PairType::Permission | PairType::CustomizablePermissionless
        )
    }

    /// **Whether a swap fills the limit orders of the pair's bins**: on a
    /// pair of limit orders, and on one of neither kind while it pays no
    /// reward.
    pub fn fills_orders(&self) -> bool {
        match self.function_type {
            FunctionType::LimitOrder => true,
            FunctionType::LiquidityMining => false,
            FunctionType::Undetermined => self.reward_mints.iter().all(|m| *m == NO_REWARD),
        }
    }

    /// **The rewards a swap pays into the bins it trades in**: each the
    /// pair has a mint for, on a pair not of limit orders. The program
    /// splits what each emitted since it was last paid over the first bins
    /// a swap trades in, and pays none on a pair of limit orders.
    pub fn rewards_paid(&self) -> u32 {
        if self.function_type == FunctionType::LimitOrder {
            return 0;
        }
        self.reward_mints
            .iter()
            .filter(|mint| **mint != NO_REWARD)
            .count() as u32
    }

    /// Whether a swap that sells X (`swap_for_y`) or Y pays its fee out of
    /// its input: always, but for a sale of X on a pair that takes its
    /// fee in Y.
    pub fn fee_on_input(&self, swap_for_y: bool) -> bool {
        match self.collect_fee_mode {
            CollectFeeMode::Input => true,
            CollectFeeMode::OnlyY => !swap_for_y,
        }
    }
}

/// The index of the array that holds bin `id`: `⌊id / 70⌋`.
pub fn array_of(id: i32) -> i32 {
    id.div_euclid(BINS_PER_ARRAY)
}

/// The lowest and the highest bin of the array of index `index`. `None`
/// past an i32.
pub fn bins_of(index: i32) -> Option<(i32, i32)> {
    let lowest = index.checked_mul(BINS_PER_ARRAY)?;
    Some((lowest, lowest.checked_add(BINS_PER_ARRAY - 1)?))
}

/// One bin, as a swap reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bin {
    /// The liquidity of each token, for market making.
    pub amount_x: u64,
    pub amount_y: u64,
    /// Y per X, in 64.64 fixed point: zero until the program stores it.
    pub price: u128,
    /// The limit orders no swap has reached yet, in the token they sell.
    pub open_orders: u64,
    /// What is left of the orders a swap has started to fill.
    pub processed_orders: u64,
    /// The orders sell X (`true`) or Y: the program takes a side flag of 1
    /// for X and any other for Y.
    pub ask_side: bool,
}

/// The bytes of a bin.
const BIN_LEN: usize = 144;
/// Where the bins start in an array.
const BINS_AT: usize = 56;

impl Bin {
    /// What the bin's orders sell a swap that buys Y (`swap_for_y`) or X:
    /// `(processed, open)`, nothing where they sell the other token.
    pub fn orders_for(&self, swap_for_y: bool) -> (u64, u64) {
        if swap_for_y != self.ask_side {
            (self.processed_orders, self.open_orders)
        } else {
            (0, 0)
        }
    }
}

/// **A bin array, read in place**: its index, its pair, and its bins as
/// a swap reaches them.
#[derive(Debug, Clone, Copy)]
pub struct BinArray<'a> {
    data: &'a [u8],
    pub index: i64,
    pub pair: Address,
}

impl<'a> BinArray<'a> {
    /// The array, from its account's bytes: the discriminator, a length of
    /// at least an array's, the version whose bins carry limit orders.
    pub fn decode(data: &'a [u8]) -> Option<BinArray<'a>> {
        if data.len() < BIN_ARRAY_LEN || data.get(..8)? != account::BIN_ARRAY {
            return None;
        }
        if u8_at(data, 16)? != BIN_ARRAY_VERSION {
            return None;
        }
        Some(BinArray {
            data,
            index: i64_at(data, 8)?,
            pair: key_at(data, 24)?,
        })
    }

    /// Bin `id`, where this array holds it.
    pub fn bin(&self, id: i32) -> Option<Bin> {
        let lowest = self.index.checked_mul(i64::from(BINS_PER_ARRAY))?;
        let place = usize::try_from(i64::from(id).checked_sub(lowest)?).ok()?;
        if place >= BINS_PER_ARRAY as usize {
            return None;
        }
        let at = BINS_AT + place * BIN_LEN;
        let d = self.data;
        Some(Bin {
            amount_x: u64_at(d, at)?,
            amount_y: u64_at(d, at + 8)?,
            price: u128_at(d, at + 16)?,
            open_orders: u64_at(d, at + 112)?,
            processed_orders: u64_at(d, at + 128)?,
            ask_side: u8_at(d, at + 140)? == 1,
        })
    }
}

/// **The bitmap extension, read in place**: the bits of the arrays past
/// the pair's own bitmap, twelve groups of 512 each way.
#[derive(Debug, Clone, Copy)]
pub struct Extension<'a> {
    data: &'a [u8],
    pub pair: Address,
}

/// Where the groups of each side start.
const POSITIVE_AT: usize = 40;
const NEGATIVE_AT: usize = POSITIVE_AT + 12 * 64;

impl<'a> Extension<'a> {
    /// The extension, from its account's bytes: the discriminator and a
    /// length of at least an extension's.
    pub fn decode(data: &'a [u8]) -> Option<Extension<'a>> {
        if data.len() < EXTENSION_LEN || data.get(..8)? != account::BITMAP_EXTENSION {
            return None;
        }
        Some(Extension {
            data,
            pair: key_at(data, 8)?,
        })
    }

    /// Word `word` (0 to 7) of group `group` (0 to 11), on the side over
    /// the pair's bitmap or under it. Over it, bit `b` of word `w` of
    /// group `g` is the array `512 · (g + 1) + 64 · w + b`; under it, the
    /// array `−512 · (g + 1) − 64 · w − b − 1`.
    pub fn word(&self, over: bool, group: usize, word: usize) -> Option<u64> {
        if group >= 12 || word >= 8 {
            return None;
        }
        let side = if over { POSITIVE_AT } else { NEGATIVE_AT };
        u64_at(self.data, side + group * 64 + word * 8)
    }
}

/// **The pair an account of the program belongs to**, for a bin array and
/// a bitmap extension: the address each names. `None` for anything else.
pub fn pair_of(data: &[u8]) -> Option<Address> {
    if let Some(array) = BinArray::decode(data) {
        return Some(array.pair);
    }
    Extension::decode(data).map(|extension| extension.pair)
}

/// **Whether a token account requires a memo on what it receives**: a
/// Token-2022 account whose `MemoTransfer` extension is set. An account of
/// the token program's length has no extension. `None` for bytes that do
/// not read as a token account's extensions.
pub fn requires_memo(data: &[u8]) -> Option<bool> {
    /// A token account's length, and the byte after it that says the
    /// extensions after it are an account's.
    const BASE: usize = 165;
    const ACCOUNT_TYPE: u8 = 2;
    const MEMO_TRANSFER: u16 = 8;
    if data.len() == BASE {
        return Some(false);
    }
    if data.get(BASE) != Some(&ACCOUNT_TYPE) {
        return None;
    }
    let mut at = BASE + 1;
    // A type of zero, or fewer bytes left than a type and a length, ends
    // the extensions.
    while let (Some(kind), Some(len)) = (u16_at(data, at), u16_at(data, at + 2)) {
        if kind == 0 {
            break;
        }
        let value = data.get(at + 4..at + 4 + usize::from(len))?;
        if kind == MEMO_TRANSFER {
            return match value {
                [0] => Some(false),
                [1] => Some(true),
                _ => None,
            };
        }
        at += 4 + usize::from(len);
    }
    Some(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pair's bytes, every field of a kind at a value the program knows.
    pub(crate) fn pair_bytes() -> Vec<u8> {
        let mut d = vec![0u8; LB_PAIR_LEN];
        d[..8].copy_from_slice(&account::LB_PAIR);
        d[80..82].copy_from_slice(&10u16.to_le_bytes());
        d[882] = LB_PAIR_VERSION;
        d
    }

    #[test]
    fn a_pair_reads_at_its_offsets() {
        let mut d = pair_bytes();
        d[8..10].copy_from_slice(&10_000u16.to_le_bytes());
        d[10..12].copy_from_slice(&30u16.to_le_bytes());
        d[12..14].copy_from_slice(&600u16.to_le_bytes());
        d[14..16].copy_from_slice(&5_000u16.to_le_bytes());
        d[16..20].copy_from_slice(&40_000u32.to_le_bytes());
        d[20..24].copy_from_slice(&350_000u32.to_le_bytes());
        d[24..28].copy_from_slice(&(-4_000i32).to_le_bytes());
        d[28..32].copy_from_slice(&4_000i32.to_le_bytes());
        d[32..34].copy_from_slice(&500u16.to_le_bytes());
        d[34] = 1;
        d[35] = 2;
        d[36] = 1;
        d[40..44].copy_from_slice(&12_345u32.to_le_bytes());
        d[44..48].copy_from_slice(&6_789u32.to_le_bytes());
        d[48..52].copy_from_slice(&(-77i32).to_le_bytes());
        d[56..64].copy_from_slice(&1_700_000_000i64.to_le_bytes());
        d[75] = 2;
        d[76..80].copy_from_slice(&(-75i32).to_le_bytes());
        d[82] = 1;
        d[86] = 1;
        for (at, n) in [
            (88, 1u8),
            (120, 2),
            (152, 3),
            (184, 4),
            (264, 5),
            (408, 6),
            (552, 7),
            (752, 8),
        ] {
            d[at..at + 32].copy_from_slice(&[n; 32]);
        }
        d[216..224].copy_from_slice(&11u64.to_le_bytes());
        d[224..232].copy_from_slice(&12u64.to_le_bytes());
        d[584..592].copy_from_slice(&0x8000_0000_0000_0001u64.to_le_bytes());
        d[704..712].copy_from_slice(&3u64.to_le_bytes());
        d[816..824].copy_from_slice(&123u64.to_le_bytes());
        d[824..832].copy_from_slice(&45u64.to_le_bytes());
        d[880] = 1;
        let p = LbPair::decode(&d).unwrap();
        assert_eq!(
            p.fee,
            FeeParameters {
                base_factor: 10_000,
                filter_period: 30,
                decay_period: 600,
                reduction_factor: 5_000,
                variable_fee_control: 40_000,
                max_volatility_accumulator: 350_000,
                protocol_share: 500,
                base_fee_power_factor: 1,
                volatility_accumulator: 12_345,
                volatility_reference: 6_789,
                index_reference: -77,
                last_update_timestamp: 1_700_000_000,
            }
        );
        assert_eq!((p.min_bin_id, p.max_bin_id), (-4_000, 4_000));
        assert_eq!(p.function_type, FunctionType::LimitOrder);
        assert_eq!(p.collect_fee_mode, CollectFeeMode::OnlyY);
        assert_eq!(p.pair_type, PairType::CustomizablePermissionless);
        assert_eq!((p.active_id, p.bin_step), (-75, 10));
        assert!(!p.enabled);
        assert_eq!(
            ActivationType::of(p.activation_type),
            Some(ActivationType::Timestamp)
        );
        let k = |n: u8| Address::new_from_array([n; 32]);
        assert_eq!(
            [p.token_x_mint, p.token_y_mint, p.reserve_x, p.reserve_y],
            [k(1), k(2), k(3), k(4)]
        );
        assert_eq!(p.reward_mints, [k(5), k(6)]);
        assert_eq!((p.oracle, p.pre_activation_swap_address), (k(7), k(8)));
        assert_eq!((p.protocol_fee_x, p.protocol_fee_y), (11, 12));
        assert_eq!(p.bitmap[0], 0x8000_0000_0000_0001);
        assert_eq!(p.bitmap[15], 3);
        assert_eq!((p.activation_point, p.pre_activation_duration), (123, 45));
        assert_eq!((p.token_x_2022, p.token_y_2022), (true, false));
        // A longer account reads as the pair it starts with.
        let mut longer = d.clone();
        longer.push(9);
        assert_eq!(LbPair::decode(&longer), Some(p));
    }

    /// A kind the program does not know, another version, another
    /// discriminator or a shorter account is no pair.
    #[test]
    fn what_is_not_a_pair_does_not_read_as_one() {
        assert!(LbPair::decode(&pair_bytes()).is_some());
        for (at, value) in [
            (35, 3u8),
            (36, 2),
            (75, 4),
            (880, 2),
            (881, 2),
            (882, 0),
            (882, 2),
            (0, 0),
        ] {
            let mut d = pair_bytes();
            d[at] = value;
            assert_eq!(LbPair::decode(&d), None, "{at} = {value}");
        }
        // A status past 1 is a disabled pair, and an activation type the
        // pair keeps as it is: the program reads the second only where the
        // pair opens at a point.
        let mut d = pair_bytes();
        d[82] = 2;
        d[86] = 7;
        let p = LbPair::decode(&d).unwrap();
        assert!(!p.enabled);
        assert_eq!((p.activation_type, ActivationType::of(7)), (7, None));
        let d = pair_bytes();
        for len in [0, 8, 100, LB_PAIR_LEN - 1] {
            assert_eq!(LbPair::decode(&d[..len]), None, "{len}");
        }
    }

    /// The limit orders of a pair's bins are filled by its kind, and on a
    /// pair of neither kind only while it pays no reward; a swap pays each
    /// reward with a mint, on a pair not of limit orders.
    #[test]
    fn a_pairs_kind_says_whether_its_orders_are_filled() {
        for (function, rewards, fills, paid) in [
            (2u8, [0u8, 0], true, 0),
            (2, [9, 9], true, 0),
            (1, [0, 0], false, 0),
            (1, [9, 9], false, 2),
            (0, [0, 0], true, 0),
            (0, [9, 0], false, 1),
            (0, [0, 9], false, 1),
            (0, [9, 9], false, 2),
        ] {
            let mut d = pair_bytes();
            d[35] = function;
            d[264] = rewards[0];
            d[408] = rewards[1];
            let pair = LbPair::decode(&d).unwrap();
            assert_eq!(
                (pair.fills_orders(), pair.rewards_paid()),
                (fills, paid),
                "{function} {rewards:?}"
            );
        }
        let mut d = pair_bytes();
        assert!(LbPair::decode(&d).unwrap().fee_on_input(true));
        assert!(LbPair::decode(&d).unwrap().fee_on_input(false));
        d[36] = 1;
        assert!(!LbPair::decode(&d).unwrap().fee_on_input(true));
        assert!(LbPair::decode(&d).unwrap().fee_on_input(false));
    }

    fn array_bytes(index: i64, pair: Address) -> Vec<u8> {
        let mut d = vec![0u8; BIN_ARRAY_LEN];
        d[..8].copy_from_slice(&account::BIN_ARRAY);
        d[8..16].copy_from_slice(&index.to_le_bytes());
        d[16] = BIN_ARRAY_VERSION;
        d[24..56].copy_from_slice(pair.as_ref());
        d
    }

    #[test]
    fn a_bin_array_reads_its_bins_by_id() {
        let pair = Address::new_from_array([4; 32]);
        let mut d = array_bytes(-2, pair);
        // Bin −140 is the array's first, −71 its last.
        let at = BINS_AT;
        d[at..at + 8].copy_from_slice(&5u64.to_le_bytes());
        d[at + 8..at + 16].copy_from_slice(&6u64.to_le_bytes());
        d[at + 16..at + 32].copy_from_slice(&(1u128 << 64).to_le_bytes());
        d[at + 112..at + 120].copy_from_slice(&7u64.to_le_bytes());
        d[at + 128..at + 136].copy_from_slice(&8u64.to_le_bytes());
        d[at + 140] = 1;
        let last = BINS_AT + 69 * BIN_LEN;
        d[last + 8..last + 16].copy_from_slice(&99u64.to_le_bytes());
        let a = BinArray::decode(&d).unwrap();
        assert_eq!((a.index, a.pair), (-2, pair));
        let first = a.bin(-140).unwrap();
        assert_eq!(
            first,
            Bin {
                amount_x: 5,
                amount_y: 6,
                price: 1 << 64,
                open_orders: 7,
                processed_orders: 8,
                ask_side: true,
            }
        );
        assert_eq!(first.orders_for(false), (8, 7));
        assert_eq!(first.orders_for(true), (0, 0));
        assert_eq!(a.bin(-71).unwrap().amount_y, 99);
        assert_eq!(a.bin(-141), None);
        assert_eq!(a.bin(-70), None);
        assert_eq!(a.bin(i32::MIN), None);
        // A side flag of any other value is Y's, as the program reads it.
        d[at + 140] = 2;
        assert!(!BinArray::decode(&d).unwrap().bin(-140).unwrap().ask_side);
        // Another version, another kind, a shorter account: no array.
        let mut other = array_bytes(0, pair);
        other[16] = 1;
        assert!(BinArray::decode(&other).is_none());
        let other = array_bytes(0, pair);
        assert!(BinArray::decode(&other[..BIN_ARRAY_LEN - 1]).is_none());
        let mut other = array_bytes(0, pair);
        other[0] ^= 1;
        assert!(BinArray::decode(&other).is_none());
        assert_eq!(pair_of(&array_bytes(3, pair)), Some(pair));
    }

    #[test]
    fn the_extension_reads_its_words_and_names_its_pair() {
        let pair = Address::new_from_array([6; 32]);
        let mut d = vec![0u8; EXTENSION_LEN];
        d[..8].copy_from_slice(&account::BITMAP_EXTENSION);
        d[8..40].copy_from_slice(pair.as_ref());
        d[POSITIVE_AT..POSITIVE_AT + 8].copy_from_slice(&1u64.to_le_bytes());
        let end = NEGATIVE_AT + 11 * 64 + 7 * 8;
        d[end..end + 8].copy_from_slice(&u64::MAX.to_le_bytes());
        let e = Extension::decode(&d).unwrap();
        assert_eq!(e.pair, pair);
        assert_eq!(e.word(true, 0, 0), Some(1));
        assert_eq!(e.word(false, 11, 7), Some(u64::MAX));
        assert_eq!(e.word(false, 12, 0), None);
        assert_eq!(e.word(true, 0, 8), None);
        assert_eq!(pair_of(&d), Some(pair));
        assert!(Extension::decode(&d[..EXTENSION_LEN - 1]).is_none());
        assert_eq!(pair_of(&pair_bytes()), None);
    }

    #[test]
    fn a_memo_is_required_where_the_account_says() {
        let mut d = vec![0u8; 165];
        assert_eq!(requires_memo(&d), Some(false));
        d.push(2);
        assert_eq!(requires_memo(&d), Some(false));
        // ImmutableOwner (7, empty), then MemoTransfer (8, one byte).
        d.extend_from_slice(&[7, 0, 0, 0, 8, 0, 1, 0, 1]);
        assert_eq!(requires_memo(&d), Some(true));
        let at = d.len() - 1;
        d[at] = 0;
        assert_eq!(requires_memo(&d), Some(false));
        d[at] = 2;
        assert_eq!(requires_memo(&d), None);
        d.truncate(at);
        assert_eq!(requires_memo(&d), None);
        let mut mint = vec![0u8; 170];
        mint[165] = 1;
        assert_eq!(requires_memo(&mint), None);
    }

    #[test]
    fn a_bin_is_in_the_array_its_id_floors_to() {
        for (id, index) in [
            (0, 0),
            (69, 0),
            (70, 1),
            (-1, -1),
            (-70, -1),
            (-71, -2),
            (MIN_BIN_ID, -6_338),
            (MAX_BIN_ID, 6_337),
        ] {
            assert_eq!(array_of(id), index, "{id}");
            let (low, high) = bins_of(index).unwrap();
            assert!((low..=high).contains(&id), "{id}");
            assert_eq!(high - low, 69);
        }
        assert_eq!(bins_of(i32::MAX), None);
    }
}
