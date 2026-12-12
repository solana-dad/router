//! **Orca's scale from a tick to a price.**
//!
//! A tick `t` stands for the price `1.0001^t`, and the pool keeps its
//! square root as a Q64.64 number. The program does not compute that power
//! exactly: it multiplies one factor per bit of `|t|`, and a quote must
//! land on the same atom, so the scale is the program's, constant by
//! constant. It is two scales: a tick under zero is a product of 64-bit
//! factors cut to 64 fractional bits, and a tick from zero up a product of
//! 96-bit factors cut to 96, shifted down at the end. Neither is the other
//! one inverted, and another protocol's scale is another one again.

use dad_num::U256;

pub use dad_num::cl::{MAX_TICK, MIN_SQRT_PRICE, MIN_TICK};

/// The square-root price at the highest tick: the program's
/// `MAX_SQRT_PRICE_X64`. The lowest is [`MIN_SQRT_PRICE`].
pub const MAX_SQRT_PRICE: u128 = 79_226_673_515_401_279_992_447_579_055;

/// The ticks of one tick array.
pub const TICKS_PER_ARRAY: i32 = 88;

/// `(a · b) >> 96`. `None` past a u128, where the program stops.
fn mul_shr_96(a: u128, b: u128) -> Option<u128> {
    let (hi, lo) = U256::mul(a, b).parts();
    if hi >> 96 != 0 {
        return None;
    }
    Some((hi << 32) | (lo >> 96))
}

/// `√1.0001` in Q32.96: the factor of the first bit of a tick from zero
/// up.
const UP_FIRST: u128 = 79_232_123_823_359_799_118_286_999_567;
/// One, in Q32.96.
const UP_ONE: u128 = 1 << 96;
/// One factor per bit of a tick from zero up, above the first:
/// `≈ 2⁹⁶ · √1.0001^bit`.
const UP: [u128; 18] = [
    79_236_085_330_515_764_027_303_304_731,
    79_244_008_939_048_815_603_706_035_061,
    79_259_858_533_276_714_757_314_932_305,
    79_291_567_232_598_584_799_939_703_904,
    79_355_022_692_464_371_645_785_046_466,
    79_482_085_999_252_804_386_437_311_141,
    79_736_823_300_114_093_921_829_183_326,
    80_248_749_790_819_932_309_965_073_892,
    81_282_483_887_344_747_381_513_967_011,
    83_390_072_131_320_151_908_154_831_281,
    87_770_609_709_833_776_024_991_924_138,
    97_234_110_755_111_693_312_479_820_773,
    119_332_217_159_966_728_226_237_229_890,
    179_736_315_981_702_064_433_883_588_727,
    407_748_233_172_238_350_107_850_275_304,
    2_098_478_828_474_011_932_436_660_412_517,
    55_581_415_166_113_811_149_459_800_483_533,
    38_992_368_544_603_139_932_233_054_999_993_551,
];

/// `1 / √1.0001` in Q64.64: the factor of the first bit of a tick under
/// zero.
const DOWN_FIRST: u128 = 0xfffc_b933_bd6f_ad37;
/// One, in Q64.64.
const DOWN_ONE: u128 = 1 << 64;
/// One factor per bit of a tick under zero, above the first:
/// `≈ 2⁶⁴ / √1.0001^bit`.
const DOWN: [u128; 18] = [
    0xfff9_7272_373d_4132,
    0xfff2_e50f_5f65_6932,
    0xffe5_caca_7e10_e4e6,
    0xffcb_9843_d60f_6159,
    0xff97_3b41_fa98_c081,
    0xff2e_a164_66c9_6a38,
    0xfe5d_ee04_6a99_a2a8,
    0xfcbe_86c7_900a_88ae,
    0xf987_a725_3ac4_1317,
    0xf339_2b08_22b7_0005,
    0xe715_9475_a2c2_9b74,
    0xd097_f3bd_fd20_22b8,
    0xa9f7_4646_2d87_0fdf,
    0x70d8_69a1_56d2_a1b8,
    0x31be_135f_97d0_8fd9,
    0x09aa_508b_5b7a_84e1,
    0x005d_6af8_dedb_8119,
    0x2216_e584_f5fa,
];

