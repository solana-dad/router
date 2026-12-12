//! The address derivations (feature `alloc`) for ANY program id:
//! the config and the `programdata` of a deploy of `swap`, and the
//! primitives needed to compute them — SHA-256 and the membership
//! test for the ed25519 curve — written here, because the crate
//! depends on nothing.
//!
//! **Why they are needed.** The program is multi-deploy (SPEC §2.1): the same
//! ELF runs at N addresses, one per operator, and each address has its own
//! config, `[b"config"]` under ITS id. [`crate::consts::PROGRAM_ID`] and
//! [`crate::consts::CONFIG_PDA`] remain the reference deploy;
//! whoever works on another deploy — an operator's router, the admin
//! tools, a wallet with [`crate::describe::describe_for`] — derives
//! them from here.
//!
//! **The program does not go through here.** On-chain the sha256 is a syscall and
//! the curve test is done by `sol_try_find_program_address`
//! (`program/swap/src/sys.rs`); this module is the same arithmetic
//! off-chain, and the bench compares it with that of `solana-address` on
//! random ids (`swap_multi_deploy.rs`).
//!
//! No allocations and no panic on any input, except
//! [`config_pda`] and [`program_data`] in the case of probability 2⁻²⁵⁶ in which
//! no bump falls off the curve (the same panic as
//! `Address::find_program_address`); [`find_program_address`] returns it
//! as `None`.

use crate::consts::{BPF_LOADER_UPGRADEABLE, CONFIG_SEED, PDA_MARKER};

/// How many seeds a derivation allows (the runtime's `MAX_SEEDS`), bump
/// excluded.
pub const MAX_SEEDS: usize = 16;
/// The maximum length of a seed (the runtime's `MAX_SEED_LEN`).
pub const MAX_SEED_LEN: usize = 32;

// ---------------------------------------------------------------------------
// The addresses of a deploy
// ---------------------------------------------------------------------------

/// The config of a deploy: the PDA `[b"config"]` under `program_id`, with the
/// canonical bump. It is the address `INIT_CONFIG` accepts (SPEC §12.4) and the
/// bump it writes into the config (`OFF_CONFIG_BUMP`).
///
/// # Panics
///
/// If no bump falls off the curve (probability 2⁻²⁵⁶).
pub fn config_pda(program_id: &[u8; 32]) -> ([u8; 32], u8) {
    find_program_address(&[CONFIG_SEED], program_id).expect("no bump for the config")
}

/// The `programdata` of a deploy: the PDA `[program_id]` under the upgradeable
/// loader. `INIT_CONFIG` reads the upgrade authority from it.
///
/// # Panics
///
/// Same as [`config_pda`].
pub fn program_data(program_id: &[u8; 32]) -> ([u8; 32], u8) {
    find_program_address(&[program_id], &BPF_LOADER_UPGRADEABLE)
        .expect("no bump for the programdata")
}

/// The derivation the program VERIFIES at every instruction (SPEC §5
/// point 2): `sha256(b"config" ‖ [bump] ‖ program_id ‖
/// "ProgramDerivedAddress")`, with the bump read from the config, without the
/// curve test. With the canonical bump it is [`config_pda`].
pub fn config_address(program_id: &[u8; 32], bump: u8) -> [u8; 32] {
    derive_address(&[CONFIG_SEED, &[bump]], program_id)
}

// ---------------------------------------------------------------------------
// The derivations
// ---------------------------------------------------------------------------

/// `sha256(seed₀ ‖ … ‖ seedₙ ‖ program_id ‖ "ProgramDerivedAddress")`:
/// the derivation of `create_program_address` WITHOUT the rejection of points
/// on the curve, and without the limits on the seeds.
pub fn derive_address(seeds: &[&[u8]], program_id: &[u8; 32]) -> [u8; 32] {
    let mut h = Sha256::new();
    for s in seeds {
        h.update(s);
    }
    h.update(program_id);
    h.update(PDA_MARKER);
    h.finalize()
}

/// `create_program_address`: the derivation, if it falls OFF the curve and the
/// seeds are within the runtime's limits (at most [`MAX_SEEDS`], each at
/// most [`MAX_SEED_LEN`] bytes); otherwise `None`.
pub fn create_program_address(seeds: &[&[u8]], program_id: &[u8; 32]) -> Option<[u8; 32]> {
    if seeds.len() > MAX_SEEDS || seeds.iter().any(|s| s.len() > MAX_SEED_LEN) {
        return None;
    }
    let a = derive_address(seeds, program_id);
    (!is_on_curve(&a)).then_some(a)
}

