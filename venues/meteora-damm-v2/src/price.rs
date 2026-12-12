//! **What a swap on a pool pays**: the program's arithmetic, on numbers.
//!
//! A swap is charged one fee, a numerator over 10⁹: the pool's base fee
//! at the clock (flat, or on a schedule), plus the variable fee of a pool
//! that has a dynamic one, capped. The pool says which token it is taken
//! in. Taken from the input, the pool prices what is left; taken from the
//! output, the pool prices the whole input and the trader receives the
//! rest.
//!
//! The pool prices on one of two curves:
//!
//! - **one position between two prices** (`√P` in Q64.64, liquidity `L`):
//!   token a in moves the price down to `⌈L·√P / (L + Δa·√P)⌉` and pays
//!   `⌊L·(√P − √P′) / 2¹²⁸⌋` of b; token b in moves it up by
//!   `⌊Δb·2¹²⁸ / L⌋` and pays `⌊L·(√P′ − √P) / (√P·√P′)⌋` of a. A swap
//!   that would leave the range is refused whole;
//! - **a constant product on the tracked amounts**, on a compounding
//!   pool: `⌊out·in / (reserve + in)⌋`. After the swap the program writes
//!   the pool's price from what it then tracks, `⌊√⌊b·2¹²⁸ / a⌋⌋`
//!   ([`constant_product_sqrt_price`]): a swap that would leave nothing
//!   tracked of token a divides by nothing, and is refused whole.
//!
//! A pinned output is the same curves the other way, each division
//! rounded against the trader.
//!
//! A pool with a dynamic fee counts the bins between prices after every
//! swap, on either curve: from the reference to the price the swap
//! leaves, and from the price it started at. A count the program cannot
//! take refuses the swap.
//!
//! Everything is priced on what the pool tracks of each token, which the
//! swap must leave a balance: the vaults hold more, by the fees nobody
//! collected, and none of that is the pool's to pay with.
//!
//! Nothing here reads an account.

use dad_num::{div_rem_u128, U256};
use dad_venue::{Clock, Refusal};

use crate::accounts::{
    Activation, BaseFeeMode, CollectFeeMode, DynamicFee, Layout, PoolState, Terms,
};

mod spot;

/// What a fee numerator is over.
pub const FEE_DENOMINATOR: u64 = 1_000_000_000;
const MAX_BASIS_POINT: u64 = 10_000;
const ONE_Q64: u128 = 1 << 64;
/// The first exponent the program's power does not take: it reads
/// nineteen bits of one.
const POW_EXPONENTS: u32 = 0x80000;

const ARITHMETIC: Refusal = Refusal::Degenerate("the pool's fee does not compute");
/// Why a swap that gives token b has no quote and no leg while the rate
/// limiter runs: its fee is a function of its size that this module does
/// not compute, and the program takes such a swap only with the
/// instructions sysvar as a fifteenth account, which the leg does not
/// name, and only where no instruction before it in the transaction names
/// the pool.
pub(crate) const RATE_LIMITED: &str = "a swap inside the rate limiter's window";

/// **The variable fee** of a volatility accumulator:
/// `⌈control · (accumulator · bin step)² / 10¹¹⌉`. `None` where the
/// program's arithmetic overflows.
pub fn variable_fee(volatility_accumulator: u128, bin_step: u16, control: u32) -> Option<u128> {
    let square = volatility_accumulator
        .checked_mul(u128::from(bin_step))?
        .checked_pow(2)?;
    Some(
        square
            .checked_mul(u128::from(control))?
            .checked_add(99_999_999_999)?
            / 100_000_000_000,
    )
}

/// **A scheduled fee at `period`**, which stops at `periods`: linear,
/// `cliff − period · reduction`; exponential,
/// `cliff · (1 − reduction / 10⁴)^period`. `None` where the program's
/// arithmetic stops: a linear schedule that goes below zero, a power that
/// truncates to nothing.
pub fn scheduled_fee(
    cliff: u64,
    periods: u16,
    reduction: u64,
    period: u64,
    exponential: bool,
) -> Option<u64> {
    let period = period.min(u64::from(periods));
    if !exponential {
        return cliff.checked_sub(reduction.checked_mul(period)?);
    }
    if reduction == 0 {
        return Some(cliff);
    }
    let rate = (u128::from(reduction) << 64) / u128::from(MAX_BASIS_POINT);
    let power = pow(ONE_Q64.checked_sub(rate)?, u32::try_from(period).ok()?)?;
    u64::try_from(power.checked_mul(u128::from(cliff))? >> 64).ok()
}

/// The program's power of a Q64.64 base below one: one bit of the exponent
/// at a time from the lowest, every product truncated. The order of the
/// truncations is the number. A square of a number below one fits, so the
/// squares past the exponent's last bit, which the program takes all the
/// same, change nothing. A base of one or more has no power here: its
/// first product does not fit.
fn pow(base: u128, exponent: u32) -> Option<u128> {
    if exponent == 0 {
        return Some(ONE_Q64);
    }
    if exponent >= POW_EXPONENTS {
        return None;
    }
    let (mut squared, mut result, mut left) = (base, ONE_Q64, exponent);
    loop {
        if left & 1 != 0 {
            result = result.checked_mul(squared)? >> 64;
        }
        left >>= 1;
        if left == 0 {
            break;
        }
        squared = squared.checked_mul(squared)? >> 64;
    }
    (result != 0).then_some(result)
}

/// **A fee taken out of `amount`**: `⌈amount · fee / 10⁹⌉`, and what is
/// left: `(amount − fee, fee)`.
pub fn excluded_fee(fee_numerator: u64, amount: u64) -> Option<(u64, u64)> {
    let fee = if fee_numerator <= FEE_DENOMINATOR {
        // In two parts, the whole billions of the amount and the rest: no
        // product past a u64, and at most the amount.
        let (billions, rest) = (amount / FEE_DENOMINATOR, amount % FEE_DENOMINATOR);
        billions * fee_numerator + (rest * fee_numerator).div_ceil(FEE_DENOMINATOR)
    } else {
        let product = u128::from(amount) * u128::from(fee_numerator);
        u64::try_from(product.div_ceil(u128::from(FEE_DENOMINATOR))).ok()?
    };
    Some((amount.checked_sub(fee)?, fee))
}

/// **The amount whose fee leaves `amount`**: `⌈amount · 10⁹ / (10⁹ −
/// fee)⌉`, and the fee: `(gross, gross − amount)`.
pub fn included_fee(fee_numerator: u64, amount: u64) -> Option<(u64, u64)> {
    let rest = u128::from(FEE_DENOMINATOR.checked_sub(fee_numerator)?);
    let (q, r) = div_rem_u128(u128::from(amount) * u128::from(FEE_DENOMINATOR), rest)?;
    let gross = u64::try_from(q + u128::from(r != 0)).ok()?;
    Some((gross, gross.checked_sub(amount)?))
}

/// The token a between two prices: `L · (√U − √L) / (√L · √U)`, rounded
/// up where `up`. `None` past a u64, and for a price of zero.
pub fn delta_a(lower: u128, upper: u128, liquidity: u128, up: bool) -> Option<u64> {
    let numerator = U256::mul(liquidity, upper.checked_sub(lower)?);
    let denominator = U256::mul(lower, upper);
    // Past 128 bits, by one price and then by the other, each rounded the
    // way the whole is: the same quotient of two short divisions.
    let q = if denominator.try_u128().is_some() {
        numerator.div_round(&denominator, up)?
    } else {
        let by_upper = numerator.div_round(&U256::from(upper), up)?;
        by_upper.div_round(&U256::from(lower), up)?
    };
    u64::try_from(q.try_u128()?).ok()
}

/// The token b between two prices: `L · (√U − √L) / 2¹²⁸`, rounded up
/// where `up`. `None` past a u64.
pub fn delta_b(lower: u128, upper: u128, liquidity: u128, up: bool) -> Option<u64> {
    let (high, low) = U256::mul(liquidity, upper.checked_sub(lower)?).parts();
    let amount = if up && low != 0 {
        high.checked_add(1)?
    } else {
        high
    };
    u64::try_from(amount).ok()
}

/// The price after `amount` of token a comes in: `⌈L·√P / (L + Δa·√P)⌉`.
fn next_from_a_in(sqrt_price: u128, liquidity: u128, amount: u64) -> Option<u128> {
    if amount == 0 {
        return Some(sqrt_price);
    }
    let denominator =
        U256::mul(u128::from(amount), sqrt_price).checked_add(&U256::from(liquidity))?;
    U256::mul(liquidity, sqrt_price)
        .div_round(&denominator, true)?
        .try_u128()
}

/// The price after `amount` of token a goes out: `⌈L·√P / (L − Δa·√P)⌉`.
/// `None` where the output takes all the liquidity there is.
fn next_from_a_out(sqrt_price: u128, liquidity: u128, amount: u64) -> Option<u128> {
    if amount == 0 {
        return Some(sqrt_price);
    }
    let denominator =
        U256::from(liquidity).checked_sub(&U256::mul(u128::from(amount), sqrt_price))?;
    U256::mul(liquidity, sqrt_price)
        .div_round(&denominator, true)?
        .try_u128()
}

/// The price after `amount` of token b comes in: `√P + ⌊Δb·2¹²⁸ / L⌋`.
fn next_from_b_in(sqrt_price: u128, liquidity: u128, amount: u64) -> Option<u128> {
    let step = U256::from_parts(u128::from(amount), 0).div_round(&U256::from(liquidity), false)?;
    step.checked_add(&U256::from(sqrt_price))?.try_u128()
}

/// The price after `amount` of token b goes out: `√P − ⌈Δb·2¹²⁸ / L⌉`.
fn next_from_b_out(sqrt_price: u128, liquidity: u128, amount: u64) -> Option<u128> {
    let step = U256::from_parts(u128::from(amount), 0).div_round(&U256::from(liquidity), true)?;
    U256::from(sqrt_price).checked_sub(&step)?.try_u128()
}

/// **Whether the program can count the bins between two prices** of a
/// pool with a dynamic fee, as it does after a swap, and carry the count
/// where it goes. The count is `⌊(⌊upper · 2⁶⁴ / lower⌋ − 2⁶⁴) / bin
/// step⌋`, doubled. The ratio must fit 128 bits, which it does where
/// `⌊upper / 2⁶⁴⌋` is under the lower price; neither the lower price nor
/// the bin step may be zero; and the doubling must fit. The count from
/// the reference is then taken in basis points, times 10⁴, and added
/// `onto` the volatility reference: both within 128 bits, or the swap
/// fails. The count from the price before goes nowhere: `onto` is `None`.
///
/// With a bin step of a million or more and a volatility reference under
/// 2¹²⁷ no two prices have bins enough to overflow anything, and the
/// ratio is not computed: the program writes a bin step of
/// 1,844,674,407,370,955 and a reference no accumulator's maximum lets
/// past 2³² or so.
fn bins_count(bin_step: u128, a: u128, b: u128, onto: Option<u128>) -> bool {
    let (lower, upper) = (a.min(b), a.max(b));
    if lower == 0 || bin_step == 0 || (upper >> 64) >= lower {
        return false;
    }
    if bin_step >= BIN_STEP_NEVER_OVERFLOWS && onto.is_none_or(|onto| onto >> 127 == 0) {
        return true;
    }
    let Some(ratio) = U256::from_parts(upper >> 64, upper << 64)
        .div_round(&U256::from(lower), false)
        .and_then(|ratio| ratio.try_u128())
    else {
        return false;
    };
    // The ratio of an upper price to a lower one is one or more.
    let Some(twice) = ratio
        .checked_sub(ONE_Q64)
        .and_then(|over| (over / bin_step).checked_mul(2))
    else {
        return false;
    };
    match onto {
        None => true,
        Some(onto) => twice
            .checked_mul(u128::from(MAX_BASIS_POINT))
            .and_then(|added| added.checked_add(onto))
            .is_some(),
    }
}

/// The bin step from which no count overflows: a count is under
/// `2¹²⁸ / bin step`, so under 2¹⁰⁸ here, under 2¹²³ doubled and in basis
/// points, and under 2¹²⁸ on a reference under 2¹²⁷.
const BIN_STEP_NEVER_OVERFLOWS: u128 = 1 << 20;

