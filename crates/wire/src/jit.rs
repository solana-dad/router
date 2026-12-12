//! **`JIT` routing** (SPEC §4.6.1): the candidates of a group priced at
//! execution, and the input shared among them.
//!
//! A group is two to [`MAX_JIT_MEMBERS`] venue steps on the same two legs,
//! each with a `JIT` predicate naming where its reserves are. When the
//! program reaches the group it reads every candidate's reserves as they
//! are in the slot it runs in, and [`split`] decides each candidate's
//! share of the running amount; a candidate with no share is not called.
//! The minimum stays where it was: the route's claims, and the group's rate
//! held on what all its candidates together took and paid.
//!
//! Kernel 1 ([`JIT_KERNEL_CP`](crate::consts::JIT_KERNEL_CP)) is a constant product `x · y` with a fee on
//! the input and one on what the curve gives, both in parts per million,
//! each rounded against the trader: what Raydium CPMM (no creator fee or a
//! creator fee on either side), Raydium AMM v4, PumpSwap and the bonding
//! curves of Pump.fun and LaunchLab charge, with their reserves read as
//! the module reads them ([`quote`]). A kernel only chooses: what a
//! candidate pays is what its venue's program pays, measured.
//!
//! Nothing here reads an account, allocates or panics; `no_std`.

use crate::consts::{JIT_PPM, MAX_JIT_MEMBERS};

/// A candidate, priced: its reserves as read at execution and its fees.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Cand {
    /// The input reserve.
    pub x: u64,
    /// The output reserve.
    pub y: u64,
    pub fee_in_ppm: u32,
    pub fee_out_ppm: u32,
}

const PPM: u64 = JIT_PPM as u64;

/// `⌈a · r / 10⁶⌉` for `r < 10⁶`, in `u64` alone: `a = q · 10⁶ + m`.
#[inline]
fn fee_up(a: u64, r: u32) -> u64 {
    let r = r as u64;
    (a / PPM) * r + ((a % PPM) * r).div_ceil(PPM)
}

/// `a · b` as `(high, low)` words, from 32-bit halves: SBF has no
/// 128-bit multiply.
#[inline]
fn mul_wide(a: u64, b: u64) -> (u64, u64) {
    const M: u64 = 0xFFFF_FFFF;
    let (a1, a0, b1, b0) = (a >> 32, a & M, b >> 32, b & M);
    let p00 = a0 * b0;
    let p01 = a0 * b1;
    let p10 = a1 * b0;
    let p11 = a1 * b1;
    let mid = (p00 >> 32) + (p01 & M) + (p10 & M);
    let lo = (mid << 32) | (p00 & M);
    let hi = p11 + (p01 >> 32) + (p10 >> 32) + (mid >> 32);
    (hi, lo)
}

/// `⌊(u1 · 2⁶⁴ + u0) / v⌋` for `u1 < v` (Hacker's Delight, `divlu`):
/// two 32-bit digits, each from one 64-bit division.
#[inline(never)]
fn div_wide(u1: u64, u0: u64, v: u64) -> u64 {
    const B: u64 = 1 << 32;
    let s = v.leading_zeros();
    let v = v << s;
    let (vn1, vn0) = (v >> 32, v & (B - 1));
    let un32 = if s == 0 {
        u1
    } else {
        (u1 << s) | (u0 >> (64 - s))
    };
    let un10 = u0 << s;
    let (un1, un0) = (un10 >> 32, un10 & (B - 1));
    let mut q1 = un32 / vn1;
    let mut rhat = un32 - q1 * vn1;
    while q1 >= B || q1 * vn0 > B * rhat + un1 {
        q1 -= 1;
        rhat += vn1;
        if rhat >= B {
            break;
        }
    }
    let un21 = un32
        .wrapping_mul(B)
        .wrapping_add(un1)
        .wrapping_sub(q1.wrapping_mul(v));
    let mut q0 = un21 / vn1;
    rhat = un21 - q0 * vn1;
    while q0 >= B || q0 * vn0 > B * rhat + un0 {
        q0 -= 1;
        rhat += vn1;
        if rhat >= B {
            break;
        }
    }
    (q1 << 32) | q0
}

/// `⌊a · b / d⌋`, `None` past a `u64` or for `d = 0`.
#[inline(never)]
pub fn mul_div(a: u64, b: u64, d: u64) -> Option<u64> {
    if d == 0 {
        return None;
    }
    let (hi, lo) = mul_wide(a, b);
    if hi == 0 {
        Some(lo / d)
    } else if hi >= d {
        None
    } else {
        Some(div_wide(hi, lo, d))
    }
}

