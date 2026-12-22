//! **What a swap on a pair pays**: the program's arithmetic, on numbers.
//!
//! A bin's price is `(1 + step / 10,000)^(id − 2²³)` Y per X, in Q64.64,
//! raised bit by bit as the program raises it ([`price`]). A swap starts at
//! the active bin and takes what each bin sells, one bin at a time toward
//! the output, at most [`MAX_BINS`] bins: each bin at its own price
//! and its own fee.
//!
//! The fee is a base, `base_factor · step · 10` billionths, and a variable
//! part, `⌈(v · step)² · control / 10¹¹⌉`, where `v`, the volatility
//! accumulator of the bin, is `|id − reference| · 10,000` plus the
//! volatility reference, at most the pair's maximum. Once a swap, before
//! its first bin, the clock moves the references ([`Fees::at`]).
//!
//! In a bin, with the input pinned: the input that buys the whole bin is
//! `⌈out / p⌉` (or `⌈out · p⌉` for X), its fee `⌈in · f / (10⁹ − f)⌉` on
//! top; an input short of that pays its fee `⌈in · f / 10⁹⌉` and buys
//! `⌊(in − fee) · p⌋` (or `/ p`), at most the bin. With the output pinned
//! each bin takes `⌈out / p⌉` and the fee on top. Nothing here reads an
//! account.

use dad_num::{mul_div_ceil, mul_div_floor, U256};
use dad_token::TransferFee;

use crate::accounts::{Bin, FeeState};

/// Fee rates are in billionths.
pub const PRECISION: u64 = 1_000_000_000;
const VARIABLE_FEE_PRECISION: u128 = 100_000_000_000;
const BASIS_POINT_MAX: u64 = 10_000;
/// The bin of price one.
pub const MIDDLE_BIN_ID: u32 = 1 << 23;
/// The highest bin.
pub const MAX_ACTIVE_ID: u32 = (1 << 24) - 1;
/// **The most bins a swap the module prices comes to.** The program names
/// no limit of its own: it logs an event for each bin a swap trades in, by
/// calling itself, and each call takes heap that is never given back. Its
/// 32 KiB run out between the 29th and the 36th bin of a walk where every
/// bin trades, the fewest on a pair with a hook, walking up (the bench,
/// `conformance/tests/saros_dlmm.rs`, measures it on every case). A swap of
/// more is not priced: `no_depth`, though the program may fill it.
pub const MAX_BINS: u32 = 24;

const SCALE_OFFSET: u32 = 64;
const ONE: u128 = 1 << SCALE_OFFSET;
/// No exponent from this one on gives a price a Q64.64 holds.
const MAX_EXPONENTIAL: u32 = 0x80000;

/// **`base^exp` in Q64.64**, as the program raises it: the base below one
/// (inverted where it is not), its square taken bit by bit from the
/// lowest, each product shifted down, and the result inverted as
/// `u128::MAX / r` where the exponent's sign and the base's call for it.
/// `None` for an exponent of 2¹⁹ or more, a product past 128 bits, or a
/// result of zero.
pub fn pow(base: u128, exp: i32) -> Option<u128> {
    if exp == 0 {
        return Some(ONE);
    }
    let mut invert = exp.is_negative();
    let exp = exp.unsigned_abs();
    if exp >= MAX_EXPONENTIAL {
        return None;
    }
    let mut squared = base;
    let mut result = ONE;
    if squared >= result {
        squared = u128::MAX.checked_div(squared)?;
        invert = !invert;
    }
    for bit in 0..19 {
        if bit > 0 {
            squared = squared.checked_mul(squared)? >> SCALE_OFFSET;
        }
        if exp & (1 << bit) != 0 {
            result = result.checked_mul(squared)? >> SCALE_OFFSET;
        }
    }
    if result == 0 {
        return None;
    }
    if invert {
        result = u128::MAX.checked_div(result)?;
    }
    Some(result)
}

/// **The price of bin `id`** in Q64.64, Y per X, for a pair of step
/// `bin_step`.
pub fn price(bin_step: u8, id: u32) -> Option<u128> {
    let base =
        ONE.checked_add((u128::from(bin_step) << SCALE_OFFSET) / u128::from(BASIS_POINT_MAX))?;
    let exp = i32::try_from(id).ok()?.checked_sub(MIDDLE_BIN_ID as i32)?;
    pow(base, exp)
}

