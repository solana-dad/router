//! The 256-bit integer, its exact division, and `a·b/d` on u128 operands.

use crate::short;

/// An unsigned 256-bit integer, `hi·2¹²⁸ + lo`. The order is the numbers'
/// (`hi` first).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct U256 {
    hi: u128,
    lo: u128,
}

/// Up to how many quotient bits [`U256::div_rem`] stays on the binary long
/// division before Knuth's. Below, Knuth's normalisation and word estimates
/// cost what the few turns they save do; above, every turn of the binary
/// loop is one more 256-bit shift and compare, where Knuth's algorithm
/// settles a whole word. The result is the same at any threshold: the tests
/// divide every pair at three of them.
const LOOP_MAX_QUOTIENT_BITS: u32 = 8;

impl U256 {
    pub const ZERO: U256 = U256 { hi: 0, lo: 0 };
    pub const ONE: U256 = U256 { hi: 0, lo: 1 };
    pub const MAX: U256 = U256 {
        hi: u128::MAX,
        lo: u128::MAX,
    };

    /// `hi·2¹²⁸ + lo`.
    pub const fn from_parts(hi: u128, lo: u128) -> U256 {
        U256 { hi, lo }
    }

    /// `(hi, lo)`: the high half is `self >> 128`.
    pub const fn parts(&self) -> (u128, u128) {
        (self.hi, self.lo)
    }

    /// `a·b`, which always fits: the one wide product of this crate.
    pub fn mul(a: u128, b: u128) -> U256 {
        const M: u128 = u64::MAX as u128;
        let (a1, a0) = (a >> 64, a & M);
        let (b1, b0) = (b >> 64, b & M);
        let (p00, p01, p10, p11) = (a0 * b0, a0 * b1, a1 * b0, a1 * b1);
        // Three terms below 2⁶⁴ each: the sum fits.
        let mid = (p00 >> 64) + (p01 & M) + (p10 & M);
        U256 {
            hi: p11 + (p01 >> 64) + (p10 >> 64) + (mid >> 64),
            lo: (mid << 64) | (p00 & M),
        }
    }

    /// `self·c`, `None` past 256 bits: a linear bonding curve multiplies a
    /// product already in 256 bits by a third factor.
    pub fn scale(&self, c: u128) -> Option<U256> {
        let high = U256::mul(self.hi, c).try_u128()?;
        U256::mul(self.lo, c).checked_add(&U256 { hi: high, lo: 0 })
    }

    /// `a·b·c`, `None` past 256 bits.
    pub fn mul3(a: u128, b: u128, c: u128) -> Option<U256> {
        U256::mul(a, b).scale(c)
    }

    pub fn is_zero(&self) -> bool {
        self.hi == 0 && self.lo == 0
    }

    /// The value, `None` past a u128.
    pub fn try_u128(&self) -> Option<u128> {
        (self.hi == 0).then_some(self.lo)
    }

    /// The position (from 1) of the highest bit set; 0 for zero.
    pub fn bits(&self) -> u32 {
        if self.hi != 0 {
            256 - self.hi.leading_zeros()
        } else {
            128 - self.lo.leading_zeros()
        }
    }

    pub fn checked_add(&self, o: &U256) -> Option<U256> {
        let (lo, carry) = self.lo.overflowing_add(o.lo);
        let hi = self.hi.checked_add(o.hi)?.checked_add(u128::from(carry))?;
        Some(U256 { hi, lo })
    }

    pub fn checked_sub(&self, o: &U256) -> Option<U256> {
        (self >= o).then(|| self.wrapping_sub(o))
    }

    pub fn wrapping_sub(&self, o: &U256) -> U256 {
        let (lo, borrow) = self.lo.overflowing_sub(o.lo);
        U256 {
            hi: self.hi.wrapping_sub(o.hi).wrapping_sub(u128::from(borrow)),
            lo,
        }
    }

    /// `self << 64`, `None` past 256 bits: the `·2⁶⁴` of a concentrated
    /// pool's token-A delta.
    pub fn checked_shl64(&self) -> Option<U256> {
        (self.hi >> 64 == 0).then_some(U256 {
            hi: (self.hi << 64) | (self.lo >> 64),
            lo: self.lo << 64,
        })
    }

    /// `self >> n`; zero from `n = 256`.
    pub fn shr(&self, n: u32) -> U256 {
        match n {
            0 => *self,
            1..128 => U256 {
                hi: self.hi >> n,
                lo: (self.lo >> n) | (self.hi << (128 - n)),
            },
            128..256 => U256 {
                hi: 0,
                lo: self.hi >> (n - 128),
            },
            _ => U256::ZERO,
        }
    }

    /// `self / d` rounded up when `up`, down otherwise; `None` for a zero
    /// divisor. One division, rounded once: the quotient cannot overflow
    /// when it rounds up (a remainder means `d ≥ 2`).
    pub fn div_round(&self, d: &U256, up: bool) -> Option<U256> {
        let (q, r) = self.div_rem(d)?;
        Some(if up && !r.is_zero() {
            q.wrapping_add_one()
        } else {
            q
        })
    }

