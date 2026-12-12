//! **Concentrated liquidity, once**: `√P` in Q64.64, a constant `L` within
//! a range, a `liquidity_net` at every tick crossed.
//!
//! The pools that price this way are the same market maker with different
//! constants: the tick layout, the size of an array of ticks and where the
//! fee comes from change, the arithmetic does not. It is written once here,
//! because two copies drift and the drift is a price.
//!
//! What is NOT here is the scale `√P(tick)`: each program computes it with
//! constants of its own, and there too the difference is a price. Each
//! module carries its program's.
//!
//! All integer, rounded where the programs round and the way they round
//! (the input up, the output down): the number is what the program pays,
//! not a bound of it. The deltas divide once, in 256 bits
//! ([`U256::div_rem`]), not as two u128 divisions that each lose an atom.

use crate::u256::{div_rem_u128, U256};

/// One, in Q64.64.
pub const Q64: u128 = 1u128 << 64;
/// The ticks a pool can be at: `[-MAX_TICK, MAX_TICK]`.
pub const MAX_TICK: i32 = 443_636;
pub const MIN_TICK: i32 = -MAX_TICK;
/// `√P` at [`MIN_TICK`].
pub const MIN_SQRT_PRICE: u128 = 4_295_048_016;
/// The denominator of a fee rate in hundredths of a basis point.
pub const FEE_DEN: u128 = 1_000_000;

fn ordered(a: u128, b: u128) -> (u128, u128) {
    if a <= b {
        (a, b)
    } else {
        (b, a)
    }
}

/// `Δa = L·(√b − √a)·2⁶⁴ / (√a·√b)`, rounded up when `round_up`: the token
/// A a price move takes or gives (Orca Whirlpool's `get_amount_delta_a`,
/// Raydium CLMM's `get_delta_amount_0_unsigned`). `None` when it does not
/// fit a u64: the programs stop there.
pub fn amount_delta_a(sqrt_0: u128, sqrt_1: u128, l: u128, round_up: bool) -> Option<u64> {
    let (lower, upper) = ordered(sqrt_0, sqrt_1);
    let numerator = U256::mul(l, upper - lower).checked_shl64()?;
    let denominator = U256::mul(upper, lower);
    // With `bits(num) > bits(den) + 64` the quotient is at least
    // `2^(bits(num)−1) / 2^bits(den) ≥ 2⁶⁴`: past a u64, `None` already,
    // without dividing. A zero denominator would have been `None` too.
    if numerator.bits() > denominator.bits() + 64 {
        return None;
    }
    // A quotient rounded once is the same divided by one factor and then
    // by the other, each rounded that way; where the product is longer
    // than 128 bits, two short divisions are less than a long one.
    let q = if denominator.try_u128().is_some() {
        numerator.div_round(&denominator, round_up)?
    } else {
        let by_upper = numerator.div_round(&U256::from(upper), round_up)?;
        by_upper.div_round(&U256::from(lower), round_up)?
    };
    u64::try_from(q.try_u128()?).ok()
}

/// `Δb = L·(√b − √a) / 2⁶⁴`, rounded up when `round_up`: the programs'
/// `get_amount_delta_b` and `get_delta_amount_1_unsigned`.
pub fn amount_delta_b(sqrt_0: u128, sqrt_1: u128, l: u128, round_up: bool) -> Option<u64> {
    let (lower, upper) = ordered(sqrt_0, sqrt_1);
    let diff = upper - lower;
    if l == 0 || diff == 0 {
        return Some(0);
    }
    // The program multiplies in u128: past it, it stops, and this step does
    // not reach its target.
    let p = l.checked_mul(diff)?;
    let whole = u64::try_from(p >> 64).ok()?;
    if round_up && p & u128::from(u64::MAX) != 0 {
        whole.checked_add(1)
    } else {
        Some(whole)
    }
}

/// `√P` after `amount` of token A: `L·√P·2⁶⁴ / (L·2⁶⁴ ± amount·√P)`, rounded
/// UP (so the program never spends past the fixed input).
fn next_sqrt_price_from_a(sqrt_price: u128, l: u128, amount: u64, is_input: bool) -> Option<u128> {
    if amount == 0 {
        return Some(sqrt_price);
    }
    let product = U256::mul(sqrt_price, u128::from(amount));
    let numerator = U256::mul(l, sqrt_price).checked_shl64()?;
    // `liquidity << 64`: the program shifts by ONE 64-bit word.
    let l_shifted = U256::mul(l, Q64);
    // An output that takes all of `L·2⁶⁴` leaves a zero denominator: `None`
    // from the division, as the program stops there.
    let denominator = if is_input {
        l_shifted.checked_add(&product)?
    } else {
        l_shifted.checked_sub(&product)?
    };
    numerator.div_round(&denominator, true)?.try_u128()
}

/// `√P` after `amount` of token B: `√P ± amount·2⁶⁴/L`, the step rounded
/// down for an input and up for an output (the price lands on the pool's
/// side).
fn next_sqrt_price_from_b(sqrt_price: u128, l: u128, amount: u64, is_input: bool) -> Option<u128> {
    if l == 0 {
        return None;
    }
    let amount_x64 = u128::from(amount) << 64;
    let (q, r) = div_rem_u128(amount_x64, l)?;
    if is_input {
        sqrt_price.checked_add(q)
    } else {
        // Rounded up it is at most the amount in Q64.64.
        sqrt_price.checked_sub(q + u128::from(r != 0))
    }
}

/// The programs' `get_next_sqrt_price`: which token is fixed decides the
/// rounding.
pub fn next_sqrt_price(
    sqrt_price: u128,
    l: u128,
    amount: u64,
    is_input: bool,
    a_to_b: bool,
) -> Option<u128> {
    if is_input == a_to_b {
        next_sqrt_price_from_a(sqrt_price, l, amount, is_input)
    } else {
        next_sqrt_price_from_b(sqrt_price, l, amount, is_input)
    }
}

/// One exact-in step of the swap loop: what goes in (fee apart), what comes
/// out, the fee, and where `√P` lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwapStep {
    pub amount_in: u64,
    pub amount_out: u64,
    pub fee: u64,
    pub next_sqrt_price: u128,
}

