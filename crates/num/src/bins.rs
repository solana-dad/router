//! **A pair's liquidity bins, as the `swap` program's `JIT` kernel 4
//! prices them**: a swap from the active bin toward the output, each bin at its
//! own price and its own fee (a base rate and a part that grows with the
//! bins crossed from the swap's reference), its liquidity then its orders
//! sold whole while the input lasts, as the pair's program swaps. The
//! arithmetic of `dad-venue-meteora-dlmm`'s, which its proofs hold to the
//! pair's program; held to that module's quote where a module offers it.

use crate::u256::div_rem_u128;

/// Fee rates are in billionths.
pub const FEE_PRECISION: u128 = 1_000_000_000;
/// The most a bin's rate may be.
pub const MAX_FEE_RATE: u128 = 100_000_000;
const VARIABLE_DENOMINATOR: u128 = 100_000_000_000;
const BASIS_POINT_MAX: u64 = 10_000;
/// The bins of an array.
pub const BINS_PER_ARRAY: i32 = 70;
/// The ids a bin may have.
pub const MIN_BIN_ID: i32 = -443_636;
pub const MAX_BIN_ID: i32 = 443_636;

/// **The pair's fee parameters**, as its account holds them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FeeParameters {
    pub base_factor: u16,
    pub filter_period: u16,
    pub decay_period: u16,
    pub reduction_factor: u16,
    pub variable_fee_control: u32,
    pub max_volatility_accumulator: u32,
    pub base_fee_power_factor: u8,
    pub volatility_accumulator: u32,
    pub volatility_reference: u32,
    pub index_reference: i32,
    pub last_update_timestamp: i64,
}

/// **A swap's fee, bin by bin**: the pair's parameters with the references
/// the swap starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fees {
    base: u128,
    variable_fee_control: u128,
    bin_step: u128,
    volatility_reference: u64,
    index_reference: i32,
    max_volatility_accumulator: u64,
}

impl Fees {
    /// **The references a swap at `now` starts from**: under
    /// `filter_period` seconds since the last swap they stay; from it the
    /// index reference is the active bin and the volatility reference what
    /// `reduction_factor` keeps of the accumulator, or nothing from
    /// `decay_period` on. `None` where the program overflows.
    pub fn at(fee: &FeeParameters, bin_step: u16, active_id: i32, now: i64) -> Option<Fees> {
        let elapsed = now.checked_sub(fee.last_update_timestamp)?;
        let (reference, index) = if elapsed < i64::from(fee.filter_period) {
            (fee.volatility_reference, fee.index_reference)
        } else if elapsed < i64::from(fee.decay_period) {
            let kept = fee
                .volatility_accumulator
                .checked_mul(u32::from(fee.reduction_factor))?;
            (kept / BASIS_POINT_MAX as u32, active_id)
        } else {
            (0, active_id)
        };
        let base = u128::from(fee.base_factor)
            .checked_mul(u128::from(bin_step))?
            .checked_mul(10)?
            .checked_mul(10u128.checked_pow(u32::from(fee.base_fee_power_factor))?)?;
        Some(Fees {
            base,
            variable_fee_control: u128::from(fee.variable_fee_control),
            bin_step: u128::from(bin_step),
            volatility_reference: u64::from(reference),
            index_reference: index,
            max_volatility_accumulator: u64::from(fee.max_volatility_accumulator),
        })
    }

    /// **The rate of bin `id`**, in billionths: the base and the variable
    /// part, at most [`MAX_FEE_RATE`].
    pub fn rate(&self, id: i32) -> Option<u128> {
        let crossed = (i64::from(self.index_reference) - i64::from(id)).unsigned_abs();
        let accumulator = self
            .volatility_reference
            .checked_add(crossed.checked_mul(BASIS_POINT_MAX)?)?
            .min(self.max_volatility_accumulator);
        let variable = if self.variable_fee_control > 0 {
            let square = u128::from(accumulator)
                .checked_mul(self.bin_step)?
                .checked_pow(2)?;
            let rounded_up = self
                .variable_fee_control
                .checked_mul(square)?
                .checked_add(VARIABLE_DENOMINATOR - 1)?;
            rounded_up / VARIABLE_DENOMINATOR
        } else {
            0
        };
        Some(self.base.checked_add(variable)?.min(MAX_FEE_RATE))
    }
}