/// `⌊√n⌋`, for an `n` under 2²⁵⁴; `None` from 2²⁵⁴ on.
///
/// Up to 128 bits it is the integer's own root. Past them: the root of
/// the top 128 bits, taken at an even shift, is under the root by less
/// than one part in 2⁶³. One step from it, `⌊(x + ⌊n / x⌋) / 2⌋`, is
/// never under the root rounded down, and over it by one at most, where
/// `n` is just short of a square; its square says which.
fn sqrt_floor(n: &U256) -> Option<u128> {
    let bits = n.bits();
    if bits <= 128 {
        return n.try_u128().map(u128::isqrt);
    }
    if bits > 254 {
        return None;
    }
    // Even, and enough to bring `n` into 128 bits: from 2 to 126.
    let shift = (bits - 127) & !1;
    let top = n.shr(shift).try_u128()?;
    // A root of 64 bits, moved up by 1 to 63.
    let near = top.isqrt().checked_shl(shift / 2)?;
    let quotient = n.div_round(&U256::from(near), false)?.try_u128()?;
    // Their mean, without their sum: `near` is even, by its shift.
    let root = near / 2 + quotient / 2;
    if U256::mul(root, root) > *n {
        root.checked_sub(1)
    } else {
        Some(root)
    }
}

/// **The square-root price of a constant product that tracks `a` and
/// `b`**, in Q64.64, as the program writes it after a swap:
/// `⌊√⌊b · 2¹²⁸ / a⌋⌋`. `None` where the pool tracks nothing of token a:
/// the program divides by it, and the swap fails.
pub fn constant_product_sqrt_price(a: u64, b: u64) -> Option<u128> {
    let ratio = U256::from_parts(u128::from(b), 0).div_round(&U256::from(a), false)?;
    sqrt_floor(&ratio)
}

/// The curve a swap moves on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Curve {
    /// One position between `min` and `max`.
    Concentrated {
        sqrt_price: u128,
        liquidity: u128,
        min: u128,
        max: u128,
    },
    /// A constant product on the amounts the pool tracks.
    Compounding { a: u64, b: u64 },
}

impl Curve {
    /// What `amount` in pays, before any fee on the output, and the price
    /// after it on a pool that has one. `None` is a swap the program
    /// refuses: out of the range, or past its arithmetic.
    fn output(&self, amount: u64, a_to_b: bool) -> Option<(u64, Option<u128>)> {
        match *self {
            Curve::Concentrated {
                sqrt_price,
                liquidity,
                min,
                max,
            } => {
                if a_to_b {
                    let next = next_from_a_in(sqrt_price, liquidity, amount)?;
                    (next >= min)
                        .then(|| delta_b(next, sqrt_price, liquidity, false))?
                        .map(|out| (out, Some(next)))
                } else {
                    let next = next_from_b_in(sqrt_price, liquidity, amount)?;
                    (next <= max)
                        .then(|| delta_a(sqrt_price, next, liquidity, false))?
                        .map(|out| (out, Some(next)))
                }
            }
            Curve::Compounding { a, b } => {
                let (reserve_in, reserve_out) = if a_to_b { (a, b) } else { (b, a) };
                let after = u128::from(reserve_in.checked_add(amount)?);
                let (out, _) = div_rem_u128(u128::from(reserve_out) * u128::from(amount), after)?;
                Some((u64::try_from(out).ok()?, None))
            }
        }
    }

    /// What `amount` out takes, rounded up as the program rounds, and the
    /// price after it.
    fn input(&self, amount: u64, a_to_b: bool) -> Option<(u64, Option<u128>)> {
        match *self {
            Curve::Concentrated {
                sqrt_price,
                liquidity,
                min,
                max,
            } => {
                if a_to_b {
                    let next = next_from_b_out(sqrt_price, liquidity, amount)?;
                    (next >= min)
                        .then(|| delta_a(next, sqrt_price, liquidity, true))?
                        .map(|input| (input, Some(next)))
                } else {
                    let next = next_from_a_out(sqrt_price, liquidity, amount)?;
                    (next <= max)
                        .then(|| delta_b(sqrt_price, next, liquidity, true))?
                        .map(|input| (input, Some(next)))
                }
            }
            Curve::Compounding { a, b } => {
                let (reserve_in, reserve_out) = if a_to_b { (a, b) } else { (b, a) };
                let left = u128::from(reserve_out.checked_sub(amount)?);
                let (input, over) =
                    div_rem_u128(u128::from(reserve_in) * u128::from(amount), left)?;
                // A remainder means a divisor of two or more.
                Some((u64::try_from(input + u128::from(over != 0)).ok()?, None))
            }
        }
    }
}

/// What a pool tracks of each token, and the curve it prices on: what a
/// swap is priced on and paid out of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tracked {
    pub a: u64,
    pub b: u64,
    pub curve: Curve,
}

impl Tracked {
    /// **The reserves of `pool` as a swap finds them.** A compounding pool
    /// prices on the amounts its account tracks. Any other pool prices on
    /// its one position, and a pool from before the tracked amounts has
    /// them written from that position first, as the program does.
    /// [`Refusal::NoDepth`] for a pool with no liquidity, and for a
    /// position with no price.
    pub fn of(pool: &PoolState, terms: &Terms) -> Result<Tracked, Refusal> {
        Tracked::with(pool, terms, || amounts(pool))
    }

    /// The same, where `amounts` are those of its position.
    fn with(
        pool: &PoolState,
        terms: &Terms,
        amounts: impl FnOnce() -> Option<(u64, u64)>,
    ) -> Result<Tracked, Refusal> {
        // Every swap shares its fee out over the pool's liquidity, on
        // either curve: with none the program divides by nothing.
        if pool.liquidity == 0 {
            return Err(Refusal::NoDepth);
        }
        if terms.collect == CollectFeeMode::Compounding {
            return Ok(Tracked {
                a: pool.token_a_amount,
                b: pool.token_b_amount,
                curve: Curve::Compounding {
                    a: pool.token_a_amount,
                    b: pool.token_b_amount,
                },
            });
        }
        if pool.sqrt_price == 0 {
            return Err(Refusal::NoDepth);
        }
        let (a, b) = if terms.layout == Layout::BeforeTrackedAmounts {
            amounts().ok_or(Refusal::NoDepth)?
        } else {
            (pool.token_a_amount, pool.token_b_amount)
        };
        Ok(Tracked {
            a,
            b,
            curve: Curve::Concentrated {
                sqrt_price: pool.sqrt_price,
                liquidity: pool.liquidity,
                min: pool.sqrt_min_price,
                max: pool.sqrt_max_price,
            },
        })
    }
}

/// What the position of `pool` holds of each token, as the program writes
/// it on a pool from before the tracked amounts.
fn amounts(pool: &PoolState) -> Option<(u64, u64)> {
    let a = delta_a(pool.sqrt_price, pool.sqrt_max_price, pool.liquidity, true)?;
    let b = delta_b(pool.sqrt_min_price, pool.sqrt_price, pool.liquidity, true)?;
    Some((a, b))
}

/// **What a swap is priced on that no clock moves**, worked out once for a
/// state of the pool: what a pool from before the tracked amounts holds,
/// its variable fee, and the fee of each way where it stands still: from
/// the point a schedule ends at, or a window, and before it on a pool
/// whose schedule is in price.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Standing {
    amounts: Option<(u64, u64)>,
    /// The point from which the fee is the last one, where there is one,
    /// and that fee, of a swap that gives token a first.
    settles: Option<u64>,
    settled: [Fee; 2],
    /// The fee before that point, where it does not move.
    early: Option<[Fee; 2]>,
}

/// A fee that stands still.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fee {
    /// Over 10⁹.
    At(u64),
    /// It depends on the size of the swap.
    OfTheSize,
    /// It does not compute.
    Fails,
}

impl Standing {
    /// A word of each of its lines.
    pub(crate) fn touch(&self) -> u64 {
        self.settles.unwrap_or(0)
            ^ u64::from(self.amounts.is_some())
            ^ u64::from(self.early.is_some())
    }

    pub fn of(pool: &PoolState, terms: &Terms) -> Standing {
        let fee = &pool.base_fee;
        let (low, high) = fee.second_factor_halves();
        let opens = pool.activation_point;
        let (settles, moves) = match terms.base_fee {
            BaseFeeMode::TimeLinear | BaseFeeMode::TimeExponential => {
                let lasts = fee.second_factor.checked_mul(u64::from(fee.first_factor));
                (lasts.and_then(|lasts| opens.checked_add(lasts)), true)
            }
            BaseFeeMode::RateLimiter => (opens.checked_add(u64::from(low)), false),
            BaseFeeMode::PriceLinear | BaseFeeMode::PriceExponential => {
                (opens.checked_add(u64::from(high)), false)
            }
        };
        // The last two are over past their point.
        let settles = if moves {
            settles
        } else {
            settles.and_then(|last| last.checked_add(1))
        };
        let at = |current: u64| {
            [true, false].map(|a_to_b| match numerator(pool, terms, current, a_to_b) {
                Ok(Some(numerator)) => Fee::At(numerator),
                Ok(None) => Fee::OfTheSize,
                Err(_) => Fee::Fails,
            })
        };
        Standing {
            amounts: match terms.layout {
                Layout::BeforeTrackedAmounts => amounts(pool),
                Layout::TrackedAmounts => None,
            },
            settles,
            settled: settles.map_or([Fee::Fails; 2], at),
            early: (!moves).then(|| at(opens)),
        }
    }

    /// [`numerator`] at `current`, from the point the pool opens at on.
    #[inline]
    fn numerator(
        &self,
        pool: &PoolState,
        terms: &Terms,
        current: u64,
        a_to_b: bool,
    ) -> Result<Option<u64>, Refusal> {
        let fees = match self.settles {
            Some(settles) if current >= settles => &self.settled,
            _ => match &self.early {
                Some(early) => early,
                None => return numerator(pool, terms, current, a_to_b),
            },
        };
        match fees[usize::from(!a_to_b)] {
            Fee::At(numerator) => Ok(Some(numerator)),
            Fee::OfTheSize => Ok(None),
            Fee::Fails => Err(ARITHMETIC),
        }
    }
}

/// The point of `clock` a pool counts in: the slot, or the seconds.
fn point(activation: Activation, clock: &Clock) -> Result<u64, Refusal> {
    match activation {
        Activation::Slot => Ok(clock.slot),
        Activation::Timestamp => seconds(clock),
    }
}

fn seconds(clock: &Clock) -> Result<u64, Refusal> {
    u64::try_from(clock.unix_timestamp).map_err(|_| Refusal::Degenerate("a clock before 1970"))
}

/// **Whether the pool trades at `clock`**: enabled, and past the point it
/// opens at. The point it counts in is the answer.
pub fn open_at(pool: &PoolState, terms: &Terms, clock: &Clock) -> Result<u64, Refusal> {
    if pool.pool_status != 0 {
        return Err(Refusal::Inactive("the pool is disabled"));
    }
    let current = point(terms.activation, clock)?;
    if current < pool.activation_point {
        return Err(Refusal::Inactive("the pool is not open yet"));
    }
    Ok(current)
}

/// The base fee of a pool that is open at `current`. `Ok(None)` inside the
/// rate limiter's window, for a swap that gives token b: there the fee
/// depends on the swap's size.
fn base_fee(
    pool: &PoolState,
    terms: &Terms,
    current: u64,
    a_to_b: bool,
) -> Result<Option<u64>, Refusal> {
    let fee = &pool.base_fee;
    let periods = u64::from(fee.first_factor);
    let schedule = |period: u64, exponential: bool| {
        scheduled_fee(
            fee.cliff_fee_numerator,
            fee.first_factor,
            fee.third_factor,
            period,
            exponential,
        )
        .map(Some)
        .ok_or(ARITHMETIC)
    };
    let (low, high) = fee.second_factor_halves();
    match terms.base_fee {
        BaseFeeMode::TimeLinear | BaseFeeMode::TimeExponential => {
            let frequency = fee.second_factor;
            if frequency == 0 {
                return Ok(Some(fee.cliff_fee_numerator));
            }
            let period = current.saturating_sub(pool.activation_point) / frequency;
            schedule(period, terms.base_fee == BaseFeeMode::TimeExponential)
        }
        BaseFeeMode::RateLimiter => {
            let (duration, max_fee_bps) = (low, high);
            let unset =
                fee.first_factor == 0 && duration == 0 && max_fee_bps == 0 && fee.third_factor == 0;
            let inside =
                u128::from(current) <= u128::from(pool.activation_point) + u128::from(duration);
            if !unset && !a_to_b && inside {
                return Ok(None);
            }
            Ok(Some(fee.cliff_fee_numerator))
        }
        BaseFeeMode::PriceLinear | BaseFeeMode::PriceExponential => {
            let (step_bps, lasts) = (low, high);
            let expiry = pool
                .activation_point
                .checked_add(u64::from(lasts))
                .ok_or(ARITHMETIC)?;
            let period = if current > expiry {
                periods
            } else if pool.sqrt_price <= pool.init_sqrt_price {
                0
            } else {
                let risen = U256::mul(
                    pool.sqrt_price - pool.init_sqrt_price,
                    u128::from(MAX_BASIS_POINT),
                )
                .div_round(&U256::from(pool.init_sqrt_price), false)
                .and_then(|bps| bps.div_round(&U256::from(u128::from(step_bps)), false))
                .ok_or(ARITHMETIC)?;
                risen
                    .try_u128()
                    .map_or(periods, |steps| steps.min(u128::from(periods)) as u64)
            };
            schedule(period, terms.base_fee == BaseFeeMode::PriceExponential)
        }
    }
}

