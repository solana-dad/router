//! **Raydium's scale from a tick to a price.**
//!
//! A tick `t` stands for the price `1.0001^t`, and the pool keeps its
//! square root as a Q64.64 number. The program does not compute that power
//! exactly: it multiplies one 64-bit factor per bit of `|t|`, each rounded
//! its own way, and a quote must land on the same atom, so the scale is the
//! program's, constant by constant. Another protocol's scale is another one,
//! and lives in its own module.

use dad_num::cl::{MAX_TICK, Q64};
use dad_num::U256;

/// The square-root price at the highest tick: the program's
/// `MAX_SQRT_PRICE_X64`. The lowest is [`dad_num::cl::MIN_SQRT_PRICE`].
pub const MAX_SQRT_PRICE: u128 = 79_226_673_521_066_979_257_578_248_091;

/// `(a · b) >> 64`, kept to its low 128 bits.
fn mul_shr_64(a: u128, b: u128) -> u128 {
    let (hi, lo) = U256::mul(a, b).parts();
    (hi << 64) | (lo >> 64)
}

/// One factor per bit of `|tick|` above the first: `≈ 2⁶⁴ / √1.0001^bit`.
const FACTORS: [(u32, u128); 18] = [
    (0x2, 0xfff97272373d4000),
    (0x4, 0xfff2e50f5f657000),
    (0x8, 0xffe5caca7e10f000),
    (0x10, 0xffcb9843d60f7000),
    (0x20, 0xff973b41fa98e800),
    (0x40, 0xff2ea16466c9b000),
    (0x80, 0xfe5dee046a9a3800),
    (0x100, 0xfcbe86c7900bb000),
    (0x200, 0xf987a7253ac65800),
    (0x400, 0xf3392b0822bb6000),
    (0x800, 0xe7159475a2caf000),
    (0x1000, 0xd097f3bdfd2f2000),
    (0x2000, 0xa9f746462d9f8000),
    (0x4000, 0x70d869a156f31c00),
    (0x8000, 0x31be135f97ed3200),
    (0x10000, 0x9aa508b5b85a500),
    (0x20000, 0x5d6af8dedc582c),
    (0x40000, 0x2216e584f5fa),
];