    /// `(quotient, remainder)`, exact; `None` only for a zero divisor.
    ///
    /// A divisor of 128 bits at most divides without a division
    /// (the `short` module). A longer one, in three ways chosen by the
    /// length of the QUOTIENT (the bits it can have):
    /// - none: the dividend is the remainder;
    /// - up to eight quotient bits: the binary long division, one turn per
    ///   quotient bit;
    /// - above: Knuth's algorithm D on 64-bit words, one turn per quotient
    ///   WORD. Below the threshold the loop stays, so small quotients do
    ///   not pay the normalisation.
    pub fn div_rem(&self, d: &U256) -> Option<(U256, U256)> {
        if d.hi == 0 {
            let ((hi, lo), r) = short::div_rem(self.hi, self.lo, d.lo)?;
            return Some((U256 { hi, lo }, U256::from(r)));
        }
        self.div_rem_with(d, LOOP_MAX_QUOTIENT_BITS)
    }

    /// [`U256::div_rem`] with the loop/Knuth threshold as a parameter: the
    /// tests divide every pair on each way (0 is Knuth always, `u32::MAX` the
    /// binary loop always), those of a divisor of 128 bits too, which only
    /// the tests bring here: what the short division is held against.
    #[inline]
    fn div_rem_with(&self, d: &U256, loop_max: u32) -> Option<(U256, U256)> {
        if d.is_zero() {
            return None;
        }
        if self.hi == 0 && d.hi == 0 {
            return Some((U256::from(self.lo / d.lo), U256::from(self.lo % d.lo)));
        }
        let (top, bits_d) = (self.bits(), d.bits());
        if top < bits_d {
            return Some((U256::ZERO, *self));
        }
        let turns = top - (bits_d - 1);
        if turns <= loop_max {
            return Some(self.div_rem_loop(d, turns));
        }
        Some(self.div_rem_knuth(d))
    }

    /// The binary long division, one turn per bit of the QUOTIENT.
    ///
    /// The top `bits(d) − 1` bits of the dividend are fewer than the
    /// divisor's, so they sit below it: they enter the remainder together,
    /// and their quotient bits are zero. Turning them one by one was ~190
    /// turns for a token-A delta where 63 do.
    fn div_rem_loop(&self, d: &U256, turns: u32) -> (U256, U256) {
        let mut q = U256::ZERO;
        let mut r = self.shr(turns);
        for i in (0..turns).rev() {
            let (next, carry) = r.shl1_in(self.bit(i));
            r = next;
            // `r < d` at the start of the turn, so `2r + bit < 2d`: one
            // subtraction is enough. With the carry `r` is `2²⁵⁶ + next`,
            // always ≥ d.
            if carry || r >= *d {
                r = r.wrapping_sub(d);
                q.set_bit(i);
            }
        }
        (q, r)
    }

