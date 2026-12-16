//! **What a swap pays**: the fee it starts from, and the program's loop over
//! the ticks that hold something.
//!
//! A pool is a price and the liquidity in range there. A swap moves the
//! price to the next tick, paid by that liquidity; on the tick it fills the
//! limit orders that sell its way, at the tick's own price; then it crosses
//! the tick, whose liquidity joins or leaves, and goes on to the next.
//!
//! The fee is one rate for the whole swap, set before its first step by the
//! clock and the price it starts at ([`rate`]). It is taken from the output,
//! or from the input where the pool takes it in token Y and the swap gives
//! Y, rounded up at each step.
//!
//! Every rounding is the program's: the input a step takes rounds up, what
//! it pays rounds down.

use dad_num::cl::{amount_delta_a, amount_delta_b, next_sqrt_price, Q64};
use dad_num::rate::{a_for_b_at_sqrt_price, b_for_a_at_sqrt_price};
use dad_num::U256;
use dad_token::TransferFee;
use dad_venue::{Clock, Refusal};

use crate::accounts::{BaseFee, DynamicFee, PoolState, Tick};

/// What a rate is over.
pub const FEE_DEN: u64 = 1_000_000_000;
/// The most a swap is charged.
const MOST_RATE: u64 = 990_000_000;
const BPS: u64 = 10_000;
/// A reference older than this many seconds starts again.
const OLDEST_REFERENCE: u64 = 3_600;

/// The program fails on this swap, or the pool has not the depth for it.
const FAILS: Refusal = Refusal::NoDepth;

/// A rate that falls `steps` times, by `cut` each or by `cut` in ten
/// thousand of what is left.
fn fallen(rate: u64, cut: u64, steps: u16, compound: bool) -> Option<u64> {
    if !compound {
        return rate.checked_sub(cut.checked_mul(u64::from(steps))?);
    }
    if cut == 0 {
        return Some(rate);
    }
    let mut base = Q64.checked_sub((u128::from(cut) << 64) / u128::from(BPS))?;
    // At most one, in Q64.64: the products fit.
    let (mut kept, mut left) = (Q64, steps);
    if left == 0 {
        return Some(rate);
    }
    while left > 0 {
        if left & 1 == 1 {
            kept = kept.checked_mul(base)? >> 64;
        }
        base = base.checked_mul(base)? >> 64;
        left >>= 1;
    }
    if kept == 0 {
        return None;
    }
    u64::try_from(kept.checked_mul(u128::from(rate))? >> 64).ok()
}

/// The base rate at `point`, slots or seconds as the pool counts.
fn base_rate(pool: &PoolState, point: u64) -> Option<u64> {
    let opened = point.checked_sub(pool.activation_point);
    match pool.base_fee {
        BaseFee::Fixed { rate } => Some(rate),
        BaseFee::Timed {
            rate,
            every,
            cut,
            steps,
            compound,
        } => {
            // Before the pool opens the rate is the last one.
            let passed = match opened {
                None => steps,
                Some(opened) => u16::try_from(opened.checked_div(every)?)
                    .map_or(steps, |passed| passed.min(steps)),
            };
            fallen(rate, cut, passed, compound)
        }
        BaseFee::Priced {
            rate,
            cut,
            step_bps,
            lasts,
            steps,
            compound,
        } => {
            let passed = if opened.is_none_or(|opened| opened > u64::from(lasts)) {
                steps
            } else {
                match pool.sqrt_price.checked_sub(pool.first_sqrt_price) {
                    None | Some(0) => 0,
                    Some(risen) => {
                        let passed = risen
                            .checked_mul(u128::from(BPS))?
                            .checked_div(pool.first_sqrt_price)?
                            .checked_div(u128::from(step_bps))?;
                        u16::try_from(passed).map_or(steps, |passed| passed.min(steps))
                    }
                }
            };
            fallen(rate, cut, passed, compound)
        }
    }
}