/// **A swap's fee, bin by bin**: the pair's parameters with the references
/// the swap starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fees {
    base: u64,
    variable_fee_control: u32,
    bin_step: u8,
    max_volatility_accumulator: u32,
    volatility_reference: u32,
    id_reference: u32,
}

impl Fees {
    /// **The references a swap at unix time `now` starts from**: from
    /// `filter_period` seconds after the pair's last swap the reference is
    /// the active bin, and the volatility reference what `reduction_factor`
    /// keeps of the accumulator, or nothing from `decay_period` on. `None`
    /// where the program fails: a clock behind the pair's last swap, or an
    /// overflow.
    pub fn at(fee: &FeeState, bin_step: u8, active_id: u32, now: i64) -> Option<Fees> {
        let elapsed = u64::try_from(now)
            .ok()?
            .checked_sub(fee.time_last_updated)?;
        let (mut reference, mut id_reference) = (fee.volatility_reference, fee.id_reference);
        if elapsed >= u64::from(fee.filter_period) {
            id_reference = active_id;
            reference = if elapsed >= u64::from(fee.decay_period) {
                0
            } else {
                u32::try_from(
                    u64::from(fee.volatility_accumulator)
                        .checked_mul(u64::from(fee.reduction_factor))?
                        / BASIS_POINT_MAX,
                )
                .ok()?
            };
        }
        Some(Fees {
            base: u64::from(fee.base_factor)
                .checked_mul(u64::from(bin_step))?
                .checked_mul(10)?,
            variable_fee_control: fee.variable_fee_control,
            bin_step,
            max_volatility_accumulator: fee.max_volatility_accumulator,
            volatility_reference: reference,
            id_reference,
        })
    }

    /// **The rate of bin `id`**, in billionths: the base and the variable
    /// part, which the program does not cap. `None` past a u64.
    pub fn rate(&self, id: u32) -> Option<u64> {
        let accumulator = u128::from(id.abs_diff(self.id_reference))
            .checked_mul(u128::from(BASIS_POINT_MAX))?
            .checked_add(u128::from(self.volatility_reference))?
            .min(u128::from(self.max_volatility_accumulator));
        let variable = if self.variable_fee_control > 0 {
            let prod = accumulator.checked_mul(u128::from(self.bin_step))?;
            let v = prod
                .checked_mul(prod)?
                .checked_mul(u128::from(self.variable_fee_control))?
                .checked_add(VARIABLE_FEE_PRECISION - 1)?
                / VARIABLE_FEE_PRECISION;
            u64::try_from(v).ok()?
        } else {
            0
        };
        self.base.checked_add(variable)
    }
}

/// `⌈amount · f / 10⁹⌉`: the fee inside an input.
pub fn fee_of_gross(amount: u64, rate: u64) -> Option<u64> {
    let fee = (u128::from(amount) * u128::from(rate)).div_ceil(u128::from(PRECISION));
    u64::try_from(fee).ok()
}

/// `⌈amount · f / (10⁹ − f)⌉`: the fee on top of a net input. `None` for a
/// rate of the whole or more, where the program fails.
pub fn fee_on_net(amount: u64, rate: u64) -> Option<u64> {
    let rest = PRECISION.checked_sub(rate).filter(|rest| *rest > 0)?;
    let fee = (u128::from(amount) * u128::from(rate)).div_ceil(u128::from(rest));
    u64::try_from(fee).ok()
}

/// `amount · p / 2⁶⁴`: Y for X at the price.
fn y_for_x(amount: u64, price: u128, up: bool) -> Option<u64> {
    let ratio = if up { mul_div_ceil } else { mul_div_floor };
    u64::try_from(ratio(u128::from(amount), price, ONE)?).ok()
}

/// `amount · 2⁶⁴ / p`: X for Y at the price.
fn x_for_y(amount: u64, price: u128, up: bool) -> Option<u64> {
    let ratio = if up { mul_div_ceil } else { mul_div_floor };
    u64::try_from(ratio(u128::from(amount), ONE, price)?).ok()
}

/// **What one bin trades**: the input with its fee, the output, the fee.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Step {
    pub input: u64,
    pub output: u64,
    pub fee: u64,
}

