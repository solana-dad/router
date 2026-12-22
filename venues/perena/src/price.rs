//! **The curve of a coin against the pool's unit of account, and a swap
//! through two of them.**
//!
//! A coin's reserve `x` and the unit's `y` beside it keep, with `L` the
//! coin's liquidity and `A`, `a`, `b` its curve's numbers in millionths,
//!
//! ```text
//! x/L + y/L - A/(x/L + a) - A/(y/L + b)  =  2 - A/(1 + a) - A/(1 + b)
//! ```
//!
//! (Perena's page on the design of its AMM). A swap adds its input to the
//! first coin's reserve and finds the least whole `y` that keeps the curve;
//! what `y` gave goes to the second coin's, and the least whole `x` there is
//! what stays: the rest is paid. The program works each out in floating
//! point and holds it to the curve in integers, so what it settles on is
//! the curve's own answer, rounded up; here it is the same, held to the
//! curve exactly in 256 bits.

use dad_num::{mul_div_ceil, mul_div_floor, U256};

use crate::accounts::Coin;

/// The scale of a curve's numbers: millionths.
const SCALE: u64 = 1_000_000;

/// The least units of account an exact output is taken to cost: the
/// program settles on no less.
const LEAST_UNITS: u64 = 2;

/// Which reserve of a coin is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Known {
    Coin,
    Unit,
}

/// **A coin's curve**, its parts that no swap moves worked out once. With
/// `X = SCALE x + a L` and `Y = SCALE y + b L`, the curve is
///
/// ```text
/// X Y ((x + y) kd - kn L)  =  A L^2 kd (X + Y)
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Curve {
    liquidity: u64,
    amp: u64,
    a: u64,
    b: u64,
    /// `a L` and `b L`.
    a_l: u128,
    b_l: u128,
    /// The right side of the equation of the module's page is `kn / kd`.
    kd: u128,
    kn_l: u128,
    amp_l2_kd: U256,
}

impl Curve {
    /// The curve of `coin`. `None` where its numbers are none the module's
    /// arithmetic holds, which no pool's are.
    pub fn of(coin: &Coin) -> Option<Curve> {
        let (l, amp) = (u128::from(coin.liquidity), u128::from(coin.amp));
        let (a, b) = (u128::from(coin.a), u128::from(coin.b));
        if l == 0 {
            return None;
        }
        let (a_1, b_1) = (a + u128::from(SCALE), b + u128::from(SCALE));
        let kd = a_1.checked_mul(b_1)?;
        let kn = kd
            .checked_mul(2)?
            .checked_sub(amp.checked_mul(a_1.checked_add(b_1)?)?)?;
        Some(Curve {
            liquidity: coin.liquidity,
            amp: coin.amp,
            a: coin.a,
            b: coin.b,
            a_l: a.checked_mul(l)?,
            b_l: b.checked_mul(l)?,
            kd,
            kn_l: kn.checked_mul(l)?,
            amp_l2_kd: U256::mul(amp.checked_mul(l)?, l).scale(kd)?,
        })
    }

    /// **Whether the reserves `known` and `other`, less `less` of the
    /// other, keep the curve** or more than it. `None` past 256 bits.
    fn keeps(&self, side: Known, known: u64, other: u64, less: u64) -> Option<bool> {
        let (at, of) = match side {
            Known::Coin => (self.a_l, self.b_l),
            Known::Unit => (self.b_l, self.a_l),
        };
        let scaled = |n: u64| u128::from(n) * u128::from(SCALE);
        let known_side = scaled(known).checked_add(at)?;
        let Some(other_side) = scaled(other)
            .checked_add(of)?
            .checked_sub(scaled(less))
            .filter(|side| *side != 0)
        else {
            return Some(false);
        };
        let sum = (u128::from(known) + u128::from(other)).checked_sub(u128::from(less));
        let Some(over) = sum
            .and_then(|sum| sum.checked_mul(self.kd))?
            .checked_sub(self.kn_l)
        else {
            return Some(false);
        };
        let left = U256::mul(known_side, other_side).scale(over)?;
        let right = self.amp_l2_kd.scale(known_side.checked_add(other_side)?)?;
        Some(left >= right)
    }

