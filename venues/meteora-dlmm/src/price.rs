//! **What a swap pays on a pair, on numbers**: the fee of each bin, what a
//! bin sells and for how much, and the walk of a swap from bin to bin.
//!
//! A bin is one price: `(1 + step / 10,000)^id` Y per X, stored in the bin
//! in 64.64 fixed point. A swap takes what the bin it is in sells (Y where
//! it sells X, X where it buys it) at that price, and goes to the next bin
//! that way when the bin is empty. What a bin sells comes in up to three
//! layers, taken in this order at the bin's price, each priced on its own:
//! the liquidity, what is left of the limit orders a swap has started to
//! fill, and the limit orders no swap has reached. The two layers of
//! orders count where the pair fills orders and they sell what the swap
//! buys ([`crate::accounts::LbPair::fills_orders`]).
//!
//! Each bin has its own fee rate, in billionths: a base, `base_factor ·
//! step · 10 · 10^power`, and a variable part, `⌈vfc · (v · step)² /
//! 10¹¹⌉`, together at most 10%. `v` is the volatility accumulator, `min(
//! vref + |iref − id| · 10,000, max)`: the variable part grows with the
//! square of the bins the swap is from the reference. The reference is set
//! once a swap, by the clock ([`Fees::at`]). A rate is taken off the
//! amount that carries it, rounded up: `⌈x · r / 10⁹⌉` out of a gross
//! amount, `⌈x · r / (10⁹ − r)⌉` on top of a net one.

use dad_num::{div_rem_u128, U256};
use dad_token::TransferFee;
use dad_venue::Refusal;

use crate::accounts::{bins_of, Bin, FeeParameters, MAX_BIN_ID, MIN_BIN_ID};
use crate::laid::Resumed;

/// Rates are in billionths.
pub const FEE_PRECISION: u128 = 1_000_000_000;
/// The most a bin's rate is: 10%.
pub const MAX_FEE_RATE: u128 = 100_000_000;
/// What the variable part of a rate is over.
const VARIABLE_DENOMINATOR: u128 = 100_000_000_000;
/// The accumulator's step a bin, and the whole of the reduction factor.
const BASIS_POINT_MAX: u64 = 10_000;
/// One in 64.64 fixed point.
const ONE: u128 = 1 << 64;

/// The program fails: an overflow, or a walk past the end of the scale.
const FAILS: Refusal = Refusal::NoDepth;
/// The pair's fee overflows where the program computes it.
const FEE_OVERFLOWS: Refusal = Refusal::Degenerate("the pair's fee overflows");

/// **What a swap's start does to a pair's references**: the one thing its
/// clock decides of the walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Regime {
    /// They are as they were left.
    Held,
    /// The volatility is what the reduction keeps of the accumulator, the
    /// index the active bin.
    Reduced,
    /// The volatility is none, the index the active bin.
    Reset,
}

/// Every one of them, each at its place.
pub(crate) const REGIMES: [Regime; 3] = [Regime::Held, Regime::Reduced, Regime::Reset];

/// **A swap's fee, bin by bin**: the pair's parameters with the
/// references the swap starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fees {
    /// The base rate, in billionths.
    base: u128,
    variable_fee_control: u128,
    bin_step: u128,
    volatility_reference: u64,
    index_reference: i32,
    max_volatility_accumulator: u64,
    regime: Regime,
}

impl Fees {
    /// **The references a swap at `now` starts from**, as the program sets
    /// them once a swap: under `filter_period` seconds since the last swap
    /// they stay; from it the index reference is the active bin and the
    /// volatility reference what `reduction_factor` keeps of the
    /// accumulator, or nothing from `decay_period` on. `None` where the
    /// program overflows.
    pub fn at(fee: &FeeParameters, bin_step: u16, active_id: i32, now: i64) -> Option<Fees> {
        let elapsed = now.checked_sub(fee.last_update_timestamp)?;
        let regime = if elapsed < i64::from(fee.filter_period) {
            Regime::Held
        } else if elapsed < i64::from(fee.decay_period) {
            Regime::Reduced
        } else {
            Regime::Reset
        };
        Fees::within(fee, bin_step, active_id, regime)
    }

    /// The same, where the clock makes of the references what `regime`
    /// says.
    pub(crate) fn within(
        fee: &FeeParameters,
        bin_step: u16,
        active_id: i32,
        regime: Regime,
    ) -> Option<Fees> {
        let (reference, index) = match regime {
            Regime::Held => (fee.volatility_reference, fee.index_reference),
            Regime::Reduced => {
                let kept = fee
                    .volatility_accumulator
                    .checked_mul(u32::from(fee.reduction_factor))?;
                (kept / BASIS_POINT_MAX as u32, active_id)
            }
            Regime::Reset => (0, active_id),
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
            regime,
        })
    }

    /// What its clock made of the references.
    pub(crate) fn regime(&self) -> Regime {
        self.regime
    }

    /// The volatility accumulator at bin `id`.
    pub fn accumulator(&self, id: i32) -> Option<u64> {
        let crossed = (i64::from(self.index_reference) - i64::from(id)).unsigned_abs();
        Some(
            self.volatility_reference
                .checked_add(crossed.checked_mul(BASIS_POINT_MAX)?)?
                .min(self.max_volatility_accumulator),
        )
    }

    /// **The rate of bin `id`**, in billionths: the base and the variable
    /// part, at most [`MAX_FEE_RATE`]. `None` where the program overflows.
    pub fn rate(&self, id: i32) -> Option<u128> {
        self.rate_of(self.accumulator(id)?)
    }

    /// The rate where the accumulator is `accumulator`.
    pub(crate) fn rate_of(&self, accumulator: u64) -> Option<u128> {
        let variable = if self.variable_fee_control > 0 {
            let square = u128::from(accumulator)
                .checked_mul(self.bin_step)?
                .checked_pow(2)?;
            let rounded_up = self
                .variable_fee_control
                .checked_mul(square)?
                .checked_add(VARIABLE_DENOMINATOR - 1)?;
            match u64::try_from(rounded_up) {
                Ok(few) => u128::from(few / VARIABLE_DENOMINATOR as u64),
                Err(_) => rounded_up / VARIABLE_DENOMINATOR,
            }
        } else {
            0
        };
        Some(self.base.checked_add(variable)?.min(MAX_FEE_RATE))
    }
}