/// **What `a` pays on the candidate**: the input fee `⌈a · f_in / 10⁶⌉`
/// off the input, `⌊net · y / (x + net)⌋` from the curve, the output fee
/// `⌈out · f_out / 10⁶⌉` off that. Zero on an empty pool or fees of the
/// whole.
#[inline(never)]
pub fn quote(c: &Cand, a: u64) -> u64 {
    if c.x == 0 || c.y == 0 || c.fee_in_ppm >= JIT_PPM || c.fee_out_ppm >= JIT_PPM {
        return 0;
    }
    let net = a - fee_up(a, c.fee_in_ppm).min(a);
    let out = match c.x.checked_add(net) {
        // `net · y / (x + net) < y`: never past a u64.
        Some(d) => mul_div(net, c.y, d).unwrap_or(0),
        // Past a u64 only for reserves no mint holds: the same halved.
        None => mul_div(net >> 1, c.y, (c.x >> 1) + (net >> 1) + 1).unwrap_or(0),
    };
    out - fee_up(out, c.fee_out_ppm).min(out)
}

/// `⌊√n⌋`.
#[inline(never)]
pub fn isqrt(n: u64) -> u64 {
    if n < 2 {
        return n;
    }
    let bits = 64 - n.leading_zeros();
    let mut x = 1u64 << bits.div_ceil(2);
    loop {
        let y = (x + n / x) >> 1;
        if y >= x {
            return x;
        }
        x = y;
    }
}

/// A share smaller than this part of the input is not worth a call: it
/// goes to the other candidates.
pub const MIN_SHARE_DIV: u64 = 64;

/// The bits the split's arithmetic keeps: every quantity is shifted under
/// `2³⁰`, so that a product of two, and a root times a sum of five, stay
/// in a `u64`. The shares come out within `2⁻³⁰` of the input of the
/// optimum, which a split rounds to atoms anyway.
const SPLIT_BITS: u32 = 30;

/// The input reserve and the output reserve of a candidate as a curve with
/// no fee: `x / (1 − f_in)` and `y · (1 − f_out)`.
#[inline(never)]
fn effective(c: &Cand) -> (u64, u64) {
    let kin = PPM - c.fee_in_ppm as u64;
    let kout = PPM - c.fee_out_ppm as u64;
    (
        mul_div(c.x, PPM, kin).unwrap_or(u64::MAX),
        mul_div(c.y, kout, PPM).unwrap_or(0),
    )
}

/// The shares of `set` (a mask of candidates) at equal marginal price:
/// `aᵢ = sᵢ · (A + Σ xⱼ) / Σ sⱼ − xᵢ`, `sᵢ = √(xᵢ · yᵢ)`, on the shifted
/// quantities. A candidate the optimum gives nothing gets 0, and the mask
/// of those left.
#[inline(never)]
fn solve(
    a: u64,
    ex: &[(u64, u64); MAX_JIT_MEMBERS],
    n: usize,
    set: u8,
    out: &mut [u64; MAX_JIT_MEMBERS],
) -> u8 {
    let mut s = [0u64; MAX_JIT_MEMBERS];
    let (mut tx, mut ts) = (a, 0u64);
    for i in 0..n {
        if set & (1 << i) != 0 {
            s[i] = isqrt(ex[i].0 * ex[i].1);
            tx += ex[i].0;
            ts += s[i];
        }
    }
    let mut left = 0u8;
    for i in 0..n {
        out[i] = 0;
        if set & (1 << i) == 0 || ts == 0 {
            continue;
        }
        let share = s[i] * tx / ts;
        if share > ex[i].0 {
            out[i] = share - ex[i].0;
            left |= 1 << i;
        }
    }
    left
}