/// **`√(1.0001^tick)` in Q64.64, as the program computes it.** The factors
/// of the bits of `|tick|` multiplied together, each product cut to 64
/// fractional bits; a positive tick is `u128::MAX` divided by that. `None`
/// outside the ticks a pool has.
pub fn sqrt_price_at_tick(tick: i32) -> Option<u128> {
    let abs_tick = tick.unsigned_abs();
    if abs_tick > MAX_TICK.unsigned_abs() {
        return None;
    }
    let mut ratio: u128 = if abs_tick & 0x1 != 0 {
        0xfffcb933bd6fb800
    } else {
        Q64
    };
    for (bit, factor) in FACTORS {
        if abs_tick & bit != 0 {
            ratio = mul_shr_64(ratio, factor);
        }
    }
    if tick > 0 {
        ratio = u128::MAX / ratio;
    }
    Some(ratio)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_num::cl::{MIN_SQRT_PRICE, MIN_TICK};

    /// The two ends of the scale are the program's two constants, and
    /// nothing is past them.
    #[test]
    fn the_scale_ends_where_the_program_says() {
        assert_eq!(sqrt_price_at_tick(0), Some(Q64));
        assert_eq!(sqrt_price_at_tick(MIN_TICK), Some(MIN_SQRT_PRICE));
        assert_eq!(sqrt_price_at_tick(MAX_TICK), Some(MAX_SQRT_PRICE));
        assert_eq!(sqrt_price_at_tick(MAX_TICK + 1), None);
        assert_eq!(sqrt_price_at_tick(MIN_TICK - 1), None);
        assert_eq!(sqrt_price_at_tick(i32::MIN), None);
        assert_eq!(sqrt_price_at_tick(i32::MAX), None);
    }

    /// The first factor and the last, each alone.
    #[test]
    fn a_single_bit_is_its_own_factor() {
        assert_eq!(sqrt_price_at_tick(-1), Some(0xfffcb933bd6fb800));
        assert_eq!(sqrt_price_at_tick(-262_144), Some(0x2216e584f5fa));
        assert_eq!(sqrt_price_at_tick(-2), Some(0xfff97272373d4000));
        assert_eq!(sqrt_price_at_tick(1), Some(u128::MAX / 0xfffcb933bd6fb800));
        assert!(sqrt_price_at_tick(-1).unwrap() < Q64);
        assert!(sqrt_price_at_tick(1).unwrap() > Q64);
    }

    /// The scale rises with the tick over the whole domain, sampled, and at
    /// every tick around zero and around both ends.
    #[test]
    fn the_scale_rises_with_the_tick() {
        let rises = |ticks: &mut dyn Iterator<Item = i32>| {
            let mut last: Option<u128> = None;
            for tick in ticks {
                let now = sqrt_price_at_tick(tick).unwrap();
                if let Some(before) = last {
                    assert!(now > before, "tick {tick}");
                }
                last = Some(now);
            }
        };
        rises(&mut (MIN_TICK..=MAX_TICK).step_by(997));
        rises(&mut (-70_000..=70_000));
        rises(&mut (MIN_TICK..MIN_TICK + 5_000));
        rises(&mut (MAX_TICK - 5_000..=MAX_TICK));
    }

    /// The price at each tick of one bit, in decimal: the scale's nineteen
    /// factors, written a second time so that a change of one is seen.
    #[test]
    fn each_single_bit_tick_has_the_price_written_here() {
        for (tick, price) in [
            (-1, 18_445_821_805_675_395_072u128),
            (-2, 18_444_899_583_751_176_192u128),
            (-4, 18_443_055_278_223_355_904u128),
            (-8, 18_439_367_220_385_607_680u128),
            (-16, 18_431_993_317_065_453_568u128),
            (-32, 18_417_254_355_718_170_624u128),
            (-64, 18_387_811_781_193_609_216u128),
            (-128, 18_329_067_761_203_558_400u128),
            (-256, 18_212_142_134_806_163_456u128),
            (-512, 17_980_523_815_641_700_352u128),
            (-1024, 17_526_086_738_831_433_728u128),
            (-2048, 16_651_378_430_235_570_176u128),
            (-4096, 15_030_750_278_694_412_288u128),
            (-8192, 12_247_334_978_884_435_968u128),
            (-16384, 8_131_365_268_886_854_656u128),
            (-32768, 3_584_323_654_725_218_816u128),
            (-65536, 696_457_651_848_324_352u128),
            (-131072, 26_294_789_957_507_116u128),
            (-262144, 37_481_735_321_082u128),
        ] {
            assert_eq!(sqrt_price_at_tick(tick), Some(price), "tick {tick}");
            // Upward, the same factor under `u128::MAX`.
            assert_eq!(sqrt_price_at_tick(-tick), Some(u128::MAX / price));
        }
    }

    /// Every factor is used on its bit: the price of a tick with one bit
    /// set is not the price of the tick with the next bit.
    #[test]
    fn every_bit_has_its_factor() {
        let mut seen = Vec::new();
        for bit in 0..19 {
            let tick = -(1i32 << bit);
            let price = sqrt_price_at_tick(tick).unwrap();
            assert!(!seen.contains(&price), "bit {bit}");
            seen.push(price);
        }
        // Each is within one part in 10¹⁰ of the exact power: 1.0001^(−2ᵏ⁻¹)
        // squared k times over from the first.
        let mut exact = 0xfffcb933bd6fb800u128;
        for (bit, price) in seen.iter().enumerate() {
            let off = price.abs_diff(exact);
            assert!(off <= exact / 10_000_000_000, "bit {bit}: off by {off}");
            exact = mul_shr_64(exact, exact);
        }
    }
}