    /// **The least whole reserve that keeps the curve beside `known`**.
    /// `None` where the curve asks for one atom less than nothing at
    /// least: the program has not the liquidity.
    ///
    /// The curve is a quadratic in the reserve asked for: its root in
    /// floating point is within an atom of the answer, and the curve
    /// itself, in integers, says which atom.
    fn other(&self, side: Known, known: u64) -> Option<u64> {
        let scale = SCALE as f64;
        let l = self.liquidity as f64;
        let amp = self.amp as f64 / scale;
        let (at, of) = match side {
            Known::Coin => (self.a as f64 / scale, self.b as f64 / scale),
            Known::Unit => (self.b as f64 / scale, self.a as f64 / scale),
        };
        let u = known as f64 / l;
        let k = 2.0 - amp / (1.0 + at) - amp / (1.0 + of);
        let c = k - u + amp / (u + at);
        let p = of - c;
        let root = (((p * p + 4.0 * (of * c + amp)).sqrt() - p) / 2.0) * l;
        // A cast stops at the ends of a `u64`, and is nothing for no number.
        let mut other = root.ceil() as u64;
        // The root is within an atom for every reserve a pool can hold; the
        // curve's own word is what is returned.
        for _ in 0..64 {
            if !self.keeps(side, known, other, 0)? {
                other = other.checked_add(1)?;
            } else if self.keeps(side, known, other, 1)? {
                other = other.checked_sub(1)?;
            } else {
                return Some(other);
            }
        }
        None
    }

    /// The least of the unit that stays beside `x` of the coin.
    pub fn unit(&self, x: u64) -> Option<u64> {
        self.other(Known::Coin, x)
    }

    /// The least of the coin that stays beside `y` of the unit.
    pub fn coin(&self, y: u64) -> Option<u64> {
        self.other(Known::Unit, y)
    }
}

/// **A coin of a pool as a swap takes it**: its reserves, its curve, and
/// how far each reserve stands over the curve, which the next swap that
/// takes from it is paid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Priced {
    pub x: u64,
    pub y: u64,
    pub curve: Curve,
    over_x: u64,
    over_y: u64,
}

impl Priced {
    /// `None` where the module's arithmetic does not hold the curve.
    pub fn of(coin: &Coin) -> Option<Priced> {
        let curve = Curve::of(coin)?;
        let over = |held: u64, least: Option<u64>| held.saturating_sub(least.unwrap_or(held)) + 1;
        Some(Priced {
            x: coin.x,
            y: coin.y,
            curve,
            over_x: over(coin.x, curve.coin(coin.y)),
            over_y: over(coin.y, curve.unit(coin.x)),
        })
    }

    /// **The units an atom of the coin is worth here**, over the part both
    /// ways share, times 2^64: `1 + A SCALE L^2 / X^2`, and the same of the
    /// unit. `(coin, unit)`, rounded as `up` says.
    fn slopes(&self, up: bool) -> Option<(u128, u128)> {
        let l = u128::from(self.curve.liquidity);
        let top = U256::mul(
            (u128::from(self.curve.amp) * u128::from(SCALE)).checked_mul(l)?,
            l,
        )
        .checked_shl64()?;
        let slope = |held: u64, at: u128| {
            let side = (u128::from(held) * u128::from(SCALE)).checked_add(at)?;
            top.div_round(&U256::mul(side, side), up)?
                .try_u128()?
                .checked_add(1 << 64)
        };
        Some((
            slope(self.x, self.curve.a_l)?,
            slope(self.y, self.curve.b_l)?,
        ))
    }
}

/// What a swap takes and pays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swapped {
    /// What leaves the trader, the fee in it.
    pub input: u64,
    pub fee: u64,
    pub out: u64,
}

/// **An exact input of `amount`**: the fee comes off it, rounded for the
/// pool; the rest crosses both curves. `None` where a reserve does not
/// hold what the curve asks of it.
pub fn exact_in(from: &Priced, to: &Priced, kept: (u32, u32), amount: u64) -> Option<Swapped> {
    let net = mul_div_floor(u128::from(amount), kept.0.into(), kept.1.into())?;
    let net = u64::try_from(net).ok()?;
    let y = from.curve.unit(from.x.checked_add(net)?)?;
    let units = from.y.checked_sub(y)?;
    let x = to.curve.coin(to.y.checked_add(units)?)?;
    Some(Swapped {
        input: amount,
        fee: amount.checked_sub(net)?,
        out: to.x.checked_sub(x)?,
    })
}

