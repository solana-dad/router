//! The square root of a 256-bit integer, rounded down.

use crate::U256;

/// `⌊√n⌋`, for an `n` under 2²⁵⁴; `None` from 2²⁵⁴ on.
///
/// Up to 128 bits it is the integer's own root. Past them: the root of
/// the top 128 bits, taken at an even shift, is under the root by less
/// than one part in 2⁶³. One step from it, `⌊(x + ⌊n / x⌋) / 2⌋`, is
/// never under the root rounded down, and over it by one at most, where
/// `n` is just short of a square; its square says which.
pub fn sqrt_floor(n: &U256) -> Option<u128> {
    let bits = n.bits();
    if bits <= 128 {
        return n.try_u128().map(u128::isqrt);
    }
    if bits > 254 {
        return None;
    }
    // Even, and enough to bring `n` into 128 bits: from 2 to 126.
    let shift = (bits - 127) & !1;
    let top = n.shr(shift).try_u128()?;
    // A root of 64 bits, moved up by 1 to 63.
    let near = top.isqrt().checked_shl(shift / 2)?;
    let quotient = n.div_round(&U256::from(near), false)?.try_u128()?;
    // Their mean, without their sum: `near` is even, by its shift.
    let root = near / 2 + quotient / 2;
    if U256::mul(root, root) > *n {
        root.checked_sub(1)
    } else {
        Some(root)
    }
}
