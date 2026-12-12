//! **The two-route section**, for a search whose routes are not smooth:
//! where a route refused an amount it was offered, where one paid more per
//! unit for more than for less (a route whose middle amount rounds
//! coarsely), or where the probe is all rounding, the division over up to
//! four routes can end short of a split of two that a section over the
//! share finds. There the pairs are searched as well, as the split of two
//! routes was before the division (`search`): the pairs from the highest
//! bound, a golden section on the share in bps, then an ascent by
//! [`STEPS`] bps around the best; a pair whose bound does not beat the
//! split found is passed over.

use std::collections::HashMap;

use super::{probe, Prices, Route, PROBE_SLACK};

/// The pairs priced in full, from the highest bound.
pub const PAIRS_MAX: usize = 8;

/// The shares the golden section prices per pair.
pub const GOLDEN_TURNS: usize = 14;

/// The steps, in bps, the ascent moves a share by while it pays more.
pub const STEPS: [u16; 3] = [16, 4, 1];

/// The shares an ascent prices, at most.
pub const ASCENT_TURNS: usize = 12;

/// The inputs of the two routes at `bps` of `x` on the first: the first's
/// rounded down, and the second takes the rest.
fn shares(x: u64, bps: u16) -> (u64, u64) {
    let a = (u128::from(x) * u128::from(bps) / 10_000) as u64;
    (a, x - a)
}

/// The shares, in bps, where both routes take at least the probe. `None`
/// where an amount is too small to share.
fn domain(x: u64) -> Option<(u16, u16)> {
    let lo = (u128::from(probe(x)) * 10_000).div_ceil(u128::from(x.max(1)));
    (lo <= 5_000).then_some((lo as u16, 10_000 - lo as u16))
}

/// **The most a pair can pay** at any share where both take the probe
/// `d`, on concave curves: each route under the least of its line through
/// the probe, drawn through `slack` atoms fewer, and its whole price. The
/// sum is concave and piecewise linear in the share: its most is at an end
/// or beside a knee.
fn bound(x: u64, d: u64, a: &Route, b: &Route, slack: u64) -> u128 {
    let through = d.saturating_sub(slack);
    let g = |r: &Route, v: u64| -> u128 {
        let line = (through > 0)
            .then(|| (u128::from(v) * (u128::from(r.at_probe) + 1)).div_ceil(u128::from(through)));
        match (line, r.at_full) {
            (Some(line), Some(full)) => line.min(u128::from(full)),
            (Some(line), None) => line,
            (None, Some(full)) => u128::from(full),
            (None, None) => u128::MAX,
        }
    };
    let knee = |r: &Route| -> Option<u64> {
        let full = r.at_full?;
        if through == 0 {
            return None;
        }
        u64::try_from(u128::from(full) * u128::from(through) / (u128::from(r.at_probe) + 1)).ok()
    };
    let lo = d.min(x);
    let hi = x.saturating_sub(d).max(lo);
    let at = |xa: u64| {
        let xa = xa.clamp(lo, hi);
        g(a, xa).saturating_add(g(b, x - xa))
    };
    let mut most = at(lo).max(at(hi));
    if let Some(k) = knee(a) {
        most = most.max(at(k)).max(at(k.saturating_add(1)));
    }
    if let Some(k) = knee(b) {
        let xa = x.saturating_sub(k);
        most = most.max(at(xa)).max(at(xa.saturating_sub(1)));
    }
    most
}

/// A share evaluated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Value {
    /// Both routes price: the sum.
    Pays(u64),
    /// The first route does not price: the share is to go down.
    Down,
    /// The second does not: the share is to go up.
    Up,
    /// Neither prices, or the sum is no amount.
    Neither,
}

/// The shares of the pairs evaluated, on the search's prices.
struct Shares<'p, 'r, F> {
    prices: &'p mut Prices<'r, F>,
    seen: HashMap<(usize, usize, u16), Value>,
}

impl<F: FnMut(usize, u64) -> Option<u64>> Shares<'_, '_, F> {
    fn value(&mut self, (a, b): (usize, usize), bps: u16) -> Value {
        if let Some(v) = self.seen.get(&(a, b, bps)) {
            return *v;
        }
        let (xa, xb) = shares(self.prices.x, bps);
        let v = match (self.prices.out(a, xa), self.prices.out(b, xb)) {
            (Some(oa), Some(ob)) => oa.checked_add(ob).map_or(Value::Neither, Value::Pays),
            (None, Some(_)) => Value::Down,
            (Some(_), None) => Value::Up,
            (None, None) => Value::Neither,
        };
        self.seen.insert((a, b, bps), v);
        v
    }

    /// The best share evaluated for a pair: the most paid, the smaller
    /// share on a tie.
    fn best(&self, (a, b): (usize, usize)) -> Option<(u64, u16)> {
        self.seen
            .iter()
            .filter(|((x, y, _), _)| (*x, *y) == (a, b))
            .filter_map(|((_, _, q), v)| match v {
                Value::Pays(o) => Some((*o, std::cmp::Reverse(*q))),
                _ => None,
            })
            .max()
            .map(|(o, q)| (o, q.0))
    }

