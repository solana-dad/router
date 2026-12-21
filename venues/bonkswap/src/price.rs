//! **What a swap on a pool pays**: the program's arithmetic, on numbers.
//!
//! `a` in leaves `⌈k / (R_in + a)⌉` of the output in the pool and releases
//! the rest of its reserve. Four fees are taken of what is released, each
//! rounded up; the referrer's reaches the trader, who is its own referrer
//! in the legs of this crate. What stays of the other three is in the
//! vaults beside the reserves.

use dad_num::rate::at_ratio;
use dad_num::{sqrt_floor, U256};

use crate::accounts::Fees;

/// The parts a fee and a price are written in.
pub const WHOLE: u128 = 1_000_000_000_000;

/// **A pool as a swap finds it**, by the side that goes in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sides {
    pub reserve_in: u64,
    pub reserve_out: u64,
    /// The product of the two.
    pub k: u128,
    /// `true` where the pool's first mint goes in: a price is of its
    /// second an atom of its first.
    pub x_in: bool,
}

/// What a swap pays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swapped {
    /// What leaves the pool's reserve.
    pub released: u64,
    /// The three fees the program keeps of it.
    pub fee: u64,
    /// What reaches the trader, its own referral's share in it.
    pub pays: u64,
}

/// What the three fees the program keeps leave of a swap, in parts of
/// [`WHOLE`]. `None` where the four take all of it or more: the program
/// refuses every swap of the pool.
pub fn kept(fees: &Fees) -> Option<u128> {
    let taken = fees
        .lp
        .checked_add(fees.buyback)?
        .checked_add(fees.project)?;
    let all = taken.checked_add(fees.referral)?;
    (all < WHOLE).then(|| WHOLE - taken)
}

/// `rate` of `released`, rounded up.
fn part(released: u64, rate: u128) -> Option<u128> {
    Some(u128::from(released).checked_mul(rate)?.div_ceil(WHOLE))
}

/// What reaches the trader of `released`, and the fees kept of it. `None`
/// where the four fees, each rounded up, are more than all of it.
fn paid(released: u64, fees: &Fees) -> Option<(u64, u64)> {
    let taken = part(released, fees.lp)?
        .checked_add(part(released, fees.buyback)?)?
        .checked_add(part(released, fees.project)?)?;
    let all = taken.checked_add(part(released, fees.referral)?)?;
    let released = u128::from(released);
    if all > released {
        return None;
    }
    Some((
        u64::try_from(released - taken).ok()?,
        u64::try_from(taken).ok()?,
    ))
}

/// **`amount` in**. `None` where the program fails: a reserve past a u64,
/// less than one whole atom of the output left, or fees past the release.
pub fn swap(amount: u64, sides: &Sides, fees: &Fees) -> Option<Swapped> {
    let after = u128::from(sides.reserve_in.checked_add(amount)?);
    if after == 0 || sides.k < after {
        return None;
    }
    let stays = u64::try_from(sides.k.div_ceil(after)).ok()?;
    let released = sides.reserve_out.checked_sub(stays)?;
    let (pays, fee) = paid(released, fees)?;
    Some(Swapped {
        released,
        fee,
        pays,
    })
}

/// **`amount` at the pool's price before a swap moves it**, the fees kept
/// taken at their fractions: the rate `R_out · kept / (R_in · WHOLE)`.
///
/// - `exact_in`: what `amount` of the input is worth, `⌈amount · rate⌉`;
/// - otherwise: what `amount` of the output costs, `⌊amount / rate⌋`.
///
/// [`u64::MAX`] past a u64; `None` for a pool of no reserves.
pub fn at_spot(amount: u64, sides: &Sides, kept: u128, exact_in: bool) -> Option<u64> {
    if sides.reserve_in == 0 || sides.reserve_out == 0 {
        return None;
    }
    let amount = u128::from(amount);
    let (reserve_in, reserve_out) = (u128::from(sides.reserve_in), u128::from(sides.reserve_out));
    if exact_in {
        at_ratio(amount * reserve_out, kept, reserve_in, WHOLE, true)
    } else {
        at_ratio(amount * reserve_in, WHOLE, reserve_out, kept, false)
    }
}

/// The price the program writes for a pool of `x` and `y`.
fn price(x: u128, y: u128) -> Option<u128> {
    y.checked_mul(WHOLE)?.checked_div(x)
}

/// The price of a pool whose input's reserve is `after` on the product `k`.
fn price_at(after: u128, k: u128, x_in: bool) -> Option<u128> {
    if after == 0 {
        return None;
    }
    let stays = k.div_ceil(after);
    if x_in {
        price(after, stays)
    } else {
        price(stays, after)
    }
}

/// **The price limit of a minimum output**: the price a swap of `amount`
/// that pays exactly `minimum` leaves on the pool's product. The program
/// refuses a swap that leaves the pool's first mint cheaper than the limit
/// where it goes in, and dearer where it comes out.
///
/// Read from the pool as it stands, and never past the price the swap
/// leaves on it: a swap that pays the minimum here is let through. A
/// minimum this pool does not pay gives a limit it does not meet; a
/// minimum of zero, none.
pub fn limit(minimum: u64, amount: u64, sides: &Sides, fees: &Fees) -> u128 {
    let x_in = sides.x_in;
    let none = if x_in { 0 } else { u128::MAX };
    if minimum == 0 {
        return none;
    }
    found(minimum, amount, sides, fees).unwrap_or(if x_in { u128::MAX } else { 0 })
}