/// **The shares of `amount` among `cands`**, written into `shares` (as
/// many as `cands`), summing to `amount`. A candidate priced at nothing
/// ([`quote`] of the whole is 0) takes none. At most `max_legs` take a
/// share, none of them less than `amount / MIN_SHARE_DIV`; the split is
/// served only where its quotes together pay more than the best
/// candidate alone. Returns what the shares quote together, 0 where no
/// candidate pays anything.
#[inline(never)]
pub fn split(amount: u64, cands: &[Cand], max_legs: u8, shares: &mut [u64]) -> u64 {
    let n = cands.len().min(MAX_JIT_MEMBERS).min(shares.len());
    for s in shares.iter_mut() {
        *s = 0;
    }
    // The best candidate alone.
    let (mut best, mut best_out) = (0usize, 0u64);
    let mut set = 0u8;
    for (i, c) in cands.iter().enumerate().take(n) {
        let q = quote(c, amount);
        if q > 0 {
            set |= 1 << i;
        }
        if q > best_out {
            (best, best_out) = (i, q);
        }
    }
    if best_out == 0 {
        return 0;
    }
    shares[best] = amount;
    if max_legs < 2 || set.count_ones() < 2 {
        return best_out;
    }
    // Every quantity under 2^30.
    let mut ex = [(0u64, 0u64); MAX_JIT_MEMBERS];
    let mut top = amount;
    for i in 0..n {
        if set & (1 << i) != 0 {
            ex[i] = effective(&cands[i]);
            top = top.max(ex[i].0).max(ex[i].1);
        }
    }
    let k = (64 - top.leading_zeros()).saturating_sub(SPLIT_BITS);
    for e in ex.iter_mut() {
        *e = (e.0 >> k, e.1 >> k);
    }
    let a = amount >> k;
    let floor = ((amount / MIN_SHARE_DIV) >> k).max(1);
    let mut got = [0u64; MAX_JIT_MEMBERS];
    for _ in 0..2 * MAX_JIT_MEMBERS {
        let left = solve(a, &ex, n, set, &mut got);
        let mut next = left;
        // Drop the smallest share while too many, or one is too small.
        let smallest = (0..n)
            .filter(|i| left & (1 << i) != 0)
            .min_by_key(|&i| got[i]);
        if let Some(i) = smallest {
            if left.count_ones() > max_legs as u32 || got[i] < floor {
                next &= !(1 << i);
            }
        }
        if next == set || next == 0 {
            set = next;
            break;
        }
        set = next;
    }
    if set.count_ones() < 2 {
        return best_out;
    }
    // Back to atoms: each share floored, what is left to the largest.
    let mut tmp = [0u64; MAX_JIT_MEMBERS];
    let mut sum = 0u64;
    let mut largest = n;
    for i in 0..n {
        if set & (1 << i) != 0 {
            tmp[i] = (got[i] << k).min(amount);
            sum = sum.saturating_add(tmp[i]);
            if largest == n || tmp[i] > tmp[largest] {
                largest = i;
            }
        }
    }
    if sum > amount || largest == n {
        return best_out;
    }
    tmp[largest] += amount - sum;
    let mut total = 0u64;
    for i in 0..n {
        if tmp[i] > 0 {
            total = total.saturating_add(quote(&cands[i], tmp[i]));
        }
    }
    if total <= best_out {
        return best_out;
    }
    shares[..n].copy_from_slice(&tmp[..n]);
    total
}

/// **A candidate of kernel 2** ([`JIT_KERNEL_CURVE`](crate::consts::JIT_KERNEL_CURVE)): a constant product
/// whose fees are charged as Pump.fun's curves, PumpSwap's pools and
/// LaunchLab's curves charge them, and at most what the venue's real
/// reserves let it take and pay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Curve {
    /// The input reserve and the output reserve the product is of.
    pub x: u64,
    pub y: u64,
    /// The most the venue takes, and the most its product pays before
    /// fees ([`NO_CAP`]: none).
    pub in_cap: u64,
    pub out_cap: u64,
    pub mode: u8,
    /// Modes 1 to 3: three shares of the fee in basis points, each charged
    /// and rounded up on its own. Modes 4 and 5: `rates[0]` is one rate in
    /// millionths.
    pub rates: [u16; 3],
    pub rate_ppm: u32,
}

/// Kernel 2, a buy that spends an exact amount, the fees on top
/// (PumpSwap): `net₀ = ⌊spend · 10⁴ / (10⁴ + Σbps)⌋`, each share
/// `⌈net₀ · bps / 10⁴⌉`, `net = min(net₀, spend − fees)`, priced on one atom
/// less: `⌊y · (net − 1) / (x + net − 1)⌋`.
pub const CURVE_BUY: u8 = 1;
/// The same, where the venue takes the spend only whole (Pump.fun's
/// curves): no share whose net and fees are not the spend.
pub const CURVE_BUY_WHOLE: u8 = 2;
/// A sale: `⌊y · a / (x + a)⌋`, less each share of the fee rounded up.
pub const CURVE_SELL: u8 = 3;
/// One rate on the input (LaunchLab's buy): `⌈a · r / 10⁶⌉` off it, then
/// the product.
pub const CURVE_IN_PPM: u8 = 4;
/// One rate on the output (LaunchLab's sale): the product, then `⌈out ·
/// r / 10⁶⌉` off it.
pub const CURVE_OUT_PPM: u8 = 5;

const BPS: u64 = 10_000;

/// A kernel 2 candidate without a cap.
pub const NO_CAP: u64 = u64::MAX;

/// `⌈x · bps / 10⁴⌉`.
#[inline]
fn bps_up(x: u64, bps: u16) -> u64 {
    let b = bps as u64;
    (x / BPS) * b + ((x % BPS) * b).div_ceil(BPS)
}