/// **`left` of the input into a bin** of `reserve` of the output, at
/// `price` and `rate`. Nothing where the bin sells nothing.
pub fn exact_in_bin(
    reserve: u64,
    price: u128,
    rate: u64,
    left: u64,
    swap_for_y: bool,
) -> Option<Step> {
    if reserve == 0 {
        return Some(Step::default());
    }
    let max_in = if swap_for_y {
        x_for_y(reserve, price, true)?
    } else {
        y_for_x(reserve, price, true)?
    };
    let max_fee = fee_on_net(max_in, rate)?;
    let whole = max_in.checked_add(max_fee)?;
    if left >= whole {
        return Some(Step {
            input: whole,
            output: reserve,
            fee: max_fee,
        });
    }
    let fee = fee_of_gross(left, rate)?;
    let net = left.checked_sub(fee)?;
    let output = if swap_for_y {
        y_for_x(net, price, false)?
    } else {
        x_for_y(net, price, false)?
    };
    Some(Step {
        input: left,
        output: output.min(reserve),
        fee,
    })
}

/// **`left` of the output from a bin** of `reserve` of it, at `price` and
/// `rate`: what the bin sells of it and what that costs.
pub fn exact_out_bin(
    reserve: u64,
    price: u128,
    rate: u64,
    left: u64,
    swap_for_y: bool,
) -> Option<Step> {
    if reserve == 0 {
        return Some(Step::default());
    }
    let output = left.min(reserve);
    let net = if swap_for_y {
        x_for_y(output, price, true)?
    } else {
        y_for_x(output, price, true)?
    };
    let fee = fee_on_net(net, rate)?;
    Some(Step {
        input: net.checked_add(fee)?,
        output,
        fee,
    })
}

/// **Why a walk has no answer**: the program fails it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failed {
    /// It comes to a bin outside the two arrays it names, or past the
    /// last bin.
    OutOfArrays,
    /// It would come to a bin more than [`MAX_BINS`].
    TooManyBins,
    /// An overflow, a price out of range, or a fee of the whole.
    Arithmetic,
}

/// **A swap's walk, done**: the other side's amount, the fee in the input,
/// and the bins it came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Walked {
    pub amount: u64,
    pub fee: u64,
    pub bins: u32,
}

/// The bin after `id` the way the swap goes.
fn next(id: u32, swap_for_y: bool) -> Option<u32> {
    if swap_for_y {
        id.checked_sub(1)
    } else if id >= MAX_ACTIVE_ID {
        None
    } else {
        Some(id + 1)
    }
}

/// **A swap of `amount`** from bin `start`, pinned on the input
/// (`exact_in`) or the output, over the bins `bin` gives (`None` outside
/// the arrays the swap names), as the program walks it.
pub fn walk(
    fees: &Fees,
    bin_step: u8,
    start: u32,
    amount: u64,
    swap_for_y: bool,
    exact_in: bool,
    mut bin: impl FnMut(u32) -> Option<Bin>,
) -> Result<Walked, Failed> {
    let mut left = amount;
    let (mut other, mut fee, mut used) = (0u64, 0u64, 0u32);
    let mut id = start;
    while left > 0 {
        if used >= MAX_BINS {
            return Err(Failed::TooManyBins);
        }
        let rate = fees.rate(id).ok_or(Failed::Arithmetic)?;
        let held = bin(id).ok_or(Failed::OutOfArrays)?;
        let reserve = held.out(swap_for_y);
        let step = if reserve == 0 {
            Step::default()
        } else {
            let price = price(bin_step, id).ok_or(Failed::Arithmetic)?;
            if exact_in {
                exact_in_bin(reserve, price, rate, left, swap_for_y)
            } else {
                exact_out_bin(reserve, price, rate, left, swap_for_y)
            }
            .ok_or(Failed::Arithmetic)?
        };
        let (done, gained) = if exact_in {
            (step.input, step.output)
        } else {
            (step.output, step.input)
        };
        other = other.checked_add(gained).ok_or(Failed::Arithmetic)?;
        fee = fee.checked_add(step.fee).ok_or(Failed::Arithmetic)?;
        left = left.checked_sub(done).ok_or(Failed::Arithmetic)?;
        if left == 0 {
            used += 1;
            break;
        }
        id = next(id, swap_for_y).ok_or(Failed::OutOfArrays)?;
        used += 1;
    }
    Ok(Walked {
        amount: other,
        fee,
        bins: used,
    })
}

