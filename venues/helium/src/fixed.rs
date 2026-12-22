//! **The program's fixed point**: eighteen decimals in 192 bits, with a
//! logarithm and an exponential that are fdlibm's, each step rounded as the
//! program rounds it. A number here is an `i128`: nothing a redemption
//! computes is longer, but the products, taken in 256 bits.

use dad_num::U256;

/// One.
pub const ONE: u128 = 1_000_000_000_000_000_000;
const HALF: u128 = ONE / 2;
const ONE_I: i128 = ONE as i128;
const TWO: i128 = 2 * ONE_I;

/// The longest product the program holds, in bits.
const BITS: u32 = 192;

/// √½, ln 2 / 2, 3 ln 2 / 2 and 1 / ln 2.
const SQRT_HALF: i128 = 707_106_781_186_547_600;
const HALF_LN2: u128 = 346_573_590_279_972_640;
const THREE_HALVES_LN2: u128 = 1_039_720_770_839_917_900;
const INV_LN2: i128 = 1_442_695_040_888_963_387;

/// ln 2 in two parts, each a ratio of the program's own.
const LN2_HIGH: i128 = 69_314_718_036_912_381_649;
const LN2_HIGH_UNDER: U256 = U256::from_parts(0, 100_000_000_000_000_000_000);
const LN2_LOW: i128 = 19_082_149_292_705_877_000_000_000_000_000_000;
const LN2_LOW_UNDER: U256 =
    U256::from_parts(293_873, 199_985_843_050_926_627_713_990_203_980_394_790_912);

/// The coefficients of the logarithm's series, and of the exponential's.
const LOG: [i128; 7] = [
    666_666_666_666_673_513,
    399_999_999_994_094_190,
    285_714_287_436_623_914,
    222_221_984_321_497_839,
    181_835_721_616_180_501,
    153_138_376_992_093_733,
    147_981_986_051_165_859,
];
const EXP: [i128; 5] = [
    166_666_666_666_666_019,
    -2_777_777_777_701_559,
    66_137_563_214_379,
    -1_653_390_220_546,
    41_381_367_970,
];

/// `(n + ½) / d` of magnitudes, with the sign.
fn round(n: U256, d: &U256, negative: bool) -> Option<i128> {
    let n = n.checked_add(&U256::from(HALF))?;
    let whole = n.div_round(d, false)?.try_u128()?;
    let whole = i128::try_from(whole).ok()?;
    Some(if negative { -whole } else { whole })
}

/// `a · b`; `None` past what the program holds.
fn mul(a: i128, b: i128) -> Option<i128> {
    let product = U256::mul(a.unsigned_abs(), b.unsigned_abs());
    let negative = a.is_negative() != b.is_negative();
    round(
        Some(product).filter(|product| product.bits() <= BITS)?,
        &U256::from(ONE),
        negative,
    )
}

fn over(a: i128, b: &U256, negative: bool) -> Option<i128> {
    let product = U256::mul(a.unsigned_abs(), ONE);
    round(
        Some(product).filter(|product| product.bits() <= BITS)?,
        b,
        a.is_negative() != negative,
    )
}

/// `a / b`; `None` for a `b` of zero.
pub fn div(a: i128, b: i128) -> Option<i128> {
    over(a, &U256::from(b.unsigned_abs()), b.is_negative())
}

/// `n` times ln 2, in its high part and its low one.
fn ln2_times(n: i32) -> Option<(i128, i128)> {
    let n = i128::from(n);
    Some((
        over(n * LN2_HIGH, &LN2_HIGH_UNDER, false)?,
        over(n * LN2_LOW, &LN2_LOW_UNDER, false)?,
    ))
}

/// `a` as a fraction near one and a power of two.
fn split(a: i128) -> (i128, i32) {
    let length = |n: i128| (i128::BITS - n.leading_zeros()) as i32;
    if a < ONE_I {
        let up = length(ONE_I) - length(a);
        return (a << up, -up);
    }
    let down = length((a + HALF as i128) / ONE_I);
    let part = a >> down;
    if part < HALF as i128 {
        (part * 2, down - 1)
    } else {
        (part, down)
    }
}

