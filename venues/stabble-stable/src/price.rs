//! **What a swap pays, on numbers**, as stabble's stable-swap program works
//! it out (the stable math of `stabbleorg/amm-sdk`): the amplification at
//! the clock, the invariant `D` of the pool's balances by Newton's method,
//! the output's new balance from the input's by Newton's method again,
//! and the swap fee on what the curve pays.
//!
//! The program computes in 192-bit integers whose every multiply-divide
//! must land under 2¹²⁸, and holds each turn's invariant and balance to a
//! u64: every step here is held to the same bounds, so that a pool the
//! program cannot price has no number here either.

use dad_num::U256;

use crate::accounts::{Amp, Token};

/// The most turns each of Newton's loops takes; the program fails where
/// one has not settled by then.
pub const TURNS: u16 = 64;
/// The program's fixed point: one is a billion.
pub const ONE: u64 = 1_000_000_000;
/// The program's amplification is a factor times this.
const AMP_PRECISION: u64 = 1_000;
/// How far apart two turns of the invariant may be and have settled.
const INVARIANT_SETTLED: u64 = 100;
/// How far apart two turns of a balance may be and have settled.
const BALANCE_SETTLED: u64 = 1;
/// The tokens of the pools the module prices.
const N: u64 = 2;

/// **The amplification at `now`** (`get_amplification`): `initial` up to
/// the ramp's start, `target` from its stop on, and between, `initial`
/// moved towards `target` by the share of the ramp's time gone in whole
/// minutes, rounded down. `None` where the arithmetic fails.
pub fn amp_at(amp: &Amp, now: i64) -> Option<u64> {
    if now <= amp.start {
        return Some(amp.initial);
    }
    if now >= amp.stop {
        return Some(amp.target);
    }
    let elapsed = u64::try_from(now.saturating_sub(amp.start)).ok()? / 60 * 60;
    let duration = u64::try_from(amp.stop.saturating_sub(amp.start)).ok()?;
    let moved = |span: u64| -> Option<u64> {
        u64::try_from(
            u128::from(span)
                .checked_mul(u128::from(elapsed))?
                .checked_div(u128::from(duration))?,
        )
        .ok()
    };
    if amp.initial <= amp.target {
        Some(amp.initial.saturating_add(moved(amp.target - amp.initial)?))
    } else {
        Some(amp.initial.saturating_sub(moved(amp.initial - amp.target)?))
    }
}

/// A 192-bit value, carried in 256.
fn fits(v: U256) -> Option<U256> {
    (v.bits() <= 192).then_some(v)
}

fn wide(n: u64) -> U256 {
    U256::from(n)
}

/// `a · b` in 192 bits.
fn mul(a: U256, b: U256) -> Option<U256> {
    let ((a_hi, a_lo), (b_hi, b_lo)) = (a.parts(), b.parts());
    fits(if a_hi == 0 {
        b.scale(a_lo)?
    } else if b_hi == 0 {
        a.scale(b_lo)?
    } else {
        return None;
    })
}

fn add(a: U256, b: U256) -> Option<U256> {
    fits(a.checked_add(&b)?)
}

/// What the program's `checked_mul_div_down` and `_up` give: `a · b / c`
/// rounded the one way, in 192 bits, and `None` past a u128.
fn mul_div(a: U256, b: U256, c: U256, up: bool) -> Option<U256> {
    if c.is_zero() {
        return None;
    }
    let mut p = mul(a, b)?;
    if up {
        p = add(p, c.checked_sub(&U256::ONE)?)?;
    }
    let r = p.div_rem(&c)?.0;
    r.try_u128().map(|_| r)
}

/// `⌈a / c⌉` as the program's `checked_div_up`, `None` past a u128.
fn div_up(a: U256, c: U256) -> Option<U256> {
    if c.is_zero() {
        return None;
    }
    let r = add(a, c.checked_sub(&U256::ONE)?)?.div_rem(&c)?.0;
    r.try_u128().map(|_| r)
}

/// A value the program holds to a u64 at the end of each turn.
fn word(v: U256) -> Option<u64> {
    u64::try_from(v.try_u128()?).ok()
}

fn settled(now: u64, before: u64, by: u64) -> bool {
    now.abs_diff(before) <= by
}

/// **An invariant, and the turns it took to find.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Invariant {
    pub d: u64,
    pub turns: u16,
}