/// Whirlpool's `compute_swap` for an exact input, with the program's
/// arithmetic and rounding. `fee_rate` (hundredths of a bp) applies to
/// **this step**: an adaptive fee changes along the walk, one step per group
/// of ticks. `None` where the program itself would stop (overflow, a zero
/// divisor): a caller refuses instead of making a number up.
pub fn swap_step_exact_in(
    amount_remaining: u64,
    fee_rate: u32,
    l: u128,
    sqrt_current: u128,
    sqrt_target: u128,
    a_to_b: bool,
) -> Option<SwapStep> {
    if u128::from(fee_rate) >= FEE_DEN {
        return None;
    }
    // The delta of the FIXED token (the input) to reach the target, rounded
    // up. `None` = past a u64, which for the program only means "this step
    // does not reach its target".
    let fixed_to_target = if a_to_b {
        amount_delta_a(sqrt_current, sqrt_target, l, true)
    } else {
        amount_delta_b(sqrt_current, sqrt_target, l, true)
    };
    let amount_calc =
        u64::try_from(u128::from(amount_remaining) * (FEE_DEN - u128::from(fee_rate)) / FEE_DEN)
            .ok()?;
    let reaches_target = fixed_to_target.is_some_and(|d| d <= amount_calc);
    let next_sqrt_price = if reaches_target {
        sqrt_target
    } else {
        next_sqrt_price(sqrt_current, l, amount_calc, true, a_to_b)?
    };
    let is_max = next_sqrt_price == sqrt_target;
    let amount_out = if a_to_b {
        amount_delta_b(sqrt_current, next_sqrt_price, l, false)?
    } else {
        amount_delta_a(sqrt_current, next_sqrt_price, l, false)?
    };
    let amount_in = match (is_max, fixed_to_target) {
        (true, Some(d)) => d,
        _ => {
            if a_to_b {
                amount_delta_a(sqrt_current, next_sqrt_price, l, true)?
            } else {
                amount_delta_b(sqrt_current, next_sqrt_price, l, true)?
            }
        }
    };
    let fee = if is_max {
        u64::try_from(
            (u128::from(amount_in) * u128::from(fee_rate)).div_ceil(FEE_DEN - u128::from(fee_rate)),
        )
        .ok()?
    } else {
        amount_remaining.checked_sub(amount_in)?
    };
    Some(SwapStep {
        amount_in,
        amount_out,
        fee,
        next_sqrt_price,
    })
}

/// One exact-out step: `amount_remaining` is the OUTPUT still owed.
/// Whirlpool's `compute_swap` with `amount_specified_is_input = false`, which
/// is also Raydium CLMM's `compute_swap_step` with `is_base_input = false`
/// and the fee on the input: the output to the target rounded down decides
/// whether the target is reached; short of it, `√P` lands where the output
/// owed takes it (rounded toward the pool); the input is the other delta
/// rounded UP, the output is capped at what is owed, and the fee
/// `⌈in·r/(10⁶ − r)⌉` comes on top of the input. `None` where the program
/// stops.
pub fn swap_step_exact_out(
    amount_remaining: u64,
    fee_rate: u32,
    l: u128,
    sqrt_current: u128,
    sqrt_target: u128,
    a_to_b: bool,
) -> Option<SwapStep> {
    if u128::from(fee_rate) >= FEE_DEN {
        return None;
    }
    // The delta of the FIXED token (the output) to reach the target, rounded
    // down. `None` = past a u64: the step does not reach its target.
    let fixed_to_target = if a_to_b {
        amount_delta_b(sqrt_current, sqrt_target, l, false)
    } else {
        amount_delta_a(sqrt_current, sqrt_target, l, false)
    };
    let reaches_target = fixed_to_target.is_some_and(|d| d <= amount_remaining);
    let next_sqrt_price = if reaches_target {
        sqrt_target
    } else {
        next_sqrt_price(sqrt_current, l, amount_remaining, false, a_to_b)?
    };
    let is_max = next_sqrt_price == sqrt_target;
    let amount_in = if a_to_b {
        amount_delta_a(sqrt_current, next_sqrt_price, l, true)?
    } else {
        amount_delta_b(sqrt_current, next_sqrt_price, l, true)?
    };
    let amount_out = match (is_max, fixed_to_target) {
        (true, Some(d)) => d,
        _ => {
            if a_to_b {
                amount_delta_b(sqrt_current, next_sqrt_price, l, false)?
            } else {
                amount_delta_a(sqrt_current, next_sqrt_price, l, false)?
            }
        }
    }
    .min(amount_remaining);
    let fee = u64::try_from(
        (u128::from(amount_in) * u128::from(fee_rate)).div_ceil(FEE_DEN - u128::from(fee_rate)),
    )
    .ok()?;
    Some(SwapStep {
        amount_in,
        amount_out,
        fee,
        next_sqrt_price,
    })
}

/// **What a turn to a price takes**, fees apart: the input rounded up.
/// `None` past a u64: no amount reaches it, and no amount lands on it, as
/// the move an amount makes is rounded to its nearer side.
pub fn turn_input(l: u128, sqrt_0: u128, sqrt_1: u128, a_to_b: bool) -> Option<u64> {
    if a_to_b {
        amount_delta_a(sqrt_0, sqrt_1, l, true)
    } else {
        amount_delta_b(sqrt_0, sqrt_1, l, true)
    }
}

/// **What a whole turn takes and pays**, fees apart: the input to the
/// target rounded up and the output rounded down, which both steps take
/// where they reach it. `None` where either does not fit a u64, or where
/// the output in token A is past what the programs multiply in 256 bits:
/// what a step does there is the step's.
pub fn whole_turn(l: u128, sqrt_0: u128, sqrt_1: u128, a_to_b: bool) -> Option<(u64, u64)> {
    let a = amount_delta_a(sqrt_0, sqrt_1, l, a_to_b)?;
    let b = amount_delta_b(sqrt_0, sqrt_1, l, !a_to_b)?;
    Some(if a_to_b { (a, b) } else { (b, a) })
}