/// **The first bin a swap buys from**, its price and its rate: the bin it
/// starts at or the first after it that sells anything, within the bins a
/// swap may come to. `None` where there is none.
pub fn first(
    fees: &Fees,
    bin_step: u8,
    start: u32,
    swap_for_y: bool,
    mut bin: impl FnMut(u32) -> Option<Bin>,
) -> Option<(u128, u64)> {
    let mut id = start;
    for _ in 0..MAX_BINS {
        if bin(id)?.out(swap_for_y) > 0 {
            return Some((price(bin_step, id)?, fees.rate(id)?));
        }
        id = next(id, swap_for_y)?;
    }
    None
}

/// **What arrives of `amount` sent**: less what the mint withholds.
pub fn arrives(fee: Option<&TransferFee>, amount: u64) -> Option<u64> {
    match fee {
        Some(fee) => amount.checked_sub(fee.fee(amount)?),
        None => Some(amount),
    }
}

/// **What must be sent for `amount` to arrive**, as the program works it
/// out: the inverse of the mint's fee, which it then checks is the fee of
/// the sum. `None` where that check fails, as the program fails.
pub fn sent_for(fee: Option<&TransferFee>, amount: u64) -> Option<u64> {
    let Some(fee) = fee else {
        return Some(amount);
    };
    if amount == 0 {
        return Some(0);
    }
    let sent = fee.pre_fee_amount(amount)?;
    (fee.fee(sent)? == sent.checked_sub(amount)?).then_some(sent)
}