    /// Knuth's algorithm D (TAOCP vol. 2, §4.3.1, in the form of `divmnu64`
    /// of Hacker's Delight, §9-2) on 64-bit words, in fixed arrays: no
    /// allocation, no index past the four limbs.
    ///
    /// Wants `d ≠ 0` and `self ≥ d` (the ways of [`U256::div_rem_with`]
    /// before this one hold it), so the dividend has at least as many words
    /// as the divisor.
    ///
    /// - A one-word divisor: the short division, one `u128 / u64` per word
    ///   of the dividend (the partial quotient fits 64 bits because the
    ///   remainder entering on top is below the divisor).
    /// - Two words or more: normalise (divisor and dividend shifted by `s`
    ///   bits so the divisor's top word has its high bit set), estimate each
    ///   quotient word from the remainder's two top words over the divisor's
    ///   top word, and correct the estimate with the second word: after the
    ///   correction it is exact or one too big, and that rare case (~2/2⁶⁴
    ///   on random data) the add-back fixes. `s = 0` stands apart because
    ///   `x >> 64` does not exist.
    fn div_rem_knuth(&self, d: &U256) -> (U256, U256) {
        /// How many words count: the index of the highest non-zero one, plus one.
        fn words(w: &[u64; 4]) -> usize {
            w.iter().rposition(|&x| x != 0).map_or(0, |i| i + 1)
        }
        const B: u128 = 1u128 << 64;

        let u = self.limbs();
        let v = d.limbs();
        let n = words(&v);
        let m = words(&u);
        debug_assert!(n >= 1 && m >= n, "div_rem_knuth outside its domain");
        let mut q = [0u64; 4];

        if n == 1 {
            let v0 = u128::from(v[0]);
            let mut r = 0u128;
            for j in (0..m).rev() {
                let cur = (r << 64) | u128::from(u[j]);
                // `r < v0`, so `cur / v0 < 2⁶⁴`: the truncation loses nothing.
                q[j] = (cur / v0) as u64;
                r = cur % v0;
            }
            return (U256::from_limbs(q), U256::from(r));
        }

        // Normalisation: `vn[n-1]` with its high bit set, and the dividend
        // shifted by the same `s` bits into `un`, one word longer.
        let s = v[n - 1].leading_zeros();
        let mut vn = [0u64; 4];
        let mut un = [0u64; 5];
        if s == 0 {
            vn[..n].copy_from_slice(&v[..n]);
            un[..m].copy_from_slice(&u[..m]);
        } else {
            for i in (1..n).rev() {
                vn[i] = (v[i] << s) | (v[i - 1] >> (64 - s));
            }
            vn[0] = v[0] << s;
            un[m] = u[m - 1] >> (64 - s);
            for i in (1..m).rev() {
                un[i] = (u[i] << s) | (u[i - 1] >> (64 - s));
            }
            un[0] = u[0] << s;
        }

        let v_top = u128::from(vn[n - 1]);
        let v_second = u128::from(vn[n - 2]);
        for j in (0..=m - n).rev() {
            // The estimate: the remainder's two top words over the divisor's
            // top word. `un[j+n] ≤ vn[n-1]`, so `q̂ ≤ 2⁶⁴ + 1`.
            let num = (u128::from(un[j + n]) << 64) | u128::from(un[j + n - 1]);
            let mut qhat = num / v_top;
            let mut rhat = num % v_top;
            // The correction with the second word. The product is taken only
            // with `q̂ < 2⁶⁴` and `r̂ < 2⁶⁴` (the first test and the `break`
            // hold them), so neither overflows.
            while qhat >= B || qhat * v_second > ((rhat << 64) | u128::from(un[j + n - 2])) {
                qhat -= 1;
                rhat += v_top;
                if rhat >= B {
                    break;
                }
            }
            // Multiply and subtract: `un[j..=j+n] -= q̂·vn`. `q̂ < 2⁶⁴`, so
            // `q̂·vn[i] + carry < 2¹²⁸`.
            let (mut carry, mut borrow) = (0u64, false);
            for i in 0..n {
                let p = qhat * u128::from(vn[i]) + u128::from(carry);
                carry = (p >> 64) as u64;
                let (t, b1) = un[i + j].overflowing_sub(p as u64);
                let (t, b2) = t.overflowing_sub(u64::from(borrow));
                un[i + j] = t;
                borrow = b1 || b2;
            }
            let (t, b1) = un[j + n].overflowing_sub(carry);
            let (t, b2) = t.overflowing_sub(u64::from(borrow));
            un[j + n] = t;
            if b1 || b2 {
                // The estimate was one too big: add the divisor back. The
                // carry out of the top cancels the borrow above.
                qhat -= 1;
                let mut c = 0u128;
                for i in 0..n {
                    let s = u128::from(un[i + j]) + u128::from(vn[i]) + c;
                    un[i + j] = s as u64;
                    c = s >> 64;
                }
                un[j + n] = un[j + n].wrapping_add(c as u64);
            }
            q[j] = qhat as u64;
        }

        // The remainder is in `un[0..n]`, still shifted by `s` bits.
        let mut r = [0u64; 4];
        if s == 0 {
            r[..n].copy_from_slice(&un[..n]);
        } else {
            for i in 0..n - 1 {
                r[i] = (un[i] >> s) | (un[i + 1] << (64 - s));
            }
            r[n - 1] = un[n - 1] >> s;
        }
        (U256::from_limbs(q), U256::from_limbs(r))
    }

    /// `(self << 1) | bit`, and the bit that leaves on the left.
    fn shl1_in(&self, bit: u128) -> (U256, bool) {
        let carry = self.hi >> 127 != 0;
        (
            U256 {
                hi: (self.hi << 1) | (self.lo >> 127),
                lo: (self.lo << 1) | bit,
            },
            carry,
        )
    }

    fn bit(&self, i: u32) -> u128 {
        if i >= 128 {
            (self.hi >> (i - 128)) & 1
        } else {
            (self.lo >> i) & 1
        }
    }

    fn set_bit(&mut self, i: u32) {
        if i >= 128 {
            self.hi |= 1 << (i - 128);
        } else {
            self.lo |= 1 << i;
        }
    }

    fn wrapping_add_one(&self) -> U256 {
        let (lo, carry) = self.lo.overflowing_add(1);
        U256 {
            hi: self.hi.wrapping_add(u128::from(carry)),
            lo,
        }
    }

    /// The four 64-bit words, least significant first.
    fn limbs(&self) -> [u64; 4] {
        [
            self.lo as u64,
            (self.lo >> 64) as u64,
            self.hi as u64,
            (self.hi >> 64) as u64,
        ]
    }