/// `⌈x · r / 10⁹⌉`: the fee inside a gross amount.
pub fn fee_of_gross(x: u64, rate: u128) -> Option<u64> {
    const WHOLE: u64 = FEE_PRECISION as u64;
    // In two parts, the whole billions of the amount and the rest, where
    // the rate is one a bin has: no product past a u64.
    if let Some(rate) = u64::try_from(rate).ok().filter(|rate| *rate <= WHOLE) {
        // At most the amount, and one less than it has the rest to pay.
        return Some((x / WHOLE) * rate + ((x % WHOLE) * rate).div_ceil(WHOLE));
    }
    u64::try_from((u128::from(x) * rate).div_ceil(FEE_PRECISION)).ok()
}

/// `⌈x · r / (10⁹ − r)⌉`: the fee on top of a net amount.
pub fn fee_on_net(x: u64, rate: u128) -> Option<u64> {
    let (rate, rest) = rate_and_rest(rate)?;
    on_net(x, rate, |x| (x / rest, x % rest), rest)
}

/// A rate, and what it leaves of the whole: `None` for a rate of the whole.
fn rate_and_rest(rate: u128) -> Option<(u64, u64)> {
    let rest = FEE_PRECISION.checked_sub(rate).filter(|rest| *rest > 0)?;
    // Both under 10⁹ and a hair.
    Some((rate as u64, rest as u64))
}

/// [`fee_on_net`], `divided` by `rest`: the amount in two parts, the whole
/// of `rest` in it and what is left over, whose products are u64s.
#[inline]
fn on_net(x: u64, rate: u64, divided: impl Fn(u64) -> (u64, u64), rest: u64) -> Option<u64> {
    let (whole, over) = divided(x);
    let (q, r) = divided(over * rate);
    debug_assert!(r < rest);
    whole.checked_mul(rate)?.checked_add(q + u64::from(r != 0))
}

/// **The fee on top of a net amount at one rate**, kept for the bins that
/// are charged it: [`fee_on_net`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct OnNet {
    rate: u64,
    rest: u64,
    /// `⌊(2⁶⁴ − 1) / rest⌋`.
    inverse: u64,
}

impl OnNet {
    /// At `rate`: `None` for a rate of the whole.
    pub(crate) fn at(rate: u128) -> Option<OnNet> {
        let (rate, rest) = rate_and_rest(rate)?;
        Some(OnNet {
            rate,
            rest,
            inverse: u64::MAX / rest,
        })
    }

    /// On `x`: `None` past a u64.
    #[inline]
    pub(crate) fn of(&self, x: u64) -> Option<u64> {
        let divided = |x: u64| {
            // Short of the quotient by one at most: `x / rest` is over
            // `x · inverse / 2⁶⁴` by `x / 2⁶⁴` at most.
            let q = ((u128::from(x) * u128::from(self.inverse)) >> 64) as u64;
            let r = x - q * self.rest;
            if r >= self.rest {
                (q + 1, r - self.rest)
            } else {
                (q, r)
            }
        };
        on_net(x, self.rate, divided, self.rest)
    }
}

/// `x · price / 2⁶⁴`, rounded as asked. The product, up to 192 bits, is
/// taken on the two halves of the price.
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

/// What `amount_in` buys in a bin, rounded down.
fn amount_out(amount_in: u64, price: u128, swap_for_y: bool) -> Option<u64> {
    if swap_for_y {
        times_price(amount_in, price, false)
    } else {
        over_price(amount_in, price, false)
    }
}

/// What it costs to take `amount_out` out of a bin, rounded up.
fn amount_in(amount_out: u64, price: u128, swap_for_y: bool) -> Option<u64> {
    if swap_for_y {
        over_price(amount_out, price, true)
    } else {
        times_price(amount_out, price, true)
    }
}

/// **What one bin sells a swap**, in the order the swap takes it, at the
/// bin's price: the liquidity, the orders a swap has started to fill, the
/// orders none has reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layers {
    pub price: u128,
    pub swap_for_y: bool,
    pub sell: [u64; 3],
}

impl Layers {
    /// What `bin` sells a swap that buys Y (`swap_for_y`) or X, its orders
    /// counted where `orders`.
    pub fn of(bin: &Bin, swap_for_y: bool, orders: bool) -> Layers {
        let (processed, open) = if orders {
            bin.orders_for(swap_for_y)
        } else {
            (0, 0)
        };
        let liquidity = if swap_for_y {
            bin.amount_y
        } else {
            bin.amount_x
        };
        Layers {
            price: bin.price,
            swap_for_y,
            sell: [liquidity, processed, open],
        }
    }

    /// The most the bin sells, the program's sum: it stops at a u64.
    pub fn most(&self) -> u64 {
        self.sell
            .iter()
            .fold(0u64, |sum, &layer| sum.saturating_add(layer))
    }