/// **The whole fee a swap is charged at `clock`**, over 10⁹: the base fee
/// and the variable fee, capped. `Ok(None)` where it depends on the size
/// of the swap (the rate limiter's window).
///
/// The refusals are the ones a quote gives for the pool's state: a pool
/// that is disabled or not open yet, a fee that does not compute.
pub fn fee_numerator(
    pool: &PoolState,
    terms: &Terms,
    a_to_b: bool,
    clock: &Clock,
) -> Result<Option<u64>, Refusal> {
    numerator(pool, terms, open_at(pool, terms, clock)?, a_to_b)
}

/// [`fee_numerator`] of a pool that is open at `current`.
fn numerator(
    pool: &PoolState,
    terms: &Terms,
    current: u64,
    a_to_b: bool,
) -> Result<Option<u64>, Refusal> {
    let Some(base) = base_fee(pool, terms, current, a_to_b)? else {
        return Ok(None);
    };
    let variable = match &pool.dynamic_fee {
        Some(dynamic) => variable_fee(
            dynamic.volatility_accumulator,
            dynamic.bin_step,
            dynamic.variable_fee_control,
        )
        .ok_or(ARITHMETIC)?,
        None => 0,
    };
    let whole = variable
        .checked_add(u128::from(base))
        .and_then(|sum| u64::try_from(sum).ok())
        .ok_or(ARITHMETIC)?;
    Ok(Some(whole.min(terms.max_fee_numerator)))
}

/// What a swap pays or takes, and the fee it was charged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Priced {
    /// With the input pinned, what the pool sends; with the output
    /// pinned, what it takes.
    pub amount: u64,
    /// The fee, in atoms of the token it is taken in.
    pub fee: u64,
}

/// **A swap resolved at the clock**: what stays put while its amount
/// moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swap {
    pub a_to_b: bool,
    /// The whole fee, over 10⁹.
    pub fee_numerator: u64,
    /// Whether the fee is taken from the input, or from the output.
    pub fee_on_input: bool,
    tracked: Tracked,
    protocol_fee_percent: u8,
    compounding_fee_bps: u16,
    /// What the protocol has accumulated, and nobody collected, of the
    /// token this swap's fee is taken in.
    protocol_fee_accumulated: u64,
    /// The dynamic fee's tracker as the swap finds it, on a pool that has
    /// one.
    volatility: Option<Volatility>,
    sqrt_price: u128,
}

/// What the bins are counted with and from after a swap, on a pool with a
/// dynamic fee, as the program has them once it has looked at the clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Volatility {
    /// The bin step, in Q64.64.
    bin_step: u128,
    /// The price the bins are counted from.
    sqrt_price_reference: u128,
    /// What the count is added to.
    volatility_reference: u128,
}

impl Volatility {
    /// **The tracker of `dynamic` at `now`, on a pool priced at
    /// `sqrt_price`**, as the program updates it before a swap. Inside the
    /// filter period since the last update it is the written one. From
    /// the end of it the price reference is the pool's own price, and the
    /// volatility reference what the reduction factor keeps of the
    /// accumulator, `⌊accumulator · factor / 10⁴⌋`, until the decay
    /// period, and nothing from then on.
    ///
    /// `None` where the swap fails for it whatever its amount: a reference
    /// price or a bin step of zero, which the count after the swap
    /// divides by, and an accumulator the reduction factor takes past 128
    /// bits.
    fn at(dynamic: &DynamicFee, sqrt_price: u128, now: u64) -> Option<Volatility> {
        // A clock behind the last update is inside the filter period.
        let elapsed = now.saturating_sub(dynamic.last_update_timestamp);
        let (sqrt_price_reference, volatility_reference) =
            if elapsed < u64::from(dynamic.filter_period) {
                (dynamic.sqrt_price_reference, dynamic.volatility_reference)
            } else if elapsed < u64::from(dynamic.decay_period) {
                let kept = dynamic
                    .volatility_accumulator
                    .checked_mul(u128::from(dynamic.reduction_factor))?
                    / u128::from(MAX_BASIS_POINT);
                (sqrt_price, kept)
            } else {
                (sqrt_price, 0)
            };
        (sqrt_price_reference != 0 && dynamic.bin_step_u128 != 0).then_some(Volatility {
            bin_step: dynamic.bin_step_u128,
            sqrt_price_reference,
            volatility_reference,
        })
    }
}

impl Swap {
    /// The swap that gives token a (`a_to_b`) or token b on `pool` at
    /// `clock`, what stands of it worked out now.
    #[cfg(test)]
    pub(crate) fn at(
        pool: &PoolState,
        terms: &Terms,
        a_to_b: bool,
        clock: &Clock,
    ) -> Result<Swap, Refusal> {
        Swap::of(pool, terms, &Standing::of(pool, terms), a_to_b, clock)
    }

    /// The swap that gives token a (`a_to_b`) or token b on `pool` at
    /// `clock`, where `standing` is the pool's.
    #[inline]
    pub(crate) fn of(
        pool: &PoolState,
        terms: &Terms,
        standing: &Standing,
        a_to_b: bool,
        clock: &Clock,
    ) -> Result<Swap, Refusal> {
        let current = open_at(pool, terms, clock)?;
        let fee_numerator = standing
            .numerator(pool, terms, current, a_to_b)?
            .ok_or(Refusal::Unsupported(RATE_LIMITED))?;
        let volatility = match &pool.dynamic_fee {
            Some(dynamic) => {
                Some(Volatility::at(dynamic, pool.sqrt_price, seconds(clock)?).ok_or(ARITHMETIC)?)
            }
            None => None,
        };
        let fee_on_input = terms.collect.fee_on_input(a_to_b);
        // The fee is in the token it is taken from: the one that comes in
        // where it is taken from the input, the one that goes out where it
        // is not.
        let fee_in_a = fee_on_input == a_to_b;
        Ok(Swap {
            a_to_b,
            fee_numerator,
            fee_on_input,
            tracked: Tracked::with(pool, terms, || standing.amounts)?,
            protocol_fee_percent: pool.protocol_fee_percent,
            compounding_fee_bps: pool.compounding_fee_bps,
            protocol_fee_accumulated: if fee_in_a {
                pool.protocol_a_fee
            } else {
                pool.protocol_b_fee
            },
            volatility,
            sqrt_price: pool.sqrt_price,
        })
    }

    /// **The protocol's part of a fee, and the share of it a pool puts
    /// back into what it tracks of token b**, as the program splits a
    /// fee: the protocol's part first, `⌊fee · percent / 100⌋`, then of
    /// the rest the pool's, `⌊rest · bps / 10⁴⌋`, and what is left for its
    /// liquidity.
    ///
    /// `None` where the program's split fails, and the swap with it: a
    /// protocol's part above the fee (a percentage over 100), or a pool's
    /// part above the rest (over 10⁴ basis points). Neither fails on a
    /// fee too small for its part to pass it.
    fn split(&self, fee: u64) -> Option<(u64, u64)> {
        let part = |of: u64, share: u64, whole: u64| match of.checked_mul(share) {
            Some(product) => Some(product / whole),
            None => u64::try_from(u128::from(of) * u128::from(share) / u128::from(whole)).ok(),
        };
        let protocol = part(fee, u64::from(self.protocol_fee_percent), 100)?;
        let rest = fee.checked_sub(protocol)?;
        if self.compounding_fee_bps == 0 {
            return Some((protocol, 0));
        }
        let kept = part(rest, u64::from(self.compounding_fee_bps), MAX_BASIS_POINT)?;
        rest.checked_sub(kept).map(|_| (protocol, kept))
    }

    /// Whether the program can write the swap down: what the pool tracks
    /// of the input grows within a balance, what it tracks of the output
    /// covers what goes out, the protocol's part of the fee fits beside
    /// what the protocol has accumulated of that token, the compounded
    /// share fits, a constant product still tracks some of token a, and
    /// on a pool with a dynamic fee the prices before and after can be
    /// counted in bins.
    ///
    /// `next` is the price the swap leaves on a pool priced between two
    /// prices. A constant product has it from what the pool tracks after
    /// the swap, the compounded share of the fee included.
    fn applies(&self, net_in: u64, gross_out: u64, fee: u64, next: Option<u128>) -> bool {
        let (tracked_in, tracked_out) = if self.a_to_b {
            (self.tracked.a, self.tracked.b)
        } else {
            (self.tracked.b, self.tracked.a)
        };
        let moved = tracked_in
            .checked_add(net_in)
            .zip(tracked_out.checked_sub(gross_out));
        let Some((tracked_in, tracked_out)) = moved else {
            return false;
        };
        let (a, b) = if self.a_to_b {
            (tracked_in, tracked_out)
        } else {
            (tracked_out, tracked_in)
        };
        let Some((protocol, kept)) = self.split(fee) else {
            return false;
        };
        // The protocol's part is added to what it has accumulated of the
        // token the fee is in, a balance too.
        if self
            .protocol_fee_accumulated
            .checked_add(protocol)
            .is_none()
        {
            return false;
        }
        let Some(b) = b.checked_add(kept) else {
            return false;
        };
        let constant_product = matches!(self.tracked.curve, Curve::Compounding { .. });
        // The program writes the price of a constant product after every
        // swap, dynamic fee or not, and divides by token a to do it.
        if constant_product && a == 0 {
            return false;
        }
        let Some(volatility) = self.volatility else {
            return true;
        };
        let next = if constant_product {
            constant_product_sqrt_price(a, b)
        } else {
            next
        };
        // From the reference, onto the volatility reference; and from the
        // price before, to say whether a bin was crossed.
        next.is_some_and(|next| {
            let Volatility {
                bin_step,
                sqrt_price_reference,
                volatility_reference,
            } = volatility;
            bins_count(
                bin_step,
                next,
                sqrt_price_reference,
                Some(volatility_reference),
            ) && bins_count(bin_step, self.sqrt_price, next, None)
        })
    }

    /// **`amount` in**: what the pool sends for it, and the fee. `None`
    /// is a swap the program refuses.
    pub fn exact_in(&self, amount: u64) -> Option<Priced> {
        let (net, fee_in) = if self.fee_on_input {
            excluded_fee(self.fee_numerator, amount)?
        } else {
            (amount, 0)
        };
        let (gross, next) = self.tracked.curve.output(net, self.a_to_b)?;
        let (out, fee_out) = if self.fee_on_input {
            (gross, 0)
        } else {
            excluded_fee(self.fee_numerator, gross)?
        };
        let fee = fee_in + fee_out;
        self.applies(net, gross, fee, next)
            .then_some(Priced { amount: out, fee })
    }

