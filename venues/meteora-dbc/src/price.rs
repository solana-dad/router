//! **What a swap on a curve pays**: the program's arithmetic, on numbers.
//!
//! A curve is a list of segments, each a price it ends at and a liquidity
//! (`√P` in Q64.64, `L`): the first starts at the config's start price,
//! every other where the one before it ends. A buy climbs them, a sale
//! goes down them, and inside a segment the amounts are the ones of a
//! position between two prices:
//!
//! - the quote between two prices is `L·(√U − √L) / 2¹²⁸`, the coin
//!   `L·(√U − √L) / (√L·√U)`;
//! - quote in moves the price up by `⌊Δq·2¹²⁸ / L⌋`, coin in moves it down
//!   to `⌈L·√P / (L + Δb·√P)⌉`; quote out moves it down by
//!   `⌈Δq·2¹²⁸ / L⌉`, coin out moves it up to `⌈L·√P / (L − Δb·√P)⌉`.
//!
//! A buy stops at the price the curve migrates at: what an exact input
//! has left there is a swap the program refuses, and what a partial fill
//! has left stays with the trader. A sale stops at the start price the
//! same way.
//!
//! A swap is charged one fee, a numerator over 10⁹: the config's base fee
//! at the clock (flat, on a schedule, or, inside the rate limiter's
//! window, a function of a buy's size) plus the variable fee of a config
//! that has a dynamic one, capped at 99%. It is taken from the input of a
//! buy on a config that takes its fee in the quote, and from the output
//! of every other swap. A fifth of it is the protocol's, a fifth of that
//! the referral's where a swap names one, and the rest is shared between
//! the creator and the partner as the config says.
//!
//! Nothing here reads an account.

use dad_num::U256;
use dad_venue::{Clock, Refusal};

use crate::accounts::{
    Activation, BaseFeeMode, DynamicFee, Fees, PoolConfig, Segment, Terms, VirtualPool, Volatility,
    SEGMENTS,
};

/// What a fee numerator is over.
pub const FEE_DENOMINATOR: u64 = 1_000_000_000;
/// The most a swap's whole fee can be, over 10⁹: 99%.
pub const MAX_FEE_NUMERATOR: u64 = 990_000_000;
/// The protocol's share of a fee, in hundredths.
pub const PROTOCOL_FEE_PERCENT: u64 = 20;
/// The referral's share of the protocol's, in hundredths, where a swap
/// names one.
pub const REFERRAL_FEE_PERCENT: u64 = 20;
const MAX_BASIS_POINT: u64 = 10_000;
const ONE_Q64: u128 = 1 << 64;
/// The first exponent the program's power does not take: it reads
/// nineteen bits of one.
const POW_EXPONENTS: u32 = 0x80000;
/// How far the migration of a curve is, as a swap writes it when it
/// completes the curve ([`crate::accounts::MigrationProgress`]).
const POST_BONDING_CURVE: u8 = 1;
const LOCKED_VESTING: u8 = 2;

const ARITHMETIC: Refusal = Refusal::Degenerate("the curve's fee does not compute");

/// A number of 256 bits as a u64. `None` past one.
fn narrow(n: U256) -> Option<u64> {
    u64::try_from(n.try_u128()?).ok()
}

/// **The coin between two prices**: `L·(√U − √L) / (√L·√U)`, rounded up
/// where `up`, in 256 bits. `None` where the program stops: the lower
/// price above the upper one, or a price of zero.
pub fn delta_base(lower: u128, upper: u128, liquidity: u128, up: bool) -> Option<U256> {
    U256::mul(liquidity, upper.checked_sub(lower)?).div_round(&U256::mul(lower, upper), up)
}

/// **The quote between two prices**: `L·(√U − √L) / 2¹²⁸`, rounded up
/// where `up`. It fits 128 bits. `None` for a lower price above the upper
/// one.
pub fn delta_quote(lower: u128, upper: u128, liquidity: u128, up: bool) -> Option<u128> {
    let (whole, part) = U256::mul(liquidity, upper.checked_sub(lower)?).parts();
    if up && part != 0 {
        whole.checked_add(1)
    } else {
        Some(whole)
    }
}

/// The program asserts a price and a liquidity above zero before it moves
/// a price by an amount.
fn movable(sqrt_price: u128, liquidity: u128) -> Option<()> {
    (sqrt_price != 0 && liquidity != 0).then_some(())
}

/// The price after `amount` of the coin comes in: `⌈L·√P / (L + Δb·√P)⌉`.
fn next_from_base_in(sqrt_price: u128, liquidity: u128, amount: u64) -> Option<u128> {
    movable(sqrt_price, liquidity)?;
    if amount == 0 {
        return Some(sqrt_price);
    }
    let denominator =
        U256::mul(u128::from(amount), sqrt_price).checked_add(&U256::from(liquidity))?;
    U256::mul(liquidity, sqrt_price)
        .div_round(&denominator, true)?
        .try_u128()
}

/// The price after `amount` of the quote comes in: `√P + ⌊Δq·2¹²⁸ / L⌋`.
fn next_from_quote_in(sqrt_price: u128, liquidity: u128, amount: u64) -> Option<u128> {
    movable(sqrt_price, liquidity)?;
    let step = U256::from_parts(u128::from(amount), 0).div_round(&U256::from(liquidity), false)?;
    step.checked_add(&U256::from(sqrt_price))?.try_u128()
}

/// The price after `amount` of the coin goes out: `⌈L·√P / (L − Δb·√P)⌉`.
/// `None` where the output takes all the liquidity there is.
fn next_from_base_out(sqrt_price: u128, liquidity: u128, amount: u64) -> Option<u128> {
    movable(sqrt_price, liquidity)?;
    if amount == 0 {
        return Some(sqrt_price);
    }
    let denominator =
        U256::from(liquidity).checked_sub(&U256::mul(u128::from(amount), sqrt_price))?;
    U256::mul(liquidity, sqrt_price)
        .div_round(&denominator, true)?
        .try_u128()
}

/// The price after `amount` of the quote goes out: `√P − ⌈Δq·2¹²⁸ / L⌉`.
fn next_from_quote_out(sqrt_price: u128, liquidity: u128, amount: u64) -> Option<u128> {
    movable(sqrt_price, liquidity)?;
    let step = U256::from_parts(u128::from(amount), 0).div_round(&U256::from(liquidity), true)?;
    U256::from(sqrt_price).checked_sub(&step)?.try_u128()
}

/// The lowest price and the highest a pool the curve migrates to is made
/// between, `√P` in Q64.64: the program's bounds.
pub const MIN_SQRT_PRICE: u128 = 4_295_048_016;
pub const MAX_SQRT_PRICE: u128 = 79_226_673_521_066_979_257_578_248_091;

/// **The price a curve stops at**, as the program works it out when it
/// writes a config: where the quote the curve takes from `start` up its
/// segments, each its price rounded up, reaches `threshold`. `None` where
/// the segments do not hold that much, or the program stops.
pub fn migration_sqrt_price(threshold: u64, start: u128, curve: &[Segment]) -> Option<u128> {
    let (first, rest) = curve.split_first()?;
    let whole = delta_quote(start, first.sqrt_price, first.liquidity, true)?;
    if whole > u128::from(threshold) {
        return next_from_quote_in(start, first.liquidity, threshold);
    }
    let mut left = threshold.checked_sub(u64::try_from(whole).ok()?)?;
    let mut price = first.sqrt_price;
    for segment in rest {
        let most = delta_quote(price, segment.sqrt_price, segment.liquidity, true)?;
        if most > u128::from(left) {
            return next_from_quote_in(price, segment.liquidity, left);
        }
        left = left.checked_sub(u64::try_from(most).ok()?)?;
        price = segment.sqrt_price;
    }
    (left == 0).then_some(price)
}

/// **The coin a curve must still hold when it completes**, as the program
/// works it out when it writes a config: what the pool it migrates to
/// takes at `sqrt_price` beside the quote it deposits, the threshold less
/// the migration's share (`fee_percentage`, rounded up for the deposit).
/// A pool of constant product (`constant_product`: the first pool program
/// a curve migrates to, or the other one compounding its fees) takes
/// `⌈Δq·2¹²⁸ / √P²⌉`; one of concentrated liquidity between the bounds
/// takes the coin of the liquidity the quote makes down to the lowest
/// price, up to the highest, rounded up. `None` where the program stops.
pub fn migration_base_threshold(
    quote_threshold: u64,
    fee_percentage: u8,
    sqrt_price: u128,
    constant_product: bool,
) -> Option<u64> {
    let kept = 100u128.checked_sub(u128::from(fee_percentage))?;
    let quote = u128::from(quote_threshold).checked_mul(kept)?.div_ceil(100);
    let deposit = U256::from_parts(quote, 0);
    if constant_product {
        return narrow(deposit.div_round(&U256::mul(sqrt_price, sqrt_price), true)?);
    }
    let above = U256::from(sqrt_price.checked_sub(MIN_SQRT_PRICE)?);
    let liquidity = deposit.div_round(&above, false)?.try_u128()?;
    narrow(delta_base(sqrt_price, MAX_SQRT_PRICE, liquidity, true)?)
}

/// What a walk of the curve came to: the amount it pays (or takes), the
/// price it stopped at, and what was left of the amount it was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Walked {
    pub amount: u64,
    pub sqrt_price: u128,
    pub left: u64,
    /// The segments the walk priced on: what the program's loop computed
    /// a delta for, which is what its compute grows with.
    pub steps: u8,
    /// Whether a sale went on under the lowest point it met, on the
    /// stretch down to the start price, which the program prices apart
    /// from its loop. It is one of the `steps`.
    pub tail: bool,
    /// Whether a sale was stopped at the start price: the program then
    /// works out what of the input that stretch took.
    pub stopped: bool,
}

/// **A curve at a price**: the config's segments, the price they start
/// at and the price a buy stops at.
#[derive(Debug, Clone, Copy)]
pub struct Curve<'a> {
    pub sqrt_start_price: u128,
    pub migration_sqrt_price: u128,
    pub segments: &'a [Segment; SEGMENTS],
    pub sqrt_price: u128,
}