/// **What `a` pays on a kernel 2 candidate**: 0 where it does not serve
/// it (past a cap, an empty side, a spend the venue would not take whole).
#[inline(never)]
pub fn curve_quote(c: &Curve, a: u64) -> u64 {
    if c.x == 0 || c.y == 0 || a == 0 || a > c.in_cap {
        return 0;
    }
    let shares = |v: u64| -> u64 {
        bps_up(v, c.rates[0])
            .saturating_add(bps_up(v, c.rates[1]))
            .saturating_add(bps_up(v, c.rates[2]))
    };
    let out = match c.mode {
        CURVE_BUY | CURVE_BUY_WHOLE => {
            let total = c.rates.iter().map(|&r| r as u64).sum::<u64>();
            let Some(net0) = mul_div(a, BPS, BPS + total) else {
                return 0;
            };
            let fee = shares(net0);
            if c.mode == CURVE_BUY_WHOLE && net0.checked_add(fee) != Some(a) {
                return 0;
            }
            let net = net0.min(a.saturating_sub(fee)).saturating_sub(1);
            let out = match c.x.checked_add(net) {
                Some(d) if d > 0 => mul_div(c.y, net, d).unwrap_or(0),
                _ => 0,
            };
            if out > c.out_cap {
                return 0;
            }
            out
        }
        CURVE_SELL => {
            let Some(d) = c.x.checked_add(a) else {
                return 0;
            };
            let gross = mul_div(c.y, a, d).unwrap_or(0);
            if gross > c.out_cap {
                return 0;
            }
            gross.saturating_sub(shares(gross))
        }
        CURVE_IN_PPM | CURVE_OUT_PPM => {
            let r = if c.mode == CURVE_IN_PPM {
                (c.rate_ppm, 0)
            } else {
                (0, c.rate_ppm)
            };
            // What the product pays before a fee on the output.
            let gross = quote(
                &Cand {
                    x: c.x,
                    y: c.y,
                    fee_in_ppm: r.0,
                    fee_out_ppm: 0,
                },
                a,
            );
            if gross > c.out_cap {
                return 0;
            }
            gross - fee_up(gross, r.1).min(gross)
        }
        _ => 0,
    };
    out
}

/// **The shares of `amount` among `n` candidates any kernel prices**:
/// `quote(i, a)` is what candidate `i` pays for `a`, 0 where it does not
/// serve it (a concentrated pool past its range). The best candidate takes
/// the whole input; with `max_legs` 2 or more, the two that pay most for
/// it share it instead at a quarter, a half or three quarters, where that
/// pays more. Written into `shares` (as many as the candidates); returns
/// what the shares quote together, 0 where no candidate pays anything.
#[inline(never)]
pub fn split_any(
    amount: u64,
    n: usize,
    max_legs: u8,
    quote: impl Fn(usize, u64) -> u64,
    shares: &mut [u64],
) -> u64 {
    let n = n.min(MAX_JIT_MEMBERS).min(shares.len());
    for s in shares.iter_mut() {
        *s = 0;
    }
    let (mut first, mut second) = ((0usize, 0u64), (n, 0u64));
    for i in 0..n {
        let q = quote(i, amount);
        if q > first.1 {
            second = first;
            first = (i, q);
        } else if q > second.1 {
            second = (i, q);
        }
    }
    if first.1 == 0 {
        return 0;
    }
    shares[first.0] = amount;
    let mut best = first.1;
    if max_legs < 2 || second.1 == 0 || second.0 >= n {
        return best;
    }
    let mut pick = 0u64;
    for quarter in 1..4u64 {
        let a = amount / 4 * quarter;
        let (qa, qb) = (quote(first.0, amount - a), quote(second.0, a));
        if qa > 0 && qb > 0 && qa + qb > best {
            best = qa + qb;
            pick = a;
        }
    }
    if pick > 0 {
        shares[first.0] = amount - pick;
        shares[second.0] = pick;
    }
    best
}

/// The chunks [`split_fine`] shares an input in.
pub const JIT_CHUNKS: u64 = 16;
/// The passes of moves between two candidates after the sixteenths: half
/// a sixteenth. Each pass is `2n(n − 1)` quotes, the most of a group's.
pub const JIT_REFINE_PASSES: u32 = 1;

