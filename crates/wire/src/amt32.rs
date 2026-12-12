//! `Amt32` (SPEC §4.7): a u64 in 4 bytes, `(raw & 0x03FF_FFFF) << (raw >> 26)`.
//!
//! 26-bit mantissa, 6-bit exponent but **cap 38**: with 63 a decoded
//! rate could swell to 2⁶³ without an error, and `(2²⁶ − 1)·2³⁸`
//! (≈ 1.84·10¹⁹) still fits a u64. It is used ONLY for the ratio of a step,
//! never for a spending cap (the `lo`/`hi` of the claims are exact i64).
//!
//! Below 2²⁶ it is exact. Above, the rounding is directed (down for `rate_num`,
//! up for `rate_den`: the floor of the leg always goes down, never up) and the
//! relative error is `< 2⁻²⁵`, not `≤ 2⁻²⁶`: that would be the bound of rounding
//! to nearest, and this rounding is directed. With the mantissa normalized in
//! `[2²⁵, 2²⁶)` one ulp is worth up to `2⁻²⁵` of the value; the test
//! `the_directed_bound_is_two_to_the_minus_25` pins a case above `2⁻²⁶`.
//! That leaves 3·10⁻⁴ bps: 3,000 times finer than one bp.

use crate::error::SwapError;

pub const MANTISSA_BITS: u32 = 26;
pub const MANTISSA_MASK: u32 = (1 << MANTISSA_BITS) - 1;
pub const MAX_EXP: u32 = 38;
/// The largest encodable value: `(2²⁶ − 1)·2³⁸`.
pub const MAX_VALUE: u64 = (MANTISSA_MASK as u64) << MAX_EXP;
/// The identity (1/1) of a builtin step, and the rate "any output > 0".
pub const ONE: u32 = 1;

#[inline]
pub const fn exponent(raw: u32) -> u32 {
    raw >> MANTISSA_BITS
}

#[inline]
pub const fn mantissa(raw: u32) -> u32 {
    raw & MANTISSA_MASK
}

/// The value of a word; an exponent above 38 ⇒ `RateExponentOutOfRange`.
#[inline]
pub const fn decode(raw: u32) -> Result<u64, SwapError> {
    let e = exponent(raw);
    if e > MAX_EXP {
        return Err(SwapError::RateExponentOutOfRange);
    }
    Ok((mantissa(raw) as u64) << e)
}

#[inline]
const fn pack(m: u64, e: u32) -> u32 {
    (e << MANTISSA_BITS) | (m as u32)
}

/// The largest encodable value `≤ v`, in the canonical form (smallest
/// exponent). Every u64 has one: `v >> 38` always fits in 26 bits.
pub const fn encode_floor(v: u64) -> u32 {
    let bits = 64 - v.leading_zeros();
    if bits <= MANTISSA_BITS {
        return v as u32;
    }
    let e = bits - MANTISSA_BITS;
    pack(v >> e, e)
}

/// The smallest encodable value `≥ v`, canonical; `None` above [`MAX_VALUE`].
pub const fn encode_ceil(v: u64) -> Option<u32> {
    let bits = 64 - v.leading_zeros();
    if bits <= MANTISSA_BITS {
        return Some(v as u32);
    }
    let e = bits - MANTISSA_BITS;
    let m = v >> e;
    if (m << e) == v {
        return Some(pack(m, e));
    }
    let m = m + 1;
    if m <= MANTISSA_MASK as u64 {
        return Some(pack(m, e));
    }
    // The mantissa overflows to 2²⁶: it is 2²⁵ at the next exponent.
    let e = e + 1;
    if e > MAX_EXP {
        return None;
    }
    Some(pack(1 << (MANTISSA_BITS - 1), e))
}

/// The rate of a leg from two quoted amounts, `out / inp`, rounded so
/// that the floor always goes down: `rate_num = encode_floor(out)`,
/// `rate_den = encode_ceil(inp)`. Above [`MAX_VALUE`] both are halved
/// (the ratio goes down again). `None` if either is 0, or if the halved
/// `out` reaches 0: a zero rate is `Coverage(8)`.
pub const fn rate(out: u64, inp: u64) -> Option<(u32, u32)> {
    if out == 0 || inp == 0 {
        return None;
    }
    let (out, inp) = if inp > MAX_VALUE {
        (out >> 1, inp.div_ceil(2))
    } else {
        (out, inp)
    };
    if out == 0 {
        return None;
    }
    match encode_ceil(inp) {
        Some(den) => Some((encode_floor(out), den)),
        None => None,
    }
}