    /// **What `amount` takes of the layers**: each one whole while the
    /// amount reaches what it costs, rounded up; the first it does not
    /// reach takes what is left of the amount, at the price rounded down,
    /// and the fill ends. The input used and the output, before any fee.
    fn fill(&self, mut amount: u64) -> Option<(u64, u64)> {
        let (mut used, mut out) = (0u64, 0u64);
        for &layer in &self.sell {
            if amount == 0 {
                break;
            }
            if layer == 0 {
                continue;
            }
            let cost = amount_in(layer, self.price, self.swap_for_y)?;
            if amount >= cost {
                used = used.checked_add(cost)?;
                out = out.checked_add(layer)?;
                amount -= cost;
            } else {
                used = used.checked_add(amount)?;
                out = out.checked_add(amount_out(amount, self.price, self.swap_for_y)?)?;
                amount = 0;
            }
        }
        Some((used, out))
    }

    /// What it costs to take `want` out of the layers, each layer's share
    /// rounded up on its own.
    fn cost_of(&self, mut want: u64) -> Option<u64> {
        let mut cost = 0u64;
        for &layer in &self.sell {
            if want == 0 {
                break;
            }
            let take = want.min(layer);
            cost = cost.checked_add(amount_in(take, self.price, self.swap_for_y)?)?;
            want -= take;
        }
        Some(cost)
    }
}

/// One bin of a swap: the input it took, fee included, the output it
/// gave, fee taken, and the fee.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    pub amount_in: u64,
    pub amount_out: u64,
    pub fee: u64,
}

/// **The program's swap of `amount` in one bin.** With the fee on the
/// input, `⌈amount · r / 10⁹⌉` comes off it first and the rest fills the
/// layers; where the rest is more than the bin sells, the bin takes what
/// its layers cost and `⌈cost · r / (10⁹ − r)⌉` on top. With the fee on
/// the output, the amount fills the layers and `⌈out · r / 10⁹⌉` comes off
/// what they give.
pub fn exact_in_at(layers: &Layers, amount: u64, rate: u128, fee_on_input: bool) -> Option<Step> {
    if fee_on_input {
        let fee = fee_of_gross(amount, rate)?;
        let net = amount.checked_sub(fee)?;
        let (used, out) = layers.fill(net)?;
        if used < net {
            let fee = fee_on_net(used, rate)?;
            return Some(Step {
                amount_in: used.checked_add(fee)?,
                amount_out: out,
                fee,
            });
        }
        return Some(Step {
            amount_in: amount,
            amount_out: out,
            fee,
        });
    }
    let (used, out) = layers.fill(amount)?;
    let fee = fee_of_gross(out, rate)?;
    Some(Step {
        amount_in: used,
        amount_out: out.checked_sub(fee)?,
        fee,
    })
}

/// **The program's swap of an output `want` in one bin.** The output, and
/// `⌈want · r / (10⁹ − r)⌉` on top where the fee comes off it, empties the
/// bin where it reaches what the bin sells: the bin then swaps as an input
/// of `u64::MAX` and gives all it has, fee taken. Otherwise what the
/// layers' share costs, each rounded up, and `⌈cost · r / (10⁹ − r)⌉` on
/// top where the fee is on the input, is swapped in, and the bin pays
/// exactly `want`: what the rounding gives over it stays in the pair. The
/// step, with what it pays.
pub fn exact_out_at(layers: &Layers, want: u64, rate: u128, fee_on_input: bool) -> Option<Step> {
    let gross = if fee_on_input {
        want
    } else {
        want.checked_add(fee_on_net(want, rate)?)?
    };
    if gross >= layers.most() {
        return exact_in_at(layers, u64::MAX, rate, fee_on_input);
    }
    let cost = layers.cost_of(gross)?;
    let amount_in = if fee_on_input {
        cost.checked_add(fee_on_net(cost, rate)?)?
    } else {
        cost
    };
    let step = exact_in_at(layers, amount_in, rate, fee_on_input)?;
    Some(Step {
        amount_out: want,
        ..step
    })
}

/// **What the bin sells of `layers`, and what it costs whole**, each layer
/// rounded up on its own. `None` where the program overflows.
pub(crate) fn whole_bin(layers: &Layers) -> Option<(u64, u64)> {
    let (mut sell, mut cost) = (0u64, 0u64);
    for layer in layers.sell.into_iter().filter(|layer| *layer != 0) {
        sell = sell.checked_add(layer)?;
        cost = cost.checked_add(amount_in(layer, layers.price, layers.swap_for_y)?)?;
    }
    Some((sell, cost))
}

/// **The bin an exact input ends in**, its fee on the input: what `left`
/// buys there, and the fee ([`exact_in_at`]). The bin has one layer, which
/// sells `sell` for `cost` at `price`, and `left` does not go past it: less
/// its fee it is `cost` at most. `None` where the program overflows.
#[inline]
pub(crate) fn last_bin(
    (price, sell, cost): (u128, u64, u64),
    swap_for_y: bool,
    left: u64,
    rate: u128,
) -> Option<(u64, u64)> {
    let fee = fee_of_gross(left, rate)?;
    let net = left.checked_sub(fee)?;
    let out = if net >= cost {
        sell
    } else {
        amount_out(net, price, swap_for_y)?
    };
    Some((out, fee))
}