    /// **`amount` out**: what the pool takes for it, fee included, and the
    /// fee. `None` is a swap the program refuses.
    pub fn exact_out(&self, amount: u64) -> Option<Priced> {
        let (gross, fee_out) = if self.fee_on_input {
            (amount, 0)
        } else {
            included_fee(self.fee_numerator, amount)?
        };
        let (input, next) = self.tracked.curve.input(gross, self.a_to_b)?;
        let (total, fee_in) = if self.fee_on_input {
            included_fee(self.fee_numerator, input)?
        } else {
            (input, 0)
        };
        let fee = fee_in + fee_out;
        self.applies(input, gross, fee, next)
            .then_some(Priced { amount: total, fee })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::BaseFee;

    const HALF_Q64: u128 = 1 << 63;

    #[test]
    fn a_variable_fee_is_rounded_up_and_stops_where_the_programs_does() {
        assert_eq!(variable_fee(0, 80, 40_000), Some(0));
        assert_eq!(variable_fee(1, 1, 1), Some(1));
        // (100,000 · 1)² · 10 is 10¹¹ to the unit: one, and not two.
        assert_eq!(variable_fee(100_000, 1, 10), Some(1));
        assert_eq!(variable_fee(100_000, 1, 11), Some(2));
        assert_eq!(variable_fee(50_000, 2, 30), Some(3));
        // The product, its square and the control each overflow on their
        // own.
        assert_eq!(variable_fee(u128::MAX, 2, 1), None);
        assert_eq!(variable_fee(1 << 64, 1, 1), None);
        assert_eq!(
            variable_fee(1 << 60, 1, 255),
            Some((255 << 120) / 100_000_000_000 + 1)
        );
        assert_eq!(variable_fee(1 << 60, 1, 256), None);
    }

    /// A pool of every kind of base fee, drawn: its factors small enough to
    /// end and large enough to overflow, a price over the first one or
    /// under it, with a dynamic fee and without, in either layout.
    fn drawn(next: &mut impl FnMut() -> u64) -> (PoolState, Terms) {
        let few =
            |bits: u64, next: &mut dyn FnMut() -> u64| next() >> (64 - bits) >> (next() % bits);
        let halves = |low: u64, high: u64| low | high << 32;
        let base_fee = BaseFee {
            cliff_fee_numerator: few(30, next),
            first_factor: few(16, next) as u16,
            second_factor: match next() % 4 {
                0 => 0,
                1 => next(),
                _ => halves(few(20, next), few(20, next)),
            },
            third_factor: few(16, next),
            mode: (next() % 5) as u8,
        };
        let price = ONE_Q64 + u128::from(few(60, next));
        let dynamic_fee = DynamicFee {
            variable_fee_control: few(20, next) as u32,
            bin_step: few(10, next) as u16,
            filter_period: 10,
            decay_period: 120,
            reduction_factor: 5_000,
            last_update_timestamp: 100,
            bin_step_u128: 1_844_674_407_370_955,
            sqrt_price_reference: ONE_Q64,
            volatility_accumulator: u128::from(few(60, next)) << 10,
            volatility_reference: 0,
        };
        let pool = PoolState {
            base_fee,
            protocol_fee_percent: 20,
            compounding_fee_bps: 0,
            dynamic_fee: next().is_multiple_of(2).then_some(dynamic_fee),
            init_sqrt_price: ONE_Q64 + u128::from(few(60, next)),
            token_a_mint: Default::default(),
            token_b_mint: Default::default(),
            token_a_vault: Default::default(),
            token_b_vault: Default::default(),
            liquidity: u128::from(few(60, next)) << 64,
            protocol_a_fee: 0,
            protocol_b_fee: 0,
            sqrt_min_price: ONE_Q64 >> 20,
            sqrt_max_price: ONE_Q64 << 20,
            sqrt_price: price,
            activation_point: match next() % 8 {
                0 => u64::MAX - few(34, next),
                _ => few(40, next),
            },
            activation_type: 0,
            pool_status: 0,
            collect_fee_mode: (next() % 3) as u8,
            fee_version: 0,
            token_a_amount: 1 << 40,
            token_b_amount: 1 << 40,
            layout_version: (next() % 2) as u8,
        };
        (pool, Terms::of(&pool).unwrap())
    }

    /// **What stands is what is asked at the clock**: the fee of each way,
    /// the refusals with it, at the point a pool opens at, about the end of
    /// its schedule or window and far past it, for every kind of fee; and
    /// what the pool tracks.
    #[test]
    fn what_stands_is_what_is_asked_at_the_clock() {
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let mut seen = [0u32; 3];
        let mut stood = 0;
        for _ in 0..40_000 {
            let (pool, terms) = drawn(&mut next);
            let standing = Standing::of(&pool, &terms);
            let opens = pool.activation_point;
            let (low, high) = pool.base_fee.second_factor_halves();
            let lasts =
                u128::from(pool.base_fee.second_factor) * u128::from(pool.base_fee.first_factor);
            let mut points = vec![
                opens,
                u64::MAX,
                opens.saturating_add(next() >> (next() % 64)),
            ];
            for end in [u128::from(low), u128::from(high), lasts] {
                let end = (u128::from(opens) + end).min(u128::from(u64::MAX)) as u64;
                points.extend([end.saturating_sub(1).max(opens), end, end.saturating_add(1)]);
            }
            for current in points {
                for a_to_b in [true, false] {
                    let want = numerator(&pool, &terms, current, a_to_b);
                    let got = standing.numerator(&pool, &terms, current, a_to_b);
                    assert_eq!(got, want, "{current} {a_to_b} {pool:?}");
                    seen[match want {
                        Ok(Some(_)) => 0,
                        Ok(None) => 1,
                        Err(_) => 2,
                    }] += 1;
                }
                stood += u32::from(standing.settles.is_some_and(|at| current >= at));
            }
            let kept = Tracked::with(&pool, &terms, || standing.amounts);
            assert_eq!(kept, Tracked::of(&pool, &terms));
        }
        assert!(
            seen.iter().all(|n| *n > 1_000) && stood > 10_000,
            "{seen:?} {stood}"
        );
    }

    /// The fees by parts and the deltas by two divisions are the quotients
    /// of the whole.
    #[test]
    fn the_fees_by_parts_are_the_quotients() {
        let mut x = 0x2545_f491_4f6c_dd1du64;
        let mut next = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let mut long = 0;
        for round in 0..300_000u32 {
            let amount = next() >> (next() % 64);
            let fee = match round % 4 {
                0 => next(),
                1 => [
                    0,
                    1,
                    FEE_DENOMINATOR - 1,
                    FEE_DENOMINATOR,
                    FEE_DENOMINATOR + 1,
                ][next() as usize % 5],
                _ => next() % (FEE_DENOMINATOR + 1),
            };
            let product = u128::from(amount) * u128::from(fee);
            let want = u64::try_from(product.div_ceil(u128::from(FEE_DENOMINATOR)))
                .ok()
                .and_then(|fee| Some((amount.checked_sub(fee)?, fee)));
            assert_eq!(excluded_fee(fee, amount), want, "{fee} {amount}");
            let rest = FEE_DENOMINATOR.checked_sub(fee).filter(|rest| *rest > 0);
            let want = rest.and_then(|rest| {
                let whole = u128::from(amount) * u128::from(FEE_DENOMINATOR);
                let gross = u64::try_from(whole.div_ceil(u128::from(rest))).ok()?;
                Some((gross, gross - amount))
            });
            assert_eq!(included_fee(fee, amount), want, "{fee} {amount}");
            let wide = |bits: u64, next: &mut dyn FnMut() -> u64| {
                (u128::from(next()) << 64 | u128::from(next())) >> (128 - bits) >> (next() % bits)
            };
            let lower = wide(100, &mut next);
            let upper = lower + wide(100, &mut next);
            let liquidity = wide(128, &mut next);
            for up in [false, true] {
                let denominator = U256::mul(lower, upper);
                let want = U256::mul(liquidity, upper - lower)
                    .div_round(&denominator, up)
                    .and_then(|q| u64::try_from(q.try_u128()?).ok());
                assert_eq!(delta_a(lower, upper, liquidity, up), want);
                long += u32::from(denominator.try_u128().is_none());
            }
        }
        assert!(long > 50_000, "{long}");
    }

    #[test]
    fn a_linear_schedule_steps_down_to_its_last_period() {
        assert_eq!(scheduled_fee(1_000, 5, 100, 0, false), Some(1_000));
        assert_eq!(scheduled_fee(1_000, 5, 100, 3, false), Some(700));
        assert_eq!(scheduled_fee(1_000, 5, 100, 5, false), Some(500));
        assert_eq!(scheduled_fee(1_000, 5, 100, 9, false), Some(500));
        assert_eq!(scheduled_fee(1_000, 10, 100, 10, false), Some(0));
        // Below zero, and past a u64, the program's subtraction and
        // product fail.
        assert_eq!(scheduled_fee(1_000, 11, 100, 11, false), None);
        assert_eq!(scheduled_fee(u64::MAX, 2, u64::MAX, 2, false), None);
    }

    #[test]
    fn an_exponential_schedule_is_the_programs_power() {
        // A reduction of half a period, in basis points: the powers of a
        // half are exact.
        assert_eq!(scheduled_fee(800, 8, 5_000, 0, true), Some(800));
        assert_eq!(scheduled_fee(800, 8, 5_000, 1, true), Some(400));
        assert_eq!(scheduled_fee(800, 8, 5_000, 3, true), Some(100));
        assert_eq!(scheduled_fee(800, 8, 5_000, 8, true), Some(3));
        assert_eq!(scheduled_fee(800, 8, 5_000, 200, true), Some(3));
        assert_eq!(scheduled_fee(800, 8, 0, 5, true), Some(800));
        // A whole reduction leaves a base of zero: the fee itself before
        // the first period, and a power that is nothing after it.
        assert_eq!(scheduled_fee(800, 8, 10_000, 0, true), Some(800));
        assert_eq!(scheduled_fee(800, 8, 10_000, 1, true), None);
        assert_eq!(scheduled_fee(800, 8, 10_001, 1, true), None);
        // 1% a period: every product truncated, in the program's order.
        let base = ONE_Q64 - (100u128 << 64) / 10_000;
        let twice = (base * base) >> 64;
        let thrice = (twice * base) >> 64;
        assert_eq!(
            scheduled_fee(1_000_000_000, 9, 100, 3, true),
            Some(((thrice * 1_000_000_000) >> 64) as u64)
        );
        assert_eq!(
            scheduled_fee(1_000_000_000, 9, 100, 3, true),
            Some(970_298_999)
        );
    }

    #[test]
    fn the_power_reads_an_exponent_bit_by_bit() {
        assert_eq!(pow(HALF_Q64, 0), Some(ONE_Q64));
        assert_eq!(pow(ONE_Q64, 0), Some(ONE_Q64));
        assert_eq!(pow(ONE_Q64, 1), None);
        assert_eq!(pow(ONE_Q64 + 1, 3), None);
        assert_eq!(pow(HALF_Q64, 1), Some(HALF_Q64));
        assert_eq!(pow(HALF_Q64, 2), Some(1 << 62));
        assert_eq!(pow(HALF_Q64, 5), Some(1 << 59));
        assert_eq!(pow(HALF_Q64, 63), Some(2));
        assert_eq!(pow(HALF_Q64, 64), Some(1));
        assert_eq!(pow(HALF_Q64, 65), None);
        assert_eq!(pow(0, 1), None);
        // Every bit of an exponent is read, in its place.
        assert_eq!(pow(HALF_Q64, 0b10_1010), Some(1 << 22));
        assert_eq!(pow(HALF_Q64, 0b11_1111), Some(2));
        // The largest exponent the program takes, and the first it does
        // not: a base an atom under one, whose powers stay above nothing.
        let nearly = ONE_Q64 - 1;
        assert!(pow(nearly, 0x7FFFF).is_some_and(|power| power < nearly));
        assert_eq!(pow(nearly, 0x80000), None);
        assert_eq!(pow(nearly, u32::MAX), None);
        // Three quarters, squared and cubed.
        let base = 3 * (1u128 << 62);
        assert_eq!(pow(base, 2), Some(9 * (1u128 << 60)));
        assert_eq!(pow(base, 3), Some(27 * (1u128 << 58)));
        assert_eq!(pow(ONE_Q64 - 1, 2), Some(ONE_Q64 - 2));
    }

    #[test]
    fn a_fee_is_taken_out_of_an_amount_rounded_up() {
        assert_eq!(excluded_fee(0, 77), Some((77, 0)));
        assert_eq!(excluded_fee(FEE_DENOMINATOR, 77), Some((0, 77)));
        assert_eq!(excluded_fee(1, 1), Some((0, 1)));
        assert_eq!(excluded_fee(1, 1_000_000_000), Some((999_999_999, 1)));
        assert_eq!(excluded_fee(1, 1_000_000_001), Some((999_999_999, 2)));
        assert_eq!(excluded_fee(250_000_000, 1_000), Some((750, 250)));
        assert_eq!(excluded_fee(250_000_000, 1_001), Some((750, 251)));
        assert_eq!(excluded_fee(FEE_DENOMINATOR, u64::MAX), Some((0, u64::MAX)));
        // More than the whole of it is no fee at all.
        assert_eq!(excluded_fee(FEE_DENOMINATOR + 1, 1_000_000_000), None);
        assert_eq!(excluded_fee(u64::MAX, u64::MAX), None);
    }

    #[test]
    fn the_amount_whose_fee_leaves_another_is_rounded_up() {
        assert_eq!(included_fee(0, 77), Some((77, 0)));
        assert_eq!(included_fee(500_000_000, 100), Some((200, 100)));
        assert_eq!(included_fee(500_000_000, 0), Some((0, 0)));
        assert_eq!(included_fee(250_000_000, 750), Some((1_000, 250)));
        assert_eq!(included_fee(250_000_000, 751), Some((1_002, 251)));
        assert_eq!(
            included_fee(999_999_997, 1),
            Some((333_333_334, 333_333_333))
        );
        // The whole of an amount, or more, leaves nothing to ask for.
        assert_eq!(included_fee(FEE_DENOMINATOR, 1), None);
        assert_eq!(included_fee(FEE_DENOMINATOR + 1, 1), None);
        assert_eq!(included_fee(500_000_000, u64::MAX), None);
        assert_eq!(
            included_fee(500_000_000, u64::MAX / 2),
            Some((u64::MAX - 1, u64::MAX / 2))
        );
    }

    #[test]
    fn the_tokens_between_two_prices_are_rounded_as_asked() {
        // Between a price of 1 and of 9 (square roots 1 and 3), on a
        // liquidity of 6: 6 · 2 / 3 of token a, 6 · 2 of token b.
        let (one, three) = (ONE_Q64, 3 * ONE_Q64);
        let liquidity = 6 * ONE_Q64;
        assert_eq!(delta_a(one, three, liquidity, false), Some(4));
        assert_eq!(delta_a(one, three, liquidity, true), Some(4));
        assert_eq!(delta_b(one, three, liquidity, false), Some(12));
        assert_eq!(delta_b(one, three, liquidity, true), Some(12));
        // On a liquidity of 5: 10 / 3 of token a, and between 1 and 1.5 a
        // liquidity of 5 is 2.5 of token b.
        let liquidity = 5 * ONE_Q64;
        assert_eq!(delta_a(one, three, liquidity, false), Some(3));
        assert_eq!(delta_a(one, three, liquidity, true), Some(4));
        let half_more = one + HALF_Q64;
        assert_eq!(delta_b(one, half_more, liquidity, false), Some(2));
        assert_eq!(delta_b(one, half_more, liquidity, true), Some(3));
        // The same price twice is no token, either way.
        assert_eq!(delta_a(one, one, liquidity, true), Some(0));
        assert_eq!(delta_b(one, one, liquidity, true), Some(0));
        // A range upside down, a price of zero, an amount past a balance.
        assert_eq!(delta_a(three, one, liquidity, false), None);
        assert_eq!(delta_b(three, one, liquidity, false), None);
        assert_eq!(delta_a(0, one, liquidity, false), None);
        assert_eq!(delta_a(1, 2, u128::MAX, false), None);
        assert_eq!(delta_b(0, u128::MAX, u128::MAX, false), None);
        assert_eq!(
            delta_b(0, ONE_Q64, u128::from(u64::MAX) << 64, false),
            Some(u64::MAX)
        );
        assert_eq!(
            delta_b(0, ONE_Q64 + 1, u128::from(u64::MAX) << 64, true),
            None
        );
    }

    #[test]
    fn a_price_moves_by_what_comes_in_and_goes_out() {
        let (price, liquidity) = (ONE_Q64, 1_000 * ONE_Q64);
        // Nothing in or out: the price where it was.
        assert_eq!(next_from_a_in(price, liquidity, 0), Some(price));
        assert_eq!(next_from_a_out(price, liquidity, 0), Some(price));
        assert_eq!(next_from_b_in(price, liquidity, 0), Some(price));
        assert_eq!(next_from_b_out(price, liquidity, 0), Some(price));
        // 1,000 of token a in at a price of 1 on a liquidity of 1,000
        // halves the square-root price; 500 out doubles it.
        assert_eq!(next_from_a_in(price, liquidity, 1_000), Some(HALF_Q64));
        assert_eq!(next_from_a_out(price, liquidity, 500), Some(2 * ONE_Q64));
        // All of it out, and more, is no price.
        assert_eq!(next_from_a_out(price, liquidity, 1_000), None);
        assert_eq!(next_from_a_out(price, liquidity, 1_001), None);
        // Token b moves it by its share of the liquidity: up, rounded
        // down; down, rounded up.
        assert_eq!(
            next_from_b_in(price, liquidity, 500),
            Some(ONE_Q64 + HALF_Q64)
        );
        assert_eq!(next_from_b_out(price, liquidity, 500), Some(HALF_Q64));
        assert_eq!(next_from_b_out(price, liquidity, 1_000), Some(0));
        assert_eq!(next_from_b_out(price, liquidity, 1_001), None);
        let thirds = 3 * ONE_Q64;
        assert_eq!(
            next_from_b_in(price, thirds, 1),
            Some(ONE_Q64 + ONE_Q64 / 3)
        );
        assert_eq!(
            next_from_b_out(price, thirds, 1),
            Some(ONE_Q64 - ONE_Q64 / 3 - 1)
        );
        // 1 of token a in on a liquidity of 3: the price is 3/4, rounded
        // up.
        assert_eq!(next_from_a_in(price, thirds, 1), Some(3 * (ONE_Q64 / 4)));
        assert_eq!(
            next_from_a_in(price, 7 * ONE_Q64, 2),
            Some((7 * ONE_Q64).div_ceil(9))
        );
        // 1 of token a out on a liquidity of 3: the price is 3/2; 2 out
        // on one of 7: 7/5, rounded up.
        assert_eq!(next_from_a_out(price, thirds, 1), Some(ONE_Q64 + HALF_Q64));
        assert_eq!(
            next_from_a_out(price, 7 * ONE_Q64, 2),
            Some((7 * ONE_Q64).div_ceil(5))
        );
        // The step of token b is of the amount alone: none of nothing,
        // on the least liquidity there is.
        assert_eq!(next_from_b_in(price, 1, 0), Some(price));
        assert_eq!(next_from_b_out(price, 1, 0), Some(price));
        // No liquidity is no price, and a price past 128 bits is none.
        assert_eq!(next_from_b_in(price, 0, 1), None);
        assert_eq!(next_from_b_out(price, 0, 1), None);
        assert_eq!(next_from_b_in(u128::MAX, 1, 1), None);
    }

    /// The bin step the program writes: a basis point, in Q64.64.
    const BIN_STEP: u128 = 1_844_674_407_370_955;

    #[test]
    fn the_bins_between_two_prices_are_counted_or_the_swap_fails() {
        let step = BIN_STEP;
        for onto in [None, Some(0), Some(60_000)] {
            assert!(bins_count(step, ONE_Q64, 2 * ONE_Q64, onto));
            assert!(bins_count(step, 2 * ONE_Q64, ONE_Q64, onto));
            assert!(bins_count(step, ONE_Q64, ONE_Q64, onto));
            assert!(bins_count(1, ONE_Q64, ONE_Q64, onto));
            assert!(!bins_count(0, ONE_Q64, 2 * ONE_Q64, onto));
            assert!(!bins_count(step, 0, ONE_Q64, onto));
            assert!(!bins_count(step, ONE_Q64, 0, onto));
            // The ratio of the two prices, in Q64.64, has to fit 128 bits.
            assert!(bins_count(step, 1, ONE_Q64 - 1, onto));
            assert!(!bins_count(step, 1, ONE_Q64, onto));
            assert!(!bins_count(step, ONE_Q64, 1, onto));
            assert!(!bins_count(step, 1, u128::MAX, onto));
        }
    }

    /// **A count is carried where the program carries it, or the swap
    /// fails**: doubled within 128 bits; and, from the reference, in
    /// basis points and onto the volatility reference within 128 bits.
    #[test]
    fn a_count_of_bins_is_held_to_what_the_programs_arithmetic_holds() {
        // Doubled. A bin step of 1 and prices 2⁶³ apart: 2¹²⁷ − 2⁶⁴ bins,
        // which double; one part in 2⁶³ more and they are 2¹²⁷, which do
        // not.
        let lower = 1u128 << 10;
        assert!(bins_count(1, lower, lower << 63, None));
        assert!(bins_count(1, lower << 63, lower, None));
        assert!(!bins_count(1, lower, (lower << 63) + lower, None));
        // In basis points: the same doubled count times 10⁴ is past 128
        // bits, whatever it is added to.
        assert!(!bins_count(1, lower, lower << 63, Some(0)));
        assert!(!bins_count(1, lower, lower << 50, Some(0)));
        assert!(!bins_count(17, 3, (3 << 64) - 1, Some(0)));
        // Onto the reference. The widest two prices there are, 1 and
        // 2⁶⁴ − 1, at a bin step of 20,000: 17,014,118,346,...,455 bins,
        // which doubled and in basis points leave room for
        // 36,893,488,147,419,111,455 and not one more.
        let widest = |step: u128, onto: u128| bins_count(step, 1, ONE_Q64 - 1, Some(onto));
        assert!(widest(20_000, 0));
        assert!(widest(20_000, 36_893_488_147_419_111_455));
        assert!(!widest(20_000, 36_893_488_147_419_111_456));
        assert!(!widest(20_000, u128::MAX));
        // At the program's own bin step the count is small, and only a
        // reference near the end of 128 bits is too much for it.
        let room = 340_282_366_917_249_114_648_632_696_785_768_211_455;
        assert_eq!(room, u128::MAX - 3_689_348_814_741_910_646_000_000_000);
        assert!(widest(BIN_STEP, room));
        assert!(!widest(BIN_STEP, room + 1));
        assert!(!widest(BIN_STEP, u128::MAX));
        assert!(bins_count(BIN_STEP, ONE_Q64, ONE_Q64, Some(u128::MAX)));
        assert!(!bins_count(
            BIN_STEP,
            ONE_Q64,
            ONE_Q64 + BIN_STEP,
            Some(u128::MAX)
        ));
        assert!(bins_count(
            BIN_STEP,
            ONE_Q64,
            ONE_Q64 + BIN_STEP,
            Some(u128::MAX - 20_000)
        ));
        assert!(!bins_count(
            BIN_STEP,
            ONE_Q64,
            ONE_Q64 + BIN_STEP,
            Some(u128::MAX - 19_999)
        ));
        // The count from the price before is added to nothing.
        assert!(bins_count(BIN_STEP, 1, ONE_Q64 - 1, None));
    }

    /// The bins of two prices counted and carried with no short cut: the
    /// ratio, the count, its double, its basis points and the sum, each
    /// checked.
    fn counted_in_full(bin_step: u128, a: u128, b: u128, onto: Option<u128>) -> bool {
        let (lower, upper) = (a.min(b), a.max(b));
        if lower == 0 || bin_step == 0 {
            return false;
        }
        let ratio = U256::from_parts(upper >> 64, upper << 64)
            .div_round(&U256::from(lower), false)
            .and_then(|ratio| ratio.try_u128());
        let twice = ratio
            .and_then(|ratio| ratio.checked_sub(ONE_Q64))
            .and_then(|over| (over / bin_step).checked_mul(2));
        match (twice, onto) {
            (None, _) => false,
            (Some(_), None) => true,
            (Some(twice), Some(onto)) => twice
                .checked_mul(10_000)
                .and_then(|added| added.checked_add(onto))
                .is_some(),
        }
    }

    /// **The count without the ratio is the count with it**: a bin step
    /// of a million or more and a reference under 2¹²⁷ take the short
    /// way, and answer as the long one on prices, steps and references of
    /// every size, either side of the two lines.
    #[test]
    fn the_short_count_answers_as_the_full_one() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut wide = |bits: u32| {
            let all = (u128::from(next()) << 64) | u128::from(next());
            all >> (128 - bits.clamp(1, 128))
        };
        let (mut short, mut long, mut refused) = (0u32, 0u32, 0u32);
        for round in 0..200_000u32 {
            let lower_bits = 1 + round % 128;
            let a = wide(lower_bits);
            let b = wide(1 + (round / 3) % 128);
            let bin_step = match round % 7 {
                0 => BIN_STEP,
                1 => (1 << 20) - 1,
                2 => 1 << 20,
                3 => wide(1 + round % 24),
                4 => wide(1 + round % 70),
                5 => 0,
                _ => 20_000 + u128::from(round % 5),
            };
            let onto = match round % 5 {
                0 => None,
                1 => Some(0),
                2 => Some((1 << 127) - 1 - u128::from(round % 2)),
                3 => Some((1 << 127) + u128::from(round % 2)),
                _ => Some(wide(1 + round % 128)),
            };
            let full = counted_in_full(bin_step, a, b, onto);
            assert_eq!(
                bins_count(bin_step, a, b, onto),
                full,
                "{bin_step} {a} {b} {onto:?}"
            );
            let taken_short =
                bin_step >= BIN_STEP_NEVER_OVERFLOWS && onto.is_none_or(|onto| onto >> 127 == 0);
            short += u32::from(full && taken_short);
            long += u32::from(full && !taken_short);
            refused += u32::from(!full);
        }
        // Every way out was taken many times.
        assert!(short > 10_000 && long > 10_000 && refused > 10_000);
    }