    fn from_limbs(w: [u64; 4]) -> U256 {
        U256 {
            hi: (u128::from(w[3]) << 64) | u128::from(w[2]),
            lo: (u128::from(w[1]) << 64) | u128::from(w[0]),
        }
    }
}

impl From<u128> for U256 {
    fn from(lo: u128) -> U256 {
        U256 { hi: 0, lo }
    }
}

impl From<u64> for U256 {
    fn from(lo: u64) -> U256 {
        U256::from(u128::from(lo))
    }
}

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

/// `(n / d, n mod d)`, without the call a u128's division is: `None` for a
/// zero divisor.
#[inline]
pub fn div_rem_u128(n: u128, d: u128) -> Option<(u128, u128)> {
    let ((_, q), r) = short::div_rem(0, n, d)?;
    Some((q, r))
}

/// `⌊a·b/d⌋`, `None` for a zero divisor or a quotient past a u128.
pub fn mul_div_floor(a: u128, b: u128, d: u128) -> Option<u128> {
    mul_div(a, b, d).map(|(q, _)| q)
}

/// `⌈a·b/d⌉`, `None` for a zero divisor or a quotient past a u128.
pub fn mul_div_ceil(a: u128, b: u128, d: u128) -> Option<u128> {
    let (q, r) = mul_div(a, b, d)?;
    q.checked_add(u128::from(r != 0))
}