impl<'a> Curve<'a> {
    /// The curve of `config` at `sqrt_price`.
    pub const fn of(config: &'a PoolConfig, sqrt_price: u128) -> Curve<'a> {
        Curve {
            sqrt_start_price: config.sqrt_start_price,
            migration_sqrt_price: config.migration_sqrt_price,
            segments: &config.curve,
            sqrt_price,
        }
    }

    /// **`amount` of the quote in**: the coin it buys, up the segments to
    /// the price the curve migrates at. What is left there is in the
    /// answer.
    pub fn buy_in(&self, amount: u64) -> Option<Walked> {
        let stop = self.migration_sqrt_price;
        let (mut current, mut left, mut out) = (self.sqrt_price, amount, 0u64);
        let mut steps = 0u8;
        for segment in self.segments {
            if segment.sqrt_price == 0 || segment.liquidity == 0 {
                break;
            }
            let target = stop.min(segment.sqrt_price);
            if target <= current {
                continue;
            }
            steps += 1;
            let most = delta_quote(current, target, segment.liquidity, true)?;
            if u128::from(left) < most {
                let next = next_from_quote_in(current, segment.liquidity, left)?;
                let bought = narrow(delta_base(current, next, segment.liquidity, false)?)?;
                out = out.checked_add(bought)?;
                current = next;
                left = 0;
                break;
            }
            let bought = narrow(delta_base(current, target, segment.liquidity, false)?)?;
            out = out.checked_add(bought)?;
            current = target;
            // Not above `left`: it fits.
            left = left.checked_sub(u64::try_from(most).ok()?)?;
            if target == stop {
                break;
            }
        }
        Some(Walked {
            amount: out,
            sqrt_price: current,
            left,
            steps,
            tail: false,
            stopped: false,
        })
    }

    /// **`amount` of the coin in**: the quote it sells for, down the
    /// segments to the start price. What is left there is in the answer.
    ///
    /// Above a point the curve has the liquidity of the segment that ends
    /// at the next one; below the first point, the first segment's.
    pub fn sell_in(&self, amount: u64) -> Option<Walked> {
        let (mut current, mut left, mut out) = (self.sqrt_price, amount, 0u64);
        let mut steps = 0u8;
        for at in (0..SEGMENTS - 1).rev() {
            let (point, above) = (self.segments.get(at)?, self.segments.get(at + 1)?);
            if point.sqrt_price == 0 || point.liquidity == 0 || point.sqrt_price >= current {
                continue;
            }
            steps += 1;
            let most = delta_base(point.sqrt_price, current, above.liquidity, true)?;
            if U256::from(left) < most {
                let next = next_from_base_in(current, above.liquidity, left)?;
                let sold =
                    u64::try_from(delta_quote(next, current, above.liquidity, false)?).ok()?;
                out = out.checked_add(sold)?;
                current = next;
                left = 0;
                break;
            }
            let sold = u64::try_from(delta_quote(
                point.sqrt_price,
                current,
                above.liquidity,
                false,
            )?)
            .ok()?;
            out = out.checked_add(sold)?;
            current = point.sqrt_price;
            left = left.checked_sub(narrow(most)?)?;
        }
        let tail = left != 0;
        let mut stopped = false;
        if tail {
            steps += 1;
            let first = self.segments.first()?.liquidity;
            let mut next = next_from_base_in(current, first, left)?;
            if next < self.sqrt_start_price {
                stopped = true;
                next = self.sqrt_start_price;
                let taken = narrow(delta_base(next, current, first, true)?)?;
                left = left.checked_sub(taken)?;
            } else {
                left = 0;
            }
            let sold = u64::try_from(delta_quote(next, current, first, false)?).ok()?;
            out = out.checked_add(sold)?;
            current = next;
        }
        Some(Walked {
            amount: out,
            sqrt_price: current,
            left,
            steps,
            tail,
            stopped,
        })
    }

    /// **`amount` of the coin out**: the quote it costs, up the segments
    /// to the last one's end. `None` past it. The walk does not stop at
    /// the price the curve migrates at: a swap that pins its output is
    /// held to that price after it ([`Swap::exact_out`]).
    pub fn buy_out(&self, amount: u64) -> Option<Walked> {
        let (mut current, mut left, mut cost) = (self.sqrt_price, amount, 0u64);
        let mut steps = 0u8;
        for segment in self.segments {
            if segment.sqrt_price == 0 || segment.liquidity == 0 {
                break;
            }
            if segment.sqrt_price <= current {
                continue;
            }
            steps += 1;
            let most = delta_base(current, segment.sqrt_price, segment.liquidity, false)?;
            if U256::from(left) < most {
                let next = next_from_base_out(current, segment.liquidity, left)?;
                let paid =
                    u64::try_from(delta_quote(current, next, segment.liquidity, true)?).ok()?;
                cost = cost.checked_add(paid)?;
                current = next;
                left = 0;
                break;
            }
            let paid = u64::try_from(delta_quote(
                current,
                segment.sqrt_price,
                segment.liquidity,
                true,
            )?)
            .ok()?;
            cost = cost.checked_add(paid)?;
            current = segment.sqrt_price;
            left = left.checked_sub(narrow(most)?)?;
        }
        (left == 0).then_some(Walked {
            amount: cost,
            sqrt_price: current,
            left,
            steps,
            tail: false,
            stopped: false,
        })
    }

    /// **`amount` of the quote out**: the coin it costs, down the segments
    /// to the start price. `None` below it.
    pub fn sell_out(&self, amount: u64) -> Option<Walked> {
        let (mut current, mut left, mut cost) = (self.sqrt_price, amount, 0u64);
        let mut steps = 0u8;
        for at in (0..SEGMENTS - 1).rev() {
            let (point, above) = (self.segments.get(at)?, self.segments.get(at + 1)?);
            if point.sqrt_price == 0 || point.liquidity == 0 || point.sqrt_price >= current {
                continue;
            }
            steps += 1;
            let most = delta_quote(point.sqrt_price, current, above.liquidity, false)?;
            if u128::from(left) < most {
                let next = next_from_quote_out(current, above.liquidity, left)?;
                let paid = narrow(delta_base(next, current, above.liquidity, true)?)?;
                cost = cost.checked_add(paid)?;
                current = next;
                left = 0;
                break;
            }
            let paid = narrow(delta_base(
                point.sqrt_price,
                current,
                above.liquidity,
                true,
            )?)?;
            cost = cost.checked_add(paid)?;
            current = point.sqrt_price;
            left = left.checked_sub(u64::try_from(most).ok()?)?;
        }
        let tail = left != 0;
        if tail {
            steps += 1;
            let first = self.segments.first()?.liquidity;
            let most = delta_quote(self.sqrt_start_price, current, first, false)?;
            if u128::from(left) > most {
                return None;
            }
            let next = next_from_quote_out(current, first, left)?;
            if next < self.sqrt_start_price {
                return None;
            }
            let paid = narrow(delta_base(next, current, first, true)?)?;
            cost = cost.checked_add(paid)?;
            current = next;
        }
        Some(Walked {
            amount: cost,
            sqrt_price: current,
            left: 0,
            steps,
            tail,
            stopped: false,
        })
    }

    /// **The price the next atom trades at one way**, where anything
    /// trades that way at any amount. A buy trades at the curve's price
    /// where a segment with liquidity ends above it, under the price the
    /// curve migrates at. A sale trades at the curve's price where the
    /// curve has liquidity under it, above the start price; over a
    /// stretch with none, which only a price written above the last
    /// segment has, the program takes a sale down to the next point for
    /// nothing, and the sale trades from there.
    fn spot_price(&self, buy: bool) -> Option<u128> {
        if self.sqrt_price == 0 {
            return None;
        }
        if buy {
            for segment in self.segments {
                if segment.sqrt_price == 0 || segment.liquidity == 0 {
                    break;
                }
                if self.migration_sqrt_price.min(segment.sqrt_price) > self.sqrt_price {
                    return Some(self.sqrt_price);
                }
            }
            return None;
        }
        let mut current = self.sqrt_price;
        for at in (0..SEGMENTS - 1).rev() {
            let (point, above) = (self.segments.get(at)?, self.segments.get(at + 1)?);
            if point.sqrt_price == 0 || point.liquidity == 0 || point.sqrt_price >= current {
                continue;
            }
            if above.liquidity != 0 {
                return Some(current);
            }
            current = point.sqrt_price;
        }
        (current > self.sqrt_start_price && self.segments.first()?.liquidity != 0)
            .then_some(current)
    }
}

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
/// arithmetic stops: a linear schedule that goes below zero, a reduction
/// above the whole, a power that truncates to nothing.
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
    let rate = u128::from(reduction).checked_mul(ONE_Q64)? / u128::from(MAX_BASIS_POINT);
    let power = pow(ONE_Q64.checked_sub(rate)?, u32::try_from(period).ok()?)?;
    u64::try_from(power.checked_mul(u128::from(cliff))? >> 64).ok()
}

/// The program's power of a Q64.64 base: one bit of the exponent at a
/// time from the lowest, every product truncated, the base squared
/// nineteen times whatever the exponent. The order of the truncations is
/// the number. A base of one or more is inverted first and the result
/// inverted back, as the program does: here that is the base of a
/// schedule that reduces nothing.
fn pow(base: u128, exponent: u32) -> Option<u128> {
    if exponent == 0 {
        return Some(ONE_Q64);
    }
    if exponent >= POW_EXPONENTS {
        return None;
    }
    let (mut squared, inverted) = if base >= ONE_Q64 {
        (u128::MAX.checked_div(base)?, true)
    } else {
        (base, false)
    };
    let mut result = ONE_Q64;
    let mut bit = 1u32;
    loop {
        if exponent & bit != 0 {
            result = result.checked_mul(squared)? >> 64;
        }
        bit <<= 1;
        if bit >= POW_EXPONENTS {
            break;
        }
        squared = squared.checked_mul(squared)? >> 64;
    }
    if result == 0 {
        return None;
    }
    if inverted {
        u128::MAX.checked_div(result)
    } else {
        Some(result)
    }
}

/// **A fee taken out of `amount`**: `⌈amount · fee / 10⁹⌉`, and what is
/// left: `(amount − fee, fee)`.
pub fn excluded_fee(fee_numerator: u64, amount: u64) -> Option<(u64, u64)> {
    let fee = u64::try_from(
        (u128::from(amount) * u128::from(fee_numerator)).div_ceil(u128::from(FEE_DENOMINATOR)),
    )
    .ok()?;
    Some((amount.checked_sub(fee)?, fee))
}

/// **The amount whose fee leaves `amount`**: `⌈amount · 10⁹ / (10⁹ −
/// fee)⌉`, and the fee: `(gross, gross − amount)`.
pub fn included_fee(fee_numerator: u64, amount: u64) -> Option<(u64, u64)> {
    let rest = u128::from(FEE_DENOMINATOR.checked_sub(fee_numerator)?);
    if rest == 0 {
        return None;
    }
    let gross =
        u64::try_from((u128::from(amount) * u128::from(FEE_DENOMINATOR)).div_ceil(rest)).ok()?;
    Some((gross, gross.checked_sub(amount)?))
}

/// **Who a fee goes to.** The four add up to the fee.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shares {
    /// The protocol's: a fifth of the fee, less the referral's.
    pub protocol: u64,
    /// The referral's, where the swap names one: a fifth of the
    /// protocol's fifth. The program pays it out of the vault at once.
    pub referral: u64,
    /// The partner's: what is left, less the creator's.
    pub partner: u64,
    /// The creator's: the config's share of what is left.
    pub creator: u64,
}

impl Shares {
    /// The shares of `fee`: `⌊fee · 20 / 100⌋` for the protocol, of which
    /// `⌊· 20 / 100⌋` for a referral, and of the rest
    /// `⌊· creator_percent / 100⌋` for the creator. `None` for a share
    /// above the whole, where the program's subtraction stops.
    pub fn of(fee: u64, referral: bool, creator_percent: u8) -> Option<Shares> {
        let protocol = u128::from(fee) * u128::from(PROTOCOL_FEE_PERCENT) / 100;
        let trading = u128::from(fee) - protocol;
        let referral = if referral {
            protocol * u128::from(REFERRAL_FEE_PERCENT) / 100
        } else {
            0
        };
        let creator = trading * u128::from(creator_percent) / 100;
        Some(Shares {
            protocol: (protocol - referral) as u64,
            referral: referral as u64,
            partner: u64::try_from(trading.checked_sub(creator)?).ok()?,
            creator: creator as u64,
        })
    }

    /// The trading fee: the partner's and the creator's together.
    pub const fn trading(&self) -> u64 {
        self.partner + self.creator
    }
}

/// `⌊√n⌋`, a digit of base four at a time, as the program takes it.
fn sqrt(radicand: U256) -> Option<U256> {
    if radicand.is_zero() {
        return Some(U256::ZERO);
    }
    let shift = (radicand.bits() - 1) & !1;
    let mut bit = if shift < 128 {
        U256::from_parts(0, 1 << shift)
    } else {
        U256::from_parts(1 << (shift - 128), 0)
    };
    let (mut left, mut root) = (radicand, U256::ZERO);
    while !bit.is_zero() {
        let with_bit = root.checked_add(&bit)?;
        if left >= with_bit {
            left = left.checked_sub(&with_bit)?;
            root = root.shr(1).checked_add(&bit)?;
        } else {
            root = root.shr(1);
        }
        bit = bit.shr(2);
    }
    Some(root)
}

/// **The rate limiter of a config, inside its window**: a buy pays the
/// cliff on its first `reference` atoms, and `increment` more over 10⁹ on
/// each `reference` after, up to 99%.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limiter {
    pub cliff: u64,
    /// The increment a tier, over 10⁹: the config's basis points times
    /// 10⁵.
    pub increment: u64,
    pub reference: u64,
}

impl Limiter {
    /// The tier at which the rate reaches 99%: `(99% − cliff) /
    /// increment`.
    fn max_index(&self) -> Option<u64> {
        MAX_FEE_NUMERATOR
            .checked_sub(self.cliff)?
            .checked_div(self.increment)
    }

    /// **The fee numerator of a buy of `amount`, fee included**: the cliff
    /// up to the reference; above it the tiers summed
    /// (`x₀·(c + c·a + i·a(a+1)/2) + b·(c + i·(a+1))` for `amount = x₀ +
    /// a·x₀ + b`, and at 99% past the tier that reaches it), divided by
    /// 10⁹ rounding up, and turned back into a numerator,
    /// `⌈fee · 10⁹ / amount⌉`. Both roundings count.
    pub fn of_included(&self, amount: u64) -> Option<u64> {
        if amount <= self.reference {
            return Some(self.cliff);
        }
        let (c, i, x0) = (
            u128::from(self.cliff),
            u128::from(self.increment),
            u128::from(self.reference),
        );
        let over = u128::from(amount) - x0;
        let (a, b) = (over.checked_div(x0)?, over.checked_rem(x0)?);
        let max_index = u128::from(self.max_index()?);
        // `c + c·n + i·n(n+1)/2`: the first `n + 1` tiers, a unit of the
        // reference each.
        let tiers = |n: u128| -> Option<U256> {
            let triangle = U256::mul(n, n + 1).shr(1).scale(i)?;
            U256::mul(c, n + 1).checked_add(&triangle)
        };
        let total = if a < max_index {
            tiers(a)?
                .scale(x0)?
                .checked_add(&U256::mul(b, c + i * (a + 1)))?
        } else {
            let rest = (a - max_index) * x0 + b;
            tiers(max_index)?
                .scale(x0)?
                .checked_add(&U256::mul(rest, u128::from(MAX_FEE_NUMERATOR)))?
        };
        let fee = narrow(total.div_round(&U256::from(FEE_DENOMINATOR), true)?)?;
        u64::try_from((u128::from(fee) * u128::from(FEE_DENOMINATOR)).div_ceil(u128::from(amount)))
            .ok()
    }

    /// What a buy of `amount`, fee included, leaves after its fee.
    fn excluded(&self, amount: u64) -> Option<u64> {
        excluded_fee(self.of_included(amount)?, amount).map(|(left, _)| left)
    }

