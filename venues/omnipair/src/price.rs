//! **What a swap on a pair pays**: the program's arithmetic, on numbers.
//!
//! A swap first adds to each reserve the interest its borrowers owe since
//! the pair's last update, to the slot. Its fee is then taken off the
//! input, rounded up, and what is left buys on the product of the two
//! reserves, rounded down. The output is paid from the pair's cash alone.

use dad_num::rate::at_ratio;

use crate::accounts::{RateModel, Token};

/// The parts a rate and a share lent are written in.
pub const WHOLE: u128 = 1_000_000_000;
/// The basis points of a whole.
const BPS: u128 = 10_000;
/// The milliseconds the program counts for a slot.
const SLOT_MS: u64 = 400;
/// The milliseconds of the year a rate is of.
const YEAR_MS: u128 = 31_536_000_000;
/// The natural logarithm of two, in parts of [`WHOLE`].
const LN_2: i128 = 693_147_180;

/// A side of a pair as a swap finds it: its reserve and its cash, with the
/// interest in them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Side {
    pub reserve: u64,
    pub cash: u64,
}

/// What a swap pays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swapped {
    /// The fee, of the input.
    pub fee: u64,
    pub pays: u64,
}

/// `e^-x` in parts of [`WHOLE`], as the program approximates it: five
/// terms of the series of a tenth of `x`, to the tenth power, inverted.
fn decay(x: u128) -> u128 {
    if x == 0 {
        return WHOLE;
    }
    let tenth = x / 10;
    let (mut term, mut sum) = (WHOLE, WHOLE);
    for i in 1..=5u128 {
        term = term.checked_mul(tenth).map_or(0, |t| t / (i * WHOLE));
        sum = sum.saturating_add(term);
    }
    let mut power = WHOLE;
    for _ in 0..10 {
        power = power.checked_mul(sum).map_or(u128::MAX, |p| p / WHOLE);
    }
    WHOLE * WHOLE / power
}

/// The natural logarithm of `x`, both in parts of [`WHOLE`], as the
/// program approximates it. `x` is at least one whole.
fn ln(x: u64) -> i128 {
    let (mut z, mut twos) = (i128::from(x), 0i128);
    let whole = WHOLE.cast_signed();
    while z >= whole * 2 {
        z /= 2;
        twos += 1;
    }
    let v = (z - whole) * whole / (z + whole);
    let squared = v * v / whole;
    let (mut power, mut series) = (v, v);
    for odd in [3, 5, 7, 9] {
        power = power * squared / whole;
        series += power / odd;
    }
    2 * series + twos * LN_2
}

/// The milliseconds a rate takes from `less` to `more`, or back, at the
/// model's speed.
fn time_between(less: u128, more: u128, speed: u128) -> u128 {
    let ratio = more.saturating_mul(WHOLE) / less.max(1);
    let time = ln(u64::try_from(ratio).unwrap_or(u64::MAX)) / speed.cast_signed();
    u128::try_from(time).unwrap_or(0)
}

/// **The time since a pair's last update**, and what it does to a rate:
/// one for both tokens of the pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Elapsed {
    ms: u128,
    decay: u128,
}

impl Elapsed {
    /// From the slot of the last update to `slot`. `None` where the pair
    /// is read as the slot's last swap left it, and nothing is added; and
    /// past every time a chain can count.
    pub fn between(last_update: u64, slot: u64, model: &RateModel) -> Option<Elapsed> {
        let ms = slot.checked_sub(last_update)?.checked_mul(SLOT_MS)?;
        if ms == 0 {
            return None;
        }
        let x = u128::from(model.speed) * u128::from(ms);
        Some(Elapsed {
            ms: u128::from(ms),
            decay: decay(x),
        })
    }
}