/// What a swap is asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Start {
    pub fees: Fees,
    /// The swap sells X: the walk goes down the bins.
    pub swap_for_y: bool,
    pub fee_on_input: bool,
    /// The pair fills its bins' orders.
    pub orders: bool,
    pub exact_in: bool,
    /// Exact-in: what the pair is given. Exact-out: what it sends.
    pub amount: u64,
}

/// What a walk adds up to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Walked {
    /// Exact-in: what the pair sends. Exact-out: what it takes, fees
    /// included.
    pub amount: u64,
    /// The fees charged, in the token they are taken in.
    pub fee: u64,
    /// The bins the swap traded in: those with something to sell it.
    pub turns: u32,
}

/// **The bin a swap goes to when it enters the array of index `index`**,
/// which the program found next, from bin `id`: where the array is past
/// it, the array's edge that way, its highest bin going down and its
/// lowest going up. `None` past an i32.
pub fn enter(id: i32, index: i32, swap_for_y: bool) -> Option<i32> {
    let (lowest, highest) = bins_of(index)?;
    Some(if swap_for_y {
        id.min(highest)
    } else {
        id.max(lowest)
    })
}

/// The bin after `id` that way. Past the end of the scale the program
/// fails: `None`.
pub fn advance(id: i32, swap_for_y: bool) -> Option<i32> {
    let next = if swap_for_y {
        id.checked_sub(1)
    } else {
        id.checked_add(1)
    };
    next.filter(|id| (MIN_BIN_ID..=MAX_BIN_ID).contains(id))
}

/// **Where the swap leaves array `index` from bin `id` in it, the bins
/// between not read**: what [`advance`] bin by bin, within the pair's own
/// bins `low..=high`, comes to past the array's last bin that way. `None`
/// where that walk meets the end of the scale or of the pair's bins first.
/// The ids go one way, so the first step and the last bound every one
/// between.
pub fn leave(id: i32, index: i32, swap_for_y: bool, low: i32, high: i32) -> Option<i32> {
    let (lowest, highest) = bins_of(index)?;
    let (first, last) = if swap_for_y {
        (id.checked_sub(1)?, lowest.checked_sub(1)?)
    } else {
        (id.checked_add(1)?, highest.checked_add(1)?)
    };
    let within = low.max(MIN_BIN_ID)..=high.min(MAX_BIN_ID);
    (within.contains(&first) && within.contains(&last)).then_some(last)
}

/// **The swap loop**, fed one bin at a time in the swap's order: each bin
/// of the arrays the program goes to, from the one the swap is in
/// ([`enter`], [`advance`]).
#[derive(Debug, Clone)]
pub struct Swap {
    start: Start,
    /// Exact-in: the input left. Exact-out: the output still owed.
    left: u64,
    calculated: u64,
    fee: u64,
    turns: u32,
    /// A swap of no size, which stops at the first bin that sells: the
    /// price of that bin and its rate, once found.
    spot: Option<Option<(u128, u128)>>,
}

impl Swap {
    pub fn new(start: &Start) -> Swap {
        Swap {
            start: *start,
            left: start.amount,
            calculated: 0,
            fee: 0,
            turns: 0,
            spot: None,
        }
    }

    /// **The same walk by a swap of no size**: it trades nothing, and stops
    /// at the first bin that has something to sell it ([`Swap::found`]).
    /// The amount and the mode of `start` are not read.
    pub fn spot(start: &Start) -> Swap {
        let mut swap = Swap::new(&Start {
            exact_in: true,
            amount: 1,
            ..*start
        });
        swap.spot = Some(None);
        swap
    }

    /// The walk gone on to where `from` says.
    pub(crate) fn resume(&mut self, from: &Resumed) -> Result<(), Refusal> {
        self.left = self.left.checked_sub(from.taken).ok_or(FAILS)?;
        self.calculated = from.paid;
        self.fee = from.fee;
        self.turns = from.turns;
        Ok(())
    }

    /// The price and the rate of the bin a swap of no size stopped at.
    pub fn found(&self) -> Option<(u128, u128)> {
        self.spot.flatten()
    }

    pub fn done(&self) -> bool {
        self.left == 0 || self.found().is_some()
    }

    /// **Bin `id`, as its array holds it.** A bin with nothing to sell the
    /// swap is passed; one with something is a turn, at its own rate.
    pub fn cross(&mut self, id: i32, bin: &Bin) -> Result<(), Refusal> {
        let s = &self.start;
        let layers = Layers::of(bin, s.swap_for_y, s.orders);
        if layers.most() == 0 {
            return Ok(());
        }
        // A bin with something to sell has its price: the program stores
        // it when it first puts liquidity or an order there.
        if bin.price == 0 {
            return Err(Refusal::Degenerate("a bin with liquidity has no price"));
        }
        let rate = s.fees.rate(id).ok_or(FEE_OVERFLOWS)?;
        if let Some(spot) = &mut self.spot {
            *spot = Some((bin.price, rate));
            return Ok(());
        }
        self.turns += 1;
        if s.exact_in {
            let step = exact_in_at(&layers, self.left, rate, s.fee_on_input).ok_or(FAILS)?;
            self.left = self.left.checked_sub(step.amount_in).ok_or(FAILS)?;
            self.calculated = self.calculated.checked_add(step.amount_out).ok_or(FAILS)?;
            self.fee = self.fee.checked_add(step.fee).ok_or(FAILS)?;
        } else {
            let step = exact_out_at(&layers, self.left, rate, s.fee_on_input).ok_or(FAILS)?;
            // A bin that pays nothing once its fee is taken is not traded.
            if step.amount_out > 0 {
                self.left = self.left.checked_sub(step.amount_out).ok_or(FAILS)?;
                self.calculated = self.calculated.checked_add(step.amount_in).ok_or(FAILS)?;
                self.fee = self.fee.checked_add(step.fee).ok_or(FAILS)?;
            }
        }
        Ok(())
    }