/// `⌈x · r / 10⁹⌉`: the fee inside a gross amount.
pub fn fee_of_gross(x: u64, rate: u128) -> Option<u64> {
    u64::try_from((u128::from(x) * rate).div_ceil(FEE_PRECISION)).ok()
}

/// `⌈x · r / (10⁹ − r)⌉`: the fee on top of a net amount.
pub fn fee_on_net(x: u64, rate: u128) -> Option<u64> {
    let rest = FEE_PRECISION.checked_sub(rate).filter(|rest| *rest > 0)?;
    u64::try_from((u128::from(x) * rate).div_ceil(rest)).ok()
}

/// `x · price / 2⁶⁴`, rounded as asked.
fn times_price(x: u64, price: u128, up: bool) -> Option<u64> {
    let x = u128::from(x);
    let low = x * (price & u128::from(u64::MAX));
    let whole = (x * (price >> 64)).checked_add(low >> 64)?;
    let whole = if up && low & u128::from(u64::MAX) != 0 {
        whole.checked_add(1)?
    } else {
        whole
    };
    u64::try_from(whole).ok()
}

/// `x · 2⁶⁴ / price`, rounded as asked.
fn over_price(x: u64, price: u128, up: bool) -> Option<u64> {
    let (q, r) = div_rem_u128(u128::from(x) << 64, price)?;
    u64::try_from(q + u128::from(up && r != 0)).ok()
}

fn amount_out(amount_in: u64, price: u128, swap_for_y: bool) -> Option<u64> {
    if swap_for_y {
        times_price(amount_in, price, false)
    } else {
        over_price(amount_in, price, false)
    }
}

fn amount_in(amount_out: u64, price: u128, swap_for_y: bool) -> Option<u64> {
    if swap_for_y {
        over_price(amount_out, price, true)
    } else {
        times_price(amount_out, price, true)
    }
}

/// **A bin**, as its array holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Bin {
    pub amount_x: u64,
    pub amount_y: u64,
    /// Y per X, in 64.64 fixed point.
    pub price: u128,
    pub open_orders: u64,
    pub processed_orders: u64,
    /// The orders sell X.
    pub ask_side: bool,
}

/// Where a bin is in its array: its liquidity of X, of Y, its price, its
/// open and processed orders, its side.
pub const BIN_LEN: usize = 144;
pub const BINS_AT: usize = 56;

impl Bin {
    /// Bin `place` of an array's bytes.
    pub fn read(array: &[u8], place: usize) -> Option<Bin> {
        let at = BINS_AT.checked_add(place.checked_mul(BIN_LEN)?)?;
        let u64_at = |o: usize| -> Option<u64> {
            Some(u64::from_le_bytes(
                array.get(at + o..at + o + 8)?.try_into().ok()?,
            ))
        };
        Some(Bin {
            amount_x: u64_at(0)?,
            amount_y: u64_at(8)?,
            price: u128::from_le_bytes(array.get(at + 16..at + 32)?.try_into().ok()?),
            open_orders: u64_at(112)?,
            processed_orders: u64_at(128)?,
            ask_side: *array.get(at + 140)? == 1,
        })
    }

    /// What the bin sells a swap: its liquidity, then its orders where the
    /// pair fills them and they sell that token.
    fn layers(&self, swap_for_y: bool, orders: bool) -> [u64; 3] {
        let (processed, open) = if orders && swap_for_y != self.ask_side {
            (self.processed_orders, self.open_orders)
        } else {
            (0, 0)
        };
        let liquidity = if swap_for_y {
            self.amount_y
        } else {
            self.amount_x
        };
        [liquidity, processed, open]
    }
}