/// **`amount` at the first bin's `price` and `rate`**, the mints' fees
/// taken: what `amount` of the input is worth, rounded up
/// (`exact_in`), or what `amount` of the output costs, rounded down.
/// [`u64::MAX`] past a u64.
pub fn at_spot(
    amount: u64,
    price: u128,
    rate: u64,
    swap_for_y: bool,
    exact_in: bool,
    input: Option<&TransferFee>,
    output: Option<&TransferFee>,
) -> Option<u64> {
    let kept = PRECISION.checked_sub(rate).filter(|kept| *kept > 0)?;
    let (kept, whole) = (u128::from(kept), u128::from(PRECISION));
    let clip = |v: U256| {
        v.try_u128()
            .map_or(u64::MAX, |v| u64::try_from(v).unwrap_or(u64::MAX))
    };
    if exact_in {
        let x = u128::from(arrives(input, amount)?);
        // Y for X: x · p · kept / (2⁶⁴ · 10⁹); X for Y: x · 2⁶⁴ · kept / (p · 10⁹).
        let worth = if swap_for_y {
            U256::mul3(x, price, kept)?.div_round(&U256::mul(ONE, whole), true)?
        } else {
            U256::mul3(x, ONE, kept)?.div_round(&U256::mul(price, whole), true)?
        };
        let worth = clip(worth);
        if worth == u64::MAX {
            return Some(worth);
        }
        return arrives(output, worth);
    }
    let Some(priced) = sent_for(output, amount) else {
        return Some(u64::MAX);
    };
    let y = u128::from(priced);
    let costs = if swap_for_y {
        U256::mul3(y, ONE, whole)?.div_round(&U256::mul(price, kept), false)?
    } else {
        U256::mul3(y, price, whole)?.div_round(&U256::mul(ONE, kept), false)?
    };
    let costs = clip(costs);
    if costs == u64::MAX {
        return Some(costs);
    }
    Some(sent_for(input, costs).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The price of a bin is one at the middle, and a step's ratio from one
    /// bin to the next, as the program raises it.
    #[test]
    fn a_bins_price_is_the_step_raised_to_its_distance_from_the_middle() {
        assert_eq!(price(1, MIDDLE_BIN_ID), Some(ONE));
        let up = price(100, MIDDLE_BIN_ID + 1).unwrap();
        // 1.01 in Q64.64, within the rounding of the inverse.
        let want = ONE + ONE / 100;
        assert!(up.abs_diff(want) < 4, "{up} {want}");
        let down = price(100, MIDDLE_BIN_ID - 1).unwrap();
        assert!(down < ONE && down > ONE - ONE / 99);
        // An exponent past 2¹⁹ prices nothing.
        assert_eq!(pow(ONE + 1, 1 << 19), None);
        assert_eq!(pow(ONE + 1, -(1 << 19)), None);
    }

    /// A clock within the filter period keeps the references, one past it
    /// moves them to the active bin and keeps half the accumulator, and one
    /// past the decay period keeps none of it.
    #[test]
    fn the_references_move_with_the_clock() {
        let fee = FeeState {
            base_factor: 8_000,
            filter_period: 120,
            decay_period: 600,
            reduction_factor: 5_000,
            variable_fee_control: 5_000,
            max_volatility_accumulator: 200_000,
            protocol_share: 2_000,
            time_last_updated: 1_000,
            volatility_accumulator: 110_000,
            volatility_reference: 7,
            id_reference: 90,
        };
        let within = Fees::at(&fee, 100, 100, 1_100).unwrap();
        assert_eq!((within.id_reference, within.volatility_reference), (90, 7));
        let past = Fees::at(&fee, 100, 100, 1_120).unwrap();
        assert_eq!(
            (past.id_reference, past.volatility_reference),
            (100, 55_000)
        );
        let decayed = Fees::at(&fee, 100, 100, 1_600).unwrap();
        assert_eq!(decayed.volatility_reference, 0);
        assert_eq!(Fees::at(&fee, 100, 100, 999), None);
        // The base: 8,000 · 100 · 10 = 0.8%. The variable part at the
        // reference itself: (55,000 · 100)² · 5,000 / 10¹¹, rounded up.
        assert_eq!(past.rate(100), Some(8_000_000 + 1_512_500));
        // Ten bins away it is 155,000; fifteen away, capped at 200,000.
        assert_eq!(past.rate(110), Some(8_000_000 + 12_012_500));
        assert_eq!(past.rate(85), Some(8_000_000 + 20_000_000));
    }

    /// A bin bought whole takes the fee on top of its input; one bought in
    /// part takes the fee inside it.
    #[test]
    fn a_bin_is_bought_whole_or_in_part() {
        // Price two: one X is two Y.
        let two = 2 * ONE;
        let rate = 10_000_000; // 1%
                               // 100 Y sell for 50 X, and ⌈50 · 0.01 / 0.99⌉ = 1 of fee.
        let whole = exact_in_bin(100, two, rate, 1_000, true).unwrap();
        assert_eq!(
            whole,
            Step {
                input: 51,
                output: 100,
                fee: 1
            }
        );
        // 40 X pay ⌈0.4⌉ = 1 of fee, and 39 buy 78 Y.
        let part = exact_in_bin(100, two, rate, 40, true).unwrap();
        assert_eq!(
            part,
            Step {
                input: 40,
                output: 78,
                fee: 1
            }
        );
        // 78 Y out cost 39 X and the fee on top.
        let out = exact_out_bin(100, two, rate, 78, true).unwrap();
        assert_eq!(
            out,
            Step {
                input: 40,
                output: 78,
                fee: 1
            }
        );
        assert_eq!(exact_in_bin(0, two, rate, 40, true), Some(Step::default()));
    }

    /// A walk stops at the bins it may not come to.
    #[test]
    fn a_walk_fails_outside_its_arrays_and_past_its_bins() {
        let fee = FeeState {
            base_factor: 10_000,
            filter_period: 10,
            decay_period: 120,
            reduction_factor: 5_000,
            max_volatility_accumulator: 100_000,
            ..FeeState::default()
        };
        let fees = Fees::at(&fee, 1, MIDDLE_BIN_ID, 0).unwrap();
        let full = |_| Some(Bin { x: 1_000, y: 1_000 });
        let walked = walk(&fees, 1, MIDDLE_BIN_ID, 2_500, true, true, full).unwrap();
        assert_eq!(walked.bins, 3);
        let at = |id: u32| (id >= MIDDLE_BIN_ID - 1).then_some(Bin { x: 1_000, y: 1_000 });
        assert_eq!(
            walk(&fees, 1, MIDDLE_BIN_ID, 2_500, true, true, at),
            Err(Failed::OutOfArrays)
        );
        assert_eq!(
            walk(&fees, 1, MIDDLE_BIN_ID, 40_000, true, true, full),
            Err(Failed::TooManyBins)
        );
        // Twenty-four whole bins are the most a walk sells.
        assert!(walk(&fees, 1, MIDDLE_BIN_ID, 24_000, false, false, full).is_ok());
        assert_eq!(
            walk(&fees, 1, MIDDLE_BIN_ID, 24_001, false, false, full),
            Err(Failed::TooManyBins)
        );
    }
}