/// `find_program_address`: the first bump from 255 down (to 1, like the
/// runtime: `try_find_program_address` of `solana-address` does not try 0)
/// whose derivation falls off the curve, with the address. `None` if the
/// seeds are beyond the limits (with the bump, at most [`MAX_SEEDS`]) or if no
/// bump works.
pub fn find_program_address(seeds: &[&[u8]], program_id: &[u8; 32]) -> Option<([u8; 32], u8)> {
    if seeds.len() >= MAX_SEEDS || seeds.iter().any(|s| s.len() > MAX_SEED_LEN) {
        return None;
    }
    let n = seeds.len() + 1;
    for bump in (1..=u8::MAX).rev() {
        let b = [bump];
        let mut with_bump: [&[u8]; MAX_SEEDS] = [&[]; MAX_SEEDS];
        with_bump[..seeds.len()].copy_from_slice(seeds);
        with_bump[seeds.len()] = &b;
        if let Some(a) = create_program_address(&with_bump[..n], program_id) {
            return Some((a, bump));
        }
    }
    None
}

// ---------------------------------------------------------------------------
// SHA-256 (FIPS 180-4), streaming, without allocating
// ---------------------------------------------------------------------------

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

const H0: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

/// The state of a hash in progress: the eight words, the partial block and the
/// length of the data.
struct Sha256 {
    h: [u32; 8],
    block: [u8; 64],
    filled: usize,
    len: u64,
}

impl Sha256 {
    fn new() -> Sha256 {
        Sha256 {
            h: H0,
            block: [0; 64],
            filled: 0,
            len: 0,
        }
    }

    fn update(&mut self, mut d: &[u8]) {
        self.len = self.len.wrapping_add(d.len() as u64);
        while !d.is_empty() {
            let take = (64 - self.filled).min(d.len());
            self.block[self.filled..self.filled + take].copy_from_slice(&d[..take]);
            self.filled += take;
            d = &d[take..];
            if self.filled == 64 {
                let b = self.block;
                self.compress(&b);
                self.filled = 0;
            }
        }
    }

    fn finalize(mut self) -> [u8; 32] {
        let bits = self.len.wrapping_mul(8);
        self.block[self.filled] = 0x80;
        self.block[self.filled + 1..].fill(0);
        if self.filled >= 56 {
            let b = self.block;
            self.compress(&b);
            self.block = [0; 64];
        }
        self.block[56..].copy_from_slice(&bits.to_be_bytes());
        let b = self.block;
        self.compress(&b);
        let mut out = [0u8; 32];
        for (o, w) in out.as_chunks_mut::<4>().0.iter_mut().zip(self.h) {
            *o = w.to_be_bytes();
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (wi, c) in w.iter_mut().zip(block.as_chunks::<4>().0) {
            *wi = u32::from_be_bytes(*c);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let mut v = self.h;
        for (k, wi) in K.iter().zip(w) {
            let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
            let ch = (v[4] & v[5]) ^ (!v[4] & v[6]);
            let t1 = v[7]
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(*k)
                .wrapping_add(wi);
            let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
            let maj = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
            let t2 = s0.wrapping_add(maj);
            v = [
                t1.wrapping_add(t2),
                v[0],
                v[1],
                v[2],
                v[3].wrapping_add(t1),
                v[4],
                v[5],
                v[6],
            ];
        }
        for (a, b) in self.h.iter_mut().zip(v) {
            *a = a.wrapping_add(b);
        }
    }
}

/// The SHA-256 of several slices in a row, as if they were concatenated: what
/// `sol_sha256` computes on-chain.
pub fn sha256v(parts: &[&[u8]]) -> [u8; 32] {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p);
    }
    h.finalize()
}

// ---------------------------------------------------------------------------
// The ed25519 curve: Euler's criterion, mod p = 2²⁵⁵ − 19
// ---------------------------------------------------------------------------

/// A field element mod p in radix 2⁵¹: five limbs, little-endian. Between
/// operations every limb stays below 2⁵⁴ (what [`mul`] and [`square`]
/// accept: their outputs are below 2⁵², a sum of two below 2⁵³); only
/// [`canonical`] reduces fully.
type Fe = [u64; 5];

