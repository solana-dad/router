//! **Division by a divisor of 128 bits, without a division.**
//!
//! The processor's division of 128 bits by 64 takes as long as dozens of
//! products, and a u128 over a u128 is a call that makes one or two. Here
//! the divisor's top word is inverted once, from a table and three turns
//! of Newton's method, and each word of the quotient is then a product and
//! its correction: the algorithms of N. Möller and T. Granlund, "Improved
//! division by invariant integers" (IEEE Transactions on Computers, 2011),
//! whose quotients are exact, not close.
//!
//! What they want of a divisor is that its top bit is set: every way in
//! here shifts the two sides first ([`Divisor`]), and the remainder back.

/// `⌊(2¹⁹ − 3 · 2⁸) / d⌋` for a `d` of nine bits, by its low eight.
const FIRST: [u16; 256] = {
    let mut table = [0u16; 256];
    let mut at = 0;
    while at < 256 {
        table[at] = (((1u32 << 19) - 3 * (1 << 8)) / (256 + at as u32)) as u16;
        at += 1;
    }
    table
};

fn wide(a: u64, b: u64) -> u128 {
    u128::from(a) * u128::from(b)
}

fn high(x: u128) -> u64 {
    (x >> 64) as u64
}

/// `⌊(2¹²⁸ − 1) / d⌋ − 2⁶⁴`, for a `d` whose top bit is set.
fn inverse(d: u64) -> u64 {
    let d40 = (d >> 24) + 1;
    let d63 = d.div_ceil(2);
    let v0 = u64::from(FIRST[(d >> 55) as usize & 255]);
    let v1 = (v0 << 11) - ((v0 * v0 * d40) >> 40) - 1;
    let v2 = (v1 << 13) + ((v1 * ((1u64 << 60) - v1 * d40)) >> 47);
    let e = ((v2 >> 1) & 0u64.wrapping_sub(d & 1)).wrapping_sub(v2.wrapping_mul(d63));
    let v3 = (high(wide(v2, e)) >> 1).wrapping_add(v2 << 31);
    v3.wrapping_sub(high(wide(v3, d) + u128::from(d)).wrapping_add(d))
}

/// A divisor, its top bit moved to the top.
#[derive(Debug, Clone, Copy)]
enum Divisor {
    /// Of one word.
    One { d: u64, inverse: u64 },
    /// Of two, the high one first.
    Two { d: u128, inverse: u64 },
}

impl Divisor {
    /// `d`, not zero, and how many bits it was moved.
    #[inline]
    fn of(d: u128) -> (Divisor, u32) {
        match u64::try_from(d) {
            Ok(d) => {
                let shift = d.leading_zeros();
                let d = d << shift;
                let inverse = inverse(d);
                (Divisor::One { d, inverse }, shift)
            }
            Err(_) => {
                let shift = d.leading_zeros();
                let d = d << shift;
                let (d1, d0) = (high(d), d as u64);
                // The inverse of both words, from that of the high one.
                let mut v = inverse(d1);
                let mut p = d1.wrapping_mul(v).wrapping_add(d0);
                if p < d0 {
                    v = v.wrapping_sub(1);
                    if p >= d1 {
                        v = v.wrapping_sub(1);
                        p = p.wrapping_sub(d1);
                    }
                    p = p.wrapping_sub(d1);
                }
                let t = wide(v, d0);
                let (p, carry) = p.overflowing_add(high(t));
                if carry {
                    v = v.wrapping_sub(1);
                    if (u128::from(p) << 64) | u128::from(t as u64) >= d {
                        v = v.wrapping_sub(1);
                    }
                }
                (Divisor::Two { d, inverse: v }, shift)
            }
        }
    }

    /// One word of the quotient: `(r · 2⁶⁴ + word) / d` and the remainder,
    /// for an `r` under `d`.
    #[inline]
    fn word(&self, r: u128, word: u64) -> (u64, u128) {
        match *self {
            Divisor::One { d, inverse } => {
                let u1 = r as u64;
                let q = wide(inverse, u1).wrapping_add((u128::from(u1) << 64) | u128::from(word));
                let (mut q1, q0) = (high(q).wrapping_add(1), q as u64);
                let mut r = word.wrapping_sub(q1.wrapping_mul(d));
                if r > q0 {
                    q1 = q1.wrapping_sub(1);
                    r = r.wrapping_add(d);
                }
                if r >= d {
                    q1 = q1.wrapping_add(1);
                    r = r.wrapping_sub(d);
                }
                (q1, u128::from(r))
            }
            Divisor::Two { d, inverse } => {
                let (u2, u1) = (high(r), r as u64);
                let q = wide(inverse, u2).wrapping_add(r);
                let (mut q1, q0) = (high(q), q as u64);
                let r1 = u1.wrapping_sub(q1.wrapping_mul(high(d)));
                let t = wide(d as u64, q1);
                let mut r = ((u128::from(r1) << 64) | u128::from(word))
                    .wrapping_sub(t)
                    .wrapping_sub(d);
                q1 = q1.wrapping_add(1);
                if high(r) >= q0 {
                    q1 = q1.wrapping_sub(1);
                    r = r.wrapping_add(d);
                }
                if r >= d {
                    q1 = q1.wrapping_add(1);
                    r = r.wrapping_sub(d);
                }
                (q1, r)
            }
        }
    }