/// **An exact output of `out`**: both curves crossed back, then the fee
/// put on, rounded for the pool.
pub fn exact_out(from: &Priced, to: &Priced, kept: (u32, u32), out: u64) -> Option<Swapped> {
    let y = to.curve.unit(to.x.checked_sub(out)?)?;
    let units = y.saturating_sub(to.y).max(LEAST_UNITS);
    // The reserve the units go to counts them in a `u64`.
    to.y.checked_add(units)?;
    let x = from.curve.coin(from.y.checked_sub(units)?)?;
    let net = x.checked_sub(from.x)?;
    let input = mul_div_ceil(u128::from(net), kept.1.into(), kept.0.into())?;
    let input = u64::try_from(input).ok()?;
    Some(Swapped {
        input,
        fee: input.checked_sub(net)?,
        out,
    })
}

/// **The rate of a swap that moves nothing**, of the input less its fee,
/// times 2^64, rounded up.
fn rate(from: &Priced, to: &Priced) -> Option<u128> {
    let (from_coin, _) = from.slopes(true)?;
    let (_, from_unit) = from.slopes(false)?;
    let (_, to_unit) = to.slopes(true)?;
    let (to_coin, _) = to.slopes(false)?;
    mul_div_ceil(
        mul_div_ceil(from_coin, to_unit, from_unit)?,
        1 << 64,
        to_coin,
    )
}

/// **What `amount` is worth at the pool's price**: of the input, what it
/// pays, rounded up; of the output (`given` false), what it costs, rounded
/// down. [`u64::MAX`] is that much at least.
pub fn at_spot(
    from: &Priced,
    to: &Priced,
    kept: (u32, u32),
    amount: u64,
    given: bool,
) -> Option<u64> {
    let rate = rate(from, to)?;
    let (num, den) = (u128::from(kept.0), u128::from(kept.1));
    let amount = u128::from(amount);
    let worth = if given {
        U256::mul(amount * num, rate).div_round(&U256::mul(den, 1 << 64), true)?
    } else {
        U256::mul(amount * den, 1 << 64).div_round(&U256::mul(num, rate), false)?
    };
    let most = u128::from(u64::MAX);
    // At most `u64::MAX`: it fits.
    Some(worth.try_u128().unwrap_or(most).min(most) as u64)
}

