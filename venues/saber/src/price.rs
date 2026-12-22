//! **What a swap pays, on numbers**, as Saber's program works it out
//! (`stable-swap-math`): the amplification at the clock, the invariant `D`
//! of the two reserves by Newton's method, the output's new reserve from
//! the input's by Newton's method again, and the trade fee on what the
//! curve pays.
//!
//! The program computes in 192-bit integers that refuse to overflow: every
//! product here is held to 192 bits too, so that a pool the program cannot
//! price has no number here either.

use dad_num::U256;

use crate::accounts::{Amp, Fees};

/// The most turns of Newton's method each loop takes; the program stops
/// there and uses what it has.
pub const TURNS: u16 = 256;

/// **The amplification at `now`** (`compute_amp_factor`): `target` from
/// `stop` on; before, `initial` moved towards `target` by the share of the
/// ramp's time gone, rounded down. `None` where the program has none: a
/// clock before the ramp's start, or arithmetic that overflows.
pub fn amp_at(amp: &Amp, now: i64) -> Option<u64> {
    if now >= amp.stop {
        return Some(amp.target);
    }
    let range = u128::try_from(amp.stop.checked_sub(amp.start)?).ok()?;
    let delta = u128::try_from(now.checked_sub(amp.start)?).ok()?;
    let moved = |span: u64| -> Option<u64> {
        u64::try_from(u128::from(span).checked_mul(delta)?.checked_div(range)?).ok()
    };
    if amp.target >= amp.initial {
        amp.initial
            .checked_add(moved(amp.target.checked_sub(amp.initial)?)?)
    } else {
        amp.initial
            .checked_sub(moved(amp.initial.checked_sub(amp.target)?)?)
    }
}

/// `a · b / c` as the program's `mul_div_imbalanced`: in 64 bits where `a`
/// is at most 2⁴⁸ and `b` at most 2¹⁶, which refuses `2⁴⁸ · 2¹⁶`, else in
/// 128; `None` for a divisor of zero or past a u64.
pub fn mul_div(a: u64, b: u64, c: u64) -> Option<u64> {
    if a > 1 << 48 || b > 1 << 16 {
        u64::try_from(
            u128::from(a)
                .checked_mul(u128::from(b))?
                .checked_div(u128::from(c))?,
        )
        .ok()
    } else {
        a.checked_mul(b)?.checked_div(c)
    }
}

/// A 192-bit value, carried in 256.
fn fits(v: U256) -> Option<U256> {
    (v.bits() <= 192).then_some(v)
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

fn div(a: U256, b: U256) -> Option<U256> {
    Some(a.div_rem(&b)?.0)
}

fn wide(n: u64) -> U256 {
    U256::from(n)
}

/// Whether Newton's method has settled: the two values one apart at most.
fn settled(now: U256, before: U256) -> bool {
    let gap = if now > before {
        now.checked_sub(&before)
    } else {
        before.checked_sub(&now)
    };
    gap.is_some_and(|gap| gap <= U256::ONE)
}

/// **An invariant, and the turns it took to find.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Invariant {
    pub d: U256,
    pub turns: u16,
}