/// The rate that grows with how far the price is from where it was
/// measured from, as a swap at `now` finds it.
fn dynamic_rate(fee: &DynamicFee, sqrt_price: u128, now: u64) -> Option<u64> {
    let here = (sqrt_price, 0);
    let (reference, volatility) = if now.saturating_sub(fee.last_reference) > OLDEST_REFERENCE {
        here
    } else {
        let elapsed = now.saturating_sub(fee.last_reference.max(fee.last_significant_swap));
        if elapsed < u64::from(fee.filter_period) {
            (fee.reference_sqrt_price, fee.reference_volatility)
        } else if elapsed < u64::from(fee.decay_period) {
            let kept = u64::from(fee.accumulator) * u64::from(fee.reduction_factor) / BPS;
            (sqrt_price, u32::try_from(kept).ok()?)
        } else {
            here
        }
    };
    // Twice the ten thousandths between two square roots is the ticks
    // between two prices, nearly.
    let (low, high) = if sqrt_price <= reference {
        (sqrt_price, reference)
    } else {
        (reference, sqrt_price)
    };
    let twice = 2 * u128::from(BPS);
    let ticks = high
        .saturating_mul(twice)
        .checked_div(low)?
        .saturating_sub(twice);
    let accumulator = ticks
        .saturating_mul(u128::from(BPS))
        .saturating_add(u128::from(volatility))
        .min(u128::from(fee.most_volatility));
    let squared = accumulator.saturating_mul(accumulator);
    let scaled = u128::from(fee.control)
        .saturating_mul(squared)
        .div_ceil(100_000_000_000);
    u64::try_from(scaled).ok()
}

/// **The rate of a swap at `clock`**, over [`FEE_DEN`]. `None` where the
/// pool's parameters make the program fail.
pub fn rate(pool: &PoolState, clock: &Clock) -> Option<u64> {
    let now = u64::try_from(clock.unix_timestamp).ok()?;
    let base = base_rate(pool, if pool.in_seconds { now } else { clock.slot })?;
    let dynamic = match &pool.dynamic_fee {
        Some(fee) => dynamic_rate(fee, pool.sqrt_price, now)?,
        None => 0,
    };
    Some(base.saturating_add(dynamic).min(MOST_RATE))
}

/// The fee on `amount`, rounded up.
fn fee_on(amount: u64, rate: u64) -> u64 {
    // A rate is under the whole, so the fee is at most the amount.
    (u128::from(amount) * u128::from(rate)).div_ceil(u128::from(FEE_DEN)) as u64
}

/// `floor(amount · √P² / 2¹²⁸)`, or rounded up: what `amount` of X is in Y
/// at an order's price. `None` past a u64.
fn y_for_x(amount: u64, sqrt_price: u128, up: bool) -> Option<u64> {
    let (whole, rest) = U256::mul(sqrt_price, sqrt_price)
        .scale(u128::from(amount))?
        .parts();
    let whole = u64::try_from(whole).ok()?;
    if up && rest != 0 {
        whole.checked_add(1)
    } else {
        Some(whole)
    }
}

/// `floor(amount · 2¹²⁸ / √P²)`, or rounded up: what `amount` of Y is in X.
fn x_for_y(amount: u64, sqrt_price: u128, up: bool) -> Option<u64> {
    let whole = U256::from_parts(u128::from(amount), 0)
        .div_round(&U256::mul(sqrt_price, sqrt_price), up)?;
    u64::try_from(whole.try_u128()?).ok()
}

/// What a swap is, before its first step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Start {
    pub sqrt_price: u128,
    pub liquidity: u128,
    /// It gives X and the price falls.
    pub swap_for_y: bool,
    /// The fee is taken from the input.
    pub fee_on_input: bool,
    /// Over [`FEE_DEN`].
    pub rate: u64,
    /// What arrives at the pool.
    pub amount: u64,
}

impl Start {
    /// A swap of `amount` on `pool`, at the rate it is charged.
    pub fn of(pool: &PoolState, rate: u64, swap_for_y: bool, amount: u64) -> Start {
        Start {
            sqrt_price: pool.sqrt_price,
            liquidity: pool.liquidity,
            swap_for_y,
            fee_on_input: pool.fee_only_y && !swap_for_y,
            rate,
            amount,
        }
    }
}

/// **The program's loop**, fed one tick that holds something at a time, in
/// the swap's order.
#[derive(Debug, Clone)]
pub struct Swap {
    start: Start,
    sqrt_price: u128,
    liquidity: u128,
    left: u64,
    out: u64,
    fee: u64,
    ticks: u16,
}