    /// **The short way starts no lower than the bin step from which no
    /// count overflows.** That line is 40,000: there the two prices with
    /// the most bins between them, counted, doubled and in basis points,
    /// leave room for every volatility reference under 2¹²⁷, and one bin
    /// step under it they do not. Under it the count is taken in full,
    /// and refused where it does not fit: at 2¹⁵ the room ends well under
    /// 2¹²⁷.
    #[test]
    fn the_short_count_starts_where_no_count_overflows() {
        // The two prices with the largest ratio the program takes, a
        // unit under 2¹²⁸ in Q64.64.
        let (lower, upper) = (ONE_Q64, u128::MAX);
        let widest = |step: u128, onto: u128| bins_count(step, lower, upper, Some(onto));
        // The largest reference the short way takes.
        let half = (1u128 << 127) - 1;
        // The room that count leaves: all of 128 bits less the count,
        // doubled and in basis points.
        let room = |step: u128| u128::MAX - (u128::MAX - ONE_Q64) / step * 20_000;
        assert_eq!(
            room(40_000),
            170_141_183_460_469_231_740_910_675_752_738_891_455
        );
        assert!(room(40_000) > half);
        assert!(widest(40_000, half));
        assert!(widest(40_000, room(40_000)));
        assert!(!widest(40_000, room(40_000) + 1));
        assert_eq!(
            room(39_999),
            170_136_929_824_541_821_824_869_713_130_381_351_455
        );
        assert!(room(39_999) < half);
        assert!(widest(39_999, room(39_999)));
        assert!(!widest(39_999, room(39_999) + 1));
        assert!(!widest(39_999, half));
        assert_eq!(
            room(1 << 15),
            132_590_492_579_545_358_333_413_753_331_390_631_455
        );
        assert!(widest(1 << 15, room(1 << 15)));
        assert!(!widest(1 << 15, room(1 << 15) + 1));
        assert!(!widest(1 << 15, half));
        // Where the short way is taken from, and one bin step under it,
        // the answer is the count in full's, either side of both lines.
        for step in [BIN_STEP_NEVER_OVERFLOWS - 1, BIN_STEP_NEVER_OVERFLOWS] {
            for onto in [half, half + 1, room(step), room(step) + 1] {
                assert_eq!(
                    widest(step, onto),
                    counted_in_full(step, lower, upper, Some(onto)),
                    "{step} {onto}"
                );
            }
        }
        // And there the short way takes every reference under 2¹²⁷, as
        // the count in full does from the line on and not under it.
        let from = BIN_STEP_NEVER_OVERFLOWS;
        assert!(widest(from, half) && !widest(from, room(from) + 1));
    }