/// **The invariant `D` of `balances` at amplification `amp`**
/// (`calc_invariant`): from their sum `S`, `P = ⌊⌊D · D / 2b₀⌋ · D /
/// 2b₁⌋` and `D ← ⌊(⌊2amp · S / 1000⌋ + 2P) · D / (⌊(2amp − 1000) · D /
/// 1000⌋ + 3P)⌋`, until it moves by a hundred at most. The order of the
/// balances matters: the program floors each division in the pool's
/// order. `None` where the program fails: no settling in [`TURNS`]
/// turns, a turn past a u64, or its arithmetic past its bounds.
pub fn invariant(amp: u64, balances: [u64; 2]) -> Option<Invariant> {
    let sum = balances[0].checked_add(balances[1])?;
    if sum == 0 {
        return Some(Invariant { d: 0, turns: 0 });
    }
    let ann = amp.checked_mul(N)?;
    let times = [balances[0].checked_mul(N)?, balances[1].checked_mul(N)?];
    let precision = wide(AMP_PRECISION);
    let leverage = mul_div(wide(ann), wide(sum), precision, false)?;
    let less_one = wide(ann.checked_sub(AMP_PRECISION)?);
    let mut d = wide(sum);
    for turn in 1..=TURNS {
        let mut p = d;
        for t in times {
            p = mul_div(p, d, wide(t), false)?;
        }
        let before = d;
        let numerator = add(leverage, mul(p, wide(N))?)?;
        let denominator = add(
            mul_div(less_one, d, precision, false)?,
            mul(wide(N + 1), p)?,
        )?;
        d = mul_div(numerator, d, denominator, false)?;
        let (now, before) = (word(d)?, word(before)?);
        if settled(now, before, INVARIANT_SETTLED) {
            return Some(Invariant {
                d: now,
                turns: turn,
            });
        }
    }
    None
}

/// **The balance of the token at `at` that keeps `d` with the others at
/// `balances`** (`get_token_balance_given_invariant_n_all_other_balances`):
/// `P` the product of every balance times two over `d` (that one's
/// included), `c = ⌈d² · 1000 / (2amp · P)⌉ · balances[at]`, `b = ⌊d ·
/// 1000 / 2amp⌋ + S − balances[at]`, and from `⌈(d² + c) / (d + b)⌉`, `y
/// ← ⌈(y² + c) / (2y + b − d)⌉` until it moves by one at most. With the
/// turns. `None` where the program fails.
pub fn balance(amp: u64, balances: [u64; 2], d: u64, at: usize) -> Option<(u64, u16)> {
    let own = *balances.get(at)?;
    let ann = wide(amp.checked_mul(N)?);
    let dd = wide(d);
    let mut sum = balances[0];
    let mut p = wide(balances[0].checked_mul(N)?);
    p = mul_div(p, wide(balances[1].checked_mul(N)?), dd, false)?;
    sum = sum.checked_add(balances[1])?;
    let sum = wide(sum.saturating_sub(own));
    let precision = wide(AMP_PRECISION);
    let d2 = mul(dd, dd)?;
    let c = mul(mul_div(d2, precision, mul(ann, p)?, true)?, wide(own))?;
    let b = add(mul_div(dd, precision, ann, false)?, sum)?;
    let mut y = div_up(add(d2, c)?, add(dd, b)?)?;
    for turn in 1..=TURNS {
        let before = y;
        let twice = mul(y, wide(2))?;
        let denominator = add(twice, b)?.checked_sub(&dd)?;
        y = div_up(add(mul(y, y)?, c)?, denominator)?;
        let (now, before) = (word(y)?, word(before)?);
        if settled(now, before, BALANCE_SETTLED) {
            return Some((now, turn));
        }
    }
    None
}

/// An amount of `token` in the pool's nine decimals (`calc_wrapped_amount`).
pub fn wrap(amount: u64, token: &Token) -> Option<u64> {
    if token.factor == 1 {
        Some(amount)
    } else if token.up {
        amount.checked_mul(token.factor)
    } else {
        amount.checked_div(token.factor)
    }
}

/// An amount in the pool's nine decimals, in `token`'s own
/// (`calc_unwrapped_amount`).
pub fn unwrap(amount: u64, token: &Token) -> Option<u64> {
    if token.factor == 1 {
        Some(amount)
    } else if token.up {
        amount.checked_div(token.factor)
    } else {
        amount.checked_mul(token.factor)
    }
}