impl Swap {
    pub fn new(start: Start) -> Swap {
        Swap {
            sqrt_price: start.sqrt_price,
            liquidity: start.liquidity,
            left: start.amount,
            out: 0,
            fee: 0,
            ticks: 0,
            start,
        }
    }

    /// The whole input is in.
    pub fn done(&self) -> bool {
        self.left == 0
    }

    /// What the pool sends, the fee the swap paid, and the ticks it came to.
    pub fn paid(&self) -> (u64, u64, u16) {
        (self.out, self.fee, self.ticks)
    }

    /// **Up to `tick`, its orders, and across it** where input is left. An
    /// error is where the program fails.
    pub fn cross(&mut self, tick: &Tick) -> Result<(), Refusal> {
        self.ticks = self.ticks.saturating_add(1);
        let rate = self.start.rate;
        // What the step has to trade: the input, less its fee where it is
        // charged that.
        let mut fee = if self.start.fee_on_input {
            fee_on(self.left, rate)
        } else {
            0
        };
        let net = self.left.checked_sub(fee).ok_or(FAILS)?;
        let (mut left, mut out) = self.range(net, tick.sqrt_price)?;
        if left > 0 && tick.sells_orders(self.start.swap_for_y) {
            for orders in [tick.begun_orders, tick.open_orders] {
                if left == 0 {
                    break;
                }
                let filled;
                (left, filled) = self.fill(left, orders, tick.sqrt_price)?;
                out = out.checked_add(filled).ok_or(FAILS)?;
            }
        }
        // A step that leaves input is charged on what it took of it.
        let taken = if left == 0 {
            self.left
        } else {
            let net = net.checked_sub(left).ok_or(FAILS)?;
            if self.start.fee_on_input {
                let whole = u128::from(net) * u128::from(FEE_DEN);
                let kept = u128::from(FEE_DEN.checked_sub(rate).ok_or(FAILS)?);
                let gross = u64::try_from(whole.div_ceil(kept)).map_err(|_| FAILS)?;
                fee = gross.checked_sub(net).ok_or(FAILS)?;
                gross
            } else {
                net
            }
        };
        if !self.start.fee_on_input {
            fee = fee_on(out, rate);
            out = out.checked_sub(fee).ok_or(FAILS)?;
        }
        self.left = self.left.checked_sub(taken).ok_or(FAILS)?;
        self.out = self.out.checked_add(out).ok_or(FAILS)?;
        self.fee = self.fee.checked_add(fee).ok_or(FAILS)?;
        if self.left > 0 {
            self.leave(tick)?;
        }
        Ok(())
    }

    /// The price on `tick` and its liquidity crossed.
    fn leave(&mut self, tick: &Tick) -> Result<(), Refusal> {
        self.sqrt_price = tick.sqrt_price;
        let net = tick.liquidity_net.unsigned_abs();
        let joins = (tick.liquidity_net > 0) != self.start.swap_for_y;
        self.liquidity = if joins || net == 0 {
            self.liquidity.checked_add(net)
        } else {
            self.liquidity.checked_sub(net)
        }
        .ok_or(FAILS)?;
        Ok(())
    }

    /// What the liquidity in range takes of `amount` up to the square root
    /// `to`: what is left of it, and what it pays.
    fn range(&self, amount: u64, to: u128) -> Result<(u64, u64), Refusal> {
        let (from, l, for_y) = (self.sqrt_price, self.liquidity, self.start.swap_for_y);
        if l == 0 || from == to {
            return Ok((amount, 0));
        }
        // A tick that is behind the price is none the program goes to.
        if (to < from) != for_y {
            return Err(FAILS);
        }
        // `None` is more than a u64 holds: more than the amount.
        let takes = if for_y {
            amount_delta_a(to, from, l, true)
        } else {
            amount_delta_b(from, to, l, true)
        };
        let (to, left) = match takes.and_then(|takes| amount.checked_sub(takes)) {
            Some(left) => (to, left),
            None => (
                next_sqrt_price(from, l, amount, true, for_y).ok_or(FAILS)?,
                0,
            ),
        };
        let pays = if for_y {
            amount_delta_b(to, from, l, false)
        } else {
            amount_delta_a(from, to, l, false)
        };
        Ok((left, pays.ok_or(FAILS)?))
    }