/// What `amount` takes of the layers at `price`: each layer whole while the
/// amount reaches its cost (rounded up), the first it does not reach what
/// is left at the price rounded down. The input used and the output.
fn fill(sell: &[u64; 3], price: u128, swap_for_y: bool, mut amount: u64) -> Option<(u64, u64)> {
    let (mut used, mut out) = (0u64, 0u64);
    for &layer in sell {
        if amount == 0 {
            break;
        }
        if layer == 0 {
            continue;
        }
        let cost = amount_in(layer, price, swap_for_y)?;
        if amount >= cost {
            used = used.checked_add(cost)?;
            out = out.checked_add(layer)?;
            amount -= cost;
        } else {
            used = used.checked_add(amount)?;
            out = out.checked_add(amount_out(amount, price, swap_for_y)?)?;
            amount = 0;
        }
    }
    Some((used, out))
}

/// **The pair's swap of `amount` in one bin**: the input it took, fee
/// included, and the output, fee taken.
fn exact_in_at(
    sell: &[u64; 3],
    price: u128,
    swap_for_y: bool,
    amount: u64,
    rate: u128,
    fee_on_input: bool,
) -> Option<(u64, u64)> {
    if fee_on_input {
        let fee = fee_of_gross(amount, rate)?;
        let net = amount.checked_sub(fee)?;
        let (used, out) = fill(sell, price, swap_for_y, net)?;
        if used < net {
            return Some((used.checked_add(fee_on_net(used, rate)?)?, out));
        }
        return Some((amount, out));
    }
    let (used, out) = fill(sell, price, swap_for_y, amount)?;
    Some((used, out.checked_sub(fee_of_gross(out, rate)?)?))
}

/// **A pair as kernel 4 swaps it**: its active bin, which way, where the
/// fee is taken, whether its bins' orders sell, and its fees now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pair {
    pub active_id: i32,
    pub swap_for_y: bool,
    pub fee_on_input: bool,
    pub orders: bool,
    pub fees: Fees,
}

/// **An exact input swapped bin by bin**, from the active bin toward the
/// output, through the `n` bin arrays a leg names in the pair's order
/// (`index(k)` the k-th one's index, `bin(k, place)` its bin at `place`):
/// in each, from the bin the swap enters it at (where the swap is, or the
/// array's edge it comes to) to its far edge, as the pair's program walks
/// the arrays with liquidity; across at most `most_bins` bins. What it
/// pays, or `None` where the arrays given do not take it whole, a bin with
/// something to sell has no price, or the program would stop.
pub fn exact_in(
    pair: &Pair,
    n: usize,
    index: impl Fn(usize) -> Option<i32>,
    bin: impl Fn(usize, usize) -> Option<Bin>,
    amount: u64,
    most_bins: u32,
) -> Option<u64> {
    if amount == 0 {
        return None;
    }
    let (mut id, mut left, mut out, mut walked) = (pair.active_id, amount, 0u64, 0u32);
    for k in 0..n {
        let lowest = index(k)?.checked_mul(BINS_PER_ARRAY)?;
        let highest = lowest.checked_add(BINS_PER_ARRAY - 1)?;
        id = if pair.swap_for_y {
            id.min(highest)
        } else {
            id.max(lowest)
        };
        while (lowest..=highest).contains(&id) {
            if walked == most_bins {
                return None;
            }
            walked += 1;
            let b = bin(k, usize::try_from(id - lowest).ok()?)?;
            let sell = b.layers(pair.swap_for_y, pair.orders);
            if sell.iter().any(|&l| l != 0) {
                if b.price == 0 {
                    return None;
                }
                let rate = pair.fees.rate(id)?;
                let (took, paid) = exact_in_at(
                    &sell,
                    b.price,
                    pair.swap_for_y,
                    left,
                    rate,
                    pair.fee_on_input,
                )?;
                left = left.checked_sub(took)?;
                out = out.checked_add(paid)?;
                if left == 0 {
                    return (out > 0).then_some(out);
                }
            }
            id = if pair.swap_for_y {
                id.checked_sub(1)?
            } else {
                id.checked_add(1)?
            };
            if !(MIN_BIN_ID..=MAX_BIN_ID).contains(&id) {
                return None;
            }
        }
    }
    None
}