    fn turn(&mut self, pair: (usize, usize), bps: u16, priced: &mut usize) -> Value {
        if !self.seen.contains_key(&(pair.0, pair.1, bps)) {
            *priced += 1;
        }
        self.value(pair, bps)
    }

    /// The golden section on `[lo, hi]` bps, every share of what it is
    /// left with where that is three or fewer, then the ascent.
    fn share(&mut self, pair: (usize, usize), (lo, hi): (u16, u16)) -> Option<(u64, u16)> {
        let (mut l, mut h) = (lo, hi);
        let mut priced = 0usize;
        while h > l + 2 && priced < GOLDEN_TURNS {
            let span = u32::from(h - l);
            let c = l + (span * 382 / 1_000) as u16;
            let d = (l + (span * 618 / 1_000) as u16).max(c + 1);
            let vc = self.turn(pair, c, &mut priced);
            let vd = self.turn(pair, d, &mut priced);
            match (vc, vd) {
                (Value::Neither, _) | (_, Value::Neither) => break,
                (Value::Down, _) => h = c - 1,
                (_, Value::Up) => l = d + 1,
                (Value::Up, Value::Down) => {
                    l = c + 1;
                    h = d - 1;
                }
                (Value::Up, Value::Pays(_)) => l = c + 1,
                (Value::Pays(_), Value::Down) => h = d - 1,
                (Value::Pays(x), Value::Pays(y)) if x < y => l = c + 1,
                (Value::Pays(x), Value::Pays(y)) if x > y => h = d - 1,
                (Value::Pays(_), Value::Pays(_)) => {
                    l = c;
                    h = d;
                }
            }
        }
        if h <= l + 2 {
            for q in l..=h {
                self.value(pair, q);
            }
        }
        let (_, centre) = self.best(pair)?;
        self.ascend(pair, centre, (lo, hi))
    }

    /// From `centre`, a step of [`STEPS`] under it and then over it,
    /// moving to the first that pays more, while one does and the tries
    /// last; then the next step.
    fn ascend(
        &mut self,
        pair: (usize, usize),
        mut centre: u16,
        (lo, hi): (u16, u16),
    ) -> Option<(u64, u16)> {
        let Value::Pays(mut best) = self.value(pair, centre) else {
            return None;
        };
        let mut turns = 0usize;
        for step in STEPS {
            while turns < ASCENT_TURNS {
                let tries = [centre.saturating_sub(step).max(lo), (centre + step).min(hi)];
                let mut moved = false;
                for q in tries.into_iter().filter(|q| *q != centre) {
                    turns += 1;
                    if let Value::Pays(o) = self.value(pair, q) {
                        if o > best {
                            (best, centre, moved) = (o, q, true);
                            break;
                        }
                    }
                }
                if !moved {
                    break;
                }
            }
        }
        Some((best, centre))
    }
}

/// **The best split of two routes of `live` that pays over `beat`**:
/// the two routes and what each takes, or `None`.
pub(super) fn search<F: FnMut(usize, u64) -> Option<u64>>(
    prices: &mut Prices<'_, F>,
    live: &[usize],
    admitted: &impl Fn(usize, usize) -> bool,
    beat: u128,
) -> Option<(u64, [(usize, u64); 2])> {
    let (x, d) = (prices.x, prices.d);
    let dom = domain(x)?;
    let mut pairs: Vec<(u128, u128, usize, usize)> = Vec::new();
    for (at, &i) in live.iter().enumerate() {
        let Some(ra) = prices.routes.get(i).copied().flatten() else {
            continue;
        };
        for &j in &live[at + 1..] {
            let Some(rb) = prices.routes.get(j).copied().flatten() else {
                continue;
            };
            let (i, j, ra, rb) = if i < j {
                (i, j, ra, rb)
            } else {
                (j, i, rb, ra)
            };
            if !admitted(i, j) {
                continue;
            }
            let b = bound(x, d, &ra, &rb, PROBE_SLACK);
            if b >= beat {
                pairs.push((bound(x, d, &ra, &rb, 0), b, i, j));
            }
        }
    }
    pairs.sort_unstable_by_key(|&(exact, _, i, j)| (std::cmp::Reverse(exact), i, j));
    let mut shares_of = Shares {
        prices,
        seen: HashMap::new(),
    };
    let mut found: Option<(u64, [(usize, u64); 2])> = None;
    for &(_, b, i, j) in pairs.iter().take(PAIRS_MAX) {
        let best = found.map_or(beat, |(o, _)| beat.max(u128::from(o) + 1));
        if b < best {
            continue;
        }
        let Some((total, bps)) = shares_of.share((i, j), dom) else {
            continue;
        };
        if u128::from(total) < best {
            continue;
        }
        let (xa, xb) = shares(x, bps);
        found = Some((total, [(i, xa), (j, xb)]));
    }
    found
}
