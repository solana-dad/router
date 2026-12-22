//! **What a swap pays, on numbers**, as stabble's weighted-swap program
//! works it out (the weighted math of `stabbleorg/amm-sdk`, Balancer's):
//! the output's fall `bO · (1 − (bI / (bI + aI))^(wI / wO))`, the power in
//! the binary fixed point of the `fixed` crate (`U34F30`) as the
//! `fixed-exp` library raises it, and the swap fee on what the curve pays.
//!
//! Every step is the program's, rounding and bounds included: its
//! multiply-divides of nine decimals in 128 bits held to a u64, and the
//! power's multiplications truncated to thirty fractional bits, so a pool
//! the program cannot price has no number here either.

use dad_num::U256;

use crate::accounts::Token;

/// The program's fixed point: one is a billion.
pub const ONE: u64 = 1_000_000_000;
const TWO: u64 = 2 * ONE;
const THREE: u64 = 3 * ONE;
const FOUR: u64 = 4 * ONE;
/// One in the power's binary fixed point: thirty fractional bits.
const BITS_ONE: u64 = 1 << FRAC;
const FRAC: u32 = 30;
/// The most of its balance a swap may put in: 30%.
pub const MAX_IN_RATIO: u64 = 300_000_000;

/// `a · b / c` rounded the one way, `None` past a u64 or for a `c` of
/// zero: the program's `checked_mul_div_down` and `_up`.
fn mul_div(a: u64, b: u64, c: u64, up: bool) -> Option<u64> {
    if c == 0 {
        return None;
    }
    let product = u128::from(a) * u128::from(b);
    let r = if up {
        product.checked_add(u128::from(c - 1))? / u128::from(c)
    } else {
        product / u128::from(c)
    };
    u64::try_from(r).ok()
}

fn mul_down(a: u64, b: u64) -> Option<u64> {
    mul_div(a, b, ONE, false)
}

fn mul_up(a: u64, b: u64) -> Option<u64> {
    mul_div(a, b, ONE, true)
}

fn div_down(a: u64, b: u64) -> Option<u64> {
    mul_div(a, ONE, b, false)
}

fn div_up(a: u64, b: u64) -> Option<u64> {
    mul_div(a, ONE, b, true)
}

/// **What raising a number cost**, in the operations whose rounding can
/// take the power under its exact value: the square roots and the
/// truncated multiplications. Zero where the power took no such step.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Steps {
    pub roots: u16,
    pub products: u16,
}

/// The fixed point's multiplication: the product's thirty fractional bits
/// truncated, `None` past a u64.
fn fmul(a: u64, b: u64, steps: &mut Steps) -> Option<u64> {
    steps.products = steps.products.saturating_add(1);
    u64::try_from((u128::from(a) * u128::from(b)) >> FRAC).ok()
}

/// **`fixed-exp`'s square root**: the largest root whose truncated square
/// is not over `x`. The library finds it bit by bit, from the power of two
/// under it; under one, where the square of a power of two is `x` itself,
/// it starts from the power below and ends an ulp short.
fn sqrt(x: u64, steps: &mut Steps) -> Option<u64> {
    if x == 0 || x == BITS_ONE {
        return Some(x);
    }
    steps.roots = steps.roots.saturating_add(1);
    // `⌊r² / 2³⁰⌋ ≤ x` is `r² < (x + 1) · 2³⁰`.
    let under = ((u128::from(x) + 1) << FRAC) - 1;
    let root = match u64::try_from(under) {
        Ok(under) => under.isqrt(),
        Err(_) => u64::try_from(under.isqrt()).ok()?,
    };
    if x < BITS_ONE {
        let power = 1u64 << root.checked_ilog2()?;
        if (u128::from(power) * u128::from(power)) >> FRAC == u128::from(x) {
            return Some(power - 1);
        }
    }
    Some(root)
}

/// `x` to a power under one: a root for each bit of `n` from the top, the
/// roots of the bits that are set multiplied together.
fn pow_fraction(mut x: u64, mut n: u64, steps: &mut Steps) -> Option<u64> {
    let top = 1u64 << (FRAC - 1);
    let mask = !(1u64 << FRAC);
    let mut acc: Option<u64> = None;
    while n != 0 {
        x = sqrt(x, steps)?;
        if n & top != 0 {
            acc = Some(match acc {
                Some(acc) => fmul(acc, x, steps)?,
                None => x,
            });
        }
        n = (n << 1) & mask;
    }
    acc
}