/// **`√(1.0001^tick)` in Q64.64, as the program computes it.** The factors
/// of the bits of `|tick|` multiplied together, each product cut to the
/// fractional bits of its scale. `None` outside the ticks a pool has.
pub fn sqrt_price_at_tick(tick: i32) -> Option<u128> {
    if !(MIN_TICK..=MAX_TICK).contains(&tick) {
        return None;
    }
    let bits = tick.unsigned_abs();
    if tick >= 0 {
        let mut ratio = if bits & 1 != 0 { UP_FIRST } else { UP_ONE };
        for (at, factor) in UP.iter().enumerate() {
            if bits & (2 << at) != 0 {
                ratio = mul_shr_96(ratio, *factor)?;
            }
        }
        Some(ratio >> 32)
    } else {
        let mut ratio = if bits & 1 != 0 { DOWN_FIRST } else { DOWN_ONE };
        for (at, factor) in DOWN.iter().enumerate() {
            if bits & (2 << at) != 0 {
                // Both under 2⁶⁴ and a hair: the product fits.
                ratio = ratio.checked_mul(*factor)? >> 64;
            }
        }
        Some(ratio)
    }
}

/// **The tick array a tick is in, by its index**: the array's first tick
/// over the ticks an array of the pool spans, counted toward −∞. `None`
/// on a pool without a tick spacing.
pub fn array_index(tick: i32, tick_spacing: u16) -> Option<i32> {
    let span = array_span(tick_spacing);
    (span != 0).then(|| tick.div_euclid(span))
}

/// The ticks one tick array spans at `tick_spacing`: zero on a pool
/// without one.
pub const fn array_span(tick_spacing: u16) -> i32 {
    TICKS_PER_ARRAY * tick_spacing as i32
}