    fn dynamic_fee() -> DynamicFee {
        DynamicFee {
            variable_fee_control: 956,
            bin_step: 1,
            filter_period: 10,
            decay_period: 120,
            reduction_factor: 5_000,
            last_update_timestamp: 1_000,
            bin_step_u128: BIN_STEP,
            sqrt_price_reference: 7 * ONE_Q64,
            volatility_accumulator: 160_001,
            volatility_reference: 60_000,
        }
    }

    /// **The tracker a swap finds**, as the program updates it before the
    /// swap: the written references inside the filter period; the pool's
    /// price and what the reduction factor keeps of the accumulator from
    /// its end to the decay period; the price and nothing from there.
    #[test]
    fn the_references_a_swap_counts_from_move_with_the_clock() {
        let fee = dynamic_fee();
        let price = 3 * ONE_Q64;
        let at = |now: u64| {
            Volatility::at(&fee, price, now).map(|found| {
                assert_eq!(found.bin_step, BIN_STEP);
                (found.sqrt_price_reference, found.volatility_reference)
            })
        };
        let written = Some((7 * ONE_Q64, 60_000));
        // 160,001 at 5,000 basis points, rounded down.
        let decayed = Some((price, 80_000));
        let none = Some((price, 0));
        for (now, found) in [
            // A clock behind the last update is inside the filter period.
            (0, written),
            (999, written),
            (1_000, written),
            (1_009, written),
            (1_010, decayed),
            (1_119, decayed),
            (1_120, none),
            (u64::MAX, none),
        ] {
            assert_eq!(at(now), found, "{now}");
        }
        // A decay period that ends with the filter period, or before it:
        // nothing is kept.
        for decay_period in [0, 10] {
            let short = DynamicFee {
                decay_period,
                ..fee
            };
            assert_eq!(
                Volatility::at(&short, price, 1_010).map(|found| found.volatility_reference),
                Some(0)
            );
        }
        // Nothing to count from, or with: no swap, at any time.
        for now in [1_000, 1_010, 1_120] {
            let stepless = DynamicFee {
                bin_step_u128: 0,
                ..fee
            };
            assert_eq!(Volatility::at(&stepless, price, now), None, "{now}");
        }
        let unreferenced = DynamicFee {
            sqrt_price_reference: 0,
            ..fee
        };
        assert_eq!(Volatility::at(&unreferenced, price, 1_009), None);
        assert!(Volatility::at(&unreferenced, price, 1_010).is_some());
        assert_eq!(Volatility::at(&fee, 0, 1_010), None);
        assert!(Volatility::at(&fee, 0, 1_009).is_some());
        // An accumulator the reduction factor takes past 128 bits stops
        // the swap between the two periods, and only there.
        let most = u128::MAX / 5_000;
        for (accumulator, kept) in [(most, Some(most * 5_000 / 10_000)), (most + 1, None)] {
            let huge = DynamicFee {
                volatility_accumulator: accumulator,
                ..fee
            };
            assert_eq!(
                Volatility::at(&huge, price, 1_010).map(|found| found.volatility_reference),
                kept
            );
            assert!(Volatility::at(&huge, price, 1_009).is_some());
            assert!(Volatility::at(&huge, price, 1_120).is_some());
        }
    }

    #[test]
    fn a_constant_product_pays_and_takes_as_the_program_rounds() {
        let curve = Curve::Compounding { a: 1_000, b: 2_000 };
        assert_eq!(curve.output(100, true), Some((181, None)));
        assert_eq!(curve.output(100, false), Some((47, None)));
        assert_eq!(curve.output(0, true), Some((0, None)));
        assert_eq!(curve.input(181, true), Some((100, None)));
        assert_eq!(curve.input(47, false), Some((99, None)));
        assert_eq!(curve.input(1_999, true), Some((1_999_000, None)));
        // All a pool tracks, and more, has no price.
        assert_eq!(curve.input(2_000, true), None);
        assert_eq!(curve.input(2_001, true), None);
        assert_eq!(curve.input(1_000, false), None);
        // Reserves that do not add up, and none at all.
        let full = Curve::Compounding { a: u64::MAX, b: 7 };
        assert_eq!(full.output(1, true), None);
        assert_eq!(full.output(1, false), Some((u64::MAX / 8, None)));
        assert_eq!(full.input(6, true), None);
        assert_eq!(full.input(6, false), Some((1, None)));
        let empty = Curve::Compounding { a: 0, b: 0 };
        assert_eq!(empty.output(0, true), None);
        assert_eq!(empty.output(5, true), Some((0, None)));
    }

    #[test]
    fn a_position_pays_inside_its_range_and_nothing_past_it() {
        let curve = |min: u128, max: u128| Curve::Concentrated {
            sqrt_price: ONE_Q64,
            liquidity: 1_000 * ONE_Q64,
            min,
            max,
        };
        let wide = curve(HALF_Q64, 2 * ONE_Q64);
        // 1,000 of token a in halves the square-root price and pays 500 of
        // token b; 500 of token b in raises it by half and pays 333 of a.
        assert_eq!(wide.output(1_000, true), Some((500, Some(HALF_Q64))));
        assert_eq!(
            wide.output(500, false),
            Some((333, Some(ONE_Q64 + HALF_Q64)))
        );
        // The same the other way, rounded up.
        assert_eq!(wide.input(500, true), Some((1_000, Some(HALF_Q64))));
        assert_eq!(wide.input(500, false), Some((1_000, Some(2 * ONE_Q64))));
        assert_eq!(
            wide.input(333, false),
            Some((500, Some((1_000 * ONE_Q64).div_ceil(667))))
        );
        // The range ends at its two prices, and a swap that ends on one
        // is inside it.
        assert_eq!(wide.output(1_001, true), None);
        assert_eq!(wide.output(1_000, false), Some((500, Some(2 * ONE_Q64))));
        assert_eq!(wide.output(1_001, false), None);
        assert_eq!(wide.input(501, true), None);
        assert_eq!(wide.input(501, false), None);
        let narrow = curve(HALF_Q64 + 1, 2 * ONE_Q64 - 1);
        assert_eq!(narrow.output(1_000, true), None);
        assert_eq!(narrow.output(1_000, false), None);
        assert_eq!(narrow.input(500, true), None);
        assert_eq!(narrow.input(500, false), None);
    }

    /// A swap on a pool that tracks `a` and `b`, with nothing else set.
    fn swap(a_to_b: bool, a: u64, b: u64) -> Swap {
        Swap {
            a_to_b,
            fee_numerator: 0,
            fee_on_input: false,
            tracked: Tracked {
                a,
                b,
                curve: Curve::Compounding { a, b },
            },
            protocol_fee_percent: 0,
            compounding_fee_bps: 0,
            protocol_fee_accumulated: 0,
            volatility: None,
            sqrt_price: ONE_Q64,
        }
    }

    #[test]
    fn the_share_of_a_fee_a_pool_keeps_is_of_what_the_protocol_leaves() {
        let kept = |protocol_fee_percent: u8, compounding_fee_bps: u16, fee: u64| {
            Swap {
                protocol_fee_percent,
                compounding_fee_bps,
                ..swap(true, 1, 1)
            }
            .split(fee)
            .map(|(_, kept)| kept)
        };
        // A fifth to the protocol, half of the rest to the pool.
        assert_eq!(kept(20, 5_000, 1_000), Some(400));
        assert_eq!(kept(0, 10_000, 1_000), Some(1_000));
        assert_eq!(kept(100, 10_000, 1_000), Some(0));
        assert_eq!(kept(20, 0, 1_000), Some(0));
        // Each division rounded down: 20% of 1,003 is 200, and a third of
        // the 803 left is 267.
        assert_eq!(kept(20, 3_333, 1_003), Some(267));
        assert_eq!(kept(33, 9_999, 7), Some(4));
        assert_eq!(kept(0, 10_000, u64::MAX), Some(u64::MAX));
    }

    /// **A share the program cannot take stops the swap**: a protocol's
    /// part above the fee, a pool's part above what the protocol leaves.
    /// A percentage over 100 or a share over 10⁴ basis points fails only
    /// from the fee whose part, rounded down, passes it.
    #[test]
    fn a_share_above_the_whole_has_no_swap() {
        let kept = |protocol_fee_percent: u8, compounding_fee_bps: u16, fee: u64| {
            Swap {
                protocol_fee_percent,
                compounding_fee_bps,
                ..swap(true, 1, 1)
            }
            .split(fee)
            .map(|(_, kept)| kept)
        };
        // 101% of 99 is 99, rounded down: all of the fee, and no more. Of
        // 100 it is 101.
        for bps in [0, 5_000, 10_000] {
            assert_eq!(kept(100, bps, u64::MAX), Some(0));
            assert_eq!(kept(101, bps, 0), Some(0));
            assert_eq!(kept(101, bps, 99), Some(0));
            assert_eq!(kept(101, bps, 100), None);
            assert_eq!(kept(101, bps, 1_000_000), None);
            assert_eq!(kept(200, bps, 0), Some(0));
            assert_eq!(kept(200, bps, 1), None);
            assert_eq!(kept(255, bps, 1), None);
            assert_eq!(kept(255, bps, u64::MAX), None);
        }
        // 10,001 basis points of 9,999 are 9,999, rounded down: all that
        // is left. Of 10,000 they are 10,001.
        assert_eq!(kept(0, 10_000, 10_000), Some(10_000));
        assert_eq!(kept(0, 10_001, 0), Some(0));
        assert_eq!(kept(0, 10_001, 9_999), Some(9_999));
        assert_eq!(kept(0, 10_001, 10_000), None);
        assert_eq!(kept(0, 20_000, 0), Some(0));
        assert_eq!(kept(0, 20_000, 1), None);
        assert_eq!(kept(0, 65_535, 0), Some(0));
        assert_eq!(kept(0, 65_535, 1), None);
        assert_eq!(kept(0, 65_535, u64::MAX), None);
        // The pool's part is of what the protocol leaves: half of a fee
        // of 20,000 is under the line, all of it over.
        assert_eq!(kept(50, 10_001, 19_998), Some(9_999));
        assert_eq!(kept(50, 10_001, 20_000), None);
        // A swap whose share cannot be taken cannot be written down.
        let over = |protocol_fee_percent: u8, compounding_fee_bps: u16| Swap {
            protocol_fee_percent,
            compounding_fee_bps,
            ..swap(true, 1_000_000, 1_000_000)
        };
        assert!(over(101, 0).applies(10, 10, 99, None));
        assert!(!over(101, 0).applies(10, 10, 100, None));
        assert!(over(0, 10_001).applies(10, 10, 9_999, None));
        assert!(!over(0, 10_001).applies(10, 10, 10_000, None));
    }