/// `x` to a whole power of at least one, by squaring.
fn pow_whole(mut x: u64, mut n: u64, steps: &mut Steps) -> Option<u64> {
    let mut acc = x;
    n -= 1;
    while n > 0 {
        if n & 1 == 1 {
            acc = fmul(acc, x, steps)?;
        }
        x = fmul(x, x, steps)?;
        n >>= 1;
    }
    Some(acc)
}

/// **`fixed-exp`'s `powf` on `U34F30`**, on the bits: the whole part of
/// the power by squaring, the fraction by roots.
pub fn powf(x: u64, n: u64, steps: &mut Steps) -> Option<u64> {
    if n == 0 {
        return Some(BITS_ONE);
    }
    if x == 0 {
        return Some(0);
    }
    let (whole, fraction) = (n >> FRAC, n & (BITS_ONE - 1));
    if whole == 0 {
        return pow_fraction(x, fraction, steps);
    }
    let whole = pow_whole(x, whole, steps)?;
    if fraction == 0 {
        return Some(whole);
    }
    let fraction = pow_fraction(x, fraction, steps)?;
    fmul(whole, fraction, steps)
}

/// **The program's `pow_up`**, in nine decimals: the powers of one to
/// four by multiplications rounded up; any other in the binary fixed
/// point, the base and the power taken there rounded up and the result
/// brought back rounded up.
pub fn pow_up(base: u64, exponent: u64, steps: &mut Steps) -> Option<u64> {
    match exponent {
        0 => Some(ONE),
        ONE => Some(base),
        TWO => mul_up(base, base),
        THREE => mul_up(mul_up(base, base)?, base),
        FOUR => {
            let square = mul_up(base, base)?;
            mul_up(square, square)
        }
        _ => {
            let base = mul_up(base, BITS_ONE)?;
            let exponent = mul_up(exponent, BITS_ONE)?;
            div_up(powf(base, exponent, steps)?, BITS_ONE)
        }
    }
}

/// The power a swap raises its base to: the input's weight over the
/// output's, in nine decimals rounded down.
pub fn exponent(weight_in: u64, weight_out: u64) -> Option<u64> {
    div_down(weight_in, weight_out)
}

/// **`calc_out_given_in`**: what the curve pays out of `balance_out` for
/// `amount_in` more of `balance_in`, before the fee, both in nine
/// decimals. `None` past 30% of the input's balance, as the program.
pub fn out_given_in(
    balance_in: u64,
    weight_in: u64,
    balance_out: u64,
    weight_out: u64,
    amount_in: u64,
    steps: &mut Steps,
) -> Option<u64> {
    if amount_in > mul_down(balance_in, MAX_IN_RATIO)? {
        return None;
    }
    let base = div_up(balance_in, balance_in.checked_add(amount_in)?)?;
    let exponent = exponent(weight_in, weight_out)?;
    let power = pow_up(base, exponent, steps)?;
    mul_down(balance_out, ONE.saturating_sub(power))
}

/// An amount in the token's atoms, scaled to the pool's nine decimals as
/// the program scales it (`calc_wrapped_amount`).
pub fn wrap(amount: u64, token: &Token) -> Option<u64> {
    if token.factor == 1 {
        Some(amount)
    } else if token.up {
        amount.checked_mul(token.factor)
    } else {
        amount.checked_div(token.factor)
    }
}

/// A balance in nine decimals, back in the token's atoms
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

/// The two tokens of a swap, the one that goes in first.
#[derive(Debug, Clone, Copy)]
pub struct Sides<'a> {
    pub input: &'a Token,
    pub output: &'a Token,
}

/// **What a swap pays**: the trader's output and the fee kept from it, in
/// the output's atoms, and what raising the power took.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swapped {
    pub out: u64,
    pub fee: u64,
    pub steps: Steps,
}

/// **The swap of `amount` atoms in** (`swap_v2`): scaled, priced on the
/// curve, the fee's complement taken off rounding down, scaled back.
/// `None` where the program fails: past 30% of the input's balance, a
/// balance past a u64, arithmetic past its bounds.
pub fn exact_in(amount: u64, sides: &Sides<'_>, fee: u64) -> Option<Swapped> {
    let (tin, tout) = (sides.input, sides.output);
    let wrapped = wrap(amount, tin)?;
    let mut steps = Steps::default();
    let fall = out_given_in(
        tin.balance,
        tin.weight,
        tout.balance,
        tout.weight,
        wrapped,
        &mut steps,
    )?;
    let paid = mul_down(fall, ONE.saturating_sub(fee))?;
    // The input's balance grows by what was wrapped: past a u64 the
    // program stops.
    tin.balance.checked_add(wrapped)?;
    Some(Swapped {
        out: unwrap(paid, tout)?,
        fee: unwrap(fall.saturating_sub(paid), tout)?,
        steps,
    })
}