/// **The shares of `amount` among `n` candidates any kernel prices, a
/// sixteenth at a time**: each sixteenth (the last one with what the
/// division leaves) goes to the candidate it pays most on top of what that
/// candidate already holds, among those that still serve their share with
/// it (`quote(i, a)` is 0 where candidate `i` does not serve `a`: a
/// concentrated pool past its range, a curve past its cap). Where
/// `max_legs` is under the candidates, the sixteenths go among the
/// `max_legs` that pay most for the first one. The sharing [`split_any`]
/// finds (the best alone, or the best two at quarters) is kept where it
/// pays more, so this never pays less. After the sixteenths, half of one
/// moves from a candidate to another wherever that pays more
/// ([`JIT_REFINE_PASSES`]). Written into `shares`; returns what
/// the shares quote together, 0 where no sharing serves the whole input.
#[inline(never)]
pub fn split_fine(
    amount: u64,
    n: usize,
    max_legs: u8,
    quote: impl Fn(usize, u64) -> u64,
    shares: &mut [u64],
) -> u64 {
    let n = n.min(MAX_JIT_MEMBERS).min(shares.len());
    let coarse = split_any(amount, n, max_legs, &quote, shares);
    if n < 2 || max_legs < 2 || amount < JIT_CHUNKS {
        return coarse;
    }
    let chunk = amount / JIT_CHUNKS;
    // The candidates the sixteenths may go to.
    let mut allowed = [true; MAX_JIT_MEMBERS];
    if usize::from(max_legs) < n {
        let mut first = [0u64; MAX_JIT_MEMBERS];
        for (i, f) in first.iter_mut().enumerate().take(n) {
            *f = quote(i, chunk);
        }
        for i in 0..n {
            let better = (0..n)
                .filter(|&j| first[j] > first[i] || (first[j] == first[i] && j < i))
                .count();
            allowed[i] = better < usize::from(max_legs);
        }
    }
    let mut fine = [0u64; MAX_JIT_MEMBERS];
    let mut paid = [0u64; MAX_JIT_MEMBERS];
    for c in 0..JIT_CHUNKS {
        let step = if c == JIT_CHUNKS - 1 {
            amount - chunk * (JIT_CHUNKS - 1)
        } else {
            chunk
        };
        let mut pick: Option<(usize, u64, u64)> = None;
        for i in 0..n {
            if !allowed[i] {
                continue;
            }
            let q = quote(i, fine[i] + step);
            if q == 0 {
                continue;
            }
            let gain = q.saturating_sub(paid[i]);
            let better = match pick {
                None => true,
                Some((_, g, _)) => gain > g,
            };
            if better {
                pick = Some((i, gain, q));
            }
        }
        let Some((i, _, q)) = pick else {
            return coarse;
        };
        fine[i] += step;
        paid[i] = q;
    }
    // Then halves, quarters, eighths and sixteenths of a sixteenth moved
    // from one candidate to another where that pays more.
    let mut step = chunk / 2;
    for _ in 0..JIT_REFINE_PASSES {
        if step == 0 {
            break;
        }
        for i in 0..n {
            for j in 0..n {
                if i == j || !allowed[j] || fine[i] < step {
                    continue;
                }
                let qi = if fine[i] == step {
                    0
                } else {
                    quote(i, fine[i] - step)
                };
                if qi == 0 && fine[i] > step {
                    continue;
                }
                let qj = quote(j, fine[j] + step);
                if qj == 0 {
                    continue;
                }
                if qi + qj > paid[i] + paid[j] {
                    fine[i] -= step;
                    fine[j] += step;
                    paid[i] = qi;
                    paid[j] = qj;
                }
            }
        }
        step /= 2;
    }
    let total: u64 = paid[..n].iter().sum();
    if total > coarse {
        shares[..n].copy_from_slice(&fine[..n]);
        total
    } else {
        coarse
    }
}

/// **What a group runs**: its shares, what they quote together, and
/// whether they are the split's ([`choose`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chosen {
    pub total: u64,
    /// The split's shares: each candidate runs as its route ran, held to its
    /// route's own minimum, not to a kernel's price.
    pub as_split: bool,
}