/// What a debt of one owes for `elapsed`, in parts of [`WHOLE`]: the
/// yearly rate over the time, as the model moves it from `rate` with the
/// share `lent` of the reserve.
fn owed(model: &RateModel, rate: u64, lent: u64, elapsed: &Elapsed) -> u128 {
    let (ms, speed) = (elapsed.ms, u128::from(model.speed));
    let (least, most) = (u128::from(model.least), u128::from(model.most));
    let from = u128::from(rate).max(least);
    // A rate that moved from `less` to `more`, or back, then stood at
    // `flat` for what was left of the time.
    let to_a_bound = |less: u128, more: u128, flat: u128| {
        let moved = (more - less).saturating_mul(WHOLE).div_ceil(speed);
        let rest = ms.saturating_sub(time_between(less, more, speed));
        moved.saturating_add(flat.saturating_mul(rest))
    };
    let over_time = if lent > model.grows_over {
        let to = from.saturating_mul(WHOLE) / elapsed.decay.max(1);
        if most == 0 || to <= most {
            to.saturating_sub(from).saturating_mul(WHOLE) / speed
        } else if from >= most {
            most.saturating_mul(ms)
        } else {
            to_a_bound(from, most, most)
        }
    } else if lent < model.falls_under {
        let to = from.saturating_mul(elapsed.decay) / WHOLE;
        if to >= least {
            from.saturating_sub(to).saturating_mul(WHOLE) / speed
        } else if from <= least {
            least.saturating_mul(ms)
        } else {
            to_a_bound(least, from, least)
        }
    } else {
        from.saturating_mul(ms)
    };
    over_time.div_ceil(YEAR_MS).min(u128::from(u64::MAX))
}

/// **A side with the interest its borrowers owe added**, to the end of
/// `elapsed`. The program's share is on top of the interest: it leaves the
/// cash, and is lent on where the cash does not cover it. `None` where the
/// program fails, on numbers past a u64.
pub fn accrued(
    token: &Token,
    model: &RateModel,
    interest_bps: u16,
    elapsed: Option<&Elapsed>,
) -> Option<Side> {
    let (reserve, cash, debt) = (token.reserve, token.cash, u128::from(token.debt));
    let Some(elapsed) = elapsed.filter(|_| debt != 0) else {
        return Some(Side { reserve, cash });
    };
    let lent = (debt * WHOLE).checked_div(u128::from(reserve)).unwrap_or(0);
    let lent = u64::try_from(lent).unwrap_or(u64::MAX);
    let interest = debt
        .checked_mul(owed(model, token.rate, lent, elapsed))?
        .div_ceil(WHOLE);
    let share = interest.checked_mul(u128::from(interest_bps))? / BPS;
    let (interest, share) = (u64::try_from(interest).ok()?, u64::try_from(share).ok()?);
    token.debt.checked_add(interest.checked_add(share)?)?;
    let covered = share.min(cash);
    Some(Side {
        reserve: reserve.saturating_add(interest.checked_add(share - covered)?),
        cash: cash - covered,
    })
}

/// **`amount` in**, on the two sides as the swap finds them. `None` where
/// the program fails: a fee over the input, a reserve past a u64, more
/// than the cash there is.
pub fn swap(amount: u64, side_in: &Side, side_out: &Side, fee_bps: u16) -> Option<Swapped> {
    let fee = (u128::from(amount) * u128::from(fee_bps)).div_ceil(BPS);
    let fee = u64::try_from(fee).ok()?;
    let buys = amount.checked_sub(fee)?;
    // The program's share of the fee stays out of the reserve; the module
    // refuses the last few atoms under a u64 as if it did not.
    side_in.reserve.checked_add(amount)?;
    let after = u128::from(side_in.reserve) + u128::from(buys);
    let pays = (u128::from(buys) * u128::from(side_out.reserve)).checked_div(after)?;
    let pays = u64::try_from(pays).ok()?;
    (pays <= side_out.cash).then_some(Swapped { fee, pays })
}