/// **The invariant `D` of reserves `source` and `destination` at
/// amplification `amp`** (`compute_d`): from their sum, `D_P = ⌊⌊D · D /
/// 2·source⌋ · D / 2·destination⌋` and `D ← ⌊(ann · S + 2 · D_P) · D /
/// ((ann − 1) · D + 3 · D_P)⌋` with `ann = 2 · amp`, until it moves by one
/// at most or [`TURNS`] turns. The order of the two reserves matters: the
/// program floors each division in that order. `None` where the program
/// fails: a reserve of zero beside one that is not, a reserve over half a
/// u64, an amplification of zero, or 192 bits overflowed.
pub fn invariant(amp: u64, source: u64, destination: u64) -> Option<Invariant> {
    let sum = source.checked_add(destination)?;
    if sum == 0 {
        return Some(Invariant {
            d: U256::ZERO,
            turns: 0,
        });
    }
    let ann = amp.checked_mul(2)?;
    let leverage = U256::from(u128::from(sum).checked_mul(u128::from(ann))?);
    let ann_less_one = wide(ann.checked_sub(1)?);
    let (source2, destination2) = (
        wide(source.checked_mul(2)?),
        wide(destination.checked_mul(2)?),
    );
    let mut d = wide(sum);
    let mut turns = 0;
    while turns < TURNS {
        turns += 1;
        let d_prod = div(mul(div(mul(d, d)?, source2)?, d)?, destination2)?;
        let before = d;
        let numerator = mul(d, add(mul(d_prod, wide(2))?, leverage)?)?;
        let denominator = add(mul(d, ann_less_one)?, mul(d_prod, wide(3))?)?;
        d = div(numerator, denominator)?;
        if settled(d, before) {
            break;
        }
    }
    Some(Invariant { d, turns })
}

/// **The other reserve where one is `x`**, on the invariant `d` at
/// amplification `amp` (`compute_y`): `c = ⌊⌊d · d / 2x⌋ · d / 2·ann⌋`,
/// `b = x + ⌊d / ann⌋`, then `y ← ⌊(y² + c) / (2y + b − d)⌋` from `d`,
/// until it moves by one at most or [`TURNS`] turns. With the turns.
/// `None` where the program fails, or past a u64.
pub fn other(amp: u64, x: u64, d: U256) -> Option<(u64, u16)> {
    let ann = amp.checked_mul(2)?;
    let c = div(
        mul(div(mul(d, d)?, wide(x.checked_mul(2)?))?, d)?,
        wide(ann.checked_mul(2)?),
    )?;
    let b = add(div(d, wide(ann))?, wide(x))?;
    let mut y = d;
    let mut turns = 0;
    while turns < TURNS {
        turns += 1;
        let before = y;
        let numerator = add(mul(y, y)?, c)?;
        let denominator = add(mul(y, wide(2))?, b)?.checked_sub(&d)?;
        y = div(numerator, denominator)?;
        if settled(y, before) {
            break;
        }
    }
    let (hi, lo) = y.parts();
    if hi != 0 {
        return None;
    }
    Some((u64::try_from(lo).ok()?, turns))
}

/// **A swap, priced whole** (`swap_to`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swapped {
    /// What reaches the trader.
    pub out: u64,
    /// The trade fee, of the output: kept by the pool but for the admin's
    /// share.
    pub fee: u64,
    /// The admin's share of the fee, sent out of the output vault.
    pub admin_fee: u64,
    /// The turns of Newton's method the invariant's loop took, and the
    /// new reserve's.
    pub d_turns: u16,
    pub y_turns: u16,
}

/// **What `amount` into a pool of `source` and `destination` pays**, on
/// the invariant `d` of the two in that order (see [`invariant`]): the
/// destination's fall is `destination − y − 1`, `y` the destination's
/// new reserve from the source's, and the trader gets that less the trade
/// fee, `⌊fall · n / d⌋`; the admin's share of the fee also leaves the
/// vault. `None` where the program fails.
pub fn exact_in(
    amp: u64,
    amount: u64,
    source: u64,
    destination: u64,
    d: &Invariant,
    fees: &Fees,
) -> Option<Swapped> {
    let (y, turns) = other(amp, source.checked_add(amount)?, d.d)?;
    let fall = destination.checked_sub(y)?.checked_sub(1)?;
    let fee = mul_div(fall, fees.trade_numerator, fees.trade_denominator)?;
    let admin_fee = mul_div(fee, fees.admin_numerator, fees.admin_denominator)?;
    let out = fall.checked_sub(fee)?;
    destination.checked_sub(out)?.checked_sub(admin_fee)?;
    Some(Swapped {
        out,
        fee,
        admin_fee,
        d_turns: d.turns,
        y_turns: turns,
    })
}