/// **The shares a group runs** (SPEC §4.6.1): the program's own sharing
/// ([`split`] where every candidate is a constant product, [`split_fine`]
/// otherwise), or the split's shares where they are given (`split`, summing
/// to `amount`) and pay at least as much, or where the kernels cannot price
/// them whole, or where the program's own finds nothing. So a group runs
/// what its split would where it cannot show it does better: its result is
/// the split's or better, and it lands where the split lands.
#[allow(clippy::too_many_arguments)]
pub fn choose(
    amount: u64,
    cands: &[Cand],
    all_cp: bool,
    max_legs: u8,
    quote: impl Fn(usize, u64) -> u64,
    given: Option<&[u64; MAX_JIT_MEMBERS]>,
    shares: &mut [u64; MAX_JIT_MEMBERS],
) -> Chosen {
    let n = cands.len().min(MAX_JIT_MEMBERS);
    let own = if all_cp {
        split(amount, &cands[..n], max_legs, shares)
    } else {
        split_fine(amount, n, max_legs, &quote, shares)
    };
    let Some(given) =
        given.filter(|g| g[..n].iter().sum::<u64>() == amount && g[n..].iter().all(|&s| s == 0))
    else {
        return Chosen {
            total: own,
            as_split: false,
        };
    };
    // The split's shares, priced whole or not at all.
    let mut theirs = 0u64;
    let mut whole = true;
    for (i, &s) in given[..n].iter().enumerate() {
        if s == 0 {
            continue;
        }
        let q = quote(i, s);
        if q == 0 {
            whole = false;
        }
        theirs = theirs.saturating_add(q);
    }
    if own == 0 || !whole || theirs >= own {
        shares.copy_from_slice(given);
        return Chosen {
            total: if whole { theirs } else { 0 },
            as_split: true,
        };
    }
    Chosen {
        total: own,
        as_split: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cp(x: u64, y: u64, f: u32) -> Cand {
        Cand {
            x,
            y,
            fee_in_ppm: f,
            fee_out_ppm: 0,
        }
    }

    #[test]
    fn isqrt_is_the_floor() {
        for n in [
            0u64,
            1,
            2,
            3,
            4,
            15,
            16,
            17,
            1 << 62,
            u64::MAX,
            10u64.pow(18),
        ] {
            let r = isqrt(n) as u128;
            let n = n as u128;
            assert!(r * r <= n && (r + 1) * (r + 1) > n, "{n}");
        }
    }

    #[test]
    fn mul_div_is_the_wide_floor() {
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for _ in 0..200_000 {
            let (a, b, d) = (
                next() >> (next() % 64),
                next() >> (next() % 64),
                next() >> (next() % 64),
            );
            let want = (d != 0)
                .then(|| a as u128 * b as u128 / d as u128)
                .and_then(|q| u64::try_from(q).ok());
            assert_eq!(mul_div(a, b, d), want, "{a} {b} {d}");
        }
        for (a, r) in [
            (u64::MAX, 999_999u32),
            (999_999, 2_500),
            (1, 1),
            (0, 5),
            (1_000_000, 3),
        ] {
            assert_eq!(
                fee_up(a, r) as u128,
                (a as u128 * r as u128).div_ceil(1_000_000)
            );
        }
    }

    #[test]
    fn quote_is_the_cpmm_formula() {
        // 1 SOL into 100 SOL / 15,000 USDC at 0.25 %.
        let c = cp(100_000_000_000, 15_000_000_000, 2_500);
        let net = 1_000_000_000u128 - (1_000_000_000u128 * 2_500).div_ceil(1_000_000);
        let want = (net * 15_000_000_000 / (100_000_000_000 + net)) as u64;
        assert_eq!(quote(&c, 1_000_000_000), want);
        assert_eq!(quote(&cp(0, 1, 0), 5), 0);
        assert_eq!(quote(&cp(1, 1, 1_000_000), 5), 0);
    }

    #[test]
    fn the_better_pool_alone_takes_a_small_order() {
        let a = cp(100_000_000_000, 15_000_000_000, 2_500);
        let b = cp(100_000_000_000, 14_900_000_000, 2_500);
        let mut s = [0u64; 2];
        let out = split(1_000_000, &[b, a], 4, &mut s);
        assert_eq!(s, [0, 1_000_000]);
        assert_eq!(out, quote(&a, 1_000_000));
    }

    #[test]
    fn a_large_order_is_shared_and_pays_more_than_either_pool() {
        let a = cp(100_000_000_000, 15_000_000_000, 2_500);
        let b = cp(60_000_000_000, 9_000_000_000, 2_500);
        let amount = 20_000_000_000;
        let mut s = [0u64; 2];
        let out = split(amount, &[a, b], 2, &mut s);
        assert_eq!(s[0] + s[1], amount);
        assert!(s[0] > 0 && s[1] > 0, "{s:?}");
        assert!(out > quote(&a, amount) && out > quote(&b, amount));
        // Equal reserves ratio: the shares follow the depths.
        let ratio = s[0] as f64 / s[1] as f64;
        assert!((ratio - 100.0 / 60.0).abs() < 0.01, "{ratio}");
        // Near the optimum: moving 1 % of the input either way pays no more.
        for d in [amount / 100, amount / 1000] {
            for (p, q) in [(s[0] + d, s[1] - d), (s[0] - d, s[1] + d)] {
                assert!(quote(&a, p) + quote(&b, q) <= out + 1, "{d}");
            }
        }
    }

    #[test]
    fn max_legs_one_picks_the_best() {
        let a = cp(100_000_000_000, 15_000_000_000, 2_500);
        let b = cp(60_000_000_000, 9_000_000_000, 2_500);
        let mut s = [0u64; 2];
        split(20_000_000_000, &[a, b], 1, &mut s);
        assert_eq!(s, [20_000_000_000, 0]);
    }

    #[test]
    fn an_empty_candidate_takes_nothing_and_none_pays_nothing() {
        let a = cp(100_000_000_000, 15_000_000_000, 2_500);
        let mut s = [7u64; 3];
        let out = split(5_000_000_000, &[cp(0, 0, 0), a, cp(5, 0, 0)], 4, &mut s);
        assert_eq!(s, [0, 5_000_000_000, 0]);
        assert_eq!(out, quote(&a, 5_000_000_000));
        assert_eq!(split(1, &[cp(0, 0, 0)], 4, &mut s), 0);
    }

    #[test]
    fn any_kernel_picks_the_best_or_shares_with_the_second() {
        let a = cp(100_000_000_000, 15_000_000_000, 2_500);
        let b = cp(60_000_000_000, 9_000_000_000, 2_500);
        let cands = [cp(0, 0, 0), a, b];
        let q = |i: usize, x: u64| quote(&cands[i], x);
        let mut s = [0u64; 3];
        assert_eq!(split_any(1_000_000, 3, 4, q, &mut s), quote(&a, 1_000_000));
        assert_eq!(s, [0, 1_000_000, 0]);
        let amount = 20_000_000_000;
        let out = split_any(amount, 3, 2, q, &mut s);
        assert_eq!(s[1] + s[2], amount);
        assert!(s[1] > 0 && s[2] > 0);
        assert_eq!(out, quote(&a, s[1]) + quote(&b, s[2]));
        assert!(out > quote(&a, amount));
        assert_eq!(split_any(amount, 3, 1, q, &mut s), quote(&a, amount));
        assert_eq!(split_any(5, 1, 2, |_, _| 0, &mut s), 0);
    }

    #[test]
    fn a_curve_charges_its_fees_as_its_venue() {
        // PumpSwap-like buy: 20 + 5 + 5 bps on top, one atom short.
        let c = Curve {
            x: 80_000_000_000,
            y: 800_000_000_000_000,
            in_cap: NO_CAP,
            out_cap: NO_CAP,
            mode: CURVE_BUY,
            rates: [20, 5, 5],
            rate_ppm: 0,
        };
        let spend = 1_000_000_000u64;
        let net0 = (spend as u128 * 10_000 / 10_030) as u64;
        let fee: u64 = [20u64, 5, 5]
            .iter()
            .map(|b| (net0 as u128 * *b as u128).div_ceil(10_000) as u64)
            .sum();
        let net = net0.min(spend - fee) - 1;
        let want = (c.y as u128 * net as u128 / (c.x as u128 + net as u128)) as u64;
        assert_eq!(curve_quote(&c, spend), want);
        // The same where the venue takes the spend only whole.
        let whole = Curve {
            mode: CURVE_BUY_WHOLE,
            ..c
        };
        assert_eq!(
            curve_quote(&whole, spend),
            if net0 + fee == spend { want } else { 0 }
        );
        // A sale: the fee shares off what the product pays.
        let s = Curve {
            x: 800_000_000_000_000,
            y: 80_000_000_000,
            in_cap: NO_CAP,
            out_cap: NO_CAP,
            mode: CURVE_SELL,
            rates: [20, 5, 5],
            rate_ppm: 0,
        };
        let gross = (s.y as u128 * 1_000_000 / (s.x as u128 + 1_000_000)) as u64;
        let fee: u64 = [20u64, 5, 5]
            .iter()
            .map(|b| (gross as u128 * *b as u128).div_ceil(10_000) as u64)
            .sum();
        assert_eq!(curve_quote(&s, 1_000_000), gross - fee);
        // Caps.
        assert_eq!(
            curve_quote(
                &Curve {
                    out_cap: gross - 1,
                    ..s
                },
                1_000_000
            ),
            0
        );
        assert_eq!(
            curve_quote(
                &Curve {
                    out_cap: gross,
                    ..s
                },
                1_000_000
            ),
            gross - fee
        );
        assert_eq!(
            curve_quote(
                &Curve {
                    in_cap: 999_999,
                    ..s
                },
                1_000_000
            ),
            0
        );
        // One rate on the input is kernel 1's.
        let l = Curve {
            mode: CURVE_IN_PPM,
            rate_ppm: 2_500,
            ..c
        };
        assert_eq!(
            curve_quote(&l, spend),
            quote(
                &Cand {
                    x: c.x,
                    y: c.y,
                    fee_in_ppm: 2_500,
                    fee_out_ppm: 0
                },
                spend
            )
        );
        let o = Curve {
            mode: CURVE_OUT_PPM,
            rate_ppm: 2_500,
            ..s
        };
        assert_eq!(
            curve_quote(&o, 1_000_000),
            quote(
                &Cand {
                    x: s.x,
                    y: s.y,
                    fee_in_ppm: 0,
                    fee_out_ppm: 2_500
                },
                1_000_000
            )
        );
        // A cap of nothing serves nothing.
        assert_eq!(curve_quote(&Curve { out_cap: 0, ..c }, spend), 0);
    }

    #[test]
    fn huge_reserves_do_not_overflow() {
        let a = cp(u64::MAX / 2, u64::MAX / 3, 2_500);
        let b = cp(u64::MAX / 4, u64::MAX / 6, 10_000);
        let mut s = [0u64; 2];
        let out = split(u64::MAX / 8, &[a, b], 2, &mut s);
        assert_eq!(s[0] + s[1], u64::MAX / 8);
        assert!(out >= quote(&a, u64::MAX / 8));
    }

    /// `split_fine` on constant products: at least what `split_any` pays,
    /// and within a sixteenth's worth of the closed form's equal marginal
    /// price; a candidate past its cap takes no more; a group none of whose
    /// candidates serves a sixteenth is priced at nothing.
    #[test]
    fn split_fine_shares_by_sixteenths() {
        let cands = [
            cp(4_000_000_000, 1_000_000_000_000, 2_500),
            cp(1_000_000_000, 260_000_000_000, 3_000),
            cp(500_000_000, 124_000_000_000, 1_000),
        ];
        for amount in [1_000u64, 10_000_000, 300_000_000, 2_000_000_000] {
            for max_legs in [1u8, 2, 3] {
                let mut fine = [0u64; MAX_JIT_MEMBERS];
                let mut any = [0u64; MAX_JIT_MEMBERS];
                let f = split_fine(amount, 3, max_legs, |i, a| quote(&cands[i], a), &mut fine);
                let a = split_any(amount, 3, max_legs, |i, a| quote(&cands[i], a), &mut any);
                assert!(f >= a, "{amount} {max_legs}: {f} < {a}");
                assert_eq!(fine.iter().sum::<u64>(), amount);
                assert!(fine.iter().filter(|&&s| s > 0).count() <= usize::from(max_legs));
                let q: u64 = (0..3)
                    .map(|i| {
                        if fine[i] > 0 {
                            quote(&cands[i], fine[i])
                        } else {
                            0
                        }
                    })
                    .sum();
                assert_eq!(q, f);
                if max_legs == 3 {
                    let mut best = [0u64; MAX_JIT_MEMBERS];
                    let b = split(amount, &cands, 3, &mut best);
                    // A sixteenth off the best sharing costs at most what a
                    // sixteenth moved between the two marginal prices does.
                    assert!(
                        f as u128 * 10_000 >= b as u128 * 9_990,
                        "{amount}: {f} vs {b}"
                    );
                }
            }
        }
        // A cap: candidate 0 serves at most 100; the rest goes to 1.
        let capped = |i: usize, a: u64| -> u64 {
            match i {
                0 if a <= 100 => a * 3,
                0 => 0,
                _ => a,
            }
        };
        let mut sh = [0u64; MAX_JIT_MEMBERS];
        let got = split_fine(1_600, 2, 2, capped, &mut sh);
        assert_eq!(sh[..2], [100, 1_500]);
        assert_eq!(got, 300 + 1_500);
        // Nobody serves past 100 each: no sharing of 1,600 takes it whole.
        let both = |_: usize, a: u64| -> u64 {
            if a <= 100 {
                a
            } else {
                0
            }
        };
        assert_eq!(split_fine(1_600, 2, 2, both, &mut sh), 0);
        assert_eq!(sh, [0; MAX_JIT_MEMBERS]);
    }

    /// `choose`: the program's own sharing where it pays more than the
    /// split's shares and those are priced whole; the split's otherwise,
    /// priced or not.
    #[test]
    fn choose_runs_the_split_unless_its_own_pays_more() {
        let cands = [
            cp(4_000_000_000, 1_000_000_000_000, 2_500),
            cp(1_000_000_000, 260_000_000_000, 3_000),
        ];
        let q = |i: usize, a: u64| quote(&cands[i], a);
        let mut sh = [0u64; MAX_JIT_MEMBERS];
        let even = [500_000_000, 500_000_000, 0, 0];
        let c = choose(1_000_000_000, &cands, true, 2, q, Some(&even), &mut sh);
        assert!(!c.as_split && c.total > q(0, even[0]) + q(1, even[1]));
        let mut best = [0u64; MAX_JIT_MEMBERS];
        split(1_000_000_000, &cands, 2, &mut best);
        let c = choose(1_000_000_000, &cands, true, 2, q, Some(&best), &mut sh);
        assert!(c.as_split);
        assert_eq!(sh, best);
        let capped = |i: usize, a: u64| {
            if i == 1 && a > 100_000_000 {
                0
            } else {
                q(i, a)
            }
        };
        let c = choose(
            1_000_000_000,
            &cands,
            false,
            2,
            capped,
            Some(&even),
            &mut sh,
        );
        assert!(c.as_split && c.total == 0);
        assert_eq!(sh, even);
        let wrong = [1, 2, 0, 0];
        assert!(!choose(1_000_000_000, &cands, true, 2, q, Some(&wrong), &mut sh).as_split);
    }
}