/// True if the word is the canonical form of its value: exponent 0, or
/// a normalized mantissa (bit 25 set). The wire accepts the other forms too.
pub const fn is_canonical(raw: u32) -> bool {
    exponent(raw) == 0 || mantissa(raw) >= (1 << (MANTISSA_BITS - 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn dec(raw: u32) -> u64 {
        decode(raw).unwrap()
    }

    #[test]
    fn the_edges() {
        assert_eq!(dec(0), 0);
        assert_eq!(dec(MANTISSA_MASK), (1 << 26) - 1);
        assert_eq!(dec(pack(1, 38)), 1 << 38);
        assert_eq!(dec((38 << 26) | MANTISSA_MASK), MAX_VALUE);
        assert_eq!(decode(39 << 26), Err(SwapError::RateExponentOutOfRange));
        assert_eq!(decode(u32::MAX), Err(SwapError::RateExponentOutOfRange));
        assert_eq!(encode_floor(u64::MAX), (38 << 26) | MANTISSA_MASK);
        assert_eq!(encode_ceil(MAX_VALUE), Some((38 << 26) | MANTISSA_MASK));
        assert_eq!(encode_ceil(MAX_VALUE + 1), None);
        assert_eq!(encode_ceil(u64::MAX), None);
        assert_eq!(encode_ceil((1 << 26) - 1), Some(MANTISSA_MASK));
        // 2²⁶ + 1: the ceil goes up to 2²⁶ + 2.
        assert_eq!(dec(encode_ceil((1 << 26) + 1).unwrap()), (1 << 26) + 2);
        assert_eq!(dec(encode_floor((1 << 26) + 1)), 1 << 26);
        // The mantissa overflow in the ceil.
        let v = ((1u64 << 26) - 1) * 4 + 1;
        assert_eq!(dec(encode_ceil(v).unwrap()), 1 << 28);
        assert!(is_canonical(encode_ceil(v).unwrap()));
    }

    #[test]
    fn a_rate_never_rounds_up() {
        let (n, d) = rate(1_000_000_007, 3).unwrap();
        assert!(dec(n) as u128 * 3 <= 1_000_000_007u128 * dec(d) as u128);
        let (n, d) = rate(5, u64::MAX).unwrap();
        assert!((dec(n) as u128) * (u64::MAX as u128) <= 5u128 * dec(d) as u128);
        assert_eq!(rate(0, 1), None);
        assert_eq!(rate(1, 0), None);
        assert_eq!(rate(1, u64::MAX), None, "the halved output is 0");
    }

    #[test]
    fn the_directed_bound_is_two_to_the_minus_25() {
        // 2²⁷ + 3: the floor is 2²⁷, error 3, and 3·2²⁶ > 2²⁷ + 3.
        let v = (1u64 << 27) + 3;
        let err = v - dec(encode_floor(v));
        assert_eq!(err, 3);
        assert!(err << 26 > v, "above 2^-26");
        assert!(err << 25 < v, "below 2^-25");
    }

    fn check(v: u64) {
        let f = encode_floor(v);
        let fv = dec(f);
        assert!(fv <= v);
        assert!(is_canonical(f));
        if v < (1 << 26) {
            assert_eq!(fv, v);
            assert_eq!(exponent(f), 0);
        }
        // Relative error < 2⁻²⁵ (and zero below 2²⁶).
        assert!(((v - fv) as u128) << 25 < (v as u128).max(1) || v == fv);
        // No encodable value between fv and v: the next one exceeds v.
        if f & MANTISSA_MASK < MANTISSA_MASK {
            assert!(dec(f + 1) > v);
        }
        match encode_ceil(v) {
            Some(c) => {
                let cv = dec(c);
                assert!(cv >= v);
                assert!(is_canonical(c));
                assert!(((cv - v) as u128) << 25 < (v as u128).max(1) || cv == v);
                if v < (1 << 26) {
                    assert_eq!(cv, v);
                }
                // The previous encodable value is below v.
                if cv > v {
                    assert!(fv < v);
                    assert!(fv <= cv);
                }
            }
            None => assert!(v > MAX_VALUE),
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 100_000, ..ProptestConfig::default() })]

        #[test]
        fn floor_and_ceil_bracket_every_u64(v in any::<u64>()) {
            check(v);
        }

        #[test]
        fn floor_and_ceil_bracket_every_magnitude(e in 0u32..64, m in any::<u64>()) {
            // `any::<u64>()` is almost always above 2⁶⁰: here every order of
            // magnitude has the same probability.
            let v = if e == 0 { m & 1 } else { m >> (64 - e) };
            check(v);
        }

        #[test]
        fn a_canonical_word_encodes_to_itself(e in 0u32..=38, m in 0u32..(1 << 26)) {
            let raw = pack(m as u64, e);
            let v = dec(raw);
            if is_canonical(raw) {
                prop_assert_eq!(encode_floor(v), raw);
                prop_assert_eq!(encode_ceil(v), Some(raw));
            } else {
                // Non-canonical form: same value, smaller exponent.
                prop_assert_eq!(dec(encode_floor(v)), v);
                prop_assert!(exponent(encode_floor(v)) < e);
            }
        }
    }
}