/// **The curve's slope where it stands**, as a fraction over 2⁶⁴ rounded
/// up: of the output's reserve `y` an atom of the input's `x` takes `(4 ·
/// ann · x² · y² + d³ · y) / (4 · ann · x² · y² + d³ · x)` as an amount
/// goes to nothing, `ann = 2 · amp`. Worked as `(q + y) / (q + x)` with `q
/// = 4 · ann · (x · y)² / d³`, which is under `ann · d / 4` on the curve:
/// `q` in 64 fractional bits, rounded up in the numerator and down in the
/// denominator, so that the fraction is never under the slope.
fn slope_q64(amp: u64, x: u64, y: u64, d: U256) -> Option<U256> {
    if d.is_zero() {
        return None;
    }
    let ann4 = u128::from(amp).checked_mul(8)?;
    let t = u128::from(x).checked_mul(u128::from(y))?;
    let t2 = U256::mul(t, t);
    let (d_hi, d_lo) = d.parts();
    if d_hi != 0 {
        return None;
    }
    // ⌈t² / d⌉ · 4ann, then over d twice more, the last in 64 fractional
    // bits; each division rounded the one way.
    let q = |up: bool| -> Option<U256> {
        let a = t2.div_round(&d, up)?.scale(ann4)?;
        let b = a.div_round(&d, up)?.checked_shl64()?;
        b.div_round(&U256::from(d_lo), up)
    };
    let numerator = q(true)?.checked_add(&U256::from(y).checked_shl64()?)?;
    let denominator = q(false)?.checked_add(&U256::from(x).checked_shl64()?)?;
    numerator.checked_shl64()?.div_round(&denominator, true)
}