    /// The walk, done: what it added up to. Not done is no depth.
    pub fn finish(&self) -> Result<Walked, Refusal> {
        if self.left > 0 {
            return Err(Refusal::NoDepth);
        }
        Ok(Walked {
            amount: self.calculated,
            fee: self.fee,
            turns: self.turns,
        })
    }
}

/// **What arrives of `amount` sent**: `amount` less what the mint
/// withholds of it. `None` where the token program has no answer.
pub fn arrives(fee: Option<&TransferFee>, amount: u64) -> Option<u64> {
    match fee {
        Some(fee) => amount.checked_sub(fee.fee(amount)?),
        None => Some(amount),
    }
}

/// **What the program sends for `amount` to arrive**, as it computes it:
/// `amount` and the fee the token program withholds of the least amount
/// that delivers it, which at a fee of the whole is the fee's maximum.
/// Nothing for nothing. `None` where the program has no answer.
pub fn sent_for(fee: Option<&TransferFee>, amount: u64) -> Option<u64> {
    let Some(fee) = fee else {
        return Some(amount);
    };
    if amount == 0 {
        return Some(0);
    }
    let withheld = if fee.transfer_fee_basis_points == 10_000 {
        fee.maximum_fee
    } else {
        fee.fee(fee.pre_fee_amount(amount)?)?
    };
    amount.checked_add(withheld)
}

/// **`amount` at a bin's price, the bin's rate taken**: with `exact_in`
/// what `amount` of the input is worth, rounded up; otherwise what
/// `amount` of the output costs, rounded down. It is the limit of what a
/// swap pays an atom as its amount goes to nothing in that bin: `(10⁹ −
/// rate) / 10⁹` of the amount, at the price, whichever token the fee is
/// taken in: on the input it is taken off what goes in, on token Y off
/// what comes out, and the two are one rate. One division of the whole
/// products, [`u64::MAX`] past a u64. `None` for a rate of the whole or a
/// price of nothing.
pub fn at_price(
    amount: u64,
    price: u128,
    rate: u128,
    swap_for_y: bool,
    exact_in: bool,
) -> Option<u64> {
    let kept = FEE_PRECISION.checked_sub(rate).filter(|kept| *kept > 0)?;
    if price == 0 {
        return None;
    }
    let amount = u128::from(amount);
    // The amount is of X where X is given or wanted.
    let amount_is_x = swap_for_y == exact_in;
    let (numerator, denominator) = match (exact_in, amount_is_x) {
        // Worth, in Y, of X given: amount · kept · price / (10⁹ · 2⁶⁴).
        (true, true) => (
            U256::mul3(amount, kept, price)?,
            U256::from(FEE_PRECISION << 64),
        ),
        // Worth, in X, of Y given: amount · kept · 2⁶⁴ / (10⁹ · price).
        (true, false) => (
            U256::mul3(amount, kept, ONE)?,
            U256::mul(FEE_PRECISION, price),
        ),
        // Cost, in Y, of X wanted: amount · 10⁹ · price / (kept · 2⁶⁴).
        (false, true) => (
            U256::mul3(amount, FEE_PRECISION, price)?,
            U256::mul(kept, ONE),
        ),
        // Cost, in X, of Y wanted: amount · 10⁹ · 2⁶⁴ / (kept · price).
        (false, false) => (
            U256::mul3(amount, FEE_PRECISION, ONE)?,
            U256::mul(kept, price),
        ),
    };
    let q = numerator.div_round(&denominator, exact_in)?;
    Some(
        q.try_u128()
            .and_then(|q| u64::try_from(q).ok())
            .unwrap_or(u64::MAX),
    )
}