    /// Whether [`Limiter::of_excluded`] takes a square root for `amount`:
    /// between what the reference leaves after its fee and what the input
    /// at which the rate reaches 99% leaves. It is what the program burns
    /// most of its compute on there.
    pub fn takes_root(&self, amount: u64) -> bool {
        let inside = || {
            if amount <= self.excluded(self.reference)? {
                return Some(false);
            }
            let at_most = U256::mul(
                u128::from(self.max_index()?) + 1,
                u128::from(self.reference),
            );
            let most = self.excluded(narrow(at_most).unwrap_or(u64::MAX))?;
            Some(amount < most)
        };
        inside().unwrap_or(false)
    }

    /// **The fee numerator of a buy that leaves `amount` after its fee**:
    /// the amount whose fee leaves it is found from the tiers (the
    /// quadratic `i·x² − y·x + z = 0` solved for the whole tiers with the
    /// program's integer square root, the rest grossed up at the next
    /// tier's rate), and the numerator is that fee's,
    /// `⌈fee · 10⁹ / input⌉`. `None` where the program stops, which
    /// includes a numerator under the cliff.
    pub fn of_excluded(&self, amount: u64) -> Option<u64> {
        if amount <= self.excluded(self.reference)? {
            return Some(self.cliff);
        }
        let max_index = self.max_index()?;
        let x0 = u128::from(self.reference);
        // The input at which the rate reaches 99%, where it is one.
        let at_most = U256::mul(u128::from(max_index) + 1, x0);
        let (checked_excluded, checked_included, past) = match narrow(at_most) {
            Some(included) => (self.excluded(included)?, included, false),
            None => (self.excluded(u64::MAX)?, u64::MAX, true),
        };
        if amount == checked_excluded {
            return self.of_included(checked_included);
        }
        let included = if amount < checked_excluded {
            let (i, d, c) = (
                u128::from(self.increment),
                u128::from(FEE_DENOMINATOR),
                u128::from(self.cliff),
            );
            // `y = 2·d·x₀ + i·x₀ − 2·c·x₀`, `z = 2·amount·d·x₀`.
            let y = (2 * d * x0 + i * x0).checked_sub(2 * c * x0)?;
            let z = U256::mul(2 * u128::from(amount) * d, x0);
            let discriminant = U256::mul(y, y).checked_sub(&z.scale(4 * i)?)?;
            let whole = U256::from(y)
                .checked_sub(&sqrt(discriminant)?)?
                .div_round(&U256::from(2 * i), false)?;
            let whole = narrow(whole)?;
            let tier = u128::from(whole).checked_div(x0)?;
            let rest = amount.checked_sub(self.excluded(whole)?)?;
            let rate = u64::try_from(c + i * tier).ok()?;
            whole.checked_add(included_fee(rate, rest)?.0)?
        } else {
            if past {
                return None;
            }
            let rest = amount.checked_sub(checked_excluded)?;
            included_fee(MAX_FEE_NUMERATOR, rest)?
                .0
                .checked_add(checked_included)?
        };
        let fee = included.checked_sub(amount)?;
        if included == 0 {
            return None;
        }
        let numerator = u64::try_from(
            (u128::from(fee) * u128::from(FEE_DENOMINATOR)).div_ceil(u128::from(included)),
        )
        .ok()?;
        (numerator >= self.cliff).then_some(numerator)
    }
}

/// The base fee of a swap, before its size is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaseFee {
    /// The same at any size: a flat fee, a schedule at its period, the
    /// cliff of a rate limiter that does not apply.
    Flat(u64),
    /// A function of the size of the buy: inside the rate limiter's
    /// window.
    Limited(Limiter),
}

/// The point of `clock` a config counts in: the slot, or the seconds.
fn point(activation: Activation, clock: &Clock) -> Result<u64, Refusal> {
    match activation {
        Activation::Slot => Ok(clock.slot),
        Activation::Timestamp => seconds(clock),
    }
}

fn seconds(clock: &Clock) -> Result<u64, Refusal> {
    u64::try_from(clock.unix_timestamp).map_err(|_| Refusal::Degenerate("a clock before 1970"))
}

/// **The base fee of a buy or a sale on `pool` at `clock`.** A schedule
/// counts whole periods from the point the curve was made at, and a clock
/// before that point is a swap the program refuses; a schedule with no
/// period is its cliff at any clock. The rate limiter applies to a buy,
/// up to the last point of its window, the points before the curve was
/// made included; one with none of its three numbers set limits nothing.
pub fn base_fee(
    pool: &VirtualPool,
    config: &PoolConfig,
    terms: &Terms,
    buy: bool,
    clock: &Clock,
) -> Result<BaseFee, Refusal> {
    let fee = &config.base_fee;
    let current = point(terms.activation, clock)?;
    match terms.base_fee {
        BaseFeeMode::SchedulerLinear | BaseFeeMode::SchedulerExponential => {
            let frequency = fee.second_factor;
            if frequency == 0 {
                return Ok(BaseFee::Flat(fee.cliff_fee_numerator));
            }
            let period = current
                .checked_sub(pool.activation_point)
                .ok_or(Refusal::Inactive("the curve is not open yet"))?
                / frequency;
            scheduled_fee(
                fee.cliff_fee_numerator,
                fee.first_factor,
                fee.third_factor,
                period,
                terms.base_fee == BaseFeeMode::SchedulerExponential,
            )
            .map(BaseFee::Flat)
            .ok_or(ARITHMETIC)
        }
        BaseFeeMode::RateLimiter => {
            let unset = fee.first_factor == 0 && fee.second_factor == 0 && fee.third_factor == 0;
            let inside = u128::from(current)
                <= u128::from(pool.activation_point) + u128::from(fee.second_factor);
            if unset || !buy || !inside {
                return Ok(BaseFee::Flat(fee.cliff_fee_numerator));
            }
            Ok(BaseFee::Limited(Limiter {
                cliff: fee.cliff_fee_numerator,
                // A u16 times 10⁵ fits.
                increment: u64::from(fee.first_factor) * (FEE_DENOMINATOR / MAX_BASIS_POINT),
                reference: fee.third_factor,
            }))
        }
    }
}

/// How many bins of `bin_step` lie between two prices, twice:
/// `2·⌊(⌊upper·2⁶⁴ / lower⌋ − 2⁶⁴) / bin_step⌋`. `None` where the program
/// stops: a price or a bin step of zero, a ratio past 128 bits.
fn delta_bin(bin_step: u128, a: u128, b: u128) -> Option<u128> {
    let (lower, upper) = (a.min(b), a.max(b));
    let ratio = U256::from(upper)
        .checked_shl64()?
        .div_round(&U256::from(lower), false)?
        .try_u128()?;
    ratio
        .checked_sub(ONE_Q64)?
        .checked_div(bin_step)?
        .checked_mul(2)
}

/// The tracker of a dynamic fee as a swap at `now` finds it: past the
/// filter period the reference is the price the swap starts from, and
/// what the accumulator decays to is what the next one starts from.
fn references(
    volatility: &Volatility,
    dynamic: &DynamicFee,
    sqrt_price: u128,
    now: u64,
) -> Option<Volatility> {
    let elapsed = now.saturating_sub(volatility.last_update_timestamp);
    if elapsed < u64::from(dynamic.filter_period) {
        return Some(*volatility);
    }
    let volatility_reference = if elapsed < u64::from(dynamic.decay_period) {
        volatility
            .volatility_accumulator
            .checked_mul(u128::from(dynamic.reduction_factor))?
            / u128::from(MAX_BASIS_POINT)
    } else {
        0
    };
    Some(Volatility {
        sqrt_price_reference: sqrt_price,
        volatility_reference,
        ..*volatility
    })
}

/// What a swap pays and takes, and what it moves on the curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Priced {
    /// What the pool is sent: the input, its fee included.
    pub taken: u64,
    /// What the pool sends.
    pub sent: u64,
    /// The fee, in atoms of the token it is taken in.
    pub fee: u64,
    /// What is added to what the curve tracks of the input: the input
    /// less a fee taken from it.
    pub net_in: u64,
    /// The price the swap leaves.
    pub sqrt_price: u128,
    /// What a partial fill left with the trader of the amount it was
    /// given, before a fee on the input: `0` for a swap filled whole.
    pub left: u64,
    /// The segments the swap was priced on ([`Walked::steps`]), and
    /// whether the last was the stretch under a sale's lowest point
    /// ([`Walked::tail`]).
    pub steps: u8,
    pub tail: bool,
    /// Whether a sale was stopped at the start price ([`Walked::stopped`]).
    pub stopped: bool,
    /// Whether the fee was found from what the input leaves by the rate
    /// limiter's square root ([`Limiter::takes_root`]).
    pub rooted: bool,
}

/// **A swap resolved at the clock**: what stays put while its amount
/// moves.
#[derive(Debug, Clone, Copy)]
pub struct Swap<'a> {
    /// `true` for a buy: the quote in, the coin out.
    pub buy: bool,
    /// Whether the fee is taken from the input, or from the output.
    pub fee_on_input: bool,
    /// Whether the fee is in the coin, or in the quote.
    pub fee_in_base: bool,
    /// The base fee, before the size of the swap is known.
    pub base: BaseFee,
    /// The variable fee of the accumulator the curve holds, over 10⁹.
    pub variable: u128,
    pool: &'a VirtualPool,
    config: &'a PoolConfig,
    /// The tracker of a dynamic fee as the swap finds it, its references
    /// moved; `None` on a config with no dynamic fee.
    volatility: Option<Volatility>,
    /// The seconds of the clock.
    now: u64,
}