/// **The most a swap beats [`at_spot`] by**: a reserve is kept in whole
/// atoms, rounded up, so it stands up to an atom and what earlier swaps
/// left over its curve, and the swap that moves it keeps that. In the
/// output's atoms for an exact input, in the input's for an exact output.
pub fn beats_spot_by(from: &Priced, to: &Priced, kept: (u32, u32), given: bool) -> u64 {
    // Units over the curve, in the coin beside them.
    let in_coin = |coin: &Priced, units: u64| {
        let (_, unit) = coin.slopes(true)?;
        let (coin, _) = coin.slopes(false)?;
        mul_div_ceil(u128::from(units), unit, coin)
    };
    let bound = || {
        if given {
            return in_coin(to, from.over_y)?.checked_add(to.over_x.into());
        }
        let net = in_coin(from, to.over_y)?.checked_add(from.over_x.into())?;
        mul_div_ceil(net, kept.1.into(), kept.0.into())
    };
    bound().map_or(0, |bound| u64::try_from(bound).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_venue::Address;

    /// A coin of a pool on mainnet, as its account said it.
    fn coin(x: u64, y: u64, liquidity: u64, amp: u64, offset: u64) -> Coin {
        Coin {
            x,
            y,
            amp,
            a: offset,
            b: offset,
            liquidity,
            mint: Address::default(),
            vault: Address::default(),
            rate: (1, 1),
            decimals: 6,
        }
    }

    /// The pool of USDC, USDT and PYUSD: its first two coins.
    fn seed() -> [Priced; 2] {
        [
            coin(
                114_585_830_559,
                128_640_564_279,
                121_612_682_812,
                10_000,
                989_755,
            ),
            coin(
                105_987_617_407,
                83_191_158_047,
                94_587_642_187,
                10_000,
                989_755,
            ),
        ]
        .map(|coin| Priced::of(&coin).unwrap())
    }

    const SEED_KEPT: (u32, u32) = (999_901, 1_000_000);

    /// The amounts the program paid when it ran them, both ways.
    #[test]
    fn an_exact_input_pays_what_the_program_paid() {
        let [usdc, usdt] = seed();
        for (from, to, amount, out) in [
            (&usdc, &usdt, 1_000, 999),
            (&usdc, &usdt, 1_000_000, 1_000_809),
            (&usdc, &usdt, 1_000_000_000, 1_000_760_986),
            (&usdc, &usdt, 10_000_000_000, 10_003_294_099),
            (&usdt, &usdc, 1_000, 997),
            (&usdt, &usdc, 1_000_000, 998_993),
            (&usdt, &usdc, 1_000_000_000, 998_945_279),
            (&usdt, &usdc, 10_000_000_000, 9_985_059_999),
        ] {
            assert_eq!(
                exact_in(from, to, SEED_KEPT, amount).map(|swap| swap.out),
                Some(out),
                "{amount}"
            );
        }
        // The most each way holds, and an atom more.
        for (from, to, most) in [
            (&usdc, &usdt, 106_561_665_674),
            (&usdt, &usdc, 83_516_869_668),
        ] {
            assert!(exact_in(from, to, SEED_KEPT, most).is_some());
            assert!(exact_in(from, to, SEED_KEPT, most + 1).is_none());
        }
    }

    /// The program's own word on an exact output: two units at least, and
    /// the last atom of a reserve.
    #[test]
    fn an_exact_output_costs_what_the_program_took() {
        let [usdc, usdt] = seed();
        for (out, input) in [(1, 3), (2, 3), (3, 4), (8, 9)] {
            assert_eq!(
                exact_out(&usdc, &usdt, SEED_KEPT, out).map(|swap| swap.input),
                Some(input)
            );
        }
        for (from, to, most) in [
            (&usdc, &usdt, 105_987_617_407),
            (&usdt, &usdc, 82_996_089_253),
        ] {
            assert!(exact_out(from, to, SEED_KEPT, most).is_some());
            assert!(exact_out(from, to, SEED_KEPT, most + 1).is_none());
        }
    }

    /// A reserve is the least that keeps its curve: an atom less does not.
    #[test]
    fn a_reserve_is_the_least_that_keeps_its_curve() {
        let [usdc, _] = seed();
        let curve = usdc.curve;
        for x in [1, 999, 1_000_000, 114_585_830_559, 243_000_000_000] {
            let y = curve.unit(x).unwrap();
            assert_eq!(curve.keeps(Known::Coin, x, y, 0), Some(true));
            assert_eq!(curve.keeps(Known::Coin, x, y, 1), Some(false));
            // One curve both ways round.
            assert!(curve.coin(y).unwrap() <= x);
        }
        assert_eq!(curve.unit(u64::MAX / 2), None);
    }

    /// No swap beats the spot answer by more than the bound, both ways and
    /// in both modes.
    #[test]
    fn a_swap_stays_under_the_spot_answer_and_its_bound() {
        let [usdc, usdt] = seed();
        for (from, to) in [(&usdc, &usdt), (&usdt, &usdc)] {
            for amount in [1, 7, 1_000, 999_999, 1_000_000_000, 80_000_000_000] {
                let paid = exact_in(from, to, SEED_KEPT, amount).unwrap().out;
                let spot = at_spot(from, to, SEED_KEPT, amount, true).unwrap();
                let over = beats_spot_by(from, to, SEED_KEPT, true);
                assert!(paid <= spot + over, "{amount}: {paid} over {spot} + {over}");
                let took = exact_out(from, to, SEED_KEPT, amount).unwrap().input;
                let spot = at_spot(from, to, SEED_KEPT, amount, false).unwrap();
                let over = beats_spot_by(from, to, SEED_KEPT, false);
                assert!(
                    took + over >= spot,
                    "{amount}: {took} + {over} under {spot}"
                );
            }
        }
    }
}