/// **The turn an exact input ends in**, short of its target: what it pays,
/// and the fee: [`swap_step_exact_in`] of a turn whose target takes more
/// than what is left of it. `None` where the step is.
#[inline]
pub fn last_turn_in(
    left: u64,
    fee_rate: u32,
    l: u128,
    sqrt: u128,
    a_to_b: bool,
) -> Option<(u64, u64)> {
    let kept = FEE_DEN
        .checked_sub(u128::from(fee_rate))
        .filter(|kept| *kept != 0)?;
    let amount = u128::from(left) * kept;
    let amount = match u64::try_from(amount) {
        Ok(amount) => amount / FEE_DEN as u64,
        // Under the u64 it was of.
        Err(_) => (amount / FEE_DEN) as u64,
    };
    let (input, output) = if a_to_b {
        let next = next_sqrt_price(sqrt, l, amount, true, true)?;
        let output = amount_delta_b(sqrt, next, l, false)?;
        // The price lands less than one above where the whole amount takes
        // it: what is left of the amount is under `L · 2⁶⁴ / (next · (next
        // − 1))`, and where that is one at most, the input rounded up is
        // all of it.
        let one = U256::mul(l, Q64) <= U256::mul(next, next.checked_sub(1)?);
        let input = if one {
            amount
        } else {
            amount_delta_a(sqrt, next, l, true)?
        };
        (input, output)
    } else {
        let (moved, over) = div_rem_u128(u128::from(amount) << 64, l)?;
        let next = sqrt.checked_add(moved)?;
        let output = amount_delta_a(sqrt, next, l, false)?;
        // `L · moved` is the amount in Q64.64 but for what the division
        // left: rounded up, all of it but the whole atoms left.
        (amount - (over >> 64) as u64, output)
    };
    Some((output, left.checked_sub(input)?))
}

/// **The turn an exact output ends in**, short of its target: what it
/// takes, and the fee on top: [`swap_step_exact_out`] of a turn whose target pays
/// more than what is owed. `None` where the step is.
#[inline]
pub fn last_turn_out(
    owed: u64,
    fee_rate: u32,
    l: u128,
    sqrt: u128,
    a_to_b: bool,
) -> Option<(u64, u64)> {
    let next = next_sqrt_price(sqrt, l, owed, false, a_to_b)?;
    let (input, output) = whole_turn(l, sqrt, next, a_to_b)?;
    if output < owed {
        return None;
    }
    Some((input, crate::laid::charged(input, fee_rate)?))
}

/// `L` after a tick's `liquidity_net` (negated by the caller when the walk
/// goes down), saturating as the walk reads it.
pub fn apply_delta(l: u128, net: i128) -> u128 {
    if net >= 0 {
        l.saturating_add(net.unsigned_abs())
    } else {
        l.saturating_sub(net.unsigned_abs())
    }
}

/// **A pool's turn as the `swap` program's `JIT` kernel 3 reads it**:
/// `√P` and `L` now, the fee rate on the input (`fee_in`, millionths: what
/// is priced is `⌊amount·(10⁶ − r)/10⁶⌋`) or on the output (`fee_out`:
/// `⌈out·r/10⁶⌉` taken off what the curve gives), as Orca Whirlpool's and
/// Raydium CLMM's turns charge it, which way it goes, and the range the
/// pool held at the quote (`lower`, `upper`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Turn {
    pub sqrt_price: u128,
    pub liquidity: u128,
    pub fee_in: u32,
    pub fee_out: u32,
    pub a_to_b: bool,
    pub lower: u128,
    pub upper: u128,
}

/// **One exact-in turn that stays in its range** (the `JIT` kernel 3 of the
/// `swap` program): `amount` in on `turn`. `√P` must be in the range
/// (`lower ≤ √P < upper` for token A in, `lower ≤ √P ≤ upper` for token B
/// in) and the turn must end in it, on the side it moves toward (no lower
/// than `lower`, no higher than `upper`), so that no tick is crossed and `L`
/// holds for the whole turn. What the turn pays, or `None` where it would
/// leave the range or the program would stop.
pub fn in_range_exact_in(turn: &Turn, amount: u64) -> Option<u64> {
    let Turn {
        sqrt_price,
        liquidity: l,
        fee_in,
        fee_out,
        a_to_b,
        lower,
        upper,
    } = *turn;
    let (fin, fout) = (u128::from(fee_in), u128::from(fee_out));
    if fin >= FEE_DEN || fout >= FEE_DEN || l == 0 || amount == 0 {
        return None;
    }
    let inside = if a_to_b {
        lower <= sqrt_price && sqrt_price < upper
    } else {
        lower <= sqrt_price && sqrt_price <= upper
    };
    if !inside {
        return None;
    }
    let available = u64::try_from(u128::from(amount) * (FEE_DEN - fin) / FEE_DEN).ok()?;
    let next = next_sqrt_price(sqrt_price, l, available, true, a_to_b)?;
    if (a_to_b && next < lower) || (!a_to_b && next > upper) {
        return None;
    }
    let out = if a_to_b {
        amount_delta_b(sqrt_price, next, l, false)?
    } else {
        amount_delta_a(sqrt_price, next, l, false)?
    };
    let fee = u64::try_from((u128::from(out) * fout).div_ceil(FEE_DEN)).ok()?;
    out.checked_sub(fee)
}

/// **A tick a `JIT` kernel 3 walk crosses**: its net liquidity as the
/// pool's tick array holds it (added going up, taken going down), and the
/// range of the turn after it (`lower`, `upper`), whose bound toward the
/// swap's move is the next tick the walk may end its turn at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cross {
    pub net: i128,
    pub lower: u128,
    pub upper: u128,
}