/// **The products of a power raised in the binary fixed point**, whatever
/// its base: `None` for the powers of one to four, which are multiplied
/// out rounded up.
fn products(exponent: u64) -> Option<u32> {
    if matches!(exponent, 0 | ONE | TWO | THREE | FOUR) {
        return None;
    }
    let n = mul_up(exponent, BITS_ONE)?;
    let (whole, fraction) = (n >> FRAC, n & (BITS_ONE - 1));
    let squared = whole.saturating_sub(1);
    let by_squares = squared.count_ones() + (u64::BITS - squared.leading_zeros());
    let joined = u32::from(whole != 0 && fraction != 0);
    Some(by_squares + fraction.count_ones().saturating_sub(1) + joined)
}

/// **The most a swap's power can stand under its exact value**, in the
/// output's atoms. The powers of one to four are rounded up and take the
/// output under the curve. Any other is raised in thirty fractional bits,
/// from a base rounded up: a root is under its own by less than an ulp and
/// halves what its number was short, so a chain of roots is short of two
/// and a tenth at the most; a product adds what its two were short and an
/// ulp; and the exponent, rounded up, takes a quarter of one. Four ulps a
/// product and three more hold them all, each a share of the output's
/// balance.
pub fn power_bound(sides: &Sides<'_>) -> u64 {
    let output = sides.output;
    let Some(products) = exponent(sides.input.weight, output.weight).and_then(products) else {
        return 0;
    };
    let ulps = u128::from(products) * 4 + 3;
    let over = (u128::from(output.balance) * ulps).div_ceil(u128::from(BITS_ONE));
    let over = u64::try_from(over).unwrap_or(u64::MAX);
    if output.up {
        over.div_ceil(output.factor)
    } else {
        over.saturating_mul(output.factor)
    }
}