    /// `amount` against `orders`, what limit orders at `sqrt_price` still
    /// sell: what is left of it, and what they pay.
    fn fill(&self, amount: u64, orders: u64, sqrt_price: u128) -> Result<(u64, u64), Refusal> {
        let takes = if self.start.swap_for_y {
            x_for_y(orders, sqrt_price, true)
        } else {
            y_for_x(orders, sqrt_price, true)
        };
        if let Some(left) = takes.and_then(|takes| amount.checked_sub(takes)) {
            return Ok((left, orders));
        }
        let pays = if self.start.swap_for_y {
            y_for_x(amount, sqrt_price, false)
        } else {
            x_for_y(amount, sqrt_price, false)
        };
        Ok((0, pays.ok_or(FAILS)?))
    }

    /// **The square root of the price the next atom trades at**, where one
    /// trades before `tick` is crossed; `None` crosses it.
    pub fn next_price(&mut self, tick: &Tick) -> Result<Option<u128>, Refusal> {
        if self.liquidity != 0 && self.sqrt_price != tick.sqrt_price {
            return Ok(Some(self.sqrt_price));
        }
        if tick.sells_orders(self.start.swap_for_y) {
            return Ok(Some(tick.sqrt_price));
        }
        self.leave(tick)?;
        Ok(None)
    }
}

/// **What arrives of `amount` sent**: less what the mint withholds.
pub fn arrives(fee: Option<&TransferFee>, amount: u64) -> Option<u64> {
    match fee {
        Some(fee) => amount.checked_sub(fee.fee(amount)?),
        None => Some(amount),
    }
}

/// **`amount` at the square root `sqrt_price`**, the pool's fee and what the
/// mints withhold taken: what `amount` of the input is worth, rounded up,
/// or what `amount` of the output costs, rounded down. [`u64::MAX`] past a
/// u64.
pub fn at_spot(
    amount: u64,
    sqrt_price: u128,
    rate: u64,
    swap_for_y: bool,
    exact_in: bool,
    input: Option<&TransferFee>,
    output: Option<&TransferFee>,
) -> Option<u64> {
    let kept = FEE_DEN.checked_sub(rate).filter(|kept| *kept > 0)?;
    let of_x = swap_for_y == exact_in;
    let at_price = if of_x {
        b_for_a_at_sqrt_price
    } else {
        a_for_b_at_sqrt_price
    };
    if exact_in {
        let worth = at_price(arrives(input, amount)?, sqrt_price, kept, FEE_DEN, true)?;
        if worth == u64::MAX {
            return Some(worth);
        }
        return arrives(output, worth);
    }
    let sent = |fee: Option<&TransferFee>, amount: u64| match fee {
        Some(fee) => fee.pre_fee_amount(amount),
        None => Some(amount),
    };
    let priced = sent(output, amount);
    let costs = at_price(priced.unwrap_or(amount), sqrt_price, FEE_DEN, kept, false)?;
    Some(priced.and_then(|_| sent(input, costs)).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rate_falls_as_the_program_lowers_it() {
        assert_eq!(
            fallen(500_000_000, 1_000_000, 100, false),
            Some(400_000_000)
        );
        assert_eq!(fallen(500, 1_000, 1, false), None);
        assert_eq!(fallen(500_000_000, 0, 9, true), Some(500_000_000));
        assert_eq!(fallen(500_000_000, 500, 0, true), Some(500_000_000));
        // Five hundredths less of what is left, twice.
        assert_eq!(fallen(500_000_000, 500, 2, true), Some(451_250_000));
        assert_eq!(fallen(500_000_000, 10_001, 2, true), None);
    }

    #[test]
    fn an_order_is_priced_at_its_tick_and_rounded_against_the_trader() {
        // The square root of four: one X is four Y.
        let two = 2 << 64;
        assert_eq!(y_for_x(3, two, false), Some(12));
        assert_eq!(x_for_y(13, two, false), Some(3));
        assert_eq!(x_for_y(13, two, true), Some(4));
        assert_eq!(y_for_x(u64::MAX, two, false), None);
        assert_eq!(x_for_y(1, 0, false), None);
    }
}