/// `⌊a · b / ONE⌋`, the program's `mul_down`.
fn mul_down(a: u64, b: u64) -> Option<u64> {
    u64::try_from(u128::from(a).checked_mul(u128::from(b))? / u128::from(ONE)).ok()
}

/// **A swap, priced whole.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swapped {
    /// What reaches the trader.
    pub out: u64,
    /// The swap fee, of the output.
    pub fee: u64,
    /// The turns of Newton's method the invariant's loop took, and the
    /// new balance's.
    pub d_turns: u16,
    pub y_turns: u16,
}

/// **The sides of a swap**: the pool's two tokens, which one goes in, and
/// the balances the program prices on.
#[derive(Debug, Clone, Copy)]
pub struct Sides<'a> {
    pub tokens: [&'a Token; 2],
    /// The place of the input in the pool's list.
    pub input: usize,
}

impl Sides<'_> {
    pub fn balances(&self) -> [u64; 2] {
        [self.tokens[0].balance, self.tokens[1].balance]
    }

    fn output(&self) -> usize {
        1 - self.input
    }
}

/// **What `amount` in pays** (`get_swap_result`), on the invariant `d`
/// of the balances: the input scaled to nine decimals is added to its
/// balance, the output's fall is its balance less its new one less one,
/// the trader gets `⌊fall · (ONE − fee) / ONE⌋` of it scaled back, and the
/// fee is the rest, scaled back. `None` where the program fails.
pub fn exact_in(
    amp: u64,
    amount: u64,
    sides: &Sides<'_>,
    d: &Invariant,
    fee: u64,
) -> Option<Swapped> {
    let (i, o) = (sides.input, sides.output());
    let wrapped = wrap(amount, sides.tokens[i])?;
    let mut balances = sides.balances();
    let own = balances[o];
    balances[i] = balances[i].checked_add(wrapped)?;
    let (y, turns) = balance(amp, balances, d.d, o)?;
    let fall = own.checked_sub(y)?.checked_sub(1)?;
    let paid = mul_down(fall, ONE.saturating_sub(fee))?;
    let kept = fall.checked_sub(paid)?;
    Some(Swapped {
        out: unwrap(paid, sides.tokens[o])?,
        fee: unwrap(kept, sides.tokens[o])?,
        d_turns: d.turns,
        y_turns: turns,
    })
}

/// **The curve's slope where it stands**, in the pool's nine decimals,
/// as a fraction over 2⁶⁴ rounded up: of the output's balance `y` an
/// atom of the input's `x` takes `(q + y) / (q + x)` as an amount goes
/// to nothing, `q = 4 · ann · (x · y)² / d³` with `ann = 2amp / 1000`.
/// `q` in 64 fractional bits, rounded up in the numerator and down in
/// the denominator, so that the fraction is never under the slope.
fn slope_q64(amp: u64, x: u64, y: u64, d: u64) -> Option<U256> {
    if d == 0 {
        return None;
    }
    let ann4 = u128::from(amp).checked_mul(8)?;
    let t = u128::from(x).checked_mul(u128::from(y))?;
    let t2 = U256::mul(t, t);
    let (dd, d_thousand) = (
        wide(d),
        U256::from(u128::from(d) * u128::from(AMP_PRECISION)),
    );
    let q = |up: bool| -> Option<U256> {
        let a = t2.div_round(&dd, up)?.scale(ann4)?;
        let b = a.div_round(&dd, up)?.checked_shl64()?;
        b.div_round(&d_thousand, up)
    };
    let numerator = q(true)?.checked_add(&wide(y).checked_shl64()?)?;
    let denominator = q(false)?.checked_add(&wide(x).checked_shl64()?)?;
    numerator.checked_shl64()?.div_round(&denominator, true)
}