/// **The natural logarithm of `a`**; `None` where there is none.
pub fn ln(a: i128) -> Option<i128> {
    if a <= 0 {
        return None;
    }
    if a == ONE_I {
        return Some(0);
    }
    let (mut part, mut power) = split(a);
    if part < SQRT_HALF {
        (part, power) = (part * 2, power - 1);
    }
    let f = part - ONE_I;
    let s = div(f, TWO + f)?;
    let s2 = mul(s, s)?;
    let s4 = mul(s2, s2)?;
    let odd = LOG[4] + mul(s4, LOG[6])?;
    let odd = LOG[0] + mul(s4, LOG[2] + mul(s4, odd)?)?;
    let even = LOG[1] + mul(s4, LOG[3] + mul(s4, LOG[5])?)?;
    let r = mul(s2, odd)? + mul(s4, even)?;
    let half_square = div(mul(f, f)?, TWO)?;
    let (high, low) = ln2_times(power)?;
    Some(high - (half_square - (mul(s, half_square + r)? + low) - f))
}

/// **e to the `x`**; `None` past what the program holds.
pub fn exp(x: i128) -> Option<i128> {
    let size = x.unsigned_abs();
    let power = if size >= THREE_HALVES_LN2 {
        let turns = mul(INV_LN2, x)? + HALF as i128 * x.signum();
        i32::try_from(turns / ONE_I).ok()?
    } else if size > HALF_LN2 {
        x.signum() as i32
    } else {
        0
    };
    let (high, low) = ln2_times(power)?;
    let high = x - high;
    let y = high - low;
    let y2 = mul(y, y)?;
    let mut series = EXP[4];
    for of in EXP[..4].iter().rev() {
        series = of + mul(y2, series)?;
    }
    let c = y - mul(series, y2)?;
    let part = ONE_I + (div(mul(y, c)?, TWO - c)? - low + high);
    if power <= 0 {
        return Some(part.checked_shr(power.unsigned_abs()).unwrap_or(0));
    }
    let whole = part.checked_shl(power.unsigned_abs())?;
    (whole >> power == part).then_some(whole)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a port of the program's source gives, which its redemptions
    /// were held to.
    #[test]
    fn the_logarithm_and_the_exponential_are_the_programs() {
        for (a, is) in [
            (1, -41_446_531_673_892_822_311),
            (300_000_000_000_000_000, -1_203_972_804_325_935_991),
            (707_106_781_186_547_599, -346_573_590_279_972_548),
            (999_999_999_999_999_999, -1),
            (1_000_000_000_000_000_001, 0),
            (1_414_213_562_373_095_049, 346_573_590_279_972_654),
            (1_500_000_000_000_000_000, 405_465_108_108_164_380),
            (
                123_456_789_000_000_000_000_000_007,
                18_631_401_766_168_018_032,
            ),
            (
                158_456_325_028_528_675_187_087_900_671,
                25_788_744_840_421_872_699,
            ),
        ] {
            assert_eq!(ln(a), Some(is), "ln {a}");
        }
        for (x, is) in [
            (0, 1_000_000_000_000_000_000),
            (1, 1_000_000_000_000_000_001),
            (-1, 999_999_999_999_999_999),
            (300_000_000_000_000_000, 1_349_858_807_576_003_103),
            (-300_000_000_000_000_000, 740_818_220_681_717_866),
            (500_000_000_000_000_000, 1_648_721_270_700_128_150),
            (-500_000_000_000_000_000, 606_530_659_712_633_422),
            (1_039_720_770_839_917_900, 2_828_427_124_746_189_920),
            (
                25_000_000_000_000_000_003,
                72_004_899_337_385_872_764_314_845_184,
            ),
            (-41_000_000_000_000_000_005, 1),
        ] {
            assert_eq!(exp(x), Some(is), "exp {x}");
        }
        assert_eq!((ln(0), ln(-1), ln(ONE_I)), (None, None, Some(0)));
        assert_eq!(exp(200 * ONE_I), None);
        assert_eq!(div(1, 0), None);
    }
}