/// **What `amount` is worth at the pool's price before a swap moves it**
/// ([`dad_venue::Pool::at_spot`]): the curve's slope `bO · wI / (bI · wO)`
/// less the fee's share; exact-in, `⌈amount · s_in · bO · wI · (ONE −
/// fee) / (s_out · bI · wO · ONE)⌉` of the output, `s` a token's scale to
/// nine decimals; exact-out, the input that slope asks, rounded down,
/// [`u64::MAX`] past a u64. `None` where there is no rate: a balance of
/// zero, a fee of the whole, arithmetic past its bounds.
pub fn at_spot(amount: u64, sides: &Sides<'_>, fee: u64, exact_in: bool) -> Option<u64> {
    let (tin, tout) = (sides.input, sides.output);
    if tin.balance == 0 || tout.balance == 0 || fee >= ONE {
        return None;
    }
    let factor = |t: &Token| u128::from(t.factor);
    let times = (if tin.up { factor(tin) } else { 1 }) * (if tout.up { 1 } else { factor(tout) });
    let over = (if tin.up { 1 } else { factor(tin) }) * (if tout.up { factor(tout) } else { 1 });
    let left = u128::from(ONE - fee);
    let rate_top =
        U256::mul3(times, u128::from(tout.balance), u128::from(tin.weight))?.scale(left)?;
    let rate_bottom = U256::mul3(over, u128::from(tin.balance), u128::from(tout.weight))?
        .scale(u128::from(ONE))?;
    let saturate = |v: U256| -> u64 {
        v.try_u128()
            .and_then(|v| u64::try_from(v).ok())
            .unwrap_or(u64::MAX)
    };
    let (top, bottom) = if exact_in {
        (rate_top.scale(u128::from(amount)), rate_bottom)
    } else {
        (rate_bottom.scale(u128::from(amount)), rate_top)
    };
    let Some(top) = top else {
        return Some(u64::MAX);
    };
    Some(saturate(top.div_round(&bottom, exact_in)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_venue::Address;

    fn bits(v: f64) -> u64 {
        (v * BITS_ONE as f64) as u64
    }

    fn token(balance: u64, weight: u64) -> Token {
        Token {
            mint: Address::new_from_array([1; 32]),
            decimals: 6,
            up: true,
            factor: 1_000,
            balance,
            weight,
        }
    }

    /// The library's loop, bit by bit, as it is written there.
    fn sqrt_by_bits(x: u64) -> Option<u64> {
        if x == 0 || x == BITS_ONE {
            return Some(x);
        }
        let square = |v: u64| u64::try_from((u128::from(v) * u128::from(v)) >> FRAC).ok();
        let mut pow2 = BITS_ONE;
        let mut result;
        if x < BITS_ONE {
            while x <= square(pow2)? {
                pow2 >>= 1;
            }
            result = pow2;
        } else {
            while square(pow2)? <= x {
                pow2 <<= 1;
            }
            result = pow2 >> 1;
        }
        for _ in 0..u64::BITS {
            pow2 >>= 1;
            let next = result.checked_add(pow2)?;
            if square(next)? <= x {
                result = next;
            }
        }
        Some(result)
    }

    /// The root is the library's, to the bit: about every power of two and
    /// over a spread of the numbers a base can be.
    #[test]
    fn the_root_is_the_librarys() {
        let about = (0..40u32).flat_map(|k| {
            let power = 1u64 << k;
            [power.saturating_sub(1), power, power + 1]
        });
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        let spread = std::iter::repeat_with(|| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x % (2 * BITS_ONE)
        });
        for x in about.chain(spread.take(20_000)) {
            assert_eq!(sqrt(x, &mut Steps::default()), sqrt_by_bits(x), "{x}");
        }
    }

    /// The products counted from an exponent are those its power takes, and
    /// no power stands under the exact one by more than they are allowed.
    #[test]
    fn a_powers_products_and_shortfall_are_as_declared() {
        for weight in (50_000_000..=950_000_000u64).step_by(12_500_000) {
            let exponent = exponent(weight, ONE - weight).unwrap();
            for part in 1..=60u64 {
                // Bases a swap can have: 1 / 1.3 to one.
                let base = 769_230_770 + part * 3_800_000;
                let mut steps = Steps::default();
                let power = pow_up(base, exponent, &mut steps).unwrap();
                let Some(products) = products(exponent) else {
                    assert_eq!(steps, Steps::default());
                    continue;
                };
                assert_eq!(u32::from(steps.products), products, "{weight}");
                let exact = (base as f64 / 1e9).powf(weight as f64 / (ONE - weight) as f64);
                let short = (exact - power as f64 / 1e9) * BITS_ONE as f64;
                assert!(
                    short <= f64::from(products * 4 + 3),
                    "{weight} {base}: {short} ulps short of {products} products"
                );
            }
        }
    }

    /// The library's own example: four to the power of one and a half is
    /// eight, to the bit.
    #[test]
    fn four_to_one_and_a_half_is_eight() {
        let mut steps = Steps::default();
        assert_eq!(powf(bits(4.0), bits(1.5), &mut steps), Some(bits(8.0)));
        assert!(steps.roots > 0);
    }

    /// The library's test cases, within its own tolerance of a ten
    /// thousandth.
    #[test]
    fn powers_are_near_the_floats() {
        for (x, n) in [
            (0.8, 4.5),
            (1.2, 5.0),
            (1.6, 0.1),
            (5.9, 0.3),
            (3.1, 0.5),
            (9.4, 0.7),
            (0.7, 0.9),
        ] {
            let got =
                powf(bits(x), bits(n), &mut Steps::default()).unwrap() as f64 / BITS_ONE as f64;
            let want = (bits(x) as f64 / BITS_ONE as f64).powf(bits(n) as f64 / BITS_ONE as f64);
            assert!((got - want).abs() < 0.0001, "{x}^{n}: {got} against {want}");
        }
    }

    /// The powers of one to four take no root.
    #[test]
    fn whole_powers_are_multiplications() {
        let mut steps = Steps::default();
        assert_eq!(pow_up(500_000_000, FOUR, &mut steps), Some(62_500_000));
        assert_eq!(pow_up(500_000_000, ONE, &mut steps), Some(500_000_000));
        assert_eq!(steps, Steps::default());
    }

    /// An 80/20 pool: a swap of an eighth of a thousandth of a side pays
    /// near the slope, under it, and no swap goes past 30% of the input's
    /// balance. (A swap a thousand times smaller falls within the power's
    /// thirty bits and is paid a few hundredths of a percent under.)
    #[test]
    fn an_eighty_twenty_pool_pays_under_its_slope() {
        let (a, b) = (
            token(800_000_000_000_000, 800_000_000),
            token(200_000_000_000_000, 200_000_000),
        );
        for sides in [
            Sides {
                input: &a,
                output: &b,
            },
            Sides {
                input: &b,
                output: &a,
            },
        ] {
            let paid = exact_in(1_000_000_000, &sides, 3_000_000).unwrap();
            let spot = at_spot(1_000_000_000, &sides, 3_000_000, true).unwrap();
            assert!(paid.out <= spot + power_bound(&sides));
            assert!(paid.out * 100 >= spot * 99, "{} against {spot}", paid.out);
            let most = mul_down(sides.input.balance, MAX_IN_RATIO).unwrap() / 1_000;
            assert!(exact_in(most, &sides, 3_000_000).is_some());
            assert!(exact_in(most + 1, &sides, 3_000_000).is_none());
        }
    }
}