/// **Whether the array of index `index` is one a pool has**: its first
/// tick is inside the scale, or it is the array [`MIN_TICK`] falls in,
/// which starts under it. An array that starts past [`MAX_TICK`] is none.
pub fn has_array(index: i32, tick_spacing: u16) -> bool {
    match (
        array_index(MIN_TICK, tick_spacing),
        array_index(MAX_TICK, tick_spacing),
    ) {
        (Some(lowest), Some(highest)) => (lowest..=highest).contains(&index),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_num::cl::Q64;

    /// The two ends of the scale are the program's two constants, the
    /// middle is one, and nothing is past the ends.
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

    /// The price at each tick of one bit, each way: the two scales'
    /// thirty-eight factors, written a second time so that a change of
    /// one is seen, the ones under zero in hexadecimal.
    #[test]
    fn each_single_bit_tick_has_the_price_written_here() {
        for (tick, down, up) in [
            (1, 0xfffc_b933_bd6f_ad37u128, 18_447_666_387_855_959_850u128),
            (2, 0xfff9_7272_373d_4132, 18_448_588_748_116_922_571),
            (4, 0xfff2_e50f_5f65_6932, 18_450_433_606_991_734_263),
            (8, 0xffe5_caca_7e10_e4e6, 18_454_123_878_217_468_680),
            (16, 0xffcb_9843_d60f_6159, 18_461_506_635_090_006_701),
            (32, 0xff97_3b41_fa98_c081, 18_476_281_010_653_910_144),
            (64, 0xff2e_a164_66c9_6a38, 18_505_865_242_158_250_041),
            (128, 0xfe5d_ee04_6a99_a2a8, 18_565_175_891_880_433_522),
            (256, 0xfcbe_86c7_900a_88ae, 18_684_368_066_214_940_582),
            (512, 0xf987_a725_3ac4_1317, 18_925_053_041_275_764_671),
            (1_024, 0xf339_2b08_22b7_0005, 19_415_764_168_677_886_926),
            (2_048, 0xe715_9475_a2c2_9b74, 20_435_687_552_633_177_494),
            (4_096, 0xd097_f3bd_fd20_22b8, 22_639_080_592_224_303_007),
            (8_192, 0xa9f7_4646_2d87_0fdf, 27_784_196_929_998_399_742),
            (16_384, 0x70d8_69a1_56d2_a1b8, 41_848_122_137_994_986_128),
            (32_768, 0x31be_135f_97d0_8fd9, 94_936_283_578_220_370_716),
            (65_536, 0x09aa_508b_5b7a_84e1, 488_590_176_327_622_479_860),
            (
                131_072,
                0x005d_6af8_dedb_8119,
                12_941_056_668_319_229_769_860,
            ),
            (262_144, 0x2216_e584_f5fa, 9_078_618_265_828_848_800_676_189),
        ] {
            assert_eq!(sqrt_price_at_tick(-tick), Some(down), "tick -{tick}");
            assert_eq!(sqrt_price_at_tick(tick), Some(up), "tick {tick}");
        }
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

    /// The two scales are the same curve: a tick and its opposite multiply
    /// to one. Each scale cuts its products, so the product of the two is
    /// one within a part in ten thousand million and, where the price
    /// under zero is a few digits long, within two of its last digit.
    #[test]
    fn a_tick_and_its_opposite_multiply_to_one() {
        for tick in (0..=MAX_TICK).step_by(613).chain([1, 2, 3, MAX_TICK]) {
            let up = sqrt_price_at_tick(tick).unwrap();
            let down = sqrt_price_at_tick(-tick).unwrap();
            let (hi, lo) = U256::mul(up, down).parts();
            // `up · down / 2⁶⁴`, which is 2⁶⁴ where they are inverses.
            let product = (hi << 64) | (lo >> 64);
            let off = product.abs_diff(Q64);
            // One unit of `down`'s last digit moves the product by `up / 2⁶⁴`.
            let last_digit = (up >> 64) + 1;
            assert!(
                off <= Q64 / 10_000_000_000 + 2 * last_digit,
                "tick {tick}: off by {off}"
            );
        }
    }

    /// An array is found by its index, counted toward minus infinity, and
    /// the arrays a pool has are the ones from the array of the lowest
    /// tick to the array of the highest.
    #[test]
    fn the_arrays_of_a_pool_are_counted_from_its_lowest_tick() {
        assert_eq!(array_span(1), 88);
        assert_eq!(array_span(64), 5_632);
        assert_eq!(array_span(0), 0);
        assert_eq!(array_index(0, 64), Some(0));
        assert_eq!(array_index(5_631, 64), Some(0));
        assert_eq!(array_index(5_632, 64), Some(1));
        assert_eq!(array_index(-1, 64), Some(-1));
        assert_eq!(array_index(-5_632, 64), Some(-1));
        assert_eq!(array_index(-5_633, 64), Some(-2));
        assert_eq!(array_index(7, 0), None);
        // The lowest array starts under the lowest tick; the highest starts
        // at or under the highest.
        for (spacing, lowest, highest) in [
            (1u16, -443_696, 443_608),
            (64, -444_928, 439_296),
            (32_768, -2_883_584, 0),
            (u16::MAX, -5_767_080, 0),
        ] {
            let span = array_span(spacing);
            let low = array_index(MIN_TICK, spacing).unwrap();
            let high = array_index(MAX_TICK, spacing).unwrap();
            assert_eq!((low * span, high * span), (lowest, highest), "{spacing}");
            assert!(has_array(low, spacing) && has_array(high, spacing));
            assert!(!has_array(low - 1, spacing), "{spacing}");
            assert!(!has_array(high + 1, spacing), "{spacing}");
            assert!(has_array(0, spacing) && has_array(-1, spacing));
        }
        assert!(!has_array(0, 0));
    }
}