    /// **The protocol's part of a fee must fit beside what the protocol
    /// has accumulated of that token**: the program adds the one to the
    /// other within a balance, and the swap fails where it cannot. A part
    /// of nothing is added to anything.
    #[test]
    fn the_protocols_part_must_fit_beside_what_it_has_accumulated() {
        let split = |protocol_fee_percent: u8, compounding_fee_bps: u16, fee: u64| {
            Swap {
                protocol_fee_percent,
                compounding_fee_bps,
                ..swap(true, 1, 1)
            }
            .split(fee)
        };
        // The protocol's part, rounded down, and the pool's of the rest.
        assert_eq!(split(20, 5_000, 1_000), Some((200, 400)));
        assert_eq!(split(20, 0, 1_003), Some((200, 0)));
        assert_eq!(split(33, 9_999, 7), Some((2, 4)));
        assert_eq!(split(0, 10_000, 1_000), Some((0, 1_000)));
        assert_eq!(split(100, 10_000, 1_000), Some((1_000, 0)));
        assert_eq!(split(100, 0, u64::MAX), Some((u64::MAX, 0)));
        let accumulated = |protocol_fee_percent: u8, protocol_fee_accumulated: u64| Swap {
            protocol_fee_percent,
            protocol_fee_accumulated,
            ..swap(true, 1_000_000, 1_000_000)
        };
        // A fifth of a fee of 1,000 is 200: all the room there is, and
        // one atom less of it.
        assert!(accumulated(20, 0).applies(10, 10, 1_000, None));
        assert!(accumulated(20, u64::MAX - 200).applies(10, 10, 1_000, None));
        assert!(!accumulated(20, u64::MAX - 199).applies(10, 10, 1_000, None));
        assert!(!accumulated(20, u64::MAX).applies(10, 10, 1_000, None));
        // The part is rounded down: 200 of a fee of 1,004 still, 201 of
        // one of 1,005.
        assert!(accumulated(20, u64::MAX - 200).applies(10, 10, 1_004, None));
        assert!(!accumulated(20, u64::MAX - 200).applies(10, 10, 1_005, None));
        // A part of nothing fits beside the most there is: no fee, a fee
        // too small for a part, a protocol with no share.
        assert!(accumulated(20, u64::MAX).applies(10, 10, 0, None));
        assert!(accumulated(20, u64::MAX).applies(10, 10, 4, None));
        assert!(!accumulated(20, u64::MAX).applies(10, 10, 5, None));
        assert!(accumulated(0, u64::MAX).applies(10, 10, u64::MAX / 2, None));
        // On a pool priced between two prices as on a constant product.
        let after = Some(ONE_Q64);
        assert!(ranged(accumulated(20, u64::MAX - 200)).applies(10, 10, 1_000, after));
        assert!(!ranged(accumulated(20, u64::MAX - 199)).applies(10, 10, 1_000, after));
    }

    /// **A swap is held to the accumulated fee of the token its own fee
    /// is taken in**: token a's where the fee is taken from an output of
    /// token a, token b's everywhere else.
    #[test]
    fn a_swap_is_held_to_what_the_protocol_accumulated_of_its_fees_token() {
        let terms = |collect: CollectFeeMode| Terms {
            collect,
            base_fee: BaseFeeMode::TimeLinear,
            activation: Activation::Slot,
            max_fee_numerator: 500_000_000,
            layout: Layout::TrackedAmounts,
        };
        let pool = PoolState {
            base_fee: crate::accounts::BaseFee {
                cliff_fee_numerator: 10_000_000,
                mode: 0,
                first_factor: 0,
                second_factor: 0,
                third_factor: 0,
            },
            protocol_fee_percent: 20,
            compounding_fee_bps: 0,
            dynamic_fee: None,
            init_sqrt_price: ONE_Q64,
            token_a_mint: dad_venue::Address::new_from_array([1; 32]),
            token_b_mint: dad_venue::Address::new_from_array([2; 32]),
            token_a_vault: dad_venue::Address::new_from_array([3; 32]),
            token_b_vault: dad_venue::Address::new_from_array([4; 32]),
            liquidity: 1_000_000_000 * ONE_Q64,
            protocol_a_fee: 11,
            protocol_b_fee: 22,
            sqrt_min_price: HALF_Q64,
            sqrt_max_price: 2 * ONE_Q64,
            sqrt_price: ONE_Q64,
            activation_point: 0,
            activation_type: 0,
            pool_status: 0,
            collect_fee_mode: 0,
            fee_version: 0,
            token_a_amount: 500_000_000,
            token_b_amount: 500_000_000,
            layout_version: 1,
        };
        let clock = Clock {
            slot: 1,
            unix_timestamp: 1,
            epoch: 0,
        };
        let held = |collect: CollectFeeMode, a_to_b: bool| {
            Swap::at(&pool, &terms(collect), a_to_b, &clock)
                .unwrap()
                .protocol_fee_accumulated
        };
        // (the mode, the swap gives token a) and the token of the fee.
        for (collect, a_to_b, of_a) in [
            (CollectFeeMode::BothToken, true, false),
            (CollectFeeMode::BothToken, false, true),
            (CollectFeeMode::OnlyB, true, false),
            (CollectFeeMode::OnlyB, false, false),
            (CollectFeeMode::Compounding, true, false),
            (CollectFeeMode::Compounding, false, false),
        ] {
            assert_eq!(
                held(collect, a_to_b),
                if of_a { 11 } else { 22 },
                "{collect:?} {a_to_b}"
            );
        }
        // And a swap is refused by it, to the atom: 1,000,000 of token b
        // in at 1% is a fee of 10,000 where it is taken from the input,
        // and a fifth of it the protocol's.
        let full = |protocol_b_fee: u64| {
            let pool = PoolState {
                protocol_a_fee: u64::MAX,
                protocol_b_fee,
                ..pool
            };
            Swap::at(&pool, &terms(CollectFeeMode::OnlyB), false, &clock)
                .unwrap()
                .exact_in(1_000_000)
        };
        assert_eq!(full(0).map(|priced| priced.fee), Some(10_000));
        assert_eq!(full(u64::MAX - 2_000), full(0));
        assert_eq!(full(u64::MAX - 1_999), None);
    }

    /// The same swap on a pool priced between two prices, which has no
    /// price to write from what it tracks.
    fn ranged(swap: Swap) -> Swap {
        Swap {
            tracked: Tracked {
                curve: Curve::Concentrated {
                    sqrt_price: ONE_Q64,
                    liquidity: 1_000 * ONE_Q64,
                    min: 1,
                    max: u128::MAX,
                },
                ..swap.tracked
            },
            ..swap
        }
    }

    #[test]
    fn the_root_of_a_number_is_rounded_down() {
        let root = |n: u128| sqrt_floor(&U256::from(n));
        for (n, floor) in [
            (0u128, 0u128),
            (1, 1),
            (2, 1),
            (3, 1),
            (4, 2),
            (8, 2),
            (9, 3),
            (15, 3),
            (16, 4),
            (1_000_000, 1_000),
            (999_999, 999),
            (1_000_001, 1_000),
            (u128::MAX, u128::from(u64::MAX)),
            (1 << 126, 1 << 63),
            ((1 << 126) - 1, (1 << 63) - 1),
        ] {
            assert_eq!(root(n), Some(floor), "{n}");
        }
        // Past 128 bits: a square, an atom under it and an atom over it,
        // around roots of every length.
        for bits in [65u32, 80, 96, 100, 126] {
            for k in [(1u128 << bits) - 1, 1 << bits, (1 << bits) + 12_345] {
                let square = U256::mul(k, k);
                assert_eq!(sqrt_floor(&square), Some(k), "{k}");
                let under = square.checked_sub(&U256::ONE).unwrap();
                assert_eq!(sqrt_floor(&under), Some(k - 1), "{k}");
                let over = square.checked_add(&U256::ONE).unwrap();
                assert_eq!(sqrt_floor(&over), Some(k), "{k}");
                // The last number whose root is `k`.
                let last = square.checked_add(&U256::from(2 * k)).unwrap();
                assert_eq!(sqrt_floor(&last), Some(k), "{k}");
                let next = last.checked_add(&U256::ONE).unwrap();
                assert_eq!(sqrt_floor(&next), Some(k + 1), "{k}");
            }
        }
        // The largest number it takes, and the first it does not.
        let most = U256::from_parts((1 << 126) - 1, u128::MAX);
        assert_eq!(sqrt_floor(&most), Some((1 << 127) - 1));
        assert_eq!(sqrt_floor(&U256::from_parts(1 << 126, 0)), None);
        assert_eq!(sqrt_floor(&U256::MAX), None);
    }

    /// The root of `n` found one bit at a time from the top: the largest
    /// number whose square is no more than `n`.
    fn root_bit_by_bit(n: &U256) -> u128 {
        let mut root = 0u128;
        for bit in (0..128).rev() {
            let with = root | (1 << bit);
            if U256::mul(with, with) <= *n {
                root = with;
            }
        }
        root
    }

    /// **The root is the one found a bit at a time**, on numbers of every
    /// length it takes and on the ratios of pairs of amounts: the ends of
    /// a balance, the powers of two and their neighbours against each
    /// other, and pairs of every size.
    #[test]
    fn the_root_is_the_one_found_a_bit_at_a_time() {
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut numbers = 0u32;
        for round in 0..60_000u32 {
            let bits = 1 + round % 254;
            let all = U256::from_parts(
                (u128::from(next()) << 64) | u128::from(next()),
                (u128::from(next()) << 64) | u128::from(next()),
            );
            let n = all.shr(256 - bits);
            assert_eq!(sqrt_floor(&n), Some(root_bit_by_bit(&n)), "{n:?}");
            numbers += 1;
        }
        let mut ends = vec![1u64, 2, 3, 5, 10, 1_000_000_007];
        for bit in [8u32, 16, 31, 32, 33, 48, 62, 63] {
            ends.extend([(1 << bit) - 1, 1 << bit, (1 << bit) + 1]);
        }
        ends.extend([u64::MAX - 1, u64::MAX]);
        let mut pairs: Vec<(u64, u64)> = Vec::new();
        for a in &ends {
            pairs.push((*a, 0));
            pairs.extend(ends.iter().map(|b| (*a, *b)));
        }
        for round in 0..20_000u32 {
            let (a, b) = (next() >> (round % 64), next() >> ((round / 64) % 64));
            pairs.push((a.max(1), b));
        }
        for (a, b) in &pairs {
            let ratio = U256::from_parts(u128::from(*b), 0)
                .div_round(&U256::from(*a), false)
                .unwrap();
            assert_eq!(
                constant_product_sqrt_price(*a, *b),
                Some(root_bit_by_bit(&ratio)),
                "{a} {b}"
            );
        }
        assert!(numbers == 60_000 && pairs.len() > 20_900);
    }