const MASK51: u64 = (1 << 51) - 1;

const ONE: Fe = [1, 0, 0, 0, 0];

/// `d = −121665 / 121666 mod p`, the curve constant (the test recomputes
/// it).
const D: Fe = [
    0x3_4dca_1359_78a3,
    0x1_a828_3b15_6ebd,
    0x5_e7a2_6001_c029,
    0x7_39c6_63a0_3cbb,
    0x5_2036_cee2_b6ff,
];

/// The 255 low bits of a little-endian key as a field element (the sign
/// bit dropped, as `CompressedEdwardsY` drops it). A value in `[p, 2²⁵⁵)`
/// is not reduced: the arithmetic is mod p anyway.
fn from_bytes(b: &[u8; 32]) -> Fe {
    let load = |i: usize| {
        let mut w = [0u8; 8];
        w.copy_from_slice(&b[i..i + 8]);
        u64::from_le_bytes(w)
    };
    [
        load(0) & MASK51,
        (load(6) >> 3) & MASK51,
        (load(12) >> 6) & MASK51,
        (load(19) >> 1) & MASK51,
        (load(24) >> 12) & MASK51,
    ]
}

/// The 128-bit columns of a product carried back into 51-bit limbs, the
/// carry out of the top limb folded in as `· 19` (2²⁵⁵ ≡ 19). The top
/// column has no `· 19` term, so for limbs below 2⁵⁴ its carry stays below
/// 2⁶⁰ and `carry · 19` fits a u64.
fn carry(c: [u128; 5]) -> Fe {
    let [c0, mut c1, mut c2, mut c3, mut c4] = c;
    c1 += c0 >> 51;
    c2 += c1 >> 51;
    c3 += c2 >> 51;
    c4 += c3 >> 51;
    let mut l = [
        (c0 as u64) & MASK51,
        (c1 as u64) & MASK51,
        (c2 as u64) & MASK51,
        (c3 as u64) & MASK51,
        (c4 as u64) & MASK51,
    ];
    l[0] += ((c4 >> 51) as u64) * 19;
    l[1] += l[0] >> 51;
    l[0] &= MASK51;
    l
}

fn m(a: u64, b: u64) -> u128 {
    u128::from(a) * u128::from(b)
}

fn mul(a: &Fe, b: &Fe) -> Fe {
    let [a0, a1, a2, a3, a4] = *a;
    let [b0, b1, b2, b3, b4] = *b;
    let (b1, b2, b3, b4, b1_19, b2_19, b3_19, b4_19) =
        (b1, b2, b3, b4, b1 * 19, b2 * 19, b3 * 19, b4 * 19);
    carry([
        m(a0, b0) + m(a4, b1_19) + m(a3, b2_19) + m(a2, b3_19) + m(a1, b4_19),
        m(a1, b0) + m(a0, b1) + m(a4, b2_19) + m(a3, b3_19) + m(a2, b4_19),
        m(a2, b0) + m(a1, b1) + m(a0, b2) + m(a4, b3_19) + m(a3, b4_19),
        m(a3, b0) + m(a2, b1) + m(a1, b2) + m(a0, b3) + m(a4, b4_19),
        m(a4, b0) + m(a3, b1) + m(a2, b2) + m(a1, b3) + m(a0, b4),
    ])
}

/// [`mul`] of `a` by itself, the symmetric terms counted once and doubled.
fn square(a: &Fe) -> Fe {
    let [a0, a1, a2, a3, a4] = *a;
    let (a3_19, a4_19) = (a3 * 19, a4 * 19);
    carry([
        m(a0, a0) + 2 * (m(a1, a4_19) + m(a2, a3_19)),
        m(a3, a3_19) + 2 * (m(a0, a1) + m(a2, a4_19)),
        m(a1, a1) + 2 * (m(a0, a2) + m(a4, a3_19)),
        m(a4, a4_19) + 2 * (m(a0, a3) + m(a1, a2)),
        m(a2, a2) + 2 * (m(a0, a4) + m(a1, a3)),
    ])
}

/// `a` squared `n` times.
fn square_n(a: &Fe, n: u32) -> Fe {
    let mut x = *a;
    for _ in 0..n {
        x = square(&x);
    }
    x
}

fn add(a: &Fe, b: &Fe) -> Fe {
    let mut r = [0u64; 5];
    for i in 0..5 {
        r[i] = a[i] + b[i];
    }
    r
}