/// **`amount` at the pair's price before a swap moves it**, the fee taken
/// at its fraction: the rate `R_out · (10⁴ - fee) / (R_in · 10⁴)`.
///
/// - `exact_in`: what `amount` of the input is worth, `⌈amount · rate⌉`;
/// - otherwise: what `amount` of the output costs, `⌊amount / rate⌋`.
///
/// [`u64::MAX`] past a u64; `None` for a side with no reserve or a fee
/// that leaves nothing.
pub fn at_spot(
    amount: u64,
    side_in: &Side,
    side_out: &Side,
    fee_bps: u16,
    exact_in: bool,
) -> Option<u64> {
    let kept = BPS.checked_sub(u128::from(fee_bps)).filter(|k| *k != 0)?;
    if side_in.reserve == 0 || side_out.reserve == 0 {
        return None;
    }
    let amount = u128::from(amount);
    let (reserve_in, reserve_out) = (u128::from(side_in.reserve), u128::from(side_out.reserve));
    if exact_in {
        at_ratio(amount * reserve_out, kept, reserve_in, BPS, true)
    } else {
        at_ratio(amount * reserve_in, BPS, reserve_out, kept, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODEL: RateModel = RateModel {
        speed: 8,
        falls_under: 500_000_000,
        grows_over: 850_000_000,
        least: 10_000_000,
        most: 0,
    };

    fn token(reserve: u64, cash: u64, debt: u64, rate: u64) -> Token {
        Token {
            mint: Default::default(),
            reserve,
            cash,
            debt,
            rate,
            vault_bump: 0,
        }
    }

    #[test]
    fn a_day_doubles_or_halves_a_rate() {
        // Half a day short of ln 2 at a speed of 8 parts a millisecond.
        let day = Elapsed::between(0, 216_000, &MODEL).unwrap();
        assert!((499_000_000..502_000_000).contains(&day.decay));
        assert_eq!(decay(0), WHOLE);
        assert_eq!(decay(u128::from(u64::MAX)), 0);
    }

    #[test]
    fn the_same_slot_adds_nothing() {
        assert_eq!(Elapsed::between(7, 7, &MODEL), None);
        assert_eq!(Elapsed::between(7, 6, &MODEL), None);
        let token = token(1_000, 400, 600, 20_000_000);
        assert_eq!(
            accrued(&token, &MODEL, 1_500, None),
            Some(Side {
                reserve: 1_000,
                cash: 400
            })
        );
    }

    #[test]
    fn a_rate_between_the_bounds_stands() {
        let model = &MODEL;
        // A year of slots at two parts in a hundred, of 600,000 lent.
        let year = Elapsed::between(0, 78_840_000, model).unwrap();
        let token = token(1_000_000, 400_000, 600_000, 20_000_000);
        assert_eq!(
            accrued(&token, model, 1_500, Some(&year)),
            Some(Side {
                reserve: 1_012_000,
                cash: 398_200
            })
        );
    }

    #[test]
    fn a_share_the_cash_does_not_cover_is_lent_on() {
        let year = Elapsed::between(0, 78_840_000, &MODEL).unwrap();
        let token = token(1_000_000, 800, 600_000, 20_000_000);
        assert_eq!(
            accrued(&token, &MODEL, 1_500, Some(&year)),
            Some(Side {
                reserve: 1_013_000,
                cash: 0
            })
        );
    }

    #[test]
    fn a_swap_is_paid_from_the_cash() {
        let side = |reserve, cash| Side { reserve, cash };
        let (a, b) = (side(1_000_000, 0), side(1_000_000, 90_000));
        let paid = swap(98_000, &a, &b, 25).unwrap();
        assert_eq!((paid.fee, paid.pays), (245, 89_049));
        assert_eq!(swap(100_000, &a, &b, 25), None);
        assert_eq!(swap(1, &a, &b, 25).map(|s| s.pays), Some(0));
    }
}