/// [`limit`], or `None` for a minimum the pool does not pay.
fn found(minimum: u64, amount: u64, sides: &Sides, fees: &Fees) -> Option<u128> {
    let now = swap(amount, sides, fees)?;
    if now.pays < minimum {
        return None;
    }
    let after = u128::from(sides.reserve_in) + u128::from(amount);
    let left = price_at(after, sides.k, sides.x_in)?;
    // The least release that pays the minimum: what the fractions say, and
    // the atoms their three roundings take over it.
    let mut released = u64::try_from((u128::from(minimum) * WHOLE).div_ceil(kept(fees)?)).ok()?;
    while released < now.released && paid(released, fees).is_none_or(|(pays, _)| pays < minimum) {
        released += 1;
    }
    if released >= now.released {
        return Some(left);
    }
    // `released = k · a / (z · (z − a))` for the input's reserve `z` after
    // the swap: `z = (a + √(a² + 4 · k · a / released)) / 2`.
    let amount = u128::from(amount);
    let (over, _) =
        U256::mul(sides.k, amount).div_rem(&U256::from_parts(0, u128::from(released)))?;
    let root = sqrt_floor(&U256::mul(amount, amount).checked_add(&over.scale(4)?)?)?;
    let there = price_at((amount + root) / 2, sides.k, sides.x_in);
    Some(if sides.x_in {
        there.map_or(left, |there| there.min(left))
    } else {
        there.map_or(left, |there| there.max(left))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FEES: Fees = Fees {
        lp: 2_500_000_000,
        buyback: 500_000_000,
        project: 0,
        referral: 0,
    };

    fn pool(x: u64, y: u64, x_in: bool) -> Sides {
        let (reserve_in, reserve_out) = if x_in { (x, y) } else { (y, x) };
        Sides {
            reserve_in,
            reserve_out,
            k: u128::from(x) * u128::from(y),
            x_in,
        }
    }

    /// 999,000 into 1,000 by 1,000 leaves one whole atom; one more leaves
    /// less, and the program fails.
    #[test]
    fn a_swap_leaves_a_whole_atom() {
        let free = Fees {
            lp: 0,
            buyback: 0,
            project: 0,
            referral: 0,
        };
        let sides = pool(1_000, 1_000, true);
        assert_eq!(swap(999_000, &sides, &free).unwrap().pays, 999);
        assert_eq!(swap(999_001, &sides, &free), None);
    }

    /// The referrer's share comes back; the other three do not.
    #[test]
    fn a_referral_is_paid_to_the_trader() {
        let fees = Fees {
            referral: 250_000_000,
            ..FEES
        };
        let sides = pool(1 << 40, 1 << 40, true);
        assert_eq!(
            swap(1 << 30, &sides, &fees).unwrap().pays,
            swap(1 << 30, &sides, &FEES).unwrap().pays
        );
        let all = Fees { lp: WHOLE, ..FEES };
        assert_eq!(kept(&all), None);
        assert_eq!(kept(&FEES), Some(WHOLE - 3_000_000_000));
    }

    /// **The limit stops the swap where trades have moved the pool to pay
    /// less than the minimum**, and not before: the pool walked along its
    /// product, either way in, at several slippages.
    #[test]
    fn a_limit_holds_the_minimum_along_the_product() {
        for x_in in [true, false] {
            for amount in [1_000_000u64, 1_000_000_000, 50_000_000_000] {
                for bps in [0u64, 10, 50, 300] {
                    let start = pool(3_000_000_000_000, 400_000_000_000, x_in);
                    let quoted = swap(amount, &start, &FEES).unwrap().pays;
                    let minimum = quoted - quoted * bps / 10_000;
                    let limit = limit(minimum, amount, &start, &FEES);
                    let (mut let_through, mut stopped) = (0, 0);
                    for step in 0..400u64 {
                        let moved = start.reserve_in + start.reserve_in / 20_000 * step;
                        let out = start.k.div_ceil(u128::from(moved)) as u64;
                        let there = Sides {
                            reserve_in: moved,
                            reserve_out: out,
                            k: u128::from(moved) * u128::from(out),
                            x_in,
                        };
                        let pays = swap(amount, &there, &FEES).unwrap().pays;
                        let after = u128::from(moved) + u128::from(amount);
                        let left = price_at(after, there.k, x_in).unwrap();
                        let runs = if x_in { left >= limit } else { left <= limit };
                        // A part in 10⁷ is what a unit of these prices is.
                        let slack = minimum / 5_000_000 + 1;
                        if runs {
                            assert!(pays + slack >= minimum, "{x_in} {amount} {bps} {step}");
                            let_through += 1;
                        } else {
                            assert!(pays <= minimum + slack, "{x_in} {amount} {bps} {step}");
                            stopped += 1;
                        }
                    }
                    assert!(let_through > 0 && stopped > 0);
                }
            }
        }
    }

    /// A minimum of zero limits nothing; one the pool does not pay is met
    /// by no price.
    #[test]
    fn the_ends_of_a_limit() {
        for x_in in [true, false] {
            let sides = pool(1 << 40, 1 << 38, x_in);
            let quoted = swap(1 << 20, &sides, &FEES).unwrap().pays;
            let (none, never) = if x_in { (0, u128::MAX) } else { (u128::MAX, 0) };
            assert_eq!(limit(0, 1 << 20, &sides, &FEES), none);
            assert_eq!(limit(quoted + 1, 1 << 20, &sides, &FEES), never);
        }
    }
}