/// Limbs brought back below 2⁵² without changing the value mod p.
fn weak_reduce(l: Fe) -> Fe {
    let c = [l[0] >> 51, l[1] >> 51, l[2] >> 51, l[3] >> 51, l[4] >> 51];
    [
        (l[0] & MASK51) + c[4] * 19,
        (l[1] & MASK51) + c[0],
        (l[2] & MASK51) + c[1],
        (l[3] & MASK51) + c[2],
        (l[4] & MASK51) + c[3],
    ]
}

/// `a − b` as `a + 16p − b` (no limb of `b` reaches 16 · 2⁵¹), weakly
/// reduced.
fn sub(a: &Fe, b: &Fe) -> Fe {
    const P16_LOW: u64 = 16 * ((1 << 51) - 19);
    const P16: u64 = 16 * MASK51;
    weak_reduce([
        a[0] + P16_LOW - b[0],
        a[1] + P16 - b[1],
        a[2] + P16 - b[2],
        a[3] + P16 - b[3],
        a[4] + P16 - b[4],
    ])
}

/// The unique representative below p, as limbs below 2⁵¹.
fn canonical(a: &Fe) -> Fe {
    let mut l = weak_reduce(*a);
    // `q` is 1 exactly when the value is at least p, i.e. value + 19 ≥ 2²⁵⁵.
    let mut q = (l[0] + 19) >> 51;
    for limb in &l[1..] {
        q = (limb + q) >> 51;
    }
    l[0] += 19 * q;
    for i in 0..4 {
        l[i + 1] += l[i] >> 51;
        l[i] &= MASK51;
    }
    l[4] &= MASK51;
    l
}

/// `z^((p − 1) / 2) = z^(2²⁵⁴ − 10)`: the addition chain of ref10's
/// `pow22501` to `z^(2²⁵⁰ − 1)`, four squarings, times `z⁶`. 254 squarings
/// and 12 multiplications, where square-and-multiply over the exponent's
/// bits costs about 500 multiplications.
fn pow_half(z: &Fe) -> Fe {
    let z2 = square(z);
    let z9 = mul(z, &square_n(&z2, 2));
    let z11 = mul(&z2, &z9);
    let z_5_0 = mul(&z9, &square(&z11)); // z^(2⁵ − 1)
    let z_10_0 = mul(&square_n(&z_5_0, 5), &z_5_0);
    let z_20_0 = mul(&square_n(&z_10_0, 10), &z_10_0);
    let z_40_0 = mul(&square_n(&z_20_0, 20), &z_20_0);
    let z_50_0 = mul(&square_n(&z_40_0, 10), &z_10_0);
    let z_100_0 = mul(&square_n(&z_50_0, 50), &z_50_0);
    let z_200_0 = mul(&square_n(&z_100_0, 100), &z_100_0);
    let z_250_0 = mul(&square_n(&z_200_0, 50), &z_50_0);
    let z6 = mul(&z2, &square(&z2));
    mul(&square_n(&z_250_0, 4), &z6)
}