/// **[`at_price`] across mints that withhold on a transfer**, each taken
/// exactly at the amount it moves. With `exact_in`: of `amount` sent, what
/// arrives is priced, and of what the pair sends, what the output's mint
/// leaves is the answer, the most a u64 holds where what it sends is past
/// one. Otherwise: the least the pair sends that leaves `amount`, and the
/// least sent in that leaves the pair its cost; past a u64 either is the
/// most one holds, and the rate is asked all the same, so that the amount
/// is not why there is no answer. `None` where the rate is none or the
/// token program has no answer.
pub fn at_spot(
    amount: u64,
    price: u128,
    rate: u128,
    swap_for_y: bool,
    exact_in: bool,
    input: Option<&TransferFee>,
    output: Option<&TransferFee>,
) -> Option<u64> {
    let least_sent = |fee: Option<&TransferFee>, amount: u64| match fee {
        Some(fee) => fee.pre_fee_amount(amount),
        None => Some(amount),
    };
    if exact_in {
        let priced = arrives(input, amount)?;
        let worth = at_price(priced, price, rate, swap_for_y, true)?;
        // Past a u64 the answer is the most one holds, whatever the mint
        // would withhold of it: less is a number, and is not.
        if worth == u64::MAX {
            return Some(worth);
        }
        arrives(output, worth)
    } else {
        let sent = least_sent(output, amount);
        let cost = at_price(sent.unwrap_or(amount), price, rate, swap_for_y, false)?;
        Some(
            sent.and_then(|_| least_sent(input, cost))
                .unwrap_or(u64::MAX),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const Q64: u128 = 1 << 64;

    /// The fee of a pair with a base of 1% (factor 10,000 at a step of
    /// 100), a variable control of 7,500 to an accumulator of 150,000, a
    /// filter of 300 s, a decay of 1,200 s, a reduction of half, the last
    /// swap at 1,000 with the accumulator at 20,000 and the reference at
    /// bin −2.
    fn parameters() -> FeeParameters {
        FeeParameters {
            base_factor: 10_000,
            filter_period: 300,
            decay_period: 1_200,
            reduction_factor: 5_000,
            variable_fee_control: 7_500,
            max_volatility_accumulator: 150_000,
            protocol_share: 500,
            base_fee_power_factor: 0,
            volatility_accumulator: 20_000,
            volatility_reference: 0,
            index_reference: -2,
            last_update_timestamp: 1_000,
        }
    }

    /// The rate grows with the square of the bins from the reference, to
    /// the accumulator's most; the whole stops at 10%. By hand: at bin 0
    /// after the filter period the reference is bin 0 and the volatility
    /// reference 10,000: `⌈7,500 · (10,000 · 100)² / 10¹¹⌉ = 75,000`.
    #[test]
    fn a_bins_rate_grows_with_the_square_of_its_distance() {
        let fees = Fees::at(&parameters(), 100, 0, 1_301).unwrap();
        let rates: Vec<u128> = [0, 1, -1, 2, 10, 14, 15, 400]
            .iter()
            .map(|&id| fees.rate(id).unwrap())
            .collect();
        assert_eq!(
            rates,
            [
                10_075_000, 10_300_000, 10_300_000, 10_675_000, 19_075_000, 26_875_000, 26_875_000,
                26_875_000
            ]
        );
        assert_eq!(fees.accumulator(1), Some(20_000));
        // A step of 400 and a factor of 10,000: 4% base, capped at 10%.
        let steep = Fees::at(&parameters(), 400, 0, 1_301).unwrap();
        assert_eq!(steep.rate(-1).unwrap(), 44_800_000);
        assert_eq!(steep.rate(10).unwrap(), MAX_FEE_RATE);
        // A power factor multiplies the base.
        let mut powered = parameters();
        powered.base_fee_power_factor = 1;
        powered.variable_fee_control = 0;
        assert_eq!(
            Fees::at(&powered, 100, 0, 0).unwrap().rate(5),
            Some(MAX_FEE_RATE)
        );
        powered.base_factor = 300;
        assert_eq!(
            Fees::at(&powered, 100, 0, 0).unwrap().rate(5),
            Some(3_000_000)
        );
        powered.base_fee_power_factor = 39;
        assert_eq!(Fees::at(&powered, 100, 0, 0), None);
    }

    /// The clock decides the references, once a swap.
    #[test]
    fn the_clock_decides_the_references() {
        let p = parameters();
        let at = |now: i64| {
            let f = Fees::at(&p, 100, 0, now).unwrap();
            (f.volatility_reference, f.index_reference)
        };
        assert_eq!(at(1_010), (0, -2));
        assert_eq!(at(1_299), (0, -2));
        assert_eq!(at(1_300), (10_000, 0));
        assert_eq!(at(2_199), (10_000, 0));
        assert_eq!(at(2_200), (0, 0));
        // A clock behind the last swap is inside the filter period.
        assert_eq!(at(500), (0, -2));
        // Inside the filter the distance is from the old reference.
        assert_eq!(
            Fees::at(&p, 100, 0, 1_010).unwrap().rate(0).unwrap(),
            10_300_000
        );
        let mut big = p;
        big.volatility_accumulator = u32::MAX;
        assert_eq!(Fees::at(&big, 100, 0, 1_300), None);
        assert!(Fees::at(&big, 100, 0, 5_000).is_some());
    }

    #[test]
    fn the_fees_round_up() {
        assert_eq!(fee_of_gross(1_000_000, 10_000_000), Some(10_000));
        assert_eq!(fee_of_gross(1_000_001, 10_000_000), Some(10_001));
        assert_eq!(fee_of_gross(0, 10_000_000), Some(0));
        assert_eq!(fee_on_net(990_000, 10_000_000), Some(10_000));
        assert_eq!(fee_on_net(990_001, 10_000_000), Some(10_001));
        assert_eq!(fee_on_net(1, FEE_PRECISION), None);
        assert_eq!(
            fee_of_gross(u64::MAX, MAX_FEE_RATE),
            Some(1_844_674_407_370_955_162)
        );
    }

    /// The fees by parts are the quotients of the whole products, at rates
    /// to the whole and past it, whatever the amount; kept for one rate as
    /// asked for each.
    #[test]
    fn the_fees_by_parts_are_the_quotients() {
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for round in 0..400_000u32 {
            let bits = next() % 64;
            let amount = match round % 16 {
                0 => u64::MAX - next() % 3,
                1 => (next() % 18_000_000_000) * FEE_PRECISION as u64,
                _ => next() >> bits,
            };
            let rate = u128::from(match round % 5 {
                0 => next() % 1_000_000_001,
                1 => {
                    [0, 1, 999_999_999, 1_000_000_000, 1_000_000_001, u64::MAX][next() as usize % 6]
                }
                _ => next() % 100_000_001,
            });
            let product = u128::from(amount) * rate;
            let gross = product.div_ceil(FEE_PRECISION);
            assert_eq!(fee_of_gross(amount, rate), u64::try_from(gross).ok());
            let net = FEE_PRECISION
                .checked_sub(rate)
                .filter(|rest| *rest > 0)
                .and_then(|rest| u64::try_from(product.div_ceil(rest)).ok());
            assert_eq!(fee_on_net(amount, rate), net, "{amount} {rate}");
            let kept = OnNet::at(rate).and_then(|fee| fee.of(amount));
            assert_eq!(kept, net, "{amount} {rate}");
        }
    }

    fn bin(x: u64, y: u64, price: u128) -> Bin {
        Bin {
            amount_x: x,
            amount_y: y,
            price,
            open_orders: 0,
            processed_orders: 0,
            ask_side: false,
        }
    }

    /// In one bin at a price of one: the fee off the input, the rest at
    /// the price; past what the bin sells, its cost and the fee on top.
    #[test]
    fn one_bin_swaps_as_the_program_does() {
        let layers = Layers::of(&bin(0, 1_000_000, Q64), true, true);
        let r = 10_000_000;
        assert_eq!(
            exact_in_at(&layers, 500_000, r, true),
            Some(Step {
                amount_in: 500_000,
                amount_out: 495_000,
                fee: 5_000
            })
        );
        // 1,000,000 + ⌈10¹³ / (9.9 · 10⁸)⌉ empties it.
        assert_eq!(
            exact_in_at(&layers, 2_000_000, r, true),
            Some(Step {
                amount_in: 1_010_102,
                amount_out: 1_000_000,
                fee: 10_102
            })
        );
        // The fee on the output: off what the layers give.
        assert_eq!(
            exact_in_at(&layers, 500_000, r, false),
            Some(Step {
                amount_in: 500_000,
                amount_out: 495_000,
                fee: 5_000
            })
        );
        assert_eq!(
            exact_in_at(&layers, 2_000_000, r, false),
            Some(Step {
                amount_in: 1_000_000,
                amount_out: 990_000,
                fee: 10_000
            })
        );
        // Exact-out: what it costs and the fee on top; past the bin, all.
        assert_eq!(
            exact_out_at(&layers, 495_000, r, true),
            Some(Step {
                amount_in: 500_000,
                amount_out: 495_000,
                fee: 5_000
            })
        );
        assert_eq!(
            exact_out_at(&layers, 1_000_000, r, true),
            Some(Step {
                amount_in: 1_010_102,
                amount_out: 1_000_000,
                fee: 10_102
            })
        );
        assert_eq!(
            exact_out_at(&layers, 990_000, r, false),
            Some(Step {
                amount_in: 1_000_000,
                amount_out: 990_000,
                fee: 10_000
            })
        );
        assert_eq!(
            exact_out_at(&layers, 1_000, r, false),
            Some(Step {
                amount_in: 1_011,
                amount_out: 1_000,
                fee: 11
            })
        );
    }

    /// **Each layer of a bin is priced on its own.** At 1.5 Y an X a bin of
    /// 1,000,001 Y, one atom of orders started and one not, costs
    /// `⌈2,000,002 / 3⌉ + 1 + 1 = 666,670` X; the fee of 1% on top makes
    /// it 673,405. One rounding of the three together would say 673,404.
    #[test]
    fn each_layer_of_a_bin_is_priced_on_its_own() {
        let mut b = bin(0, 1_000_001, Q64 / 2 * 3);
        b.open_orders = 1;
        b.processed_orders = 1;
        let layers = Layers::of(&b, true, true);
        assert_eq!(layers.sell, [1_000_001, 1, 1]);
        assert_eq!(layers.cost_of(1_000_003), Some(666_670));
        let all = exact_out_at(&layers, 1_000_003, 10_000_000, true).unwrap();
        assert_eq!((all.amount_in, all.fee), (673_405, 6_735));
        // An atom less buys the liquidity and the order started, not the
        // other.
        let short = exact_in_at(&layers, 673_404, 10_000_000, true).unwrap();
        assert_eq!(short.amount_out, 1_000_002);
        // Not counted where the pair does not fill orders, nor by a swap
        // that buys the other token.
        assert_eq!(Layers::of(&b, true, false).sell, [1_000_001, 0, 0]);
        assert_eq!(Layers::of(&b, false, true).sell, [0, 0, 0]);
        b.ask_side = true;
        assert_eq!(Layers::of(&b, false, true).sell, [0, 1, 1]);
    }

    /// A walk up three bins of a million X each, at a price of one, each
    /// bin at its own rate: the first two emptied, each for its cost and
    /// the fee on top at its rate, and the rest of the input in the third,
    /// its fee off it.
    #[test]
    fn a_walk_pays_each_bin_its_own_rate() {
        let fees = Fees::at(&parameters(), 100, 0, 1_301).unwrap();
        let start = Start {
            fees,
            swap_for_y: false,
            fee_on_input: true,
            orders: true,
            exact_in: true,
            amount: 2_500_000,
        };
        let mut swap = Swap::new(&start);
        let mut id = 0;
        loop {
            swap.cross(id, &bin(1_000_000, 0, Q64)).unwrap();
            if swap.done() {
                break;
            }
            id = advance(id, false).unwrap();
        }
        let walked = swap.finish().unwrap();
        // Bin 0 at 1.0075%: 1,000,000 + ⌈10⁶ · 10,075,000 / 989,925,000⌉.
        let first = 1_000_000 + (1_000_000u64 * 10_075_000).div_ceil(989_925_000);
        // Bin 1 at 1.03%.
        let second = 1_000_000 + (1_000_000u64 * 10_300_000).div_ceil(989_700_000);
        let rest = 2_500_000 - first - second;
        let third_fee = (rest * 10_675_000).div_ceil(1_000_000_000);
        assert_eq!(walked.amount, 2_000_000 + rest - third_fee);
        assert_eq!(
            walked.fee,
            first - 1_000_000 + second - 1_000_000 + third_fee
        );
        assert_eq!((walked.turns, id), (3, 2));
        // A bin with nothing to sell is passed, and is no turn.
        let mut swap = Swap::new(&start);
        swap.cross(0, &bin(0, 5, Q64)).unwrap();
        assert_eq!(swap.finish(), Err(Refusal::NoDepth));
        // One with something and no price is no state of the program.
        assert!(matches!(
            swap.cross(0, &bin(5, 0, 0)),
            Err(Refusal::Degenerate(_))
        ));
        // A swap of no size stops at the first bin that sells.
        let mut spot = Swap::spot(&start);
        spot.cross(0, &bin(0, 5, Q64)).unwrap();
        assert_eq!(spot.found(), None);
        spot.cross(1, &bin(5, 0, 2 * Q64)).unwrap();
        assert_eq!(spot.found(), Some((2 * Q64, 10_300_000)));
        assert!(spot.done());
    }

    /// Entering an array past the bin the swap is in starts it at the
    /// array's edge; one the swap is in leaves it where it is.
    #[test]
    fn a_swap_enters_an_array_at_its_edge() {
        assert_eq!(enter(5, 0, false), Some(5));
        assert_eq!(enter(5, 3, false), Some(210));
        assert_eq!(enter(5, -2, true), Some(-71));
        assert_eq!(enter(-71, -2, true), Some(-71));
        assert_eq!(enter(5, i32::MAX, false), None);
        assert_eq!(advance(0, true), Some(-1));
        assert_eq!(advance(0, false), Some(1));
        // At the end of the scale the program fails.
        assert_eq!(advance(MAX_BIN_ID, false), None);
        assert_eq!(advance(MIN_BIN_ID, true), None);
        assert_eq!(advance(MAX_BIN_ID, true), Some(MAX_BIN_ID - 1));
    }

    /// **Leaving an array without its bins is leaving it bin by bin**:
    /// on every bin of arrays at the middle and at both ends of the scale,
    /// both ways, and pairs that end before the array, in it, at its edge
    /// and past it, [`leave`] is where [`advance`] one bin at a time within
    /// the pair's bins comes to past the array, or `None` where that walk
    /// meets an end first.
    #[test]
    fn leaving_an_array_without_its_bins_is_leaving_it_bin_by_bin() {
        let by_bins = |mut id: i32, index: i32, swap_for_y: bool, low: i32, high: i32| {
            let (lowest, highest) = bins_of(index).unwrap();
            while (lowest..=highest).contains(&id) {
                id = advance(id, swap_for_y).filter(|next| (low..=high).contains(next))?;
            }
            Some(id)
        };
        let last = crate::accounts::array_of(MAX_BIN_ID);
        let first = crate::accounts::array_of(MIN_BIN_ID);
        let mut checked = 0;
        for index in [-3, -1, 0, 1, 4, first, first + 1, last - 1, last] {
            let (lowest, highest) = bins_of(index).unwrap();
            let ends = [
                i32::MIN,
                MIN_BIN_ID,
                lowest - 71,
                lowest - 1,
                lowest,
                lowest + 1,
                lowest + 35,
                highest - 1,
                highest,
                highest + 1,
                highest + 71,
                MAX_BIN_ID,
                i32::MAX,
            ];
            for id in lowest..=highest {
                for swap_for_y in [true, false] {
                    for &low in &ends {
                        for &high in &ends {
                            assert_eq!(
                                leave(id, index, swap_for_y, low, high),
                                by_bins(id, index, swap_for_y, low, high),
                                "{id} {index} {swap_for_y} {low} {high}"
                            );
                            checked += 1;
                        }
                    }
                }
            }
        }
        assert!(checked > 100_000);
    }

    #[test]
    fn the_transfer_fee_is_withheld_as_the_token_program_withholds_it() {
        let fee = TransferFee {
            epoch: 0,
            maximum_fee: 1_000,
            transfer_fee_basis_points: 300,
        };
        assert_eq!(arrives(Some(&fee), 10_000), Some(9_700));
        assert_eq!(arrives(None, 10_000), Some(10_000));
        assert_eq!(arrives(Some(&fee), 1_000_000), Some(999_000));
        // 9,700 arrives of 10,000.
        assert_eq!(sent_for(Some(&fee), 9_700), Some(10_000));
        assert_eq!(sent_for(Some(&fee), 0), Some(0));
        let whole = TransferFee {
            epoch: 0,
            maximum_fee: 7,
            transfer_fee_basis_points: 10_000,
        };
        assert_eq!(sent_for(Some(&whole), 5), Some(12));
    }

    /// The price before a swap: a thousand X at 150 Y an X under a rate of
    /// 0.04% is worth 149,940 Y; a thousand Y buys 6.664 X; and what an
    /// output costs is the other way round, rounded down.
    #[test]
    fn an_amount_at_a_bins_price() {
        let price = 150 * Q64;
        let r = 400_000;
        assert_eq!(at_price(1_000, price, r, true, true), Some(149_940));
        assert_eq!(at_price(1_000, price, r, false, true), Some(7));
        assert_eq!(at_price(149_940, price, r, true, false), Some(1_000));
        assert_eq!(at_price(1_000, price, r, false, false), Some(150_060));
        assert_eq!(at_price(1_000, price, FEE_PRECISION, true, true), None);
        assert_eq!(at_price(1_000, 0, r, true, true), None);
        assert_eq!(at_price(u64::MAX, u128::MAX, 0, true, true), Some(u64::MAX));
    }
}