/// `(⌊a·b/d⌋, a·b mod d)`. A product within a u128 divides natively; past
/// it, `hi ≥ d` is exactly a quotient of 2¹²⁸ or more, refused before any
/// division, and the rest is [`U256::div_rem`]'s.
fn mul_div(a: u128, b: u128, d: u128) -> Option<(u128, u128)> {
    if d == 0 {
        return None;
    }
    if let Some(p) = a.checked_mul(b) {
        return div_rem_u128(p, d);
    }
    let p = U256::mul(a, b);
    if p.hi >= d {
        return None;
    }
    let (q, r) = p.div_rem(&U256::from(d))?;
    Some((q.lo, r.lo))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A deterministic generator: xorshift64, no dependency.
    pub(crate) struct Xorshift(pub u64);

    impl Xorshift {
        pub fn next(&mut self) -> u64 {
            let x = &mut self.0;
            *x ^= *x << 13;
            *x ^= *x >> 7;
            *x ^= *x << 17;
            *x
        }

        pub fn u128(&mut self) -> u128 {
            (u128::from(self.next()) << 64) | u128::from(self.next())
        }

        /// A u128 of a random length in bits (0 to 128), so short, long and
        /// boundary lengths all come out.
        pub fn sized_u128(&mut self) -> u128 {
            let bits = (self.next() % 129) as u32;
            let raw = self.u128();
            if bits == 0 {
                0
            } else {
                raw >> (128 - bits)
            }
        }

        fn sized_u256(&mut self) -> U256 {
            let bits = (self.next() % 257) as u32;
            let raw = U256::from_parts(self.u128(), self.u128());
            raw.shr(256 - bits)
        }
    }

    /// The division one bit of the dividend at a time, all 256 of them: the
    /// reference the ways of [`U256::div_rem`] are judged by.
    fn div_rem_bitwise(n: &U256, d: &U256) -> (U256, U256) {
        let mut q = U256::ZERO;
        let mut r = U256::ZERO;
        for i in (0..n.bits()).rev() {
            let (next, carry) = r.shl1_in(n.bit(i));
            r = next;
            if carry || r >= *d {
                r = r.wrapping_sub(d);
                q.set_bit(i);
            }
        }
        (q, r)
    }

    /// The thresholds every pair below is divided with: Knuth always (0),
    /// the one in use, and the binary loop alone (`u32::MAX`). Three
    /// ways, one result.
    const THRESHOLDS: [u32; 3] = [0, LOOP_MAX_QUOTIENT_BITS, u32::MAX];

    /// `n / d` on every threshold against the bitwise division.
    fn check_division(n: &U256, d: &U256) {
        let (q0, r0) = div_rem_bitwise(n, d);
        for t in THRESHOLDS {
            let (q, r) = n.div_rem_with(d, t).unwrap();
            assert_eq!((q, r), (q0, r0), "threshold {t}: {n:?} / {d:?}");
        }
        assert_eq!(n.div_rem(d), Some((q0, r0)), "{n:?} / {d:?}");
        if let (Some(n), Some(d)) = (n.try_u128(), d.try_u128()) {
            assert_eq!(div_rem_u128(n, d), Some((n / d, n % d)));
        }
    }

    /// Which way [`U256::div_rem`] takes for `n / d`, from the inputs alone:
    /// the coverage of a bench, read without counting inside the division.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    enum Way {
        Native,
        BelowDivisor,
        Loop,
        KnuthShort,
        KnuthAligned,
        KnuthShifted,
    }

    fn way(n: &U256, d: &U256) -> Way {
        if n.hi == 0 && d.hi == 0 {
            return Way::Native;
        }
        if n.bits() < d.bits() {
            return Way::BelowDivisor;
        }
        if n.bits() - (d.bits() - 1) <= LOOP_MAX_QUOTIENT_BITS {
            return Way::Loop;
        }
        let v = d.limbs();
        let top = v.iter().rposition(|&x| x != 0).unwrap();
        match (top, v[top].leading_zeros()) {
            (0, _) => Way::KnuthShort,
            (_, 0) => Way::KnuthAligned,
            _ => Way::KnuthShifted,
        }
    }

    /// The wide product against u128 where it fits, and against its own
    /// halves where it does not: `(a1·2⁶⁴ + a0)·b` taken apart by hand.
    #[test]
    fn the_wide_product_is_the_product() {
        let mut x = Xorshift(0x5eed_0000_0000_0001);
        for _ in 0..100_000 {
            let (a, b) = (x.sized_u128(), x.sized_u128());
            let p = U256::mul(a, b);
            if let Some(native) = a.checked_mul(b) {
                assert_eq!(p, U256::from(native), "{a} · {b}");
            }
            // Commutative, and `a·b = a·(b − 1) + a`.
            assert_eq!(p, U256::mul(b, a));
            if b > 0 {
                assert_eq!(
                    Some(p),
                    U256::mul(a, b - 1).checked_add(&U256::from(a)),
                    "{a} · {b}"
                );
            }
            // `scale` and `mul3` are the same product taken in another order.
            let c = u128::from(x.next());
            assert_eq!(U256::mul(a, c).scale(b), p.scale(c));
            assert_eq!(U256::mul3(a, b, c), p.scale(c));
        }
        assert_eq!(
            U256::mul(u128::MAX, u128::MAX).parts(),
            (u128::MAX - 1, 1),
            "(2¹²⁸ − 1)² = 2²⁵⁶ − 2¹²⁹ + 1"
        );
        assert_eq!(U256::mul(1 << 64, 1 << 64).parts(), (1, 0));
        assert_eq!(U256::MAX.scale(1), Some(U256::MAX));
        assert_eq!(U256::MAX.scale(2), None);
        assert_eq!(
            U256::from_parts(1, 0).scale(u128::MAX),
            Some(U256::from_parts(u128::MAX, 0))
        );
        assert_eq!(U256::mul3(u128::MAX, u128::MAX, 2), None);
    }

    #[test]
    fn the_small_operations_carry_and_borrow() {
        let one_hi = U256::from_parts(1, 0);
        assert_eq!(U256::from(u128::MAX).checked_add(&U256::ONE), Some(one_hi));
        assert_eq!(U256::MAX.checked_add(&U256::ONE), None);
        assert_eq!(one_hi.checked_sub(&U256::ONE), Some(U256::from(u128::MAX)));
        assert_eq!(U256::ONE.checked_sub(&one_hi), None);
        assert_eq!(U256::ZERO.wrapping_sub(&U256::ONE), U256::MAX);
        assert!(one_hi > U256::from(u128::MAX) && U256::from_parts(1, 1) > one_hi);
        assert_eq!(
            U256::from(u128::MAX).checked_shl64(),
            Some(U256::from_parts(u64::MAX.into(), u128::MAX << 64))
        );
        assert_eq!(U256::from_parts(1 << 64, 0).checked_shl64(), None);
        assert_eq!(
            U256::from_parts((1 << 64) - 1, 0)
                .checked_shl64()
                .map(|x| x.bits()),
            Some(256)
        );
        assert_eq!(
            (
                U256::ZERO.bits(),
                U256::ONE.bits(),
                one_hi.bits(),
                U256::MAX.bits()
            ),
            (0, 1, 129, 256)
        );
        for n in [0, 1, 64, 127, 128, 129, 200, 255] {
            let s = U256::MAX.shr(n);
            assert_eq!(s.bits(), 256 - n, "MAX >> {n}");
        }
        assert_eq!(U256::MAX.shr(256), U256::ZERO);
        assert_eq!(U256::from_parts(5, 0).try_u128(), None);
        assert_eq!(U256::from(7u64).try_u128(), Some(7));
    }

    /// **The three ways give the bitwise division.** Pairs at bit lengths
    /// spread over the whole range — dividend shorter than, as long as and
    /// longer than the divisor, one-bit divisors, empty and full halves —
    /// each divided with Knuth always, with the threshold in use and
    /// with the binary loop alone. Every way is taken, read from the inputs.
    #[test]
    fn every_way_of_the_division_is_the_bitwise_division() {
        let mut x = Xorshift(0x9e37_79b9_7f4a_7c15);
        let mut seen = std::collections::HashMap::<Way, u32>::new();
        for _ in 0..200_000 {
            let n = x.sized_u256();
            let mut d = x.sized_u256();
            if d.is_zero() {
                d = U256::ONE;
            }
            *seen.entry(way(&n, &d)).or_default() += 1;
            check_division(&n, &d);
        }
        for d in [U256::ONE, U256::from_parts(1, 0), U256::MAX] {
            check_division(&U256::MAX, &d);
        }
        for t in THRESHOLDS {
            assert!(U256::MAX.div_rem_with(&U256::ZERO, t).is_none());
        }
        assert_eq!(seen.len(), 6, "ways taken: {seen:?}");
        assert!(seen.values().all(|&n| n > 100), "ways taken: {seen:?}");
    }

    /// **The unbalanced generator**: words taken from the values that break
    /// word divisions (0, 1, `2⁶⁴−1`, `2⁶³`, `2⁶³ ± 1`, `2³²`, …), divisors
    /// whose top word equals the dividend's (where the estimate `q̂` reaches
    /// `2⁶⁴` and past it), all shifted by a random number of bits so the
    /// normalisation `s` takes every value.
    #[test]
    fn the_unbalanced_generator_finds_no_difference() {
        const EDGES: [u64; 12] = [
            0,
            1,
            2,
            3,
            u64::MAX,
            u64::MAX - 1,
            1 << 63,
            (1 << 63) - 1,
            (1 << 63) + 1,
            1 << 32,
            (1 << 32) - 1,
            0x5555_5555_5555_5555,
        ];
        let mut x = Xorshift(0xD1CE_5EED_0BAD_CAFE);
        let word = |x: &mut Xorshift| {
            let k = x.next();
            if k.is_multiple_of(4) {
                x.next()
            } else {
                EDGES[(k >> 8) as usize % EDGES.len()]
            }
        };
        let mut seen = std::collections::HashMap::<Way, u32>::new();
        for _ in 0..100_000 {
            let mut u = [0u64; 4];
            let mut v = [0u64; 4];
            let pu = 1 + x.next() as usize % 4;
            let pv = 1 + x.next() as usize % 4;
            for w in u.iter_mut().take(pu) {
                *w = word(&mut x);
            }
            for w in v.iter_mut().take(pv) {
                *w = word(&mut x);
            }
            // The divisor's top word equal to the dividend's at the same
            // relative place: `q̂` starts at `2⁶⁴` or `2⁶⁴ + 1`.
            if x.next().is_multiple_of(3) && pu >= pv {
                v[pv - 1] = u[pu - 1];
            }
            let n = U256::from_limbs(u).shr((x.next() % 64) as u32);
            let mut d = U256::from_limbs(v).shr((x.next() % 64) as u32);
            if d.is_zero() {
                d = U256::from_limbs([word(&mut x) | 1, 0, 0, 0]);
            }
            *seen.entry(way(&n, &d)).or_default() += 1;
            check_division(&n, &d);
        }
        for w in [Way::KnuthShort, Way::KnuthAligned, Way::KnuthShifted] {
            assert!(
                seen.get(&w).is_some_and(|&n| n > 100),
                "ways taken: {seen:?}"
            );
        }
    }

    /// **Hacker's Delight's vectors** (`divmnu64.c`, §9-2), carried from
    /// 32-bit digits to 64-bit words: where the original has `0x80000000`
    /// here is `2⁶³`, where it has the half digits `0x8000`/`0xffff`/`0x7fff`
    /// here are `2³¹`/`2³²−1`/`2³¹−1`. The expected result is the bitwise
    /// division's, not transcribed.
    ///
    /// The six marked are those where the corrected estimate `q̂` is still
    /// one too big, and only the add-back gives the right quotient (four are
    /// the original's "add back required", two of its "unsigned" ones):
    /// random pairs reach that branch with probability ~2⁻⁶³, these on every
    /// run. Without the add-back, or with a wrong one, these six fail and
    /// the others pass.
    ///
    /// The vector `[3, 0, 2⁶³] / [1, 0, 2⁶¹]` by hand: `s = 2`, `vn = [4, 0,
    /// 2⁶³]`, `un = [12, 0, 0, 2]`; `q̂ = (2·2⁶⁴) / 2⁶³ = 4`, the divisor's
    /// second word is zero and the correction does not fire, `4·vn = [16, 0,
    /// 0, 2]` passes `un` by 4 in the low word: add back, `q = 3`, `r = [0,
    /// 0, 2⁶¹]`.
    #[test]
    fn hackers_delight_vectors_take_the_add_back() {
        const H: u64 = 1 << 63;
        const M: u64 = u64::MAX;
        // (dividend, divisor, the add-back gives its quotient)
        let vectors: &[([u64; 4], [u64; 4], bool)] = &[
            ([3, 0, 0, 0], [2, 0, 0, 0], false),
            ([3, 0, 0, 0], [3, 0, 0, 0], false),
            ([3, 0, 0, 0], [4, 0, 0, 0], false),
            ([0, 0, 0, 0], [M, 0, 0, 0], false),
            ([M, 0, 0, 0], [1, 0, 0, 0], false),
            ([M, 0, 0, 0], [M, 0, 0, 0], false),
            ([M, 0, 0, 0], [3, 0, 0, 0], false),
            ([M, M, 0, 0], [1, 0, 0, 0], false),
            ([M, M, 0, 0], [M, 0, 0, 0], false),
            ([M, M - 1, 0, 0], [M, 0, 0, 0], false),
            (
                [0x5678 << 32, 0x1234 << 32, 0, 0],
                [0x9abc << 32, 0, 0, 0],
                false,
            ),
            ([0, 0, 0, 0], [0, 1, 0, 0], false),
            ([0, 7, 0, 0], [0, 3, 0, 0], false),
            ([5, 7, 0, 0], [0, 3, 0, 0], false),
            ([0, 6, 0, 0], [0, 2, 0, 0], false),
            ([H, 0, 0, 0], [(1 << 62) + 1, 0, 0, 0], false),
            ([0, H, 0, 0], [(1 << 62) + 1, 0, 0, 0], false),
            ([0, H, 0, 0], [1, 1 << 62, 0, 0], false),
            (
                [0x789a << 32, 0xbcde << 32, 0, 0],
                [0x789a << 32, 0xbcde << 32, 0, 0],
                false,
            ),
            (
                [(0x789a << 32) + 1, 0xbcde << 32, 0, 0],
                [0x789a << 32, 0xbcde << 32, 0, 0],
                false,
            ),
            (
                [(0x789a << 32) - 1, 0xbcde << 32, 0, 0],
                [0x789a << 32, 0xbcde << 32, 0, 0],
                false,
            ),
            (
                [0xffff_ffff, 0xffff_ffff, 0, 0],
                [0xffff_ffff, 0xffff_ffff, 0, 0],
                false,
            ),
            ([0xffff_ffff, 0xffff_ffff, 0, 0], [0, 1 << 32, 0, 0], false),
            (
                [0x89ab << 32, 0x4567 << 32, 0x123 << 32, 0],
                [0, 1, 0, 0],
                false,
            ),
            // "The first q̂ can be b + 1."
            (
                [0, 0xffff_fffe, 1 << 31, 0],
                [0xffff_ffff, 1 << 31, 0, 0],
                false,
            ),
            ([0, M - 1, H, 0], [M, H, 0, 0], false),
            // "Add back required."
            ([3, 0, H, 0], [1, 0, 1 << 61, 0], true),
            ([3, 0, 1 << 31, 0], [1, 0, 1 << 29, 0], true),
            ([0, 0, 1 << 31, (1 << 31) - 1], [1, 0, 1 << 31, 0], true),
            ([0, 0, H, H - 1], [1, 0, H, 0], true),
            // "The multiply-subtract quantity cannot be treated as signed."
            // The first and the third take the add-back too.
            (
                [0, 0xffff_fffe, 0, 1 << 31],
                [0xffff_ffff, 0, 1 << 31, 0],
                true,
            ),
            ([0, M - 1, 0, H], [0xffff_ffff, 0, H, 0], false),
            ([0, M - 1, 0, H], [M, 0, H, 0], true),
        ];
        let words = |w: &[u64; 4]| w.iter().rposition(|&x| x != 0).map_or(0, |i| i + 1);
        let mut add_backs = 0;
        for (i, (u, v, add_back)) in vectors.iter().enumerate() {
            let n = U256::from_limbs(*u);
            let d = U256::from_limbs(*v);
            if d.is_zero() {
                continue;
            }
            // Straight into Knuth where its domain allows it (as many words
            // in the dividend as in the divisor): the fast ways of `div_rem`
            // would take half of them otherwise.
            if words(u) >= words(v) {
                assert_eq!(
                    n.div_rem_knuth(&d),
                    div_rem_bitwise(&n, &d),
                    "vector {i}: {u:?} / {v:?}"
                );
            }
            check_division(&n, &d);
            if *add_back {
                // Divided by Knuth's long branch above (the dividend as long
                // as the divisor, two words or more), the one with the
                // add-back, and again with threshold 0 in `check_division`.
                assert!(words(u) >= words(v) && words(v) >= 2, "vector {i}");
                add_backs += 1;
            }
        }
        assert_eq!(add_backs, 6);
        // The vector worked by hand, by number.
        let (q, r) = U256::from_limbs([3, 0, H, 0])
            .div_rem(&U256::from_limbs([1, 0, 1 << 61, 0]))
            .unwrap();
        assert_eq!(q, U256::from(3u64));
        assert_eq!(r, U256::from_limbs([0, 0, 1 << 61, 0]));
    }

    #[test]
    fn div_round_rounds_once_and_only_with_a_remainder() {
        let n = U256::mul(u128::MAX, 3);
        let d = U256::from(u128::MAX);
        assert_eq!(n.div_round(&d, true), Some(U256::from(3u64)));
        assert_eq!(n.div_round(&d, false), Some(U256::from(3u64)));
        let n1 = n.checked_add(&U256::ONE).unwrap();
        assert_eq!(n1.div_round(&d, true), Some(U256::from(4u64)));
        assert_eq!(n1.div_round(&d, false), Some(U256::from(3u64)));
        // A quotient across the halves rounds up with its carry.
        let n = U256::from_parts(1, 0).wrapping_sub(&U256::ONE);
        assert_eq!(n.div_round(&U256::ONE, true), Some(n));
        let n = U256::from_parts(2, 1);
        assert_eq!(
            n.div_round(&U256::from(2u64), true),
            Some(U256::from_parts(1, 1))
        );
        assert_eq!(U256::MAX.div_round(&U256::ZERO, true), None);
        assert_eq!(U256::MAX.div_round(&U256::MAX, true), Some(U256::ONE));
    }

    /// `mul_div_floor` and `mul_div_ceil` against the u128 arithmetic where
    /// the product fits, and against `q·d + r = a·b, r < d` where it does
    /// not: the characterisation of the division, which holds no matter how
    /// the quotient was found. A refusal must be a quotient of 2¹²⁸ or more:
    /// a 256/128 long division that gives up when its remainder reaches
    /// 2¹²⁷, instead of carrying the bit, refuses 1,178,076 of 5 million
    /// random triples, every one with a divisor of 2¹²⁷ or more (the last
    /// asserts are such).
    #[test]
    fn mul_div_is_the_quotient_of_the_wide_product() {
        let mut x = Xorshift(0x0DE1_7A00_A000_0002);
        let (mut wide, mut refused) = (0u32, 0u32);
        for _ in 0..200_000 {
            let (a, b, d) = (x.sized_u128(), x.sized_u128(), x.sized_u128());
            let (floor, ceil) = (mul_div_floor(a, b, d), mul_div_ceil(a, b, d));
            if d == 0 {
                assert_eq!((floor, ceil), (None, None));
                continue;
            }
            if let Some(p) = a.checked_mul(b) {
                assert_eq!(floor, Some(p / d));
                assert_eq!(ceil, p.checked_div(d).map(|_| p.div_ceil(d)));
                continue;
            }
            wide += 1;
            let p = U256::mul(a, b);
            let Some(q) = floor else {
                // Refused: the quotient is 2¹²⁸ or more, `2¹²⁸·d ≤ a·b`.
                assert!(U256::from_parts(d, 0) <= p, "{a} {b} {d}");
                assert_eq!(ceil, None);
                refused += 1;
                continue;
            };
            let qd = U256::mul(q, d);
            let r = p.checked_sub(&qd).expect("q·d ≤ a·b");
            assert!(r < U256::from(d), "{a} {b} {d}");
            let exact = r.is_zero();
            assert_eq!(ceil, if exact { Some(q) } else { q.checked_add(1) });
        }
        assert!(
            wide > 50_000 && refused > 10_000,
            "wide {wide}, refused {refused}"
        );
        // Divisors past 2¹²⁷ with a quotient that fits.
        assert_eq!(
            mul_div_floor(u128::MAX, u128::MAX - 1, u128::MAX),
            Some(u128::MAX - 1)
        );
        assert_eq!(
            mul_div_ceil(u128::MAX, u128::MAX, u128::MAX),
            Some(u128::MAX)
        );
        assert_eq!(mul_div_floor(u128::MAX, u128::MAX, u128::MAX - 1), None);
        assert_eq!(mul_div_ceil(u128::MAX, 2, 2), Some(u128::MAX));
        // A ceiling one past a u128.
        assert_eq!(mul_div_floor(u128::MAX, 3, 3), Some(u128::MAX));
        assert_eq!(mul_div_ceil(u128::MAX, u128::MAX, u128::MAX - 1), None);
    }

    #[test]
    fn wide_arithmetic_agrees_with_u128_where_it_fits() {
        for (a, b, d) in [
            (7u128, 9u128, 4u128),
            (u64::MAX as u128, 3, 7),
            (1 << 100, 1 << 20, 1 << 60),
        ] {
            assert_eq!(mul_div_floor(a, b, d), Some(a * b / d));
            assert_eq!(mul_div_ceil(a, b, d), Some((a * b).div_ceil(d)));
        }
        // A curve's liquidity near 4e32 times 40e9 lamports, over 2⁶⁴.
        let liq = 411_365_071_503_931_768_634_891_457_527_794u128;
        assert!(40_000_000_000u128.checked_mul(liq).is_none());
        let q64 = 1u128 << 64;
        let got = mul_div_floor(40_000_000_000, liq, q64).unwrap();
        assert_eq!(
            got,
            (U256::mul(40_000_000_000, liq).shr(64)).try_u128().unwrap()
        );
        assert!(mul_div_floor(u128::MAX, u128::MAX, 1).is_none());
        assert_eq!(mul_div_floor(5, 5, 0), None);
    }
}