/// **The key is a point of the ed25519 curve**, as
/// `CompressedEdwardsY::decompress().is_some()`: `y` (without the sign bit)
/// is a valid coordinate iff `(y² − 1)/(d·y² + 1)` is a square, i.e. iff
/// `((y² − 1)·(d·y² + 1))^((p−1)/2) ∈ {0, 1}` (`d·y² + 1` is never 0: `d`
/// is not a square and −1 is).
pub fn is_on_curve(key: &[u8; 32]) -> bool {
    let y = from_bytes(key);
    let yy = square(&y);
    let u = sub(&yy, &ONE);
    let v = add(&mul(&D, &yy), &ONE);
    let e = canonical(&pow_half(&mul(&u, &v)));
    e == [0; 5] || e == ONE
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::consts::{
        CONFIG_BUMP, CONFIG_PDA, PROGRAM_DATA, PROGRAM_DATA_BUMP, PROGRAM_ID, SYSTEM_PROGRAM,
    };

    fn from_u64(x: u64) -> Fe {
        [x & MASK51, x >> 51, 0, 0, 0]
    }

    /// `base^exp` by square-and-multiply over the bits of `exp` (32 bytes,
    /// little-endian): the slow reference [`pow_half`] is held to.
    fn pow_bits(base: &Fe, exp: &[u8; 32]) -> Fe {
        let mut acc = ONE;
        for byte in exp.iter().rev() {
            for bit in (0..8).rev() {
                acc = square(&acc);
                if (byte >> bit) & 1 == 1 {
                    acc = mul(&acc, base);
                }
            }
        }
        acc
    }

    /// `p − k` as 32 little-endian bytes, for small `k`.
    fn p_minus(k: u8) -> [u8; 32] {
        let mut b = [0xffu8; 32];
        b[0] = 0xed - k;
        b[31] = 0x7f;
        b
    }

    fn hex32(s: &str) -> [u8; 32] {
        let mut out = [0u8; 32];
        for (i, o) in out.iter_mut().enumerate() {
            *o = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap();
        }
        out
    }

    #[test]
    fn sha256_is_sha256() {
        // FIPS 180-2, "abc".
        let abc: [u8; 32] = [
            0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae,
            0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61,
            0xf2, 0x00, 0x15, 0xad,
        ];
        assert_eq!(sha256v(&[b"abc"]), abc);
        // In pieces it is the same hash.
        assert_eq!(sha256v(&[b"a", b"", b"bc"]), abc);
        // The empty string.
        let empty: [u8; 32] = [
            0xe3, 0xb0, 0xc4, 0x42, 0x98, 0xfc, 0x1c, 0x14, 0x9a, 0xfb, 0xf4, 0xc8, 0x99, 0x6f,
            0xb9, 0x24, 0x27, 0xae, 0x41, 0xe4, 0x64, 0x9b, 0x93, 0x4c, 0xa4, 0x95, 0x99, 0x1b,
            0x78, 0x52, 0xb8, 0x55,
        ];
        assert_eq!(sha256v(&[]), empty);
        // FIPS 180-2, the 448 bits in two blocks: the padding that spills over.
        let two = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        let want: [u8; 32] = [
            0x24, 0x8d, 0x6a, 0x61, 0xd2, 0x06, 0x38, 0xb8, 0xe5, 0xc0, 0x26, 0x93, 0x0c, 0x3e,
            0x60, 0x39, 0xa3, 0x3c, 0xe4, 0x59, 0x64, 0xff, 0x21, 0x67, 0xf6, 0xec, 0xed, 0xd4,
            0x19, 0xdb, 0x06, 0xc1,
        ];
        assert_eq!(sha256v(&[two]), want);
        let (a, b) = two.split_at(33);
        assert_eq!(sha256v(&[a, b]), want);
    }

    #[test]
    fn the_curve_constants_are_recomputed() {
        // 121666⁻¹ = 121666^(p − 2).
        let inv = pow_bits(&from_u64(121_666), &p_minus(2));
        assert_eq!(canonical(&mul(&inv, &from_u64(121_666))), ONE);
        assert_eq!(
            canonical(&mul(&sub(&[0; 5], &from_u64(121_665)), &inv)),
            canonical(&D)
        );
        assert_eq!(canonical(&D), D);
    }

    /// The addition chain is the exponent `(p − 1) / 2`, on values of every
    /// size, zero and one included.
    #[test]
    fn the_chain_is_the_half_exponent() {
        // (p − 1) / 2 = 2²⁵⁴ − 10.
        let mut half = [0xffu8; 32];
        half[0] = 0xf6;
        half[31] = 0x3f;
        let mut z = from_u64(3);
        for _ in 0..24 {
            assert_eq!(canonical(&pow_half(&z)), canonical(&pow_bits(&z, &half)));
            z = add(&square(&z), &from_u64(7));
        }
        assert_eq!(canonical(&pow_half(&[0; 5])), [0; 5]);
        assert_eq!(canonical(&pow_half(&ONE)), ONE);
    }

    /// The representative below p: p itself is 0, p + 1 is 1, 2²⁵⁵ − 1 is
    /// 18, and a value just under p stays as it is.
    #[test]
    fn canonical_reduces_the_values_at_and_past_p() {
        let p_plus = |k: u8| {
            let mut b = p_minus(0);
            b[0] = 0xed + k;
            from_bytes(&b)
        };
        assert_eq!(canonical(&p_plus(0)), [0; 5]);
        assert_eq!(canonical(&p_plus(1)), ONE);
        assert_eq!(canonical(&p_plus(18)), from_u64(18));
        let below = from_bytes(&p_minus(1));
        assert_eq!(canonical(&below), below);
        assert_eq!(canonical(&sub(&[0; 5], &ONE)), below);
    }

    /// Keys whose answer Python's integers computed with Euler's criterion
    /// (`pow(u·v, (p − 1)/2, p) ∈ {0, 1}`): 40 random, 20 SHA-256 outputs,
    /// and y = p − 1, p, p + 1, 2²⁵⁵ − 1, 0, 1, 2, 19 and p + 1 with the sign
    /// bit. 38 of the 69 are on the curve.
    #[test]
    fn the_curve_check_agrees_with_big_integers() {
        let vectors: [(&str, bool); 69] = [
            (
                "593ba9cd0abbd4fe415466535b40a0f22c2a64c37400c990834b53709ac82b31",
                false,
            ),
            (
                "584a4c1bc117ad0f154451e1dce2644bac0e746222d8bc658f8bfa0a8b6b2ed3",
                true,
            ),
            (
                "9a36ca11cd8f55c7e14e9b97dff3ad9b6a8535ac89e5676e1950027c7c8abadd",
                true,
            ),
            (
                "472906a4b887146927c88a6cbb7d91448c37962f69a54c583e13d14a44ad430d",
                true,
            ),
            (
                "f70786a92639a2e142ad0a003725dbb0e092e79e86ae1cabd4870984cb2f39f6",
                false,
            ),
            (
                "6521c58cb72491903f0709fdee04e778d08efbdbc7eb66801b02f92423540028",
                false,
            ),
            (
                "c392c7e0b8b0ec69c39e09e89a929a7ac9963a74607281581cf6be24848e31b3",
                true,
            ),
            (
                "f3b67ca4babae5dff867be33fab4ee930c4cf85a66fe741effc23abaa43c69aa",
                false,
            ),
            (
                "bdc18ecd86516a5fe7022f745d05b73d8aa870b4dfc20b163d508898d1365643",
                false,
            ),
            (
                "dded798f0cfa5c3fc0639c1c69078345bf264e935eec750602306b0080409a61",
                true,
            ),
            (
                "f48ca717b917abd39febbcbebaf9e073cebd1da5f40a8cd7170d9a8bd00290f7",
                false,
            ),
            (
                "7d62f7aacbe1da58611e16d0ef7015f927a471517945263812b9bcf592013758",
                false,
            ),
            (
                "ce89efa41bb0ed3cc40e8738b74bba8632f02c7fcdd162a2c7af35178fa14054",
                true,
            ),
            (
                "fc353fcc45c38a233ce13d5db8d3dcc2cbe704997207d187f294f36bcd80a337",
                true,
            ),
            (
                "8def446b6b02de342ef67d3aca79e6492bf7e5732fc8c912dac46475ce9b9f70",
                true,
            ),
            (
                "a6d765eec376860cce2e5150743cdd7eb6a0cc26af58327c6dbd4bb9bd0095f5",
                false,
            ),
            (
                "de213970d9c977aaf44d8572523dae30400252f06092710960fc2d0f2a4279d3",
                true,
            ),
            (
                "05f5a18eecd35dcd01909629ac502a7df40c6b8fa8787269aabaa8b586e42dda",
                true,
            ),
            (
                "db3a1c2e1e4652ac386aa2038d4ae4cf001d673bf7211181cf5da15e07239a17",
                true,
            ),
            (
                "de0f469791717607e164d1a69a057610725f6840b5f9e12b23ac1d7c57e47e35",
                false,
            ),
            (
                "98c42e98c004203b1d1580bd58d0911b9df1c4ebc6f537850285d962485d9203",
                false,
            ),
            (
                "484af5ef593145e44c5603f9b8209b3c1d64eb1aea4a65b57cab5b676ebbf52a",
                false,
            ),
            (
                "8c7070a0e6e0970feb8ec7ae85c9bb381f85e4ffe970e3eb1ca355324ba3a5b2",
                true,
            ),
            (
                "ca07a317e7f04af7e3a56c04c9900768fe595e1317c3fcd843dccf57c1133a72",
                false,
            ),
            (
                "3c28592feda19e25644c455c17016ce67e4a18e792efbafbdbc23a4caf8e6041",
                false,
            ),
            (
                "c21d5e61abbe744c0b57bc5831083102030284b73021bddf2d695f51a0438e3a",
                true,
            ),
            (
                "af4df6d72d048089b3599fce247d2bb2fd8f2db589ce3256f7d0fb1468d04781",
                false,
            ),
            (
                "4922f0217387fb9f37977e457a4561aed798936284a19877956d44b0c223d2d4",
                false,
            ),
            (
                "8d1c5fd287d5ebe6e826b0fed1b99f3cb1bffc64a8bc06957a54565fe4d20ce3",
                false,
            ),
            (
                "e56fc966fa37b7bb42438f2daf5aaaf399074bb90bc1ed8135ba84eba012e68e",
                true,
            ),
            (
                "c1fc90e69f627d249489a6595e38d5018be747793bc5c962f74a101f4789efc5",
                false,
            ),
            (
                "828bac7967b5422df9e38623f4235e043bf213d180e0681474f0de6913e93cdc",
                false,
            ),
            (
                "cfca16715f8dd7b3c6ba06d79938c3e0bf1ced69d97fe5d8a50e5768b335e285",
                true,
            ),
            (
                "75e7fce6878a109c5658cda7cb2c756719c1ddeb38875a8a2f4473dfbb175605",
                false,
            ),
            (
                "48d3291793be66125a519d0a595d4d96637724cffd66b96b07faee7321169943",
                true,
            ),
            (
                "f73f5686315a7f7d677e14ac06dbd375cb9542890fa202ea345221ba2f1e3677",
                true,
            ),
            (
                "4a3fcfade456feaa013e0521f481b653dfefd890496aeff6fbbae9f1260bb58a",
                false,
            ),
            (
                "4150f7694422bff18b771813bfa0d220e1dd15cfb7db9472e5c05f84f8e6b134",
                false,
            ),
            (
                "92becb29986bb328ec77e6f3394710d3e9d4580e9055ea50361350bf9a8365b1",
                true,
            ),
            (
                "c9b1a9f5023255b646fe95b7efbc0ca360e795b187676306c2cc4972a49f4c97",
                false,
            ),
            (
                "0dd921a9e8389574ef3dad25646b52934a419546e289b6d88c849f63bd37f251",
                true,
            ),
            (
                "a58bdbe02a602a74acc15d9c31993ab890500ad7dc67c273a1345bdb5fe0d013",
                true,
            ),
            (
                "91729c7b15082cf29dd4ed3c9a8fd0d69e695223aa456ab0daa501a0e4f02b49",
                true,
            ),
            (
                "128b6a5e62efea76ca7898f30bc63154b1fc3bd2f6f95cebd938d5d67d974636",
                false,
            ),
            (
                "dd989a2203f394500a90c06ba182d6016c6eec068a0c4531d2e006e8b833ff08",
                true,
            ),
            (
                "75048bbfc2d31c62b2bf77550999c4ee681d974d8a657827b6e91a684f907d61",
                false,
            ),
            (
                "65c16802dd346fc2c4e532089349748396fc272fd12e0f736baf9d55cfef8cee",
                true,
            ),
            (
                "980f830207c381fb44dd352cfac02578312c2db318b9c645ff32885790d76eba",
                true,
            ),
            (
                "1221c5fe635ff519774a92e136443dc3abbec3b11e1e4c7424d57fa517f880ab",
                true,
            ),
            (
                "b4b84bcd94f40fd5706645b994504f6a706d012678da13f530cee148cf8ee96f",
                false,
            ),
            (
                "c3406388e721e913130d368a79dd134788dc8d112ddcff277fd2cd129db8a17c",
                false,
            ),
            (
                "bdd9afe601c5a210dad15f225ba4ea1547833f698ae313de52b860a0de50ec80",
                true,
            ),
            (
                "b380206a45dc0b037a79d927e20ad7e4bd62e47f3d53bc168436fad0443c087b",
                true,
            ),
            (
                "b19787f5b451e9b1b033213d523fbbcfa41b57eb4de22e449585e80d4da14698",
                false,
            ),
            (
                "b4c69d62016e248d27a4ca3f5e33140d1d217890180f53cbc346fecb276cc509",
                false,
            ),
            (
                "6d841e86964d29b85fd4a49a00dc4df76fb6e276bb4ab0a8e24740f177055016",
                false,
            ),
            (
                "029bfacee388120a2071c65a314d47458afca5559151b5d216ac00c48a08b98a",
                true,
            ),
            (
                "02b731b81070d0637d57bae6ef9219c080a10c12c9f7e09e6509ea5beb7066ed",
                false,
            ),
            (
                "59a3c296fd6e3a46fa32748546db679685b0df585f11b1ff19461ab5bec01a7f",
                true,
            ),
            (
                "5aeb78eabd78d95570e9ae1c7aec0e0b19495f8dc21f6b4283aeadb1b4654fda",
                true,
            ),
            (
                "ecffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
                true,
            ),
            (
                "edffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
                true,
            ),
            (
                "eeffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
                true,
            ),
            (
                "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
                true,
            ),
            (
                "0000000000000000000000000000000000000000000000000000000000000000",
                true,
            ),
            (
                "0100000000000000000000000000000000000000000000000000000000000000",
                true,
            ),
            (
                "0200000000000000000000000000000000000000000000000000000000000000",
                false,
            ),
            (
                "1300000000000000000000000000000000000000000000000000000000000000",
                true,
            ),
            (
                "eeffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
                true,
            ),
        ];
        for (hex, want) in vectors {
            assert_eq!(is_on_curve(&hex32(hex)), want, "{hex}");
        }
    }

    #[test]
    fn the_curve_check_knows_the_base_point_and_a_pda() {
        // The ed25519 base point (y = 4/5) is on the curve; the key of the
        // System program (y = 0) too: x² = −1/1 has a root mod p.
        let mut base = [0x66u8; 32];
        base[0] = 0x58;
        assert!(is_on_curve(&base));
        assert!(is_on_curve(&SYSTEM_PROGRAM));
        // A real PDA is not.
        assert!(!is_on_curve(&CONFIG_PDA));
        assert!(!is_on_curve(&PROGRAM_DATA));
    }

    /// The reference deploy: the constants of `consts` are the derivations
    /// of `PROGRAM_ID`. The config is at the first bump tried, 255; for the
    /// `programdata` 255 falls on the curve, so the canonical one is 254.
    #[test]
    fn the_reference_deploy_is_the_derivation_of_its_program_id() {
        assert_eq!(config_pda(&PROGRAM_ID), (CONFIG_PDA, CONFIG_BUMP));
        assert_eq!(program_data(&PROGRAM_ID), (PROGRAM_DATA, PROGRAM_DATA_BUMP));
        assert_eq!((CONFIG_BUMP, PROGRAM_DATA_BUMP), (255, 254));
        assert_eq!(config_address(&PROGRAM_ID, CONFIG_BUMP), CONFIG_PDA);
        assert!(!is_on_curve(&config_address(&PROGRAM_ID, 255)));
        assert_eq!(
            create_program_address(&[&PROGRAM_ID, &[255]], &BPF_LOADER_UPGRADEABLE),
            None
        );
        assert_eq!(
            create_program_address(&[&PROGRAM_ID, &[254]], &BPF_LOADER_UPGRADEABLE),
            Some(PROGRAM_DATA)
        );
    }

    /// Another deploy has another config, and the bump is that of its id.
    #[test]
    fn another_program_id_has_its_own_config() {
        let other = [0x42u8; 32];
        let (cfg, bump) = config_pda(&other);
        assert_ne!(cfg, CONFIG_PDA);
        assert_eq!(config_address(&other, bump), cfg);
        assert!(!is_on_curve(&cfg));
        // The bumps above the canonical one all fall on the curve.
        for b in (0..=u8::MAX).filter(|&b| b > bump) {
            assert!(is_on_curve(&config_address(&other, b)), "bump {b}");
        }
        // The config of one id is not the derivation of the other.
        assert_ne!(config_address(&PROGRAM_ID, bump), cfg);
        let (pd, _) = program_data(&other);
        assert_ne!(pd, PROGRAM_DATA);
    }

    #[test]
    fn the_seed_limits_are_the_runtime_ones() {
        let long = [0u8; MAX_SEED_LEN + 1];
        assert_eq!(create_program_address(&[&long], &PROGRAM_ID), None);
        assert_eq!(find_program_address(&[&long], &PROGRAM_ID), None);
        let s: &[u8] = b"x";
        let many = [s; MAX_SEEDS];
        // Sixteen seeds plus the bump are seventeen: too many.
        assert_eq!(find_program_address(&many, &PROGRAM_ID), None);
        assert!(find_program_address(&many[..MAX_SEEDS - 1], &PROGRAM_ID).is_some());
    }
}