/// **What `amount` is worth at the pool's price before a swap moves it**
/// ([`dad_venue::Pool::at_spot`]): exact-in, `⌈amount · slope · (d − n) /
/// d⌉` of the output; exact-out, `⌊amount · d / ((d − n) · slope)⌋` of the
/// input, [`u64::MAX`] past a u64. The fee is taken from the output and
/// rounded down by the program, so the trader keeps no more than the
/// fraction's ceiling: no swap is paid over the answer. `None` where there
/// is no rate: a reserve of zero, a fee of the whole or more, or
/// arithmetic past its bounds.
pub fn at_spot(
    amp: u64,
    amount: u64,
    x: u64,
    y: u64,
    d: U256,
    fees: &Fees,
    exact_in: bool,
) -> Option<u64> {
    if x == 0 || y == 0 {
        return None;
    }
    let (n, whole) = (
        u128::from(fees.trade_numerator),
        u128::from(fees.trade_denominator),
    );
    if whole == 0 || n >= whole {
        return None;
    }
    let left = whole - n;
    let slope = slope_q64(amp, x, y, d)?;
    let amount = u128::from(amount);
    let saturate = |v: U256| -> u64 {
        v.try_u128()
            .and_then(|v| u64::try_from(v).ok())
            .unwrap_or(u64::MAX)
    };
    if exact_in {
        // ⌈amount · left · slope / (whole · 2⁶⁴)⌉
        let Some(top) = slope.scale(amount * left) else {
            return Some(u64::MAX);
        };
        Some(saturate(
            top.div_round(&U256::from(whole).checked_shl64()?, true)?,
        ))
    } else {
        // ⌊amount · whole · 2⁶⁴ / (left · slope)⌋
        let Some(top) = U256::from(amount * whole).checked_shl64() else {
            return Some(u64::MAX);
        };
        let bottom = slope.scale(left)?;
        Some(saturate(top.div_round(&bottom, false)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FEES: Fees = Fees {
        admin_numerator: 0,
        admin_denominator: 10_000,
        trade_numerator: 4,
        trade_denominator: 10_000,
    };

    fn flat(amp: u64) -> Amp {
        Amp {
            initial: amp,
            target: amp,
            start: 0,
            stop: 0,
        }
    }

    /// The ramp moves linearly from its start to its stop, either way, and
    /// the program has no amplification before the start.
    #[test]
    fn the_amplification_ramps_on_the_clock() {
        let up = Amp {
            initial: 100,
            target: 200,
            start: 1_000,
            stop: 2_000,
        };
        assert_eq!(amp_at(&up, 1_000), Some(100));
        assert_eq!(amp_at(&up, 1_500), Some(150));
        assert_eq!(amp_at(&up, 1_999), Some(199));
        assert_eq!(amp_at(&up, 2_000), Some(200));
        assert_eq!(amp_at(&up, 999), None);
        let down = Amp {
            initial: 200,
            target: 100,
            ..up
        };
        assert_eq!(amp_at(&down, 1_250), Some(175));
        assert_eq!(amp_at(&flat(7), 1_700_000_000), Some(7));
        // A clock before a ramp of no length: the program divides by it.
        assert_eq!(amp_at(&flat(7), -1), None);
    }

    /// The 64-bit path refuses the one product it overflows, as the
    /// program's does; the 128-bit path answers past it.
    #[test]
    fn mul_div_takes_the_programs_two_paths() {
        assert_eq!(mul_div(1 << 48, 1 << 16, 1), None);
        assert_eq!(
            mul_div((1 << 48) + 1, 1 << 16, 1 << 16),
            Some((1 << 48) + 1)
        );
        assert_eq!(mul_div(10, 3, 4), Some(7));
        assert_eq!(mul_div(10, 3, 0), None);
        assert_eq!(mul_div(u64::MAX, 2, 1), None);
    }

    /// On a balanced pool the invariant is the sum, and a small swap pays
    /// about one for one less the fee and the atom the program keeps.
    #[test]
    fn a_balanced_pool_pays_about_one_for_one() {
        let d = invariant(100, 1_000_000_000, 1_000_000_000).unwrap();
        assert_eq!(d.d, U256::from(2_000_000_000u64));
        let swapped = exact_in(100, 1_000_000, 1_000_000_000, 1_000_000_000, &d, &FEES).unwrap();
        assert!(
            swapped.out < 1_000_000 && swapped.out > 999_000,
            "{swapped:?}"
        );
        assert_eq!(swapped.fee, (swapped.out + swapped.fee) * 4 / 10_000);
    }

    /// What the program cannot work out has no number: an empty side
    /// beside a full one, a reserve over half a u64, an amplification of
    /// zero.
    #[test]
    fn what_the_program_fails_has_no_number() {
        assert_eq!(invariant(100, 0, 1_000), None);
        assert_eq!(invariant(100, u64::MAX / 2 + 1, 1), None);
        assert_eq!(invariant(0, 1_000, 1_000), None);
        assert_eq!(invariant(100, 0, 0).map(|d| d.d), Some(U256::ZERO));
    }

    /// The spot answer is never under a small swap, both ways, at
    /// balances near and far from even.
    #[test]
    fn the_spot_answer_is_never_under_a_small_swap() {
        for (x, y) in [
            (1_000_000_000u64, 1_000_000_000u64),
            (5_000_000_000, 1_000_000_000),
            (1_000_000_000, 5_000_000_000),
            (992_300_015_967_496, 670_841),
        ] {
            for amp in [1u64, 50, 5_000] {
                let d = invariant(amp, x, y).unwrap();
                for amount in [1u64, 10, 1_000, 100_000] {
                    let spot = at_spot(amp, amount, x, y, d.d, &FEES, true).unwrap();
                    if let Some(swapped) = exact_in(amp, amount, x, y, &d, &FEES) {
                        assert!(swapped.out <= spot, "{x} {y} {amp} {amount}");
                    }
                }
            }
        }
    }
}