/// **An exact input walked across up to two ticks** (the `JIT` kernel 3 of
/// the `swap` program in its walk form), as Orca Whirlpool's and Raydium
/// CLMM's swap loops walk it with the fee on the input: a step of
/// [`swap_step_exact_in`] toward the bound of each turn in the swap's
/// direction; where the input is left past it, the tick's liquidity comes
/// or goes and the next turn begins at the tick. `turn`'s range is the
/// first turn's, its bound that way a tick (`crosses[0]` is that tick's);
/// with no crossing it is [`in_range_exact_in`]. `None` where the input
/// needs more turns than given, a fee is on the output, a turn has no
/// liquidity, or a step is past the arithmetic.
pub fn walk_exact_in(turn: &Turn, crosses: &[Cross], amount: u64) -> Option<u64> {
    if crosses.is_empty() {
        return in_range_exact_in(turn, amount);
    }
    let Turn {
        sqrt_price,
        liquidity,
        fee_in,
        fee_out,
        a_to_b,
        lower,
        upper,
    } = *turn;
    if fee_out != 0 || amount == 0 {
        return None;
    }
    if !(lower <= sqrt_price && sqrt_price <= upper) {
        return None;
    }
    let (mut sqrt, mut l, mut range) = (sqrt_price, liquidity, (lower, upper));
    let mut left = amount;
    let mut out = 0u64;
    for k in 0..=crosses.len() {
        if l == 0 {
            return None;
        }
        let target = if a_to_b { range.0 } else { range.1 };
        let step = swap_step_exact_in(left, fee_in, l, sqrt, target, a_to_b)?;
        out = out.checked_add(step.amount_out)?;
        left = left.checked_sub(step.amount_in.checked_add(step.fee)?)?;
        if left == 0 {
            return Some(out);
        }
        if step.next_sqrt_price != target {
            return None;
        }
        let c = crosses.get(k)?;
        let net = if a_to_b { c.net.checked_neg()? } else { c.net };
        l = apply_delta(l, net);
        sqrt = target;
        range = (c.lower, c.upper);
    }
    None
}

/// **A swap on one position between two prices**, as Meteora DAMM v2
/// prices it (the `swap` program's `JIT` kernel 3 in its position form):
/// `L` in Q64 of `√P` (a token b of `L·Δ√P / 2¹²⁸`), a fee numerator over
/// 10⁹ taken from the input or from what the curve gives, the position's
/// range, and what the pool tracks of the output, which a swap cannot pay
/// past.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    pub sqrt_price: u128,
    pub liquidity: u128,
    pub fee_numerator: u64,
    pub fee_on_input: bool,
    pub a_to_b: bool,
    pub min: u128,
    pub max: u128,
    pub tracked_out: u64,
}

/// What a fee numerator is over.
pub const POSITION_FEE_DEN: u64 = 1_000_000_000;

/// `⌈x · f / 10⁹⌉` off `x`.
fn less_fee(x: u64, f: u64) -> Option<u64> {
    let fee = u64::try_from((u128::from(x) * u128::from(f)).div_ceil(u128::from(POSITION_FEE_DEN)))
        .ok()?;
    x.checked_sub(fee)
}