    /// **The ratio under the root is rounded down.** For most pairs
    /// either rounding of `b · 2¹²⁸ / a` has the same root. These pairs
    /// are the others: the ratio does not divide, and rounded up it is
    /// the square of `root`, so that rounded down its root is one less.
    /// The program writes the one less (the bench runs the first pair
    /// and the last).
    #[test]
    fn the_ratio_under_the_root_is_rounded_down() {
        for (a, b, root) in [
            (
                13_646_606_416_243_480_650u64,
                5_362_623_096_017_340_757u64,
                11_563_678_976_317_780_023u128,
            ),
            (
                828_297_572_209_451_210,
                256_234_391_798_106_499,
                10_259_949_861_532_728_696,
            ),
            (
                17_173_424_415_087_031_310,
                7_733_439_206_545_150_307,
                12_378_773_283_244_353_693,
            ),
            (
                10_274_660_223_839_492_867,
                11_912_457_610_577_106_612,
                19_862_626_317_371_165_311,
            ),
        ] {
            let whole = U256::from_parts(u128::from(b), 0);
            let (down, left) = whole.div_rem(&U256::from(a)).unwrap();
            assert!(!left.is_zero(), "{a} {b}");
            let up = down.checked_add(&U256::ONE).unwrap();
            assert_eq!(up, U256::mul(root, root), "{a} {b}");
            assert_eq!(root_bit_by_bit(&up), root, "{a} {b}");
            assert_eq!(constant_product_sqrt_price(a, b), Some(root - 1), "{a} {b}");
        }
    }

    /// The price the program wrote after swaps on three recorded pools
    /// priced on a constant product, from the amounts it tracked then.
    #[test]
    fn the_price_of_a_constant_product_is_the_root_of_b_over_a() {
        for (a, b, written) in [
            (
                38_229_223_639_443u64,
                718_147_930_621u64,
                2_528_301_951_977_300_226u128,
            ),
            (
                38_229_223_640_443,
                718_147_930_603,
                2_528_301_951_912_547_287,
            ),
            (
                38_230_223_639_443,
                718_129_168_341,
                2_528_235_858_066_695_194,
            ),
            (
                38_229_223_587_009,
                718_147_931_607,
                2_528_301_955_446_819_096,
            ),
            (
                38_176_860_879_123,
                719_134_130_621,
                2_531_771_842_089_026_668,
            ),
            (9_444_570_614, 165_056_198_863, 77_116_006_836_263_583_710),
            (9_444_571_614, 165_056_181_401, 77_115_998_674_490_620_297),
            (10_444_570_614, 149_265_779_442, 69_735_601_917_814_327_617),
            (9_388_260_246, 166_046_998_637, 77_578_732_109_927_638_638),
            (
                3_759_929_221_731_479,
                173_710_022_655,
                125_384_059_337_936_505,
            ),
            (
                3_759_930_221_731_479,
                173_709_976_501,
                125_384_026_007_214_410,
            ),
            (
                3_738_515_506_680_040,
                174_706_012_811,
                126_102_604_189_334_591,
            ),
            // Written amounts: one atom a side, and nothing of token b.
            (1, 1, 1 << 64),
            (2, 718_147_930_621, 11_053_802_007_252_703_208_957_028),
            (38_229_223_639_443, 1, 2_983_472_116_416),
            (38_229_223_639_443, 0, 0),
        ] {
            assert_eq!(constant_product_sqrt_price(a, b), Some(written), "{a} {b}");
        }
        assert_eq!(constant_product_sqrt_price(4, 1), Some(1 << 63));
        assert_eq!(constant_product_sqrt_price(1, 4), Some(1 << 65));
        assert_eq!(
            constant_product_sqrt_price(1, u64::MAX),
            Some(79_228_162_514_264_337_591_396_466_687)
        );
        assert_eq!(constant_product_sqrt_price(u64::MAX, 1), Some(1 << 32));
        // Nothing of token a: the program divides by it.
        assert_eq!(constant_product_sqrt_price(0, 1), None);
        assert_eq!(constant_product_sqrt_price(0, 0), None);
    }

    #[test]
    fn a_swap_is_one_the_pool_can_write_down() {
        // What the pool tracks of the output covers what goes out, to the
        // atom, on a pool priced between two prices.
        for a_to_b in [true, false] {
            let pool = ranged(if a_to_b {
                swap(true, 1_000, 500)
            } else {
                swap(false, 500, 1_000)
            });
            assert!(pool.applies(10, 500, 0, Some(ONE_Q64)));
            assert!(!pool.applies(10, 501, 0, Some(ONE_Q64)));
            assert!(pool.applies(0, 0, 0, Some(ONE_Q64)));
        }
        // A constant product pays out all it tracks of token b, and not
        // all it tracks of token a: the price it writes after the swap
        // is of b over a.
        let gives_a = swap(true, 1_000, 500);
        assert!(gives_a.applies(10, 500, 0, None));
        assert!(!gives_a.applies(10, 501, 0, None));
        assert!(gives_a.applies(0, 0, 0, None));
        let gives_b = swap(false, 500, 1_000);
        assert!(gives_b.applies(10, 499, 0, None));
        assert!(!gives_b.applies(10, 500, 0, None));
        assert!(!gives_b.applies(10, 501, 0, None));
        assert!(gives_b.applies(0, 0, 0, None));
        // One that tracks nothing of token a takes it, and is left some;
        // with nothing coming in it is left none.
        let no_a = swap(true, 0, 500);
        assert!(no_a.applies(1, 500, 0, None));
        assert!(!no_a.applies(0, 0, 0, None));
        assert!(!swap(false, 0, 500).applies(1, 0, 0, None));
        assert!(ranged(swap(false, 0, 500)).applies(1, 0, 0, Some(ONE_Q64)));
        // What it tracks of the input grows within a balance.
        let full = swap(true, u64::MAX - 5, 500);
        assert!(full.applies(5, 1, 0, None));
        assert!(!full.applies(6, 1, 0, None));
        let full = swap(false, 500, u64::MAX - 5);
        assert!(full.applies(5, 1, 0, None));
        assert!(!full.applies(6, 1, 0, None));
        // So does token b with the share of the fee the pool keeps: of a
        // swap that gives it, and of one that takes it.
        let keeping = |a_to_b: bool, a: u64, b: u64| Swap {
            compounding_fee_bps: 10_000,
            ..swap(a_to_b, a, b)
        };
        let gives_b = keeping(false, 500, u64::MAX - 100);
        assert!(gives_b.applies(50, 1, 50, None));
        assert!(!gives_b.applies(50, 1, 51, None));
        let takes_b = keeping(true, 500, u64::MAX - 100);
        assert!(takes_b.applies(1, 10, 110, None));
        assert!(!takes_b.applies(1, 10, 111, None));
        // On a pool with a dynamic fee the bins are counted twice: from
        // the reference to the price after, and from the price before.
        let dynamic = |reference: u128, sqrt_price: u128| {
            ranged(Swap {
                volatility: Some(Volatility {
                    bin_step: BIN_STEP,
                    sqrt_price_reference: reference,
                    volatility_reference: 0,
                }),
                sqrt_price,
                ..swap(true, 1_000, 500)
            })
        };
        let after = Some(ONE_Q64);
        assert!(dynamic(ONE_Q64, ONE_Q64).applies(1, 1, 0, after));
        assert!(!dynamic(1, ONE_Q64).applies(1, 1, 0, after));
        assert!(!dynamic(ONE_Q64, 1).applies(1, 1, 0, after));
        assert!(!dynamic(0, ONE_Q64).applies(1, 1, 0, after));
        // A swap with no price after it cannot be counted.
        assert!(!dynamic(ONE_Q64, ONE_Q64).applies(1, 1, 0, None));
    }

    /// **The count from the price before is added to nothing.** Only the
    /// count from the reference goes onto the volatility reference: with
    /// that reference at the most there is, a swap that ends on the
    /// reference price, ten thousand bins from the price it started at,
    /// adds no bin to it and can be written down. The same bins counted
    /// from the reference cannot.
    #[test]
    fn the_count_from_the_price_before_is_added_to_nothing() {
        let full = |reference: u128, sqrt_price: u128, onto: u128| {
            ranged(Swap {
                volatility: Some(Volatility {
                    bin_step: BIN_STEP,
                    sqrt_price_reference: reference,
                    volatility_reference: onto,
                }),
                sqrt_price,
                ..swap(true, 1_000, 500)
            })
        };
        let (after, far) = (ONE_Q64, 2 * ONE_Q64);
        // The two prices are bins apart, and their count is carried.
        assert!(bins_count(BIN_STEP, far, after, Some(0)));
        assert!(!bins_count(BIN_STEP, far, after, Some(u128::MAX)));
        assert!(full(after, far, u128::MAX).applies(1, 1, 0, Some(after)));
        assert!(!full(far, after, u128::MAX).applies(1, 1, 0, Some(after)));
        assert!(!full(far, far, u128::MAX).applies(1, 1, 0, Some(after)));
        assert!(full(far, far, 0).applies(1, 1, 0, Some(after)));
    }

    /// **A constant product with a dynamic fee counts its bins too**, to
    /// the price of what the pool tracks after the swap, the compounded
    /// share of the fee included: `⌊upper / 2⁶⁴⌋` under the lower price,
    /// from the reference and from the price before.
    #[test]
    fn the_bins_of_a_constant_product_are_counted_to_the_price_it_is_left_at() {
        // 1,000 and 16,000 tracked: a price of 4 in Q64.64, which a swap
        // of nothing leaves where it is.
        let four = 4 * ONE_Q64;
        let tracker = |reference: u128, onto: u128| Volatility {
            bin_step: BIN_STEP,
            sqrt_price_reference: reference,
            volatility_reference: onto,
        };
        let dynamic = |a_to_b: bool, reference: u128, sqrt_price: u128| Swap {
            volatility: Some(tracker(reference, 0)),
            sqrt_price,
            ..swap(a_to_b, 1_000, 16_000)
        };
        assert_eq!(constant_product_sqrt_price(1_000, 16_000), Some(four));
        for a_to_b in [true, false] {
            let at = |reference: u128, sqrt_price: u128| {
                dynamic(a_to_b, reference, sqrt_price).applies(0, 0, 0, None)
            };
            assert!(at(four, four), "{a_to_b}");
            // A reference under the price: counted from 5 up, and not at
            // 4, where the price over 2⁶⁴ is the reference itself.
            assert!(at(5, four), "{a_to_b}");
            assert!(!at(4, four), "{a_to_b}");
            assert!(!at(1, four), "{a_to_b}");
            assert!(!at(0, four), "{a_to_b}");
            // A reference above it: counted while it is under the price
            // times 2⁶⁴.
            assert!(at(u128::MAX, four), "{a_to_b}");
            // The price before, the same way.
            assert!(at(four, 5), "{a_to_b}");
            assert!(!at(four, 4), "{a_to_b}");
            assert!(!at(four, 0), "{a_to_b}");
            assert!(at(four, u128::MAX), "{a_to_b}");
        }
        // The price is the one the swap leaves: 1,000 of token a in and
        // 12,000 of b out leave 2,000 and 4,000, a square root of
        // 1.41..., under 2: a reference of 2 counts there and not at
        // the price before.
        let left = constant_product_sqrt_price(2_000, 4_000).unwrap();
        assert_eq!(left >> 64, 1);
        assert!(!dynamic(true, 4, four).applies(0, 0, 0, None));
        assert!(!dynamic(true, 2, 5).applies(0, 0, 0, None));
        assert!(dynamic(true, 2, 5).applies(1_000, 12_000, 0, None));
        assert!(!dynamic(true, 1, 5).applies(1_000, 12_000, 0, None));
        // The share of the fee the pool keeps is in the price: all of
        // token b out leaves a price of nothing, which cannot be
        // counted, and the fee kept leaves one that can.
        let keeping = |reference: u128| Swap {
            compounding_fee_bps: 10_000,
            ..dynamic(true, reference, ONE_Q64)
        };
        assert!(!dynamic(true, ONE_Q64, ONE_Q64).applies(0, 16_000, 1_000, None));
        assert!(keeping(ONE_Q64).applies(0, 16_000, 1_000, None));
        assert_eq!(constant_product_sqrt_price(1_000, 1_000), Some(ONE_Q64));
        // Without a dynamic fee nothing is counted, whatever the price.
        assert!(swap(true, 1_000, 16_000).applies(0, 16_000, 0, None));
        // The count from the reference goes onto the volatility
        // reference: a swap that crosses no bin adds nothing to the most
        // there can be, and each bin crossed is 20,000 more.
        let onto = |volatility_reference: u128| Swap {
            volatility: Some(tracker(four, volatility_reference)),
            sqrt_price: four,
            ..swap(true, 1_000, 16_000)
        };
        assert!(onto(u128::MAX).applies(0, 0, 0, None));
        // 1 of token a in and 16 of b out leave a price 10 bins under
        // the price of 4: 200,000 to add.
        assert!(onto(0).applies(1, 16, 0, None));
        assert!(onto(u128::MAX - 200_000).applies(1, 16, 0, None));
        assert!(!onto(u128::MAX - 199_999).applies(1, 16, 0, None));
        assert!(!onto(u128::MAX).applies(1, 16, 0, None));
    }
}