    /// Whether `r` is under the divisor.
    #[inline]
    fn over(&self, r: u128) -> bool {
        match *self {
            Divisor::One { d, .. } => r < u128::from(d),
            Divisor::Two { d, .. } => r < d,
        }
    }
}

/// **`(hi · 2¹²⁸ + lo) / d`**: the quotient's halves, high first, and the
/// remainder. `None` for a `d` of zero.
#[inline]
pub(crate) fn div_rem(hi: u128, lo: u128, d: u128) -> Option<((u128, u128), u128)> {
    if d == 0 {
        return None;
    }
    if hi == 0 {
        if let (Ok(lo), Ok(d)) = (u64::try_from(lo), u64::try_from(d)) {
            return Some(((0, u128::from(lo / d)), u128::from(lo % d)));
        }
        // The native-width dividend needs no multiword normalization.
        let q = lo / d;
        return Some(((0, q), lo - q * d));
    }
    let (divisor, shift) = Divisor::of(d);
    // The dividend moved as the divisor was, five words from the top: the
    // first is what was moved out of the second.
    let [w3, w2, w1, w0] = [high(hi), hi as u64, high(lo), lo as u64];
    let moved = |above: u64, word: u64| {
        // A shift of a word's whole is none: in two halves.
        (above << shift) | ((word >> 1) >> (63 - shift))
    };
    let (u4, u3) = (moved(0, w3), moved(w3, w2));
    let (u2, u1, u0) = (moved(w2, w1), moved(w1, w0), w0 << shift);
    let mut r = u128::from(u4);
    let mut q = [0u64; 4];
    for (word, u) in q.iter_mut().zip([u3, u2, u1, u0]) {
        // What is left and the word, where they are under the divisor
        // together: no quotient yet.
        let next = (r << 64) | u128::from(u);
        if high(r) == 0 && divisor.over(next) {
            r = next;
        } else {
            (*word, r) = divisor.word(r, u);
        }
    }
    let whole = |high: u64, low: u64| (u128::from(high) << 64) | u128::from(low);
    Some(((whole(q[0], q[1]), whole(q[2], q[3])), r >> shift))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::u256::tests::Xorshift;

    /// **The inverse of a word is what it is defined as**: every nine high
    /// bits with the low ones at their ends and drawn, and two million
    /// drawn.
    #[test]
    fn the_inverse_of_a_word_is_the_quotient() {
        let want = |d: u64| (u128::MAX / u128::from(d) - (1 << 64)) as u64;
        let mut x = Xorshift(0x1D17_E5E5_0000_0001);
        for top in 256u64..512 {
            let low = 1u64 << 55;
            let ends = [0, 1, 2, low / 2 - 1, low / 2, low / 2 + 1, low - 2, low - 1];
            for at in 0..64 {
                let low = ends.get(at).copied().unwrap_or(x.next() >> 9);
                let d = (top << 55) | low;
                assert_eq!(inverse(d), want(d), "{d}");
            }
        }
        for _ in 0..2_000_000 {
            let d = x.next() | (1 << 63);
            assert_eq!(inverse(d), want(d), "{d}");
        }
    }

    /// A word that is often at an end: none, one, the most, a power of
    /// two or its neighbour, or drawn.
    fn word(x: &mut Xorshift) -> u64 {
        let power = 1u64 << (x.next() % 64);
        match x.next() % 8 {
            0 => 0,
            1 => u64::MAX,
            2 => power,
            3 => power - 1,
            4 => u64::MAX - (x.next() % 3),
            _ => x.next() >> (x.next() % 64),
        }
    }

    /// **A quotient and a remainder are the division's**: `q · d + r` is
    /// the dividend, and `r` is under `d`. Words at their ends in every
    /// place, dividends made of a quotient (the remainder none, the most
    /// there is, or drawn), and drawn.
    #[test]
    fn a_quotient_and_a_remainder_are_the_divisions() {
        use crate::U256;
        let mut x = Xorshift(0x5807_7D1F_0000_0001);
        let double = |x: &mut Xorshift| (u128::from(word(x)) << 64) | u128::from(word(x));
        for round in 0..3_000_000u32 {
            let d = match x.next() % 4 {
                0 => u128::from(word(&mut x)),
                _ => double(&mut x),
            };
            let (hi, lo) = if round % 2 == 0 {
                (double(&mut x), double(&mut x))
            } else {
                // Made of a quotient and a remainder at an end.
                let (q, r) = (double(&mut x), double(&mut x));
                let r = match x.next() % 4 {
                    0 => 0,
                    1 => d.saturating_sub(1),
                    _ => r % d.max(1),
                };
                let n = U256::mul(q, d).checked_add(&U256::from(r));
                n.map_or((0, q), |n| n.parts())
            };
            let Some(((q1, q0), r)) = div_rem(hi, lo, d) else {
                assert_eq!(d, 0);
                continue;
            };
            assert!(r < d, "{hi} {lo} {d}");
            let back = U256::from_parts(q1, q0)
                .scale(d)
                .and_then(|n| n.checked_add(&U256::from(r)));
            assert_eq!(back, Some(U256::from_parts(hi, lo)), "{hi} {lo} {d}");
        }
    }
}