/// **`amount` in on a position**: what it pays, or `None` where the pool's
/// program refuses it (out of the range, past what it tracks, past its
/// arithmetic).
pub fn position_exact_in(p: &Position, amount: u64) -> Option<u64> {
    if p.fee_numerator >= POSITION_FEE_DEN || p.liquidity == 0 || amount == 0 {
        return None;
    }
    let net = if p.fee_on_input {
        less_fee(amount, p.fee_numerator)?
    } else {
        amount
    };
    let (sqrt, l) = (p.sqrt_price, p.liquidity);
    let gross = if p.a_to_b {
        let next = if net == 0 {
            sqrt
        } else {
            let den = U256::mul(u128::from(net), sqrt).checked_add(&U256::from(l))?;
            U256::mul(l, sqrt).div_round(&den, true)?.try_u128()?
        };
        if next < p.min {
            return None;
        }
        let (high, _) = U256::mul(l, sqrt.checked_sub(next)?).parts();
        u64::try_from(high).ok()?
    } else {
        let step = U256::from_parts(u128::from(net), 0).div_round(&U256::from(l), false)?;
        let next = step.checked_add(&U256::from(sqrt))?.try_u128()?;
        if next > p.max {
            return None;
        }
        let numerator = U256::mul(l, next.checked_sub(sqrt)?);
        let denominator = U256::mul(sqrt, next);
        let q = if denominator.try_u128().is_some() {
            numerator.div_round(&denominator, false)?
        } else {
            numerator
                .div_round(&U256::from(next), false)?
                .div_round(&U256::from(sqrt), false)?
        };
        u64::try_from(q.try_u128()?).ok()?
    };
    if gross > p.tracked_out {
        return None;
    }
    if p.fee_on_input {
        Some(gross)
    } else {
        less_fee(gross, p.fee_numerator)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::u256::tests::Xorshift;

    /// `(a·b) >> 64`.
    fn mul_shr_64(a: u128, b: u128) -> u128 {
        let (hi, lo) = U256::mul(a, b).parts();
        (hi << 64) | (lo >> 64)
    }

    /// A price for a tick, for these tests: `1.0001^(tick/2)` in Q64.64 by
    /// repeated squaring, each product truncated. It is no program's scale
    /// (each module carries its own): what is tested here holds at any
    /// prices, and these are spread like a pool's.
    fn price_at(tick: i32) -> u128 {
        // √1.0001 and its inverse, in Q64.64.
        let mut base: u128 = if tick >= 0 {
            18_447_666_387_855_959_850
        } else {
            18_445_821_805_675_392_311
        };
        let mut ratio = Q64;
        let mut n = tick.unsigned_abs();
        while n > 0 {
            if n & 1 == 1 {
                ratio = mul_shr_64(ratio, base);
            }
            base = mul_shr_64(base, base);
            n >>= 1;
        }
        ratio
    }

    /// The test scale is one: it rises with the tick and spans the domain.
    #[test]
    fn the_test_scale_rises_with_the_tick() {
        assert_eq!(price_at(0), Q64);
        let mut last = price_at(MIN_TICK);
        assert!((MIN_SQRT_PRICE / 2..=MIN_SQRT_PRICE * 2).contains(&last));
        for tick in (MIN_TICK + 1..=MAX_TICK).step_by(997) {
            let now = price_at(tick);
            assert!(now > last, "tick {tick}");
            last = now;
        }
    }

    /// `Δb` against the u128 arithmetic: `L·Δ` within a u128, shifted and
    /// rounded by hand; the argument order does not matter.
    #[test]
    fn delta_b_is_the_product_shifted_and_rounded() {
        // L = 10¹², a range `[Q64, 2·Q64)` (price 1 → 4): `Δb = L`.
        let l = 1_000_000_000_000u128;
        assert_eq!(
            amount_delta_b(Q64, 2 * Q64, l, false),
            Some(1_000_000_000_000)
        );
        assert_eq!(
            amount_delta_b(Q64, 2 * Q64, l, true),
            Some(1_000_000_000_000)
        );
        assert_eq!(amount_delta_b(Q64, Q64 + 1, 1, false), Some(0));
        assert_eq!(amount_delta_b(Q64, Q64 + 1, 1, true), Some(1));
        assert_eq!(amount_delta_b(Q64, Q64, l, true), Some(0));
        assert_eq!(amount_delta_b(Q64, 2 * Q64, 0, true), Some(0));
        // Past a u128 the program stops; past a u64 too.
        assert_eq!(amount_delta_b(0, u128::MAX, 2, false), None);
        assert_eq!(amount_delta_b(0, Q64, Q64, false), None);
        assert_eq!(amount_delta_b(0, Q64, Q64 - 1, false), Some(u64::MAX));
        let mut x = Xorshift(0xDE17_A0B0_0000_0001);
        for _ in 0..100_000 {
            let lower = x.sized_u128() >> 1;
            let diff = u128::from(x.next()) >> (x.next() % 64);
            let l = u128::from(x.next()) >> (x.next() % 64);
            let upper = lower + diff;
            let p = l * diff;
            for up in [false, true] {
                let want = if up { p.div_ceil(Q64) } else { p >> 64 };
                let want = u64::try_from(want).ok();
                assert_eq!(
                    amount_delta_b(lower, upper, l, up),
                    want,
                    "{lower} {upper} {l}"
                );
                assert_eq!(amount_delta_b(upper, lower, l, up), want);
            }
        }
    }

    /// `Δa` against the u128 arithmetic where `L·Δ·2⁶⁴` and `√a·√b` both
    /// fit one: the same quotient, the same rounding, one division.
    #[test]
    fn delta_a_is_one_division_rounded_once() {
        let mut x = Xorshift(0xDE17_A0A0_0000_0001);
        let (mut some, mut none) = (0u32, 0u32);
        for _ in 0..100_000 {
            let lower = 1 + (u128::from(x.next()) >> (1 + x.next() % 63));
            let diff = u128::from(x.next()) >> (x.next() % 64);
            let Some(upper) = lower
                .checked_add(diff)
                .filter(|u| *u <= u128::from(u64::MAX))
            else {
                continue;
            };
            let l = u128::from(x.next()) >> (x.next() % 64);
            let Some(ld) = l.checked_mul(diff).filter(|p| *p < Q64) else {
                continue;
            };
            let (num, den) = (ld << 64, lower * upper);
            for up in [false, true] {
                let q = if up { num.div_ceil(den) } else { num / den };
                let want = u64::try_from(q).ok();
                assert_eq!(
                    amount_delta_a(lower, upper, l, up),
                    want,
                    "{lower} {upper} {l} {up}"
                );
                assert_eq!(amount_delta_a(upper, lower, l, up), want);
                if want.is_some() {
                    some += 1;
                } else {
                    none += 1;
                }
            }
        }
        assert!(some > 10_000 && none > 1_000, "some {some}, none {none}");
        // By hand: `L = 2⁶⁴`, `[2⁶⁴ − 999, 2⁶⁴]`: `999·2⁶⁴/(2⁶⁴ − 999)` is
        // 999 and a hair, down 999, up 1,000.
        assert_eq!(amount_delta_a(Q64 - 999, Q64, Q64, false), Some(999));
        assert_eq!(amount_delta_a(Q64 - 999, Q64, Q64, true), Some(1_000));
        assert_eq!(amount_delta_a(0, Q64, 1, false), None);
    }

    /// **The early exit of `amount_delta_a` changes no answer.** With
    /// `bits(num) > bits(den) + 64` the quotient does not fit a u64 and the
    /// function answers `None` without dividing: here the same formula
    /// without the shortcut, on prices and liquidities at spread lengths
    /// (the edges of 64 bits included), gives the same result, `None` or a
    /// number.
    #[test]
    fn the_early_exit_of_delta_a_is_the_same_answer() {
        fn without_shortcut(s0: u128, s1: u128, l: u128, up: bool) -> Option<u64> {
            let (lower, upper) = ordered(s0, s1);
            let numerator = U256::mul(l, upper - lower).checked_shl64()?;
            let q = numerator.div_round(&U256::mul(upper, lower), up)?;
            u64::try_from(q.try_u128()?).ok()
        }
        let mut x = Xorshift(0x0DE1_7A00_A000_0001);
        let (mut none, mut some) = (0u32, 0u32);
        for _ in 0..100_000 {
            let (s0, s1, l) = (x.sized_u128(), x.sized_u128(), x.sized_u128());
            for up in [false, true] {
                let want = without_shortcut(s0, s1, l, up);
                assert_eq!(amount_delta_a(s0, s1, l, up), want, "{s0} {s1} {l} {up}");
                if want.is_some() {
                    some += 1;
                } else {
                    none += 1;
                }
            }
        }
        assert!(none > 3_000 && some > 3_000, "none {none}, some {some}");
    }

    /// `√P` after an amount of A against the u128 arithmetic where
    /// `L·√P·2⁶⁴` fits: up, always; B's step down for an input, up for an
    /// output.
    #[test]
    fn next_sqrt_price_rounds_toward_the_pool() {
        let mut x = Xorshift(0x5157_0000_0000_0001);
        for _ in 0..100_000 {
            let sp = 1 + (u128::from(x.next()) >> (x.next() % 64));
            let l = 1 + (u128::from(x.next()) >> (1 + x.next() % 63));
            let amount = x.next() >> (x.next() % 64);
            let Some(lsp) = l.checked_mul(sp).filter(|p| *p < Q64) else {
                continue;
            };
            let num = lsp << 64;
            let product = u128::from(amount) * sp;
            // A in, the price down.
            let den = (l << 64) + product;
            let want = if amount == 0 { sp } else { num.div_ceil(den) };
            assert_eq!(
                next_sqrt_price(sp, l, amount, true, true),
                Some(want),
                "{sp} {l} {amount}"
            );
            // A out, the price up.
            let want = match (l << 64).checked_sub(product) {
                _ if amount == 0 => Some(sp),
                Some(den) if den > 0 => Some(num.div_ceil(den)),
                _ => None,
            };
            assert_eq!(
                next_sqrt_price(sp, l, amount, false, false),
                want,
                "{sp} {l} {amount}"
            );
            // B in, the price up; B out, the price down.
            let step = u128::from(amount) << 64;
            assert_eq!(
                next_sqrt_price(sp, l, amount, true, false),
                sp.checked_add(step / l)
            );
            assert_eq!(
                next_sqrt_price(sp, l, amount, false, true),
                sp.checked_sub(step.div_ceil(l))
            );
        }
        assert_eq!(next_sqrt_price(Q64, 0, 5, true, false), None);
        // By hand, `L = 2⁶⁴` at price 1: 1,000 of A in lands at
        // `2¹²⁸/(2⁶⁴ + 1000)` = `2⁶⁴ − 1000 + ε`, up: `2⁶⁴ − 999`.
        assert_eq!(
            next_sqrt_price(Q64, Q64, 1_000, true, true),
            Some(Q64 - 999)
        );
        assert_eq!(
            next_sqrt_price(Q64, Q64, 1_000, true, false),
            Some(Q64 + 1_000)
        );
        assert_eq!(next_sqrt_price(Q64, 3, 1, true, false), Some(Q64 + Q64 / 3));
        assert_eq!(
            next_sqrt_price(Q64, 3, 1, false, true),
            Some(Q64 - Q64 / 3 - 1)
        );
    }

    /// Steps worked by hand at price 1 with `L = 2⁶⁴`, where a token-B
    /// amount moves `√P` by as many units and every rounding shows as an
    /// atom.
    #[test]
    fn swap_steps_by_hand() {
        // B in, 1,000 short of a far target: `√P` up by 1,000, out
        // `⌊1000·2⁶⁴/(2⁶⁴ + 1000)⌋ = 999`.
        let s = swap_step_exact_in(1_000, 0, Q64, Q64, Q64 + 5_000, false).unwrap();
        assert_eq!(
            s,
            SwapStep {
                amount_in: 1_000,
                amount_out: 999,
                fee: 0,
                next_sqrt_price: Q64 + 1_000
            }
        );
        // With 0.3 %: 997 move the price, 3 are the fee.
        let s = swap_step_exact_in(1_000, 3_000, Q64, Q64, Q64 + 5_000, false).unwrap();
        assert_eq!(
            s,
            SwapStep {
                amount_in: 997,
                amount_out: 996,
                fee: 3,
                next_sqrt_price: Q64 + 997
            }
        );
        // The target at 500: reached, the fee `⌈500·3000/997000⌉ = 2` on
        // what went in, not on what was left.
        let s = swap_step_exact_in(1_000, 3_000, Q64, Q64, Q64 + 500, false).unwrap();
        assert_eq!(
            s,
            SwapStep {
                amount_in: 500,
                amount_out: 499,
                fee: 2,
                next_sqrt_price: Q64 + 500
            }
        );
        // A in: the price lands at `2⁶⁴ − 999` (rounded up), 999 of B out,
        // and the 1,000 of A it takes to get there rounded up.
        let s = swap_step_exact_in(1_000, 0, Q64, Q64, Q64 - 1_000_000, true).unwrap();
        assert_eq!(
            s,
            SwapStep {
                amount_in: 1_000,
                amount_out: 999,
                fee: 0,
                next_sqrt_price: Q64 - 999
            }
        );
        // `L = 2⁶³`: an atom of B moves `√P` by two units. A target one unit
        // away costs exactly that atom (rounded up): the step stops on the
        // target, it does not ride the atom on to `2⁶⁴ + 2`.
        let s = swap_step_exact_in(1, 0, Q64 / 2, Q64, Q64 + 1, false).unwrap();
        assert_eq!(
            s,
            SwapStep {
                amount_in: 1,
                amount_out: 0,
                fee: 0,
                next_sqrt_price: Q64 + 1
            }
        );
        assert_eq!(next_sqrt_price(Q64, Q64 / 2, 1, true, false), Some(Q64 + 2));
        // A target `Δa` of 1,000,001 (rounded up) that 1,000 do not reach.
        assert_eq!(
            amount_delta_a(Q64 - 1_000_000, Q64, Q64, true),
            Some(1_000_001)
        );
        assert_eq!(
            swap_step_exact_in(1_000, 1_000_000, Q64, Q64, Q64 + 5, false),
            None
        );
    }

    /// What every step holds, on pools at random depths and prices: the
    /// price moves toward the target and no further; a step that reaches it
    /// takes the delta to it rounded up and a fee on that, and one that
    /// does not takes everything; what comes out is the other delta rounded
    /// down; more in never gives less out.
    #[test]
    fn every_swap_step_keeps_the_program_s_books() {
        let mut x = Xorshift(0x57E9_0000_0000_0001);
        let (mut reached, mut short) = (0u32, 0u32);
        for _ in 0..30_000 {
            let tick = (x.next() % 400_001) as i32 - 200_000;
            let sp = price_at(tick) + u128::from(x.next() % 1_000);
            let l = u128::from(x.next()) >> (x.next() % 64) << (x.next() % 40);
            if l == 0 {
                continue;
            }
            let a_to_b = x.next().is_multiple_of(2);
            let span = 1 + (x.next() % 3_000) as i32;
            let target_tick = if a_to_b { tick - span } else { tick + span + 1 };
            let target = price_at(target_tick.clamp(MIN_TICK, MAX_TICK));
            let fee_rate = (x.next() % 30_001) as u32;
            for shift in [40, 30, 20, 10, 0] {
                let remaining = x.next() >> shift | 1;
                let Some(s) = swap_step_exact_in(remaining, fee_rate, l, sp, target, a_to_b) else {
                    continue;
                };
                let calc = u128::from(remaining) * (FEE_DEN - u128::from(fee_rate)) / FEE_DEN;
                let (lo, hi) = ordered(sp, target);
                assert!((lo..=hi).contains(&s.next_sqrt_price));
                type Delta = fn(u128, u128, u128, bool) -> Option<u64>;
                let (delta_in, delta_out): (Delta, Delta) = if a_to_b {
                    (amount_delta_a, amount_delta_b)
                } else {
                    (amount_delta_b, amount_delta_a)
                };
                assert_eq!(
                    Some(s.amount_out),
                    delta_out(sp, s.next_sqrt_price, l, false)
                );
                assert_eq!(Some(s.amount_in), delta_in(sp, s.next_sqrt_price, l, true));
                assert!(u128::from(s.amount_in) <= calc);
                if s.next_sqrt_price == target {
                    let fee = (u128::from(s.amount_in) * u128::from(fee_rate))
                        .div_ceil(FEE_DEN - u128::from(fee_rate));
                    assert_eq!(u128::from(s.fee), fee);
                    assert!(s.amount_in + s.fee <= remaining);
                    reached += 1;
                } else {
                    assert_eq!(s.amount_in + s.fee, remaining);
                    short += 1;
                }
            }
        }
        assert!(
            reached > 1_000 && short > 1_000,
            "reached {reached}, short {short}"
        );
        // Monotone in the input on one pool, up to the target and past it
        // (the step stops there).
        let (sp, l) = (price_at(-23_000), 3u128 << 40);
        let target = price_at(-23_064);
        let mut last = 0;
        let mut at_target = 0;
        for amount in (0..64).map(|k| 1u64 << k).chain([u64::MAX]) {
            let s = swap_step_exact_in(amount, 3_000, l, sp, target, true).unwrap();
            assert!(s.amount_out >= last, "{amount}: {} < {last}", s.amount_out);
            last = s.amount_out;
            at_target += u32::from(s.next_sqrt_price == target);
        }
        assert!(at_target > 20, "{at_target}");
        assert_eq!(Some(last), amount_delta_b(sp, target, l, false));
    }

    /// Exact-out steps by hand at price 1, `L = 2⁶⁴`: 999 of B owed moves
    /// `√P` down by 999 (the step up for an output) and takes the 1,000 of A
    /// it costs rounded up, plus `⌈1000·3000/997000⌉ = 4` of fee; a target
    /// 500 away is reached, and the output stops there.
    #[test]
    fn exact_out_steps_by_hand() {
        let s = swap_step_exact_out(999, 3_000, Q64, Q64, Q64 - 1_000_000, true).unwrap();
        assert_eq!(
            s,
            SwapStep {
                amount_in: 1_000,
                amount_out: 999,
                fee: 4,
                next_sqrt_price: Q64 - 999
            }
        );
        let s = swap_step_exact_out(999, 0, Q64, Q64, Q64 + 500, false).unwrap();
        assert_eq!(s.next_sqrt_price, Q64 + 500);
        assert_eq!(s.amount_in, 500);
        assert_eq!(
            Some(s.amount_out),
            amount_delta_a(Q64, Q64 + 500, Q64, false)
        );
        assert_eq!(s.fee, 0);
        assert_eq!(
            swap_step_exact_out(1, 1_000_000, Q64, Q64, Q64 + 5, false),
            None
        );
    }

    /// The exact-out step is the exact-in one read backwards, on pools at
    /// random depths and prices: what it charges for an output buys at least
    /// that output in, and never two atoms of output less; reaching the
    /// target owes the output delta to it rounded down.
    #[test]
    fn an_exact_out_step_is_paid_by_its_own_input() {
        let mut x = Xorshift(0xE0E0_0000_0000_0001);
        let (mut reached, mut short) = (0u32, 0u32);
        for _ in 0..30_000 {
            let tick = (x.next() % 200_001) as i32 - 100_000;
            let sp = price_at(tick);
            let l = u128::from(x.next()) >> (x.next() % 40) << (x.next() % 30);
            if l == 0 {
                continue;
            }
            let a_to_b = x.next().is_multiple_of(2);
            let span = 1 + (x.next() % 2_000) as i32;
            let target_tick = if a_to_b { tick - span } else { tick + span };
            let target = price_at(target_tick);
            let fee_rate = (x.next() % 30_001) as u32;
            let owed = x.next() >> (20 + x.next() % 44) | 1;
            let Some(s) = swap_step_exact_out(owed, fee_rate, l, sp, target, a_to_b) else {
                continue;
            };
            assert!(s.amount_out <= owed);
            let (lo, hi) = ordered(sp, target);
            assert!((lo..=hi).contains(&s.next_sqrt_price));
            if s.next_sqrt_price == target {
                reached += 1;
                let to_target = if a_to_b {
                    amount_delta_b(sp, target, l, false)
                } else {
                    amount_delta_a(sp, target, l, false)
                };
                assert_eq!(Some(s.amount_out), to_target);
            } else {
                short += 1;
                let gross = s.amount_in + s.fee;
                if let Some(back) = swap_step_exact_in(gross, fee_rate, l, sp, target, a_to_b) {
                    assert!(
                        back.amount_out + 1 >= s.amount_out,
                        "{owed}: {back:?} {s:?}"
                    );
                }
            }
        }
        assert!(
            reached > 1_000 && short > 1_000,
            "reached {reached}, short {short}"
        );
    }

    #[test]
    fn apply_delta_saturates_both_ways() {
        assert_eq!(apply_delta(10, 5), 15);
        assert_eq!(apply_delta(10, -5), 5);
        assert_eq!(apply_delta(10, -11), 0);
        assert_eq!(apply_delta(u128::MAX - 1, 5), u128::MAX);
        assert_eq!(
            apply_delta(u128::MAX, i128::MIN),
            u128::MAX - (1u128 << 127)
        );
    }

    /// A turn drawn: the price, the target, the liquidity, the rate, the
    /// way. Prices over the whole scale, targets near and far, liquidity of
    /// any size that has one, rates to the whole.
    fn turn_drawn(x: &mut Xorshift) -> (u128, u128, u128, u32, bool) {
        let tick = match x.next() % 8 {
            0 => MIN_TICK + (x.next() % 50) as i32,
            1 => MAX_TICK - (x.next() % 50) as i32,
            2 | 3 => (x.next() % 887_001) as i32 - 443_500,
            _ => (x.next() % 200_001) as i32 - 100_000,
        };
        let price = price_at(tick) + u128::from(x.next() % 1_000);
        let span = match x.next() % 8 {
            0 => 0,
            1 => 800_000,
            _ => 1 + (x.next() % 3_000) as i32,
        };
        let a_to_b = x.next().is_multiple_of(2);
        let to = if a_to_b { tick - span } else { tick + span + 1 };
        let target = price_at(to.clamp(MIN_TICK, MAX_TICK));
        let target = if (a_to_b && target > price) || (!a_to_b && target < price) {
            price
        } else {
            target
        };
        let l = match x.next() % 8 {
            0 => x.u128() >> (x.next() % 128),
            1 => 0,
            _ => u128::from(x.next()) >> (x.next() % 64) << (x.next() % 40),
        };
        let rate = match x.next() % 8 {
            0 => 0,
            1 => 999_999,
            2 => (x.next() % 1_000_000) as u32,
            _ => (x.next() % 100_001) as u32,
        };
        (price, target, l, rate, a_to_b)
    }

    /// **A turn crossed whole, by comparing, is the step's**: what a turn
    /// takes with its fee and what it pays are what decides whether a step
    /// reaches its target, at that amount, one under and one over it and at
    /// amounts drawn; where it does, they are what the step moves. Where
    /// the input to the target is past a u64 no amount reaches it, nor does
    /// the price land on it. One that falls short is the last turn's, to
    /// the atom, where there is a number and where there is none.
    #[test]
    fn a_turn_is_crossed_by_comparing_as_the_step_crosses_it() {
        let mut x = Xorshift(0xC405_5ED0_0000_0001);
        let (mut reached, mut short, mut open, mut none) = (0u32, 0u32, 0u32, 0u32);
        for _ in 0..60_000 {
            let (price, target, l, rate, a_to_b) = turn_drawn(&mut x);
            let step = |left: u64| swap_step_exact_in(left, rate, l, price, target, a_to_b);
            let whole = whole_turn(l, price, target, a_to_b);
            let input = turn_input(l, price, target, a_to_b);
            if let Some((needs, _)) = whole {
                assert_eq!(input, Some(needs));
            }
            let takes = input.and_then(|n| n.checked_add(crate::laid::charged(n, rate)?));
            let mut lefts = vec![1, u64::MAX, x.next() >> (x.next() % 64), x.next() >> 30];
            if let Some(takes) = takes {
                lefts.extend([takes.saturating_sub(1), takes, takes.saturating_add(1)]);
            }
            for left in lefts.into_iter().filter(|left| *left > 0) {
                let reaches = takes.is_some_and(|takes| left >= takes);
                if reaches {
                    let Some((needs, pays)) = whole else {
                        assert_eq!(step(left), None);
                        continue;
                    };
                    reached += 1;
                    let fee = takes.unwrap() - needs;
                    let want = SwapStep {
                        amount_in: needs,
                        amount_out: pays,
                        fee,
                        next_sqrt_price: target,
                    };
                    assert_eq!(step(left), Some(want), "{left}");
                    continue;
                }
                open += u32::from(input.is_none());
                match (step(left), last_turn_in(left, rate, l, price, a_to_b)) {
                    (Some(step), Some((paid, fee))) => {
                        short += 1;
                        assert_ne!(step.next_sqrt_price, target, "{left}");
                        assert_eq!((step.amount_out, step.fee), (paid, fee), "{left}");
                        assert_eq!(step.amount_in + step.fee, left);
                    }
                    (step, last) => {
                        none += 1;
                        assert_eq!((step, last), (None, None), "{left}");
                    }
                }
            }
        }
        assert!(
            reached > 20_000 && short > 20_000 && open > 1_000 && none > 100,
            "{reached} {short} {open} {none}"
        );
    }

    /// **The same of an exact output**: a step reaches its target where the
    /// output owed is not under what the turn pays; short of it the last
    /// turn takes what the step takes, with its fee on top.
    #[test]
    fn an_exact_output_crosses_a_turn_by_comparing_too() {
        let mut x = Xorshift(0xC405_5ED0_0000_0002);
        let (mut reached, mut short) = (0u32, 0u32);
        for _ in 0..60_000 {
            let (price, target, l, rate, a_to_b) = turn_drawn(&mut x);
            let Some((needs, pays)) = whole_turn(l, price, target, a_to_b) else {
                continue;
            };
            let Some(fee) = crate::laid::charged(needs, rate) else {
                continue;
            };
            let step = |owed: u64| swap_step_exact_out(owed, rate, l, price, target, a_to_b);
            let drawn = x.next() >> (x.next() % 64);
            for owed in [
                1,
                pays.saturating_sub(1),
                pays,
                pays.saturating_add(1),
                drawn,
            ] {
                if owed == 0 {
                    continue;
                }
                if owed >= pays {
                    reached += 1;
                    let want = SwapStep {
                        amount_in: needs,
                        amount_out: pays,
                        fee,
                        next_sqrt_price: target,
                    };
                    assert_eq!(step(owed), Some(want), "{owed}");
                    continue;
                }
                // A step that pays less than it owes short of its target is
                // the loop's to stop at: the last turn is none.
                let want = step(owed).filter(|step| step.amount_out == owed);
                let got = last_turn_out(owed, rate, l, price, a_to_b);
                assert_eq!(got, want.map(|s| (s.amount_in, s.fee)), "{owed}");
                short += u32::from(got.is_some());
            }
        }
        assert!(reached > 10_000 && short > 10_000, "{reached} {short}");
    }

    /// A price after an amount of token B, and a delta of token A whose two
    /// prices multiply past 128 bits, are what one division of the whole
    /// gives.
    #[test]
    fn short_divisions_are_the_long_ones() {
        let mut x = Xorshift(0xC405_5ED0_0000_0003);
        let mut long = 0;
        for _ in 0..100_000 {
            let (price, target, l, _, _) = turn_drawn(&mut x);
            let amount = x.next() >> (x.next() % 64);
            let moved = u128::from(amount) << 64;
            let want = |is_input| {
                if l == 0 {
                    None
                } else if is_input {
                    price.checked_add(moved / l)
                } else {
                    price.checked_sub(moved.div_ceil(l))
                }
            };
            for is_input in [true, false] {
                assert_eq!(
                    next_sqrt_price_from_b(price, l, amount, is_input),
                    want(is_input)
                );
            }
            let (lower, upper) = ordered(price, target);
            let numerator = U256::mul(l, upper - lower).checked_shl64();
            for up in [false, true] {
                let want = numerator
                    .and_then(|n| n.div_round(&U256::mul(upper, lower), up))
                    .and_then(|q| u64::try_from(q.try_u128()?).ok());
                assert_eq!(amount_delta_a(price, target, l, up), want);
                long += u32::from(U256::mul(upper, lower).try_u128().is_none());
            }
        }
        assert!(long > 10_000, "{long}");
    }
}