impl<'a> Swap<'a> {
    /// The buy or the sale on `pool` at `clock`. The refusals are the ones
    /// a quote gives for the curve's state: complete, not open yet, a fee
    /// that does not compute.
    pub fn at(
        pool: &'a VirtualPool,
        config: &'a PoolConfig,
        terms: &Terms,
        buy: bool,
        clock: &Clock,
    ) -> Result<Swap<'a>, Refusal> {
        if pool.quote_reserve >= config.migration_quote_threshold {
            return Err(Refusal::Inactive(COMPLETE));
        }
        let base = base_fee(pool, config, terms, buy, clock)?;
        let now = seconds(clock)?;
        let (variable, volatility) = match &config.dynamic_fee {
            Some(dynamic) => (
                variable_fee(
                    pool.volatility.volatility_accumulator,
                    dynamic.bin_step,
                    dynamic.variable_fee_control,
                )
                .ok_or(ARITHMETIC)?,
                Some(
                    references(&pool.volatility, dynamic, pool.sqrt_price, now)
                        .ok_or(ARITHMETIC)?,
                ),
            ),
            None => (0, None),
        };
        Ok(Swap {
            buy,
            fee_on_input: terms.collect.fee_on_input(buy),
            fee_in_base: terms.collect.fee_in_base(buy),
            base,
            variable,
            pool,
            config,
            volatility,
            now,
        })
    }

    fn curve(&self) -> Curve<'a> {
        Curve::of(self.config, self.pool.sqrt_price)
    }

    /// The whole fee numerator: the base fee and the variable fee, capped
    /// at 99%.
    fn capped(&self, base: u64) -> Option<u64> {
        let whole = self.variable.checked_add(u128::from(base))?;
        Some(whole.min(u128::from(MAX_FEE_NUMERATOR)) as u64)
    }

    /// **The whole fee of a swap of `amount`, its fee included**, over
    /// 10⁹: what a swap that pins its input is charged, whichever side
    /// the fee is taken from.
    pub fn fee_of_included(&self, amount: u64) -> Option<u64> {
        self.capped(match self.base {
            BaseFee::Flat(fee) => fee,
            BaseFee::Limited(limiter) => limiter.of_included(amount)?,
        })
    }

    /// Whether the fee of a swap that leaves `amount` after its fee is
    /// found by the rate limiter's square root.
    fn rooted(&self, amount: u64) -> bool {
        matches!(self.base, BaseFee::Limited(limiter) if limiter.takes_root(amount))
    }

    /// **The whole fee of a swap that leaves `amount` after its fee**,
    /// over 10⁹: what a swap that pins its output is charged.
    pub fn fee_of_excluded(&self, amount: u64) -> Option<u64> {
        self.capped(match self.base {
            BaseFee::Flat(fee) => fee,
            BaseFee::Limited(limiter) => limiter.of_excluded(amount)?,
        })
    }

    /// **`amount` in**: what the pool sends for it, and the fee. `None`
    /// is a swap the program refuses: an input the curve cannot take
    /// whole, among them a buy past the price the curve migrates at.
    pub fn exact_in(&self, amount: u64) -> Option<Priced> {
        let priced = self.partial_fill(amount)?;
        (priced.left == 0).then_some(priced)
    }

    /// **`amount` in at most**: the curve takes what it can of it, up to
    /// the price it migrates at or down to its start price, and the
    /// answer says what the pool is sent ([`Priced::taken`]) and what was
    /// left. A swap the curve takes whole is the swap of
    /// [`Swap::exact_in`].
    pub fn partial_fill(&self, amount: u64) -> Option<Priced> {
        let numerator = self.fee_of_included(amount)?;
        let (net, fee_in) = if self.fee_on_input {
            excluded_fee(numerator, amount)?
        } else {
            (amount, 0)
        };
        let walked = if self.buy {
            self.curve().buy_in(net)?
        } else {
            self.curve().sell_in(net)?
        };
        // What the curve did not take is given back: the input is the
        // one whose fee leaves what it took.
        let (taken, net, fee_in, rooted) = if walked.left == 0 {
            (amount, net, fee_in, false)
        } else {
            let net = net.checked_sub(walked.left)?;
            if self.fee_on_input {
                let (gross, fee) = included_fee(self.fee_of_excluded(net)?, net)?;
                (gross, net, fee, self.rooted(net))
            } else {
                (net, net, 0, false)
            }
        };
        let (sent, fee_out) = if self.fee_on_input {
            (walked.amount, 0)
        } else {
            excluded_fee(numerator, walked.amount)?
        };
        Some(Priced {
            taken,
            sent,
            fee: fee_in.checked_add(fee_out)?,
            net_in: net,
            sqrt_price: walked.sqrt_price,
            left: walked.left,
            steps: walked.steps,
            tail: walked.tail,
            stopped: walked.stopped,
            rooted,
        })
    }

    /// **`amount` out**: what the pool takes for it, fee included, and the
    /// fee. `None` is a swap the program refuses.
    pub fn exact_out(&self, amount: u64) -> Option<Priced> {
        let (gross, fee_out, rooted_out) = if self.fee_on_input {
            (amount, 0, false)
        } else {
            let (gross, fee) = included_fee(self.fee_of_excluded(amount)?, amount)?;
            (gross, fee, self.rooted(amount))
        };
        let walked = if self.buy {
            self.curve().buy_out(gross)?
        } else {
            self.curve().sell_out(gross)?
        };
        // Either way: a sale too, on a curve written above that price.
        if walked.sqrt_price > self.config.migration_sqrt_price {
            return None;
        }
        let (taken, fee_in, rooted_in) = if self.fee_on_input {
            let (taken, fee) = included_fee(self.fee_of_excluded(walked.amount)?, walked.amount)?;
            (taken, fee, self.rooted(walked.amount))
        } else {
            (walked.amount, 0, false)
        };
        Some(Priced {
            taken,
            sent: amount,
            fee: fee_in.checked_add(fee_out)?,
            net_in: walked.amount,
            sqrt_price: walked.sqrt_price,
            left: 0,
            steps: walked.steps,
            tail: walked.tail,
            stopped: walked.stopped,
            rooted: rooted_in || rooted_out,
        })
    }

    /// **The curve as the swap leaves it**, as the program writes it: the
    /// price, what it tracks of each token, the fees it holds and has
    /// ever charged, and the tracker of its dynamic fee. `referral` says
    /// whether the swap names one, which is paid out of the vault and is
    /// not held. `None` where the program cannot write the swap down: a
    /// counter past a u64, an output above what the curve tracks, bins
    /// that cannot be counted.
    ///
    /// A curve the swap completes has its progress written by
    /// [`Swap::completed`], once its vault is known to cover the
    /// migration.
    pub fn applied(&self, priced: &Priced, referral: bool) -> Option<VirtualPool> {
        let shares = Shares::of(
            priced.fee,
            referral,
            self.config.creator_trading_fee_percentage,
        )?;
        let mut next = *self.pool;
        let held = |fees: &Fees| -> Option<Fees> {
            Some(Fees {
                protocol: fees.protocol.checked_add(shares.protocol)?,
                partner: fees.partner.checked_add(shares.partner)?,
                creator: fees.creator.checked_add(shares.creator)?,
                total_protocol: fees.total_protocol.checked_add(shares.protocol)?,
                total_trading: fees.total_trading.checked_add(shares.trading())?,
            })
        };
        if self.fee_in_base {
            next.base_fees = held(&next.base_fees)?;
        } else {
            next.quote_fees = held(&next.quote_fees)?;
        }
        // What leaves what the curve tracks of the output: what it sent,
        // and a fee taken from it.
        let gross_out = if self.fee_on_input {
            priced.sent
        } else {
            priced.sent.checked_add(priced.fee)?
        };
        if self.buy {
            next.quote_reserve = next.quote_reserve.checked_add(priced.net_in)?;
            next.base_reserve = next.base_reserve.checked_sub(gross_out)?;
        } else {
            next.base_reserve = next.base_reserve.checked_add(priced.net_in)?;
            next.quote_reserve = next.quote_reserve.checked_sub(gross_out)?;
        }
        next.sqrt_price = priced.sqrt_price;
        if let (Some(dynamic), Some(found)) = (&self.config.dynamic_fee, self.volatility) {
            let moved = delta_bin(
                dynamic.bin_step_u128,
                priced.sqrt_price,
                found.sqrt_price_reference,
            )?;
            let accumulator = found
                .volatility_reference
                .checked_add(moved.checked_mul(u128::from(MAX_BASIS_POINT))?)?
                .min(u128::from(dynamic.max_volatility_accumulator));
            let crossed = delta_bin(
                dynamic.bin_step_u128,
                self.pool.sqrt_price,
                priced.sqrt_price,
            )?;
            next.volatility = Volatility {
                volatility_accumulator: accumulator,
                last_update_timestamp: if crossed > 0 {
                    self.now
                } else {
                    found.last_update_timestamp
                },
                ..found
            };
        }
        next.has_swap = 1;
        Some(next)
    }

    /// Whether `after`, a curve a swap left, is complete: it tracks the
    /// quote the config migrates at.
    pub fn completes(&self, after: &VirtualPool) -> bool {
        after.quote_reserve >= self.config.migration_quote_threshold
    }

    /// **A curve a swap completed**, where its vault of the coin, as the
    /// swap leaves it, covers the migration: what the config migrates
    /// with, the fees the curve holds in the coin and what the config
    /// locks. `None` where it does not, and the program refuses the swap.
    pub fn completed(&self, after: &VirtualPool, base_vault_after: u64) -> Option<VirtualPool> {
        let fees = &after.base_fees;
        let required = self
            .config
            .migration_base_threshold
            .checked_add(
                fees.partner
                    .checked_add(fees.protocol)?
                    .checked_add(fees.creator)?,
            )?
            .checked_add(self.config.locked_vesting.total()?)?;
        (base_vault_after >= required).then_some(VirtualPool {
            migration_progress: if self.config.locked_vesting.any() {
                POST_BONDING_CURVE
            } else {
                LOCKED_VESTING
            },
            ..*after
        })
    }

    /// **`amount` at the curve's price before the swap moves it**: the
    /// rate is what [`Swap::exact_in`] pays for an atom as its amount
    /// goes to nothing, the fee of a swap of no size taken. Both amounts
    /// are the pool's: what arrives, what it sends.
    ///
    /// With `exact_in`, what `amount` of the input is worth,
    /// `⌈amount · rate⌉`; otherwise what `amount` of the output costs,
    /// `⌊amount / rate⌋`. One division of the whole products, the square
    /// of `√P` in 256 bits, [`u64::MAX`] past a u64.
    ///
    /// At `√P` an atom of the coin is worth `√P² / 2¹²⁸` of the quote and
    /// an atom of the quote the inverse, on whichever segment the price
    /// is: a segment's liquidity is no part of the rate. The fee is the
    /// base fee of the clock (the cliff, inside the rate limiter's window:
    /// its fee only grows with size) and the variable fee, capped, from
    /// whichever side it is taken: `(10⁹ − fee) / 10⁹` of the amount is
    /// priced.
    ///
    /// `None` where nothing trades that way at any amount: a buy at the
    /// price the curve migrates at or past its last segment, a sale at
    /// the start price or where the curve has no liquidity under it, and
    /// a price of zero.
    pub fn at_spot(&self, amount: u64, exact_in: bool) -> Option<u64> {
        let numerator = self.capped(match self.base {
            BaseFee::Flat(fee) => fee,
            BaseFee::Limited(limiter) => limiter.cliff,
        })?;
        let kept = FEE_DENOMINATOR
            .checked_sub(numerator)
            .filter(|kept| *kept != 0)?;
        let sqrt_price = self.curve().spot_price(self.buy)?;
        // What multiplies the amount, over what divides it.
        let (n, d) = if exact_in {
            (kept, FEE_DENOMINATOR)
        } else {
            (FEE_DENOMINATOR, kept)
        };
        // The coin is what is asked the worth of: the input of a sale,
        // the output of a buy.
        if self.buy == exact_in {
            base_for_quote_at(amount, sqrt_price, n, d, exact_in)
        } else {
            quote_for_base_at(amount, sqrt_price, n, d, exact_in)
        }
    }
}

/// Why a curve that tracks the quote its config migrates at has no quote.
pub(crate) const COMPLETE: &str = "the curve is complete";

/// The quotient as a u64, [`u64::MAX`] past one.
fn saturated(quotient: &U256) -> u64 {
    narrow(*quotient).unwrap_or(u64::MAX)
}

/// One more, where a quotient that rounds up left a remainder.
fn rounded(floor: u64, up: bool, remainder: bool) -> u64 {
    if up && remainder {
        floor.saturating_add(1)
    } else {
        floor
    }
}

/// **The quote for `amount` of the coin at `√P`**, times `n / d`:
/// `amount · √P² · n / (2¹²⁸ · d)`, rounded up where `up`, [`u64::MAX`]
/// past a u64. `None` where `d` is zero.
fn quote_for_base_at(amount: u64, sqrt_price: u128, n: u64, d: u64, up: bool) -> Option<u64> {
    if d == 0 {
        return None;
    }
    // Under 2¹²⁸: two u64.
    let m = u128::from(amount) * u128::from(n);
    let (square_hi, square_lo) = U256::mul(sqrt_price, sqrt_price).parts();
    // `m · √P² / 2¹²⁸ = m · hi + (m · lo) / 2¹²⁸`: what the division by
    // 2¹²⁸ leaves counts as a remainder.
    let (low_hi, low_lo) = U256::mul(m, square_lo).parts();
    let whole = U256::mul(m, square_hi).checked_add(&U256::from(low_hi))?;
    let (quotient, remainder) = whole.div_rem(&U256::from(d))?;
    Some(rounded(
        saturated(&quotient),
        up,
        !remainder.is_zero() || low_lo != 0,
    ))
}