/// **What `amount` is worth at the pool's price before a swap moves it**
/// ([`dad_venue::Pool::at_spot`]): exact-in, `⌈amount · w_in · slope ·
/// (ONE − fee) / (ONE · w_out)⌉` of the output, `w` a token's scale to nine
/// decimals; exact-out, `⌊amount · ONE · w_out / ((ONE − fee) · slope ·
/// w_in)⌋` of the input, [`u64::MAX`] past a u64. The program rounds the
/// fee's complement and every scaling down, so no swap is paid over the
/// answer but for the invariant's own settling
/// ([`dad_venue::Pool::small_trade_bound`]). `None` where there is no
/// rate: a balance of zero, a fee of the whole, or arithmetic past its
/// bounds.
pub fn at_spot(
    amp: u64,
    amount: u64,
    sides: &Sides<'_>,
    d: u64,
    fee: u64,
    exact_in: bool,
) -> Option<u64> {
    let (i, o) = (sides.input, sides.output());
    let balances = sides.balances();
    let (x, y) = (balances[i], balances[o]);
    if x == 0 || y == 0 || fee >= ONE {
        return None;
    }
    let left = u128::from(ONE - fee);
    let slope = slope_q64(amp, x, y, d)?;
    let (tin, tout) = (sides.tokens[i], sides.tokens[o]);
    // The rate in the tokens' own atoms: `w_in / w_out`, as a multiplier
    // and a divisor.
    let factor = |t: &Token| u128::from(t.factor);
    let times = (if tin.up { factor(tin) } else { 1 }) * (if tout.up { 1 } else { factor(tout) });
    let over = (if tin.up { 1 } else { factor(tin) }) * (if tout.up { factor(tout) } else { 1 });
    let amount = u128::from(amount);
    let saturate = |v: U256| -> u64 {
        v.try_u128()
            .and_then(|v| u64::try_from(v).ok())
            .unwrap_or(u64::MAX)
    };
    if exact_in {
        // ⌈amount · times · left · slope / (over · ONE · 2⁶⁴)⌉
        let Some(top) = amount
            .checked_mul(times)
            .and_then(|a| a.checked_mul(left))
            .and_then(|a| slope.scale(a))
        else {
            return Some(u64::MAX);
        };
        let bottom = U256::from(over.checked_mul(u128::from(ONE))?).checked_shl64()?;
        Some(saturate(top.div_round(&bottom, true)?))
    } else {
        // ⌊amount · over · ONE · 2⁶⁴ / (times · left · slope)⌋
        let Some(top) = amount
            .checked_mul(over)
            .and_then(|a| a.checked_mul(u128::from(ONE)))
            .and_then(|a| U256::from(a).checked_shl64())
        else {
            return Some(u64::MAX);
        };
        let bottom = slope.scale(times.checked_mul(left)?)?;
        Some(saturate(top.div_round(&bottom, false)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_venue::Address;

    fn token(balance: u64) -> Token {
        Token {
            mint: Address::new_from_array([1; 32]),
            decimals: 6,
            up: true,
            factor: 1_000,
            balance,
        }
    }

    /// The ramp moves by whole minutes, either way, and holds at either
    /// end.
    #[test]
    fn the_amplification_ramps_by_the_minute() {
        let up = Amp {
            initial: 100_000,
            target: 200_000,
            start: 1_000,
            stop: 7_000,
        };
        assert_eq!(amp_at(&up, 1_000), Some(100_000));
        assert_eq!(amp_at(&up, 1_059), Some(100_000));
        assert_eq!(amp_at(&up, 1_060), Some(101_000));
        assert_eq!(amp_at(&up, 4_000), Some(150_000));
        assert_eq!(amp_at(&up, 7_000), Some(200_000));
        let down = Amp {
            initial: 200_000,
            target: 100_000,
            ..up
        };
        assert_eq!(amp_at(&down, 4_000), Some(150_000));
        assert_eq!(amp_at(&down, 0), Some(200_000));
    }

    /// The library's own test: an amplification of 5,000 on forty and
    /// sixty million in nine decimals.
    #[test]
    fn the_invariant_is_the_librarys() {
        let d = invariant(5_000_000, [40_000_000_000_000_000, 60_000_000_000_000_000]).unwrap();
        assert_eq!(d.d, 99_999_583_421_855_646);
    }

    /// A balanced pool pays about one for one less the fee.
    #[test]
    fn a_balanced_pool_pays_about_one_for_one() {
        let (a, b) = (token(1_000_000_000_000_000), token(1_000_000_000_000_000));
        let sides = Sides {
            tokens: [&a, &b],
            input: 0,
        };
        let d = invariant(100_000, sides.balances()).unwrap();
        let swapped = exact_in(100_000, 1_000_000, &sides, &d, 40_000).unwrap();
        assert!(
            swapped.out <= 1_000_000 && swapped.out > 999_000,
            "{swapped:?}"
        );
        let spot = at_spot(100_000, 1_000_000, &sides, d.d, 40_000, true).unwrap();
        assert!(spot >= swapped.out, "{spot} {swapped:?}");
    }
}