/// **The coin for `amount` of the quote at `√P`**, times `n / d`:
/// `amount · 2¹²⁸ · n / (√P² · d)`, rounded up where `up`, [`u64::MAX`]
/// past a u64. `None` where `√P` or `d` is zero.
fn base_for_quote_at(amount: u64, sqrt_price: u128, n: u64, d: u64, up: bool) -> Option<u64> {
    if d == 0 || sqrt_price == 0 {
        return None;
    }
    // Under 2¹²⁸: two u64.
    let m = u128::from(amount) * u128::from(n);
    let Some(denominator) = U256::mul(sqrt_price, sqrt_price).scale(u128::from(d)) else {
        // A divisor past 256 bits is past the numerator: nothing, and all
        // of it a remainder.
        return Some(rounded(0, up, m != 0));
    };
    let (quotient, remainder) = U256::from_parts(m, 0).div_rem(&denominator)?;
    Some(rounded(saturated(&quotient), up, !remainder.is_zero()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::{BaseFee as BaseFeeConfig, LockedVesting};

    const NO_SEGMENT: Segment = Segment {
        sqrt_price: 0,
        liquidity: 0,
    };

    /// A curve of three segments from a start price of `2⁵⁶`: to `3·2⁵⁵`
    /// at a liquidity of `2¹⁰⁴`, to `2⁵⁸` at `3·2¹⁰²`, to `2⁶⁰` at
    /// `2¹⁰³`; it migrates at `2⁵⁹`.
    fn segments() -> [Segment; SEGMENTS] {
        let mut curve = [NO_SEGMENT; SEGMENTS];
        curve[0] = Segment {
            sqrt_price: 3 << 55,
            liquidity: 1 << 104,
        };
        curve[1] = Segment {
            sqrt_price: 1 << 58,
            liquidity: 3 << 102,
        };
        curve[2] = Segment {
            sqrt_price: 1 << 60,
            liquidity: 1 << 103,
        };
        curve
    }

    const START: u128 = 1 << 56;
    const MIGRATES_AT: u128 = 1 << 59;

    fn curve(segments: &[Segment; SEGMENTS], sqrt_price: u128) -> Curve<'_> {
        Curve {
            sqrt_start_price: START,
            migration_sqrt_price: MIGRATES_AT,
            segments,
            sqrt_price,
        }
    }

    #[test]
    fn a_delta_is_rounded_as_it_is_asked_and_stops_where_the_programs_does() {
        // 12 · (3 − 2) / (2 · 3) = 2, exactly either way.
        assert_eq!(delta_base(2, 3, 12, false), Some(U256::from(2u64)));
        assert_eq!(delta_base(2, 3, 12, true), Some(U256::from(2u64)));
        // 7 · 3 / 10 = 2.1.
        assert_eq!(delta_base(2, 5, 7, false), Some(U256::from(2u64)));
        assert_eq!(delta_base(2, 5, 7, true), Some(U256::from(3u64)));
        // No move, nothing; the lower above the upper, or a price of
        // zero, no answer.
        assert_eq!(delta_base(5, 5, 7, true), Some(U256::ZERO));
        assert_eq!(delta_base(5, 2, 7, true), None);
        assert_eq!(delta_base(0, 5, 7, true), None);
        // Past a u128, still a number.
        let wide = delta_base(1, 2, u128::MAX, false).unwrap();
        assert_eq!(wide, U256::from(u128::MAX / 2));
        assert_eq!(narrow(wide), None);
        assert_eq!(narrow(U256::from(u64::MAX)), Some(u64::MAX));
        assert_eq!(narrow(U256::from(u128::from(u64::MAX) + 1)), None);
        // 2¹⁰⁰ · (2²⁸ + 1) / 2¹²⁸ = 1 and a part.
        assert_eq!(delta_quote(0, (1 << 28) + 1, 1 << 100, false), Some(1));
        assert_eq!(delta_quote(0, (1 << 28) + 1, 1 << 100, true), Some(2));
        assert_eq!(delta_quote(0, 1 << 28, 1 << 100, true), Some(1));
        assert_eq!(delta_quote(7, 7, 1 << 100, true), Some(0));
        assert_eq!(delta_quote(8, 7, 1 << 100, true), None);
        // The largest product there is rounds up within 128 bits.
        assert_eq!(
            delta_quote(0, u128::MAX, u128::MAX, false),
            Some(u128::MAX - 1)
        );
        assert_eq!(delta_quote(0, u128::MAX, u128::MAX, true), Some(u128::MAX));
    }

    #[test]
    fn a_price_moves_by_an_amount_as_the_program_moves_it() {
        // Quote in: up by ⌊Δ · 2¹²⁸ / L⌋.
        assert_eq!(next_from_quote_in(100, 1 << 127, 3), Some(106));
        assert_eq!(next_from_quote_in(100, 3 << 126, 1), Some(101));
        assert_eq!(next_from_quote_in(100, 1 << 127, 0), Some(100));
        // Quote out: down by ⌈Δ · 2¹²⁸ / L⌉.
        assert_eq!(next_from_quote_out(100, 1 << 127, 3), Some(94));
        assert_eq!(next_from_quote_out(100, 3 << 126, 1), Some(98));
        assert_eq!(next_from_quote_out(1, 1 << 127, 1), None);
        // Coin in: ⌈L · √P / (L + Δ · √P)⌉: 1000 · 10 / (1000 + 3 · 10).
        assert_eq!(next_from_base_in(10, 1_000, 3), Some(10));
        assert_eq!(next_from_base_in(10, 1_000, 30), Some(8));
        assert_eq!(next_from_base_in(10, 1_000, 0), Some(10));
        // Coin out: ⌈L · √P / (L − Δ · √P)⌉: 10000 / 970, 10000 / 700.
        assert_eq!(next_from_base_out(10, 1_000, 3), Some(11));
        assert_eq!(next_from_base_out(10, 1_000, 30), Some(15));
        assert_eq!(next_from_base_out(10, 1_000, 0), Some(10));
        // All the liquidity, and more: no price.
        assert_eq!(next_from_base_out(10, 1_000, 100), None);
        assert_eq!(next_from_base_out(10, 1_000, 101), None);
        // A price or a liquidity of zero moves nowhere, whatever the
        // amount: the program asserts both.
        for amount in [0, 5] {
            assert_eq!(next_from_quote_in(0, 1_000, amount), None);
            assert_eq!(next_from_quote_in(10, 0, amount), None);
            assert_eq!(next_from_quote_out(0, 1_000, amount), None);
            assert_eq!(next_from_quote_out(10, 0, amount), None);
            assert_eq!(next_from_base_in(0, 1_000, amount), None);
            assert_eq!(next_from_base_in(10, 0, amount), None);
            assert_eq!(next_from_base_out(0, 1_000, amount), None);
            assert_eq!(next_from_base_out(10, 0, amount), None);
        }
        // Past a u128.
        assert_eq!(next_from_quote_in(u128::MAX, 1, 1), None);
    }

    /// The quote each segment takes from its start to its end, and the
    /// coin it gives for it, on the curve of [`segments`].
    #[test]
    fn a_buy_climbs_the_segments_and_stops_where_the_curve_migrates() {
        let segments = segments();
        // The first: 2¹⁰⁴ · 2⁵⁵ / 2¹²⁸ = 2³¹ of the quote, for
        // 2¹⁰⁴ · 2⁵⁵ / (2⁵⁶ · 3 · 2⁵⁵) = 2⁴⁸ / 3 of the coin.
        let first = 1u64 << 31;
        let coin = (1u64 << 48) / 3;
        let at_start = curve(&segments, START);
        // The amount that ends a segment is priced on the next too, for
        // nothing: the program's loop goes on to it.
        assert_eq!(
            at_start.buy_in(first),
            Some(Walked {
                amount: coin,
                sqrt_price: 3 << 55,
                left: 0,
                steps: 2,
                tail: false,
                stopped: false,
            })
        );
        // An atom less stays inside the segment, an atom of price under
        // its end; an atom more is priced on the second.
        let inside = at_start.buy_in(first - 1).unwrap();
        assert_eq!((inside.left, inside.steps), (0, 1));
        assert_eq!(inside.sqrt_price, (3 << 55) - (1 << 24));
        assert!(inside.amount < coin);
        let over = at_start.buy_in(first + 1).unwrap();
        assert_eq!((over.left, over.steps), (0, 2));
        assert!(over.sqrt_price > 3 << 55 && over.amount >= coin);
        // The second: 3 · 2¹⁰² · 5 · 2⁵⁵ / 2¹²⁸ = 15 · 2²⁹; the third up
        // to the price the curve migrates at: 2¹⁰³ · 2⁵⁸ / 2¹²⁸ = 2³³.
        let to_the_end = first + (15 << 29) + (1 << 33);
        let all = at_start.buy_in(to_the_end).unwrap();
        assert_eq!((all.sqrt_price, all.left, all.steps), (MIGRATES_AT, 0, 3));
        // What is given past it is left, to the atom, and buys nothing.
        let past = at_start.buy_in(to_the_end + 5).unwrap();
        assert_eq!(
            (past.amount, past.sqrt_price, past.left, past.steps),
            (all.amount, MIGRATES_AT, 5, 3)
        );
        assert_eq!(
            at_start.buy_in(u64::MAX).unwrap().left,
            u64::MAX - to_the_end
        );
        // At that price a buy buys nothing, and above the last segment
        // too.
        for price in [MIGRATES_AT, MIGRATES_AT + 1, 1 << 60, 1 << 61] {
            let walked = curve(&segments, price).buy_in(7).unwrap();
            assert_eq!(
                (walked.amount, walked.left, walked.steps),
                (0, 7, 0),
                "{price}"
            );
        }
        // Nothing in buys nothing, on the first segment it meets.
        assert_eq!(
            at_start.buy_in(0),
            Some(Walked {
                amount: 0,
                sqrt_price: START,
                left: 0,
                steps: 1,
                tail: false,
                stopped: false,
            })
        );
        // The same coin, pinned: what it costs is the quote the segment
        // takes, and the walk stops at the same price.
        let pinned = at_start.buy_out(coin).unwrap();
        assert_eq!((pinned.left, pinned.steps), (0, 2));
        assert_eq!(pinned.sqrt_price, 3 << 55);
        assert!(pinned.amount == first || pinned.amount == first + 1);
        let pinned = at_start.buy_out(coin - 1).unwrap();
        assert_eq!(pinned.steps, 1);
        assert!(pinned.sqrt_price <= 3 << 55 && pinned.amount <= first);
        // A pinned buy walks past the price the curve migrates at, to the
        // last segment's end, and no further.
        let whole = narrow(
            delta_base(START, 3 << 55, 1 << 104, false)
                .unwrap()
                .checked_add(&delta_base(3 << 55, 1 << 58, 3 << 102, false).unwrap())
                .unwrap()
                .checked_add(&delta_base(1 << 58, 1 << 60, 1 << 103, false).unwrap())
                .unwrap(),
        )
        .unwrap();
        let last = at_start.buy_out(whole - 1).unwrap();
        assert!(last.sqrt_price > MIGRATES_AT && last.sqrt_price <= 1 << 60);
        assert_eq!(
            at_start.buy_out(whole).map(|all| all.sqrt_price),
            Some(1 << 60)
        );
        assert_eq!(at_start.buy_out(whole + 1), None);
        assert_eq!(at_start.buy_out(u64::MAX), None);
    }

    #[test]
    fn a_sale_goes_down_the_segments_and_stops_at_the_start_price() {
        let segments = segments();
        // From the end of the first segment down to the start: the coin
        // the segment gave, and the quote it took, an atom of rounding
        // apart.
        let coin = (1u64 << 48) / 3;
        let at_first = curve(&segments, 3 << 55);
        let down = at_first.sell_in(coin + 1).unwrap();
        assert_eq!(
            (
                down.sqrt_price,
                down.left,
                down.steps,
                down.tail,
                down.stopped
            ),
            (START, 0, 1, true, true)
        );
        assert_eq!(down.amount, 1 << 31);
        // More than the stretch takes is left, and the walk says it was
        // stopped.
        let past = at_first.sell_in(coin + 1 + 9).unwrap();
        assert_eq!(
            (past.amount, past.sqrt_price, past.left, past.stopped),
            (1 << 31, START, 9, true)
        );
        // Less stays above the start, and is not stopped.
        let inside = at_first.sell_in(coin / 2).unwrap();
        assert!(inside.sqrt_price > START && inside.sqrt_price < 3 << 55);
        assert_eq!(
            (inside.left, inside.steps, inside.tail, inside.stopped),
            (0, 1, true, false)
        );
        // From inside the second segment: the part of it above the first
        // point at the second's liquidity, then the stretch under it at
        // the first's.
        let above = curve(&segments, (3 << 55) + (1 << 54));
        let one = above.sell_in(1_000).unwrap();
        assert_eq!((one.steps, one.tail, one.left), (1, false, 0));
        let both = above.sell_in(u64::MAX / 4).unwrap();
        assert_eq!(
            (both.sqrt_price, both.steps, both.tail, both.stopped),
            (START, 2, true, true)
        );
        assert!(both.left > 0);
        // At the start price a sale sells nothing.
        let nothing = curve(&segments, START).sell_in(5).unwrap();
        assert_eq!(
            (nothing.amount, nothing.left, nothing.sqrt_price),
            (0, 5, START)
        );
        // The quote pinned: all the stretch gives and no more.
        let gives = u64::try_from(delta_quote(START, 3 << 55, 1 << 104, false).unwrap()).unwrap();
        let exact = at_first.sell_out(gives).unwrap();
        assert_eq!(
            (exact.sqrt_price, exact.left, exact.steps, exact.tail),
            (START, 0, 1, true)
        );
        assert!(exact.amount >= coin);
        assert_eq!(at_first.sell_out(gives + 1), None);
        let part = at_first.sell_out(gives / 3).unwrap();
        assert!(part.sqrt_price > START && part.amount < exact.amount);
        // Across a point: the second segment's part, then the first's.
        let two = above.sell_out(gives).unwrap();
        assert_eq!((two.steps, two.tail), (2, true));
        assert!(two.sqrt_price > START);
        // A curve whose first segment has no liquidity sells nothing under
        // its first point.
        let mut dry = segments;
        dry[0].liquidity = 0;
        assert_eq!(curve(&dry, 3 << 55).sell_in(5), None);
        assert_eq!(curve(&dry, 3 << 55).sell_out(5), None);
    }

    #[test]
    fn the_next_atom_trades_where_the_curve_has_liquidity_that_way() {
        let segments = segments();
        for (price, buys, sells) in [
            (START, Some(START), None),
            (START + 1, Some(START + 1), Some(START + 1)),
            (3 << 55, Some(3 << 55), Some(3 << 55)),
            (
                MIGRATES_AT - 1,
                Some(MIGRATES_AT - 1),
                Some(MIGRATES_AT - 1),
            ),
            (MIGRATES_AT, None, Some(MIGRATES_AT)),
            (1 << 60, None, Some(1 << 60)),
            // Above the last segment the curve has no liquidity: a sale
            // is taken down to its end for nothing, and trades there.
            (1 << 61, None, Some(1 << 60)),
            (0, None, None),
        ] {
            let at = curve(&segments, price);
            assert_eq!(
                (at.spot_price(true), at.spot_price(false)),
                (buys, sells),
                "{price}"
            );
        }
        // A curve with no segment sells on nothing and buys nothing, and
        // one whose first segment has no liquidity sells nothing under
        // its first point.
        let none = [NO_SEGMENT; SEGMENTS];
        assert_eq!(curve(&none, START + 1).spot_price(true), None);
        assert_eq!(curve(&none, START + 1).spot_price(false), None);
        let mut dry = segments;
        dry[0].liquidity = 0;
        assert_eq!(curve(&dry, 3 << 55).spot_price(false), None);
        assert_eq!(curve(&dry, START + 1).spot_price(true), None);
        // A segment with none in the middle: a buy stops before it, and a
        // sale from above it trades from the point under it.
        let mut holed = segments;
        holed[1].liquidity = 0;
        assert_eq!(curve(&holed, (3 << 55) + 5).spot_price(true), None);
        assert_eq!(curve(&holed, START + 5).spot_price(true), Some(START + 5));
    }

    #[test]
    fn a_variable_fee_is_rounded_up_and_stops_where_the_programs_does() {
        // (10⁴ · 1)² · 1 / 10¹¹ = 0.001.
        assert_eq!(variable_fee(10_000, 1, 1), Some(1));
        assert_eq!(variable_fee(0, 1, 1), Some(0));
        // (10⁶)² · 7 / 10¹¹ = 70, and an atom over.
        assert_eq!(variable_fee(1_000_000, 1, 7), Some(70));
        assert_eq!(variable_fee(500_000, 2, 7), Some(70));
        assert_eq!(variable_fee(1_000_001, 1, 7), Some(71));
        assert_eq!(variable_fee(u128::MAX, 1, 1), None);
        assert_eq!(variable_fee(1 << 63, 2, 1), None);
        assert_eq!(variable_fee(1 << 62, 1, u32::MAX), None);
    }

    #[test]
    fn a_scheduled_fee_steps_down_by_an_amount_or_by_a_share() {
        // Linear: 100 − 7 a period, for three periods.
        for (period, fee) in [(0, 100), (1, 93), (3, 79), (4, 79), (u64::MAX, 79)] {
            assert_eq!(
                scheduled_fee(100, 3, 7, period, false),
                Some(fee),
                "{period}"
            );
        }
        assert_eq!(scheduled_fee(20, 3, 7, 3, false), None);
        assert_eq!(scheduled_fee(100, 3, u64::MAX, 2, false), None);
        // By a share: half a period.
        for (period, fee) in [
            (0, 1_000_000_000),
            (1, 500_000_000),
            (2, 250_000_000),
            (3, 125_000_000),
            (9, 125_000_000),
        ] {
            assert_eq!(
                scheduled_fee(1_000_000_000, 3, 5_000, period, true),
                Some(fee),
                "{period}"
            );
        }
        // 1% off each period: every product truncated, in the program's
        // order.
        assert_eq!(
            scheduled_fee(1_000_000_000, 10, 100, 1, true),
            Some(990_000_000)
        );
        assert_eq!(
            scheduled_fee(1_000_000_000, 10, 100, 2, true),
            Some(980_100_000)
        );
        assert_eq!(
            scheduled_fee(1_000_000_000, 10, 100, 10, true),
            Some(904_382_075)
        );
        // A share of nothing reduces nothing, at any period: the base of
        // one is inverted and back.
        for period in [1, 2, 60, 65_535] {
            assert_eq!(
                scheduled_fee(30_000_000, u16::MAX, 0, period, true),
                Some(30_000_000)
            );
        }
        // All of it, a power that truncates to nothing, and more than
        // all: no fee.
        assert_eq!(scheduled_fee(30_000_000, 3, 10_000, 1, true), None);
        assert_eq!(
            scheduled_fee(30_000_000, u16::MAX, 9_999, 40_000, true),
            None
        );
        assert_eq!(scheduled_fee(30_000_000, 3, 10_001, 1, true), None);
        // At no period the cliff, whatever the share.
        assert_eq!(scheduled_fee(30_000_000, 3, 10_001, 0, true), None);
        assert_eq!(
            scheduled_fee(30_000_000, 3, 10_000, 0, true),
            Some(30_000_000)
        );
        assert_eq!(pow(1 << 63, 0), Some(ONE_Q64));
        assert_eq!(pow(1 << 63, 3), Some(1 << 61));
        assert_eq!(pow(1 << 63, POW_EXPONENTS), None);
        assert_eq!(pow(1 << 63, POW_EXPONENTS - 1), None);
        assert_eq!(pow(ONE_Q64, 1), Some(ONE_Q64 + 1));
    }

    #[test]
    fn a_fee_is_taken_out_of_an_amount_or_added_to_it_rounded_up() {
        assert_eq!(excluded_fee(10_000_000, 1_000), Some((990, 10)));
        assert_eq!(excluded_fee(10_000_000, 1_001), Some((990, 11)));
        assert_eq!(excluded_fee(10_000_000, 1), Some((0, 1)));
        assert_eq!(excluded_fee(0, 1_000), Some((1_000, 0)));
        assert_eq!(
            excluded_fee(MAX_FEE_NUMERATOR, u64::MAX).map(|(_, fee)| fee),
            Some(18_262_276_632_972_456_099)
        );
        // More than the whole takes more than there is.
        assert_eq!(excluded_fee(FEE_DENOMINATOR + 1, 1_000_000_000), None);
        assert_eq!(included_fee(10_000_000, 990), Some((1_000, 10)));
        assert_eq!(included_fee(10_000_000, 991), Some((1_002, 11)));
        assert_eq!(included_fee(0, 991), Some((991, 0)));
        assert_eq!(included_fee(FEE_DENOMINATOR, 5), None);
        assert_eq!(included_fee(FEE_DENOMINATOR + 1, 5), None);
        assert_eq!(included_fee(MAX_FEE_NUMERATOR, u64::MAX), None);
        assert_eq!(included_fee(MAX_FEE_NUMERATOR, 7), Some((700, 693)));
    }

    #[test]
    fn a_fee_is_shared_a_fifth_to_the_protocol_and_the_rest_as_the_config_says() {
        let of = |fee, referral, creator| Shares::of(fee, referral, creator).unwrap();
        assert_eq!(
            of(1_000, false, 0),
            Shares {
                protocol: 200,
                referral: 0,
                partner: 800,
                creator: 0
            }
        );
        assert_eq!(
            of(1_000, true, 47),
            Shares {
                protocol: 160,
                referral: 40,
                partner: 424,
                creator: 376
            }
        );
        // Each share rounds down, and the partner has what is left.
        assert_eq!(
            of(7, true, 50),
            Shares {
                protocol: 1,
                referral: 0,
                partner: 3,
                creator: 3
            }
        );
        assert_eq!(of(7, true, 50).trading(), 6);
        assert_eq!(of(0, true, 100).trading(), 0);
        assert_eq!(of(1_000, false, 100).partner, 0);
        assert_eq!(of(u64::MAX, true, 100).creator, u64::MAX - u64::MAX / 5);
        for fee in [1u64, 4, 5, 99, 12_345, u64::MAX] {
            for referral in [false, true] {
                let shares = of(fee, referral, 33);
                assert_eq!(
                    u128::from(shares.protocol)
                        + u128::from(shares.referral)
                        + u128::from(shares.partner)
                        + u128::from(shares.creator),
                    u128::from(fee)
                );
                assert_eq!(shares.referral == 0, !referral || fee < 25);
            }
        }
        // A share above the whole has no partner's part.
        assert_eq!(Shares::of(1_000, false, 101), None);
        assert_eq!(
            Shares::of(0, false, 101).map(|shares| shares.partner),
            Some(0)
        );
    }

    #[test]
    fn a_square_root_is_the_floor() {
        for (n, root) in [
            (0u128, 0u128),
            (1, 1),
            (2, 1),
            (3, 1),
            (4, 2),
            (15, 3),
            (16, 4),
            (17, 4),
            (99, 9),
            (100, 10),
        ] {
            assert_eq!(sqrt(U256::from(n)), Some(U256::from(root)), "{n}");
        }
        let big = U256::mul(u128::MAX, u128::MAX);
        assert_eq!(sqrt(big), Some(U256::from(u128::MAX)));
        assert_eq!(
            sqrt(big.checked_add(&U256::ONE).unwrap()),
            Some(U256::from(u128::MAX))
        );
        assert_eq!(
            sqrt(big.checked_sub(&U256::ONE).unwrap()),
            Some(U256::from(u128::MAX - 1))
        );
        assert_eq!(sqrt(U256::MAX), Some(U256::from(u128::MAX)));
        assert_eq!(sqrt(U256::from_parts(1, 0)), Some(U256::from(1u128 << 64)));
    }

    /// A limiter of 1% up to a thousand atoms, and ten basis points more
    /// on each thousand after.
    const LIMITER: Limiter = Limiter {
        cliff: 10_000_000,
        increment: 1_000_000,
        reference: 1_000,
    };

    #[test]
    fn the_rate_limiter_sums_its_tiers_and_turns_the_fee_into_a_numerator() {
        for amount in [0, 1, 999, 1_000] {
            assert_eq!(LIMITER.of_included(amount), Some(10_000_000), "{amount}");
        }
        // 1,500: a thousand at 1%, five hundred at 1.1%: 15.5, so 16
        // atoms, and ⌈16 · 10⁹ / 1,500⌉.
        assert_eq!(LIMITER.of_included(1_500), Some(10_666_667));
        // 2,000: a thousand at 1%, a thousand at 1.1%: 21 atoms.
        assert_eq!(LIMITER.of_included(2_000), Some(10_500_000));
        // 3,001: 1% + 1.1% + 1.2% of a thousand each and an atom at 1.3%:
        // 33.013, so 34 atoms.
        assert_eq!(LIMITER.of_included(3_001), Some(11_329_557));
        // The tier at which the rate reaches 99%: (99% − 1%) / 0.1%.
        assert_eq!(LIMITER.max_index(), Some(980));
        // Past it everything is charged 99%, and the rate nears it.
        let far = LIMITER.of_included(u64::MAX).unwrap();
        assert!(far > 989_999_000 && far <= MAX_FEE_NUMERATOR, "{far}");
        let near = LIMITER.of_included(981_000).unwrap();
        let past = LIMITER.of_included(982_000).unwrap();
        assert!(near < past && past < far);
        // What is left after the fee, and its inverse: up to what the
        // reference leaves, the cliff.
        assert_eq!(LIMITER.excluded(1_000), Some(990));
        assert_eq!(LIMITER.of_excluded(990), Some(10_000_000));
        assert_eq!(LIMITER.of_excluded(1), Some(10_000_000));
        assert!(!LIMITER.takes_root(990));
        // Past it, the root: the numerator of the input whose fee leaves
        // the amount, as the program finds that input, which is not
        // always the one it started from.
        for (included, left, numerator) in [
            (1_500u64, 1_483u64, 11_992_006u64),
            (2_000, 1_979, 10_500_000),
            (3_001, 2_966, 11_662_780),
            (50_000, 48_275, 34_500_000),
            (500_000, 370_250, 259_500_000),
            (980_999, 490_498, 499_997_452),
        ] {
            assert_eq!(LIMITER.excluded(included), Some(left), "{included}");
            assert!(LIMITER.takes_root(left), "{included}");
            assert_eq!(LIMITER.of_excluded(left), Some(numerator), "{included}");
            let (gross, _) = included_fee(numerator, left).unwrap();
            assert!(gross.abs_diff(included) <= 7, "{included}: {gross}");
        }
        // An input an atom past the reference leaves less than the
        // reference does: the two roundings of its fee.
        assert_eq!(LIMITER.excluded(1_001), Some(989));
        assert_eq!(LIMITER.of_excluded(989), Some(10_000_000));
        // At the input at which the rate reaches 99%, the answer for it;
        // past it, the rest at 99%, and no root.
        let at_most = 981_000;
        assert_eq!(LIMITER.excluded(at_most), Some(490_500));
        assert_eq!(LIMITER.of_excluded(490_500), LIMITER.of_included(at_most));
        assert_eq!(LIMITER.of_included(at_most), Some(500_000_000));
        assert!(!LIMITER.takes_root(490_500));
        assert!(LIMITER.takes_root(490_499));
        assert!(!LIMITER.takes_root(490_501));
        assert_eq!(LIMITER.of_excluded(490_509), Some(500_449_130));
        // A limiter the program stops on: no reference, no increment, a
        // cliff above 99%.
        let none = Limiter {
            reference: 0,
            ..LIMITER
        };
        assert_eq!(none.of_included(0), Some(10_000_000));
        assert_eq!(none.of_included(1), None);
        let flat = Limiter {
            increment: 0,
            ..LIMITER
        };
        assert_eq!(flat.of_included(1_001), None);
        assert_eq!(flat.of_excluded(991), None);
        let steep = Limiter {
            cliff: MAX_FEE_NUMERATOR + 1,
            ..LIMITER
        };
        assert_eq!(steep.of_included(1_001), None);
        assert_eq!(steep.max_index(), None);
        assert!(!steep.takes_root(5_000));
    }

    fn config(mode: u8, first: u16, second: u64, third: u64, collect: u8) -> PoolConfig {
        PoolConfig {
            quote_mint: dad_venue::Address::new_from_array([2; 32]),
            base_fee: BaseFeeConfig {
                cliff_fee_numerator: 20_000_000,
                mode,
                first_factor: first,
                second_factor: second,
                third_factor: third,
            },
            dynamic_fee: None,
            collect_fee_mode: collect,
            migration_option: 1,
            activation_type: 0,
            migration_fee_option: 6,
            creator_trading_fee_percentage: 25,
            migration_quote_threshold: (1 << 31) + (15 << 29) + (1 << 33),
            migration_base_threshold: 1_000,
            migration_sqrt_price: MIGRATES_AT,
            locked_vesting: LockedVesting {
                amount_per_period: 0,
                cliff_duration_from_migration_time: 0,
                frequency: 0,
                number_of_period: 0,
                cliff_unlock_amount: 0,
            },
            enable_first_swap_with_min_fee: 0,
            sqrt_start_price: START,
            curve: segments(),
            base_transfer_fee: false,
        }
    }

    fn pool(sqrt_price: u128) -> VirtualPool {
        let none = Fees {
            protocol: 0,
            partner: 0,
            creator: 0,
            total_protocol: 0,
            total_trading: 0,
        };
        VirtualPool {
            transfer_hook: false,
            volatility: Volatility {
                last_update_timestamp: 0,
                sqrt_price_reference: 0,
                volatility_accumulator: 0,
                volatility_reference: 0,
            },
            config: dad_venue::Address::new_from_array([1; 32]),
            base_mint: dad_venue::Address::new_from_array([3; 32]),
            base_vault: dad_venue::Address::new_from_array([4; 32]),
            quote_vault: dad_venue::Address::new_from_array([5; 32]),
            base_reserve: 1 << 60,
            quote_reserve: 1 << 30,
            base_fees: none,
            quote_fees: none,
            sqrt_price,
            activation_point: 1_000,
            is_migrated: 0,
            migration_progress: 0,
            has_swap: 0,
        }
    }

    const fn clock(slot: u64, unix_timestamp: i64) -> Clock {
        Clock {
            slot,
            unix_timestamp,
            epoch: 0,
        }
    }

    #[test]
    fn the_base_fee_is_the_schedules_at_the_clock_or_the_limiters_in_its_window() {
        let pool = pool(START);
        let fee = |config: &PoolConfig, buy: bool, clock: &Clock| {
            base_fee(&pool, config, &Terms::of(config).unwrap(), buy, clock)
        };
        // A schedule with no period is its cliff at any clock, the points
        // before the curve was made included.
        let flat = config(0, 0, 0, 0, 0);
        for slot in [0, 999, 1_000, u64::MAX] {
            assert_eq!(
                fee(&flat, true, &clock(slot, 0)),
                Ok(BaseFee::Flat(20_000_000))
            );
        }
        // 1,000,000 off every 10 slots, five times.
        let linear = config(0, 5, 10, 1_000_000, 0);
        for (slot, numerator) in [
            (1_000, 20_000_000),
            (1_009, 20_000_000),
            (1_010, 19_000_000),
            (1_049, 16_000_000),
            (1_050, 15_000_000),
            (9_000, 15_000_000),
        ] {
            for buy in [true, false] {
                assert_eq!(
                    fee(&linear, buy, &clock(slot, 5)),
                    Ok(BaseFee::Flat(numerator)),
                    "{slot}"
                );
            }
        }
        assert_eq!(
            fee(&linear, true, &clock(999, 5)),
            Err(Refusal::Inactive("the curve is not open yet"))
        );
        // The same counted in seconds does not move with the slot.
        let timed = PoolConfig {
            activation_type: 1,
            ..linear
        };
        assert_eq!(
            fee(&timed, true, &clock(5, 1_010)),
            Ok(BaseFee::Flat(19_000_000))
        );
        assert_eq!(
            fee(&timed, true, &clock(1_050, 1_000)),
            Ok(BaseFee::Flat(20_000_000))
        );
        assert_eq!(
            fee(&timed, true, &clock(1_050, -1)),
            Err(Refusal::Degenerate("a clock before 1970"))
        );
        // Half every 10 slots.
        let halving = config(1, 3, 10, 5_000, 0);
        assert_eq!(
            fee(&halving, true, &clock(1_020, 0)),
            Ok(BaseFee::Flat(5_000_000))
        );
        // A schedule that goes below nothing does not compute.
        let below = config(0, 5, 10, 5_000_000, 0);
        assert_eq!(fee(&below, true, &clock(1_050, 0)), Err(ARITHMETIC));
        // The limiter: a buy, up to the last point of its window, the
        // points before the curve was made among them.
        let limiter = config(2, 10, 50, 1_000, 0);
        let limited = Ok(BaseFee::Limited(Limiter {
            cliff: 20_000_000,
            increment: 1_000_000,
            reference: 1_000,
        }));
        for (slot, inside) in [(0, true), (1_000, true), (1_050, true), (1_051, false)] {
            assert_eq!(
                fee(&limiter, true, &clock(slot, 0)),
                if inside {
                    limited.clone()
                } else {
                    Ok(BaseFee::Flat(20_000_000))
                },
                "{slot}"
            );
            assert_eq!(
                fee(&limiter, false, &clock(slot, 0)),
                Ok(BaseFee::Flat(20_000_000))
            );
        }
        // One of its three numbers set is a limiter; none is not.
        for (first, second, third) in [(1, 0, 0), (0, 1, 0), (0, 0, 1)] {
            let one = config(2, first, second, third, 0);
            assert!(matches!(
                fee(&one, true, &clock(1_000, 0)),
                Ok(BaseFee::Limited(_))
            ));
        }
        assert_eq!(
            fee(&config(2, 0, 0, 0, 0), true, &clock(1_000, 0)),
            Ok(BaseFee::Flat(20_000_000))
        );
    }

    /// A buy at 2% taken from the input on the curve of [`segments`]: the
    /// fee, what is left, and the curve it leaves.
    #[test]
    fn a_swap_is_priced_and_written_down_as_the_program_does() {
        let (in_quote, at) = (config(0, 0, 0, 0, 0), pool(START));
        let terms = Terms::of(&in_quote).unwrap();
        let buy = Swap::at(&at, &in_quote, &terms, true, &clock(1_000, 50)).unwrap();
        assert!(buy.fee_on_input && !buy.fee_in_base);
        assert_eq!(
            (buy.fee_of_included(5), buy.fee_of_excluded(5)),
            (Some(20_000_000), Some(20_000_000))
        );
        // The quote the first segment takes, grossed up by the fee: the
        // swap lands on the segment's end.
        let net = 1u64 << 31;
        let (gross, fee) = included_fee(20_000_000, net).unwrap();
        let priced = buy.exact_in(gross).unwrap();
        assert_eq!(
            priced,
            Priced {
                taken: gross,
                sent: (1 << 48) / 3,
                fee,
                net_in: net,
                sqrt_price: 3 << 55,
                left: 0,
                steps: 2,
                tail: false,
                stopped: false,
                rooted: false,
            }
        );
        assert_eq!(buy.partial_fill(gross), Some(priced));
        // The same coin pinned costs the same, an atom of rounding at
        // most, and walks to the same price.
        let pinned = buy.exact_out(priced.sent).unwrap();
        assert_eq!((pinned.sent, pinned.sqrt_price), (priced.sent, 3 << 55));
        assert!(pinned.taken.abs_diff(gross) <= 2);
        // Written down: the price, the reserves by what priced the swap,
        // the fee's shares in the quote, and that the curve has swapped.
        let after = buy.applied(&priced, false).unwrap();
        assert_eq!(after.sqrt_price, 3 << 55);
        assert_eq!(after.quote_reserve, at.quote_reserve + net);
        assert_eq!(after.base_reserve, at.base_reserve - priced.sent);
        let protocol = fee / 5;
        let creator = (fee - protocol) / 4;
        assert_eq!(
            after.quote_fees,
            Fees {
                protocol,
                partner: fee - protocol - creator,
                creator,
                total_protocol: protocol,
                total_trading: fee - protocol,
            }
        );
        assert_eq!(after.base_fees, at.base_fees);
        assert_eq!((after.has_swap, after.migration_progress), (1, 0));
        assert_eq!(after.volatility, at.volatility);
        assert!(!buy.completes(&after));
        // With a referral the protocol's share is less by a fifth of it.
        let referred = buy.applied(&priced, true).unwrap();
        assert_eq!(referred.quote_fees.protocol, protocol - protocol / 5);
        assert_eq!(referred.quote_fees.partner, after.quote_fees.partner);
        // A sale: the fee from the quote it pays, and the reserves the
        // other way.
        let up = pool(3 << 55);
        let sale = Swap::at(&up, &in_quote, &terms, false, &clock(1_000, 50)).unwrap();
        assert!(!sale.fee_on_input && !sale.fee_in_base);
        let sold = sale.exact_in(1 << 40).unwrap();
        assert_eq!(sold.net_in, 1 << 40);
        let gross_out = sold.sent + sold.fee;
        assert_eq!(
            excluded_fee(20_000_000, gross_out),
            Some((sold.sent, sold.fee))
        );
        let after = sale.applied(&sold, false).unwrap();
        assert_eq!(after.base_reserve, up.base_reserve + (1 << 40));
        assert_eq!(after.quote_reserve, up.quote_reserve - gross_out);
        assert_eq!(
            after.quote_fees.total_trading + after.quote_fees.total_protocol,
            sold.fee
        );
        // A sale that pays more than the curve tracks of the quote cannot
        // be written down.
        let thin = VirtualPool {
            quote_reserve: gross_out - 1,
            ..up
        };
        let short = Swap::at(&thin, &in_quote, &terms, false, &clock(1_000, 50)).unwrap();
        assert_eq!(short.applied(&sold, false), None);
        // Taken from what the swap pays out: a buy's fee is in the coin.
        let in_output = config(0, 0, 0, 0, 1);
        let terms = Terms::of(&in_output).unwrap();
        let buy = Swap::at(&at, &in_output, &terms, true, &clock(1_000, 50)).unwrap();
        assert!(!buy.fee_on_input && buy.fee_in_base);
        let bought = buy.exact_in(net).unwrap();
        assert_eq!(bought.taken, net);
        assert_eq!(
            excluded_fee(20_000_000, (1 << 48) / 3),
            Some((bought.sent, bought.fee))
        );
        let after = buy.applied(&bought, false).unwrap();
        assert_eq!(after.base_reserve, at.base_reserve - (1 << 48) / 3);
        assert_eq!(
            after.base_fees.total_trading + after.base_fees.total_protocol,
            bought.fee
        );
        assert_eq!(after.quote_fees, at.quote_fees);
        let pinned = buy.exact_out(bought.sent).unwrap();
        assert!(pinned.taken.abs_diff(net) <= 1 && pinned.fee.abs_diff(bought.fee) <= 1);
    }

    #[test]
    fn a_buy_past_the_curve_is_refused_whole_or_filled_in_part() {
        let (config, at) = (config(0, 0, 0, 0, 0), pool(START));
        let terms = Terms::of(&config).unwrap();
        let buy = Swap::at(&at, &config, &terms, true, &clock(1_000, 50)).unwrap();
        let to_the_end = (1u64 << 31) + (15 << 29) + (1 << 33);
        let (gross, fee) = included_fee(20_000_000, to_the_end).unwrap();
        // All the curve takes, to the atom: it lands on the price it
        // migrates at.
        let last = buy.exact_in(gross).unwrap();
        assert_eq!(
            (last.sqrt_price, last.left, last.steps, last.fee),
            (MIGRATES_AT, 0, 3, fee)
        );
        // More is refused whole with the input pinned, and filled in part
        // otherwise: what is taken is what the curve took, grossed up.
        assert_eq!(buy.exact_in(gross + 100), None);
        let part = buy.partial_fill(gross + 100).unwrap();
        assert_eq!(
            (
                part.taken,
                part.sent,
                part.fee,
                part.net_in,
                part.sqrt_price
            ),
            (gross, last.sent, fee, to_the_end, MIGRATES_AT)
        );
        assert!(part.left > 0);
        assert_eq!(
            buy.partial_fill(u64::MAX).map(|part| part.taken),
            Some(gross)
        );
        // The curve it leaves is complete where it tracks the threshold.
        let quarter_full = VirtualPool {
            quote_reserve: 0,
            ..at
        };
        let buy = Swap::at(&quarter_full, &config, &terms, true, &clock(1_000, 50)).unwrap();
        let after = buy.applied(&part, false).unwrap();
        assert_eq!(after.quote_reserve, config.migration_quote_threshold);
        assert!(buy.completes(&after));
        let under = VirtualPool {
            quote_reserve: after.quote_reserve - 1,
            ..after
        };
        assert!(!buy.completes(&under));
        // Its vault of the coin must hold what the migration takes and
        // the fees the curve holds in the coin.
        let with_fees = VirtualPool {
            base_fees: Fees {
                protocol: 3,
                partner: 5,
                creator: 7,
                total_protocol: 0,
                total_trading: 0,
            },
            ..after
        };
        assert_eq!(buy.completed(&with_fees, 1_014), None);
        let done = buy.completed(&with_fees, 1_015).unwrap();
        assert_eq!(done.migration_progress, LOCKED_VESTING);
        // And what the config locks, where it locks anything; the curve
        // then waits for that.
        let locking = PoolConfig {
            locked_vesting: LockedVesting {
                amount_per_period: 10,
                number_of_period: 4,
                cliff_unlock_amount: 2,
                cliff_duration_from_migration_time: 0,
                frequency: 1,
            },
            ..config
        };
        let buy = Swap::at(&quarter_full, &locking, &terms, true, &clock(1_000, 50)).unwrap();
        assert_eq!(buy.completed(&with_fees, 1_056), None);
        assert_eq!(
            buy.completed(&with_fees, 1_057)
                .map(|done| done.migration_progress),
            Some(POST_BONDING_CURVE)
        );
        // A complete curve has no swap.
        assert_eq!(
            Swap::at(&after, &config, &terms, true, &clock(1_000, 50)).map(|_| ()),
            Err(Refusal::Inactive(COMPLETE))
        );
        // A pinned buy that would leave a price above the one the curve
        // migrates at is refused; one that lands on it is not.
        let buy = Swap::at(&at, &config, &terms, true, &clock(1_000, 50)).unwrap();
        assert!(buy.exact_out(last.sent).is_some());
        assert_eq!(buy.exact_out(last.sent + (1 << 30)), None);
        // And so is a sale, on a curve written above that price.
        let above = pool(MIGRATES_AT + (1 << 50));
        let sale = Swap::at(&above, &config, &terms, false, &clock(1_000, 50)).unwrap();
        assert_eq!(sale.exact_out(1), None);
        assert_eq!(sale.exact_out(1 << 24), None);
        assert!(sale.exact_out(1 << 26).is_some());
    }

    #[test]
    fn a_dynamic_fee_is_charged_from_the_accumulator_and_tracked_after_the_swap() {
        let dynamic = DynamicFee {
            max_volatility_accumulator: 500_000,
            variable_fee_control: 7,
            bin_step: 1,
            filter_period: 10,
            decay_period: 120,
            reduction_factor: 5_000,
            // A basis point in Q64.64.
            bin_step_u128: 1_844_674_407_370_955,
        };
        let config = PoolConfig {
            dynamic_fee: Some(dynamic),
            ..config(0, 0, 0, 0, 0)
        };
        let terms = Terms::of(&config).unwrap();
        let tracked = VirtualPool {
            volatility: Volatility {
                last_update_timestamp: 1_000,
                sqrt_price_reference: START,
                volatility_accumulator: 1_000_000,
                volatility_reference: 77,
            },
            ..pool(START)
        };
        // The variable fee is the accumulator's as the curve holds it:
        // 70 over the base.
        let swap = |seconds: i64| {
            Swap::at(&tracked, &config, &terms, true, &clock(1_000, seconds)).unwrap()
        };
        assert_eq!(swap(1_000).fee_of_included(1), Some(20_000_070));
        assert_eq!(swap(1_000).variable, 70);
        // The references a swap finds: as written inside the filter
        // period; the price it starts from at it, with the accumulator
        // halved; and nothing from the decay period on.
        for (seconds, reference, decayed) in [
            (1_000, START, 77),
            (1_009, START, 77),
            (1_010, START, 500_000),
            (1_119, START, 500_000),
            (1_120, START, 0),
            (9_999, START, 0),
            // A clock behind the last update is inside the filter period.
            (5, START, 77),
        ] {
            let found = swap(seconds).volatility.unwrap();
            assert_eq!(
                (found.sqrt_price_reference, found.volatility_reference),
                (reference, decayed),
                "{seconds}"
            );
        }
        // A price half as high again is 5,000 bins away, counted twice:
        // the accumulator is what it decayed to and 10⁴ a bin, capped.
        let priced = swap(1_120)
            .exact_in(included_fee(20_000_070, 1 << 31).unwrap().0)
            .unwrap();
        assert_eq!(priced.sqrt_price, 3 << 55);
        let after = swap(1_120).applied(&priced, false).unwrap();
        assert_eq!(after.volatility.volatility_accumulator, 500_000);
        assert_eq!(after.volatility.last_update_timestamp, 1_120);
        assert_eq!(after.volatility.sqrt_price_reference, START);
        assert_eq!(after.volatility.volatility_reference, 0);
        // A swap that crosses no bin leaves the time of the last move.
        let small = swap(1_005).exact_in(3).unwrap();
        let after = swap(1_005).applied(&small, false).unwrap();
        assert_eq!(after.volatility.last_update_timestamp, 1_000);
        assert_eq!(after.volatility.volatility_accumulator, 77);
        // Bins between two prices: twice the whole ones.
        assert_eq!(delta_bin(dynamic.bin_step_u128, START, START), Some(0));
        assert_eq!(
            delta_bin(dynamic.bin_step_u128, START, 3 << 55),
            Some(10_000)
        );
        assert_eq!(
            delta_bin(dynamic.bin_step_u128, 3 << 55, START),
            Some(10_000)
        );
        assert_eq!(
            delta_bin(dynamic.bin_step_u128, START, START + (START / 10_000)),
            Some(0)
        );
        assert_eq!(
            delta_bin(dynamic.bin_step_u128, START, START + (START / 9_999) + 1),
            Some(2)
        );
        // What the program stops on: a price or a step of zero, a ratio
        // past 128 bits, a count past them.
        assert_eq!(delta_bin(dynamic.bin_step_u128, 0, START), None);
        assert_eq!(delta_bin(0, START, 3 << 55), None);
        assert_eq!(delta_bin(1, 1, 1 << 64), None);
        assert_eq!(delta_bin(1, 1 << 64, (1 << 127) + (1 << 64)), None);
        assert!(delta_bin(1, 1 << 64, (1 << 126) + (1 << 64)).is_some());
        // A reference of zero inside the filter period cannot be counted
        // from, and the swap cannot be written down.
        let unset = VirtualPool {
            volatility: Volatility {
                sqrt_price_reference: 0,
                ..tracked.volatility
            },
            ..tracked
        };
        let stuck = Swap::at(&unset, &config, &terms, true, &clock(1_000, 1_005)).unwrap();
        assert_eq!(stuck.applied(&small, false), None);
        let moved = Swap::at(&unset, &config, &terms, true, &clock(1_000, 1_010)).unwrap();
        assert!(moved.applied(&small, false).is_some());
        // An accumulator the fee does not compute from.
        let wild = VirtualPool {
            volatility: Volatility {
                volatility_accumulator: u128::MAX,
                ..tracked.volatility
            },
            ..tracked
        };
        assert_eq!(
            Swap::at(&wild, &config, &terms, true, &clock(1_000, 1_005)).map(|_| ()),
            Err(ARITHMETIC)
        );
        // The whole fee is capped at 99%.
        let steep = PoolConfig {
            base_fee: BaseFeeConfig {
                cliff_fee_numerator: 989_999_990,
                ..config.base_fee
            },
            ..config
        };
        let capped = Swap::at(&tracked, &steep, &terms, true, &clock(1_000, 1_005)).unwrap();
        assert_eq!(capped.fee_of_included(1), Some(MAX_FEE_NUMERATOR));
    }

    /// The worth of an amount at the curve's price is what a swap of it
    /// comes to as it shrinks: never under what the swap pays, and an
    /// amount a thousand times smaller is a thousand times nearer.
    #[test]
    fn an_amount_at_the_curves_price_is_the_limit_of_its_swaps() {
        let config = config(0, 0, 0, 0, 0);
        let terms = Terms::of(&config).unwrap();
        // √P = 2⁵⁶: an atom of the coin is worth 2⁻¹⁶ of the quote.
        let at = pool(START + (1 << 54));
        let price = at.sqrt_price;
        let buy = Swap::at(&at, &config, &terms, true, &clock(1_000, 50)).unwrap();
        let sale = Swap::at(&at, &config, &terms, false, &clock(1_000, 50)).unwrap();
        // The rate, by hand: the amount, 98% of it, over or times √P².
        let square = U256::mul(price, price);
        let worth_of_quote = |amount: u64| -> u64 {
            let numerator = U256::from_parts(u128::from(amount) * 980_000_000, 0);
            narrow(
                numerator
                    .div_round(&square.scale(1_000_000_000).unwrap(), true)
                    .unwrap(),
            )
            .unwrap()
        };
        for amount in [1u64, 999, 1_000_000, 123_456_789_012] {
            assert_eq!(
                buy.at_spot(amount, true),
                Some(worth_of_quote(amount)),
                "{amount}"
            );
        }
        // 2⁴⁰ of the coin at (5/4 · 2⁻⁸)² of the quote each, less 2%.
        assert_eq!(
            sale.at_spot(1 << 40, true),
            Some(((1u128 << 40) * 25 * 98).div_ceil(16 * 65_536 * 100) as u64)
        );
        // No swap pays more than the answer, and the difference shrinks
        // with the amount: by a thousand for a thousandth, on a curve
        // deep enough to tell.
        for (swap, large) in [(&buy, 1u64 << 28), (&sale, 1 << 44)] {
            let lost = |amount: u64| {
                let worth = swap.at_spot(amount, true).unwrap();
                let paid = swap.exact_in(amount).unwrap().sent;
                assert!(paid <= worth, "{amount}: {paid} over {worth}");
                (worth - paid, worth)
            };
            let (far, of_far) = lost(large);
            let (near, of_near) = lost(large / 1_024);
            assert!(far > 0);
            // Per atom of worth, at least five hundred times nearer.
            assert!(
                u128::from(near) * u128::from(of_far) * 500
                    <= u128::from(far) * u128::from(of_near) + u128::from(of_far) * 2,
                "{near} of {of_near} against {far} of {of_far}"
            );
            // Twice the amount is twice the answer, an atom of rounding
            // apart.
            let (one, two) = (
                swap.at_spot(large, true).unwrap(),
                swap.at_spot(2 * large, true).unwrap(),
            );
            assert!(two.abs_diff(2 * one) <= 1);
            // What an output costs is never more than a swap takes for
            // it.
            let out = swap.exact_in(large).unwrap().sent;
            let costs = swap.at_spot(out, false).unwrap();
            assert!(costs <= swap.exact_out(out).unwrap().taken);
            assert!(costs <= large);
        }
        // An output worth under an atom of the input costs nothing, and
        // an amount past a u64 is the most one holds.
        assert_eq!(buy.at_spot(1, false), Some(0));
        assert_eq!(buy.at_spot(u64::MAX, true), Some(u64::MAX));
        assert_eq!(sale.at_spot(u64::MAX, false), Some(u64::MAX));
        // The fee is no part of the liquidity: a curve a million times
        // thinner prices an amount the same.
        let mut thin = config;
        for segment in thin.curve.iter_mut() {
            segment.liquidity /= 1_000_000;
        }
        let thinner = Swap::at(&at, &thin, &terms, true, &clock(1_000, 50)).unwrap();
        assert_eq!(thinner.at_spot(16, true), buy.at_spot(16, true));
        assert!(thinner.exact_in(16).unwrap().sent < buy.exact_in(16).unwrap().sent);
        // Inside the rate limiter's window the rate is the cliff's: the
        // fee of a swap of no size.
        let windowed = super::tests::config(2, 10, 50, 1_000, 0);
        let limited = Swap::at(
            &at,
            &windowed,
            &Terms::of(&windowed).unwrap(),
            true,
            &clock(1_000, 50),
        )
        .unwrap();
        assert!(matches!(limited.base, BaseFee::Limited(_)));
        assert_eq!(limited.at_spot(1 << 30, true), buy.at_spot(1 << 30, true));
        // Where nothing trades one way there is no rate that way: a buy
        // at the price the curve migrates at, a sale at the start price,
        // a fee of the whole.
        let top = pool(MIGRATES_AT);
        assert_eq!(
            Swap::at(&top, &config, &terms, true, &clock(1_000, 50))
                .unwrap()
                .at_spot(5, true),
            None
        );
        assert!(Swap::at(&top, &config, &terms, false, &clock(1_000, 50))
            .unwrap()
            .at_spot(5, true)
            .is_some());
        let bottom = pool(START);
        assert_eq!(
            Swap::at(&bottom, &config, &terms, false, &clock(1_000, 50))
                .unwrap()
                .at_spot(5, true),
            None
        );
        assert!(Swap::at(&bottom, &config, &terms, true, &clock(1_000, 50))
            .unwrap()
            .at_spot(5, true)
            .is_some());
        let whole = PoolConfig {
            base_fee: BaseFeeConfig {
                cliff_fee_numerator: FEE_DENOMINATOR,
                ..config.base_fee
            },
            ..config
        };
        // Capped at 99%: a hundredth is still priced.
        assert!(Swap::at(&at, &whole, &terms, true, &clock(1_000, 50))
            .unwrap()
            .at_spot(1 << 30, true)
            .is_some());
        // The two rates by hand, each rounded once.
        assert_eq!(
            quote_for_base_at(1 << 20, 1 << 63, 1, 1, false),
            Some(1 << 18)
        );
        assert_eq!(quote_for_base_at(3, 1 << 63, 1, 1, false), Some(0));
        assert_eq!(quote_for_base_at(3, 1 << 63, 1, 1, true), Some(1));
        assert_eq!(quote_for_base_at(3, 1 << 63, 1, 0, true), None);
        assert_eq!(
            base_for_quote_at(1 << 18, 1 << 63, 1, 1, false),
            Some(1 << 20)
        );
        assert_eq!(base_for_quote_at(5, 1 << 65, 1, 1, false), Some(1));
        assert_eq!(base_for_quote_at(5, 1 << 65, 1, 1, true), Some(2));
        assert_eq!(base_for_quote_at(5, 0, 1, 1, true), None);
        assert_eq!(base_for_quote_at(5, 1 << 65, 1, 0, true), None);
        assert_eq!(base_for_quote_at(5, u128::MAX, 1, 2, true), Some(1));
        assert_eq!(base_for_quote_at(0, u128::MAX, 1, 2, true), Some(0));
        assert_eq!(
            base_for_quote_at(u64::MAX, 1, u64::MAX, 1, false),
            Some(u64::MAX)
        );
    }
}
