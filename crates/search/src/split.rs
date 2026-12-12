//! **Several routes for one input**: whether an amount is worth spreading
//! over more than one route, and how much each takes.
//!
//! Past some size one route drains the pools it crosses, and routes that
//! share no pool pay more together than any does alone. A split here is
//! exact-in, of routes from the same input to the same output, each priced
//! on its own amount by the caller: its number is a sum of quotes, and
//! nothing here computes a price.
//!
//! The search ([`search`]), on routes the caller prices:
//!
//! - **the bound**: on a concave curve with `out(0) = 0` the yield per unit
//!   does not grow with the amount, so for `v ≥ d`, `out(v) ≤ v·out(d)/d`,
//!   and `out(v) ≤ out(x)` where the route was priced at the whole amount
//!   `x`. Each route is held under the least of its line and its whole
//!   price, and the most any division of `x` can pay under those caps is
//!   the routes filled from the steepest line down. Where that does not
//!   reach the threshold ([`threshold`]) nothing is priced. A price at the
//!   probe ([`probe`]) is a rounded one: the line is drawn with one atom
//!   added to what the probe paid, and through [`PROBE_SLACK`] atoms fewer
//!   than it took. Where a route is not concave past that a split can be
//!   missed, never a number answered wrong: every split answered is priced;
//! - **the division**: the amount in [`UNITS`] equal parts, each given in
//!   turn to the route it adds most to (`greedy`); a route takes its
//!   first part only where the caller admits it beside every route that
//!   already took one, and at most `most` routes take parts. A route that
//!   refuses an amount is given no more. On concave curves this is the
//!   best division into whole parts;
//! - **the refinement**: then amounts of half a part, a quarter, down to
//!   a [`FINEST`]th of the amount, moved from the route that loses least
//!   by giving them up to the one that gains most by taking them, while a
//!   move pays an atom more. A route not taking part yet is one of the
//!   takers, the [`ENTERING`] steepest at the probe: a pool that fills
//!   less than a part, or less than the whole amount, still takes what
//!   pays. Then a route that a route taking part keeps out is given that
//!   one's amount in its place and the division refined again, kept where
//!   it pays more (`swap`). A split stays one: of two routes, neither gives
//!   all it takes. A route that refused more is then taken nearer the edge
//!   of what it takes, down to a [`EDGE`]th of the amount;
//! - **where the division ends short**: where the routes given parts
//!   cannot take the whole amount (routes that refuse past an amount and
//!   keep out the others), the parts are given again without the last
//!   route to enter, or else the first, and else in smaller pieces. Where
//!   every part goes to one route that pays the threshold alone, it keeps
//!   all but the probe for a route it goes with (`divide`); where one route
//!   took every part and others go with it not, the others are divided
//!   without it as well. The split that pays most of those is answered;
//! - **routes that are not smooth** (`rough`: a route refused an amount,
//!   paid more per unit for more, or nothing at the probe, the probe is
//!   all rounding, or the prices ran out): the pairs are searched as well,
//!   a golden section on the share of each from the highest bound
//!   (`pair`), with [`PAIR_PRICES`] prices more, and the better split is
//!   answered. On smooth routes nothing more is priced.
//!
//! What a caller adds: which routes may go together (no pool in common,
//! and whatever else its venues and its transaction ask), and whether a
//! split builds. A caller whose split does not build asks again with the
//! route that failed it left out.

use std::collections::HashMap;

mod pair;

/// **How much a split must pay over the single route, in bps.** One: under
/// it, more instructions in place of one are more accounts, more compute
/// and a more fragile transaction, for a gain nobody sees.
pub const SPLIT_MIN_GAIN_BPS: u64 = 1;

/// The parts the amount is divided into before the refinement.
pub const UNITS: u64 = 16;

/// The finest amount the refinement moves: this part of the amount.
pub const FINEST: u64 = 4_096;

/// The finest amount a route at the edge of what it takes is moved by,
/// past [`FINEST`]: this part of the amount.
pub const EDGE: u64 = 1 << 20;

/// The prices the two-route section may ask for past those of the
/// division, where the routes are not smooth (`pair`).
pub const PAIR_PRICES: usize = 256;

/// **The most prices a division asks for**, the probes and whole amounts
/// the caller stated aside: past them a route is taken to refuse the
/// amount it is offered, so that a split's look costs a quote what a few
/// dozen pool quotes cost, and no more. Every split answered is still
/// priced; one the cap stopped short pays less than it could.
pub const PRICES_MOST: usize = 64;

/// The moves the refinement makes at one size before it halves it.
pub const MOVES: usize = 6;

/// The routes taking no part that the refinement offers an amount to: the
/// steepest at the probe that the routes taking part admit.
pub const ENTERING: usize = 3;

/// The routes taking no part, not admitted beside one route that takes
/// part, that are offered its whole amount in its place (`swap`): the
/// steepest at the probe.
pub const SWAPS: usize = 2;

/// **The atoms of its input a price at the probe may hide.** A venue that
/// rounds a fee on what it is given prices the probe as if it took less,
/// by one atom over what it keeps of each: under two atoms for one fee of
/// up to half, under four for two. The bound draws a route's line through
/// that many atoms fewer than the probe.
pub const PROBE_SLACK: u64 = 4;

/// The probe of an amount: a 1,024th of it (`>> 10`), at least an atom.
/// Small enough to sit at the marginal price of every curve quoted, large
/// enough not to be all rounding at middle amounts.
pub const fn probe(amount: u64) -> u64 {
    let p = amount >> 10;
    if p == 0 {
        1
    } else {
        p
    }
}

/// The least output that beats `single` by [`SPLIT_MIN_GAIN_BPS`], and by an
/// atom at least. Past what a u64 holds where `single` is near the top of
/// one: nothing reaches it then.
pub fn threshold(single: u64) -> u128 {
    let single = u128::from(single);
    (single * u128::from(10_000 + SPLIT_MIN_GAIN_BPS))
        .div_ceil(10_000)
        .max(single + 1)
}

/// What `out` pays over `single`, in bps, rounded down.
pub fn gain_bps(out: u64, single: u64) -> u32 {
    let g = u128::from(out.saturating_sub(single)) * 10_000 / u128::from(single.max(1));
    u32::try_from(g).unwrap_or(u32::MAX)
}

/// A route as the bound sees it: what it pays at the probe of the amount
/// ([`probe`]), and at the whole amount where it was priced there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Route {
    pub at_probe: u64,
    pub at_full: Option<u64>,
}

/// **The most a division of `x` can pay** over `routes` (see the module):
/// each route under the least of its line through the probe `d`, drawn
/// through `slack` atoms fewer, and its price for the whole amount; the
/// routes filled from the steepest line. `u128::MAX` where a route has
/// neither.
fn bound(x: u64, d: u64, routes: &[Option<Route>], slack: u64) -> u128 {
    let through = u128::from(d.saturating_sub(slack));
    // Each route: its line as (atoms out, atoms in), and its cap.
    let mut lines: Vec<(u128, u128, Option<u128>)> = Vec::with_capacity(routes.len());
    for route in routes.iter().flatten() {
        let cap = route.at_full.map(u128::from);
        if through == 0 {
            match cap {
                // No line: the route pays at most its whole price, and
                // takes nothing from the others to do it.
                Some(cap) => lines.push((cap, 0, Some(cap))),
                None => return u128::MAX,
            }
        } else {
            lines.push((u128::from(route.at_probe) + 1, through, cap));
        }
    }
    // The steepest first: a/b over c/d as a·d over c·b, products of two
    // numbers under 2⁶⁵ and 2⁶⁴.
    lines.sort_by(|p, q| match (p.1, q.1) {
        (0, 0) => std::cmp::Ordering::Equal,
        (0, _) => std::cmp::Ordering::Less,
        (_, 0) => std::cmp::Ordering::Greater,
        _ => (q.0 * p.1).cmp(&(p.0 * q.1)),
    });
    let mut left = u128::from(x);
    let mut most = 0u128;
    for (out, per, cap) in lines {
        if per == 0 {
            most = most.saturating_add(out);
            continue;
        }
        if left == 0 {
            break;
        }
        // What the line pays for all that is left, and the amount at
        // which it meets the cap.
        let all = (left * out).div_ceil(per);
        match cap {
            Some(cap) if cap < all => {
                most = most.saturating_add(cap);
                left -= (cap * per / out).min(left);
            }
            _ => {
                most = most.saturating_add(all);
                left = 0;
            }
        }
    }
    most
}

/// **Whether a division of `x` over `routes` may pay the least gain over
/// `single`** ([`threshold`]), by the bound (see the module): `false`
/// says no split of them can, on concave curves; nothing is priced.
pub fn may_pay(x: u64, single: u64, routes: &[Option<Route>]) -> bool {
    x >= 2 && bound(x, probe(x), routes, PROBE_SLACK) >= threshold(single)
}

/// **What one route of a split takes and pays**: the caller's index of
/// the route, and its two amounts as the caller priced them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    pub route: usize,
    pub amount_in: u64,
    pub amount_out: u64,
}

/// **A split found**: its routes, the largest first, and what they pay
/// together. The amounts taken add up to the whole, and `out` is the sum
/// of the amounts paid, each one the caller priced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Split {
    pub parts: Vec<Part>,
    pub out: u64,
}

/// Why no split beats the single route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    /// Fewer than two routes priced at the probe, no two the caller
    /// admits together, or an amount too small to share.
    NoPair,
    /// The bound of every division is under the threshold.
    Bound,
    /// Priced, no division pays the threshold.
    NoGain,
}

impl Skip {
    pub const ALL: [Skip; 3] = [Skip::NoPair, Skip::Bound, Skip::NoGain];

    /// A fixed string, so that skips can be counted.
    pub const fn label(self) -> &'static str {
        match self {
            Skip::NoPair => "no_pair",
            Skip::Bound => "bound",
            Skip::NoGain => "no_gain",
        }
    }
}

/// The routes' prices on their amounts, remembered: the search comes back
/// to the same amounts. Nothing is asked for nothing, for the probe or for
/// the whole amount: those are known.
struct Prices<'r, F> {
    out: F,
    x: u64,
    d: u64,
    routes: &'r [Option<Route>],
    memo: HashMap<(usize, u64), Option<u64>>,
    /// The prices asked for so far, and the most that may be
    /// ([`PRICES_MOST`], and [`PAIR_PRICES`] more for the section).
    asked: usize,
    most: usize,
}

impl<F: FnMut(usize, u64) -> Option<u64>> Prices<'_, F> {
    fn out(&mut self, route: usize, amount: u64) -> Option<u64> {
        if amount == 0 {
            return Some(0);
        }
        let known = self.routes.get(route).copied().flatten()?;
        if amount == self.d {
            return Some(known.at_probe);
        }
        if amount == self.x {
            return known.at_full;
        }
        if let Some(o) = self.memo.get(&(route, amount)) {
            return *o;
        }
        if self.asked >= self.most {
            return None;
        }
        self.asked += 1;
        let o = (self.out)(route, amount);
        self.memo.insert((route, amount), o);
        o
    }

    /// What `route` pays more for `to` than for `from`: `None` where it
    /// refuses `to`. Signed: a route may pay less for more.
    fn gain(&mut self, route: usize, from: u64, to: u64) -> Option<i128> {
        let at_to = i128::from(self.out(route, to)?);
        let at_from = i128::from(self.out(route, from)?);
        Some(at_to - at_from)
    }
}

/// **A division in progress**: what each route takes, and which take part.
#[derive(Clone)]
struct Division {
    amounts: Vec<u64>,
    taking: Vec<usize>,
}

impl Division {
    /// Whether `route` may take a first amount beside those taking part,
    /// with `leaving` about to leave.
    fn may_enter(
        &self,
        route: usize,
        leaving: Option<usize>,
        most: usize,
        admitted: &impl Fn(usize, usize) -> bool,
    ) -> bool {
        let staying = self.taking.iter().filter(|t| Some(**t) != leaving);
        let count = staying.clone().count();
        count < most
            && staying
                .clone()
                .all(|t| admitted(route.min(*t), route.max(*t)))
    }
}

/// **The division into [`UNITS`] parts** (see the module): `Err` where
/// the routes cannot take the whole amount between them, with the routes
/// given parts, in the order they took their first: they keep out others
/// that could. With `fill`, where no route takes a whole part more, what
/// is left is given in smaller pieces first.
fn greedy<F: FnMut(usize, u64) -> Option<u64>>(
    prices: &mut Prices<'_, F>,
    live: &[usize],
    most: usize,
    admitted: &impl Fn(usize, usize) -> bool,
    fill: bool,
) -> Result<Division, Vec<usize>> {
    let x = prices.x;
    let units = UNITS.min(x);
    let at = |u: u64| (u128::from(x) * u128::from(u) / u128::from(units)) as u64;
    let mut parts = vec![0u64; prices.routes.len()];
    let mut division = Division {
        amounts: vec![0; prices.routes.len()],
        taking: Vec::with_capacity(most),
    };
    let mut short = false;
    for _ in 0..units {
        let mut best: Option<(i128, usize)> = None;
        for &route in live {
            let taking = parts[route] > 0;
            if !taking && !division.may_enter(route, None, most, admitted) {
                continue;
            }
            let Some(g) = prices.gain(route, at(parts[route]), at(parts[route] + 1)) else {
                continue;
            };
            // The most it adds; on a tie, a route already taking part,
            // then the one listed first.
            let better = match best {
                None => true,
                Some((b, r)) => g > b || (g == b && taking && parts[r] == 0),
            };
            if better {
                best = Some((g, route));
            }
        }
        let Some((_, route)) = best else {
            if !fill {
                // Those taking part keep out those that could.
                return Err(division.taking);
            }
            short = true;
            break;
        };
        if parts[route] == 0 {
            division.taking.push(route);
        }
        parts[route] += 1;
    }
    for &route in &division.taking {
        division.amounts[route] = at(parts[route]);
    }
    if short {
        // No route takes a whole part more: what is left is given in
        // halves of one, a half, a quarter, down to a [`EDGE`]th of the
        // amount, each to the route it adds most to.
        let edge = (x / EDGE).max(1);
        let mut piece = (x / units / 2).max(1);
        let mut left = x - division.amounts.iter().sum::<u64>();
        while left > 0 && piece >= edge {
            let size = piece.min(left);
            let mut best: Option<(i128, usize)> = None;
            for &route in live {
                let v = division.amounts[route];
                if v == 0 && !division.may_enter(route, None, most, admitted) {
                    continue;
                }
                let Some(g) = prices.gain(route, v, v + size) else {
                    continue;
                };
                if best.is_none_or(|(b, _)| g > b) {
                    best = Some((g, route));
                }
            }
            match best {
                Some((_, route)) => {
                    if division.amounts[route] == 0 {
                        division.taking.push(route);
                    }
                    division.amounts[route] += size;
                    left -= size;
                }
                None => piece /= 2,
            }
        }
    }
    // What the parts left of the whole by rounding goes to the route
    // taking most that takes it.
    let left = x - division.amounts.iter().sum::<u64>();
    // Largest first, the lower route of equals, without a buffer: each
    // turn the largest of those after the last tried.
    let key = |r: usize| (std::cmp::Reverse(division.amounts[r]), r);
    let mut tried: Option<(std::cmp::Reverse<u64>, usize)> = None;
    while let Some(route) = division
        .taking
        .iter()
        .copied()
        .filter(|r| tried.is_none_or(|t| key(*r) > t))
        .min_by_key(|r| key(*r))
    {
        if prices.out(route, division.amounts[route] + left).is_some() {
            division.amounts[route] += left;
            return Ok(division);
        }
        tried = Some(key(route));
    }
    Err(division.taking)
}

/// **The refinement** of a division (see the module).
fn refine<F: FnMut(usize, u64) -> Option<u64>>(
    prices: &mut Prices<'_, F>,
    division: &mut Division,
    entering: &[usize],
    most: usize,
    admitted: &impl Fn(usize, usize) -> bool,
) {
    let x = prices.x;
    let finest = (x / FINEST).max(1);
    let mut size = x / (2 * UNITS.min(x));
    // The routes taking part that refused more: at the edge of what they
    // take.
    let mut edged: Vec<usize> = Vec::new();
    while size >= finest {
        for _ in 0..MOVES {
            // The route that loses least by giving `size` up.
            let mut giver: Option<(i128, usize)> = None;
            let two = division.taking.len() <= 2;
            for &route in &division.taking {
                let v = division.amounts[route];
                // A split stays one: of two routes, neither gives all.
                if v < size || (two && v == size) {
                    continue;
                }
                let Some(loss) = prices.gain(route, v - size, v) else {
                    continue;
                };
                if giver.is_none_or(|(l, _)| loss < l) {
                    giver = Some((loss, route));
                }
            }
            let Some((loss, from)) = giver else { break };
            // The route that gains most by taking it.
            let mut taker: Option<(i128, usize)> = None;
            let leaving = (division.amounts[from] == size).then_some(from);
            let candidates = division.taking.iter().chain(entering.iter());
            for &route in candidates {
                if route == from {
                    continue;
                }
                let v = division.amounts[route];
                if v == 0 && !division.may_enter(route, leaving, most, admitted) {
                    continue;
                }
                // On a concave curve a route entering pays at most its
                // line through the probe for `size` past the probe, and
                // what it pays at the probe under it: one that cannot
                // beat the loss is not priced.
                if v == 0 && most_entering(prices, route, size).is_some_and(|m| m <= loss) {
                    continue;
                }
                let Some(g) = prices.gain(route, v, v + size) else {
                    if v > 0 && !edged.contains(&route) {
                        edged.push(route);
                    }
                    continue;
                };
                if taker.is_none_or(|(b, _)| g > b) {
                    taker = Some((g, route));
                }
            }
            let Some((gain, to)) = taker else { break };
            if gain <= loss {
                break;
            }
            if division.amounts[to] == 0 {
                division.taking.push(to);
            }
            division.amounts[to] += size;
            division.amounts[from] -= size;
            if division.amounts[from] == 0 {
                division.taking.retain(|r| *r != from);
            }
        }
        size /= 2;
    }
    // A route at its edge is taken nearer it, past the finest size: what
    // it refuses is halved, toward a [`EDGE`]th of the amount, from the
    // route that loses least.
    let edge = (x / EDGE).max(1);
    while size >= edge && !edged.is_empty() {
        let mut best: Option<(i128, usize, usize)> = None;
        for &to in &edged {
            let v = division.amounts[to];
            let Some(gain) = prices.gain(to, v, v + size) else {
                continue;
            };
            for &from in &division.taking {
                let w = division.amounts[from];
                if from == to || w <= size {
                    continue;
                }
                let Some(loss) = prices.gain(from, w - size, w) else {
                    continue;
                };
                if gain > loss && best.is_none_or(|(b, _, _)| gain - loss > b) {
                    best = Some((gain - loss, to, from));
                }
            }
        }
        if let Some((_, to, from)) = best {
            division.amounts[to] += size;
            division.amounts[from] -= size;
        }
        size /= 2;
    }
}

/// The most `route` may pay for `size` from nothing, on a concave curve:
/// its line through the probe, drawn through [`PROBE_SLACK`] atoms fewer,
/// past the probe, and its price at the probe under it. `None` where no
/// line is drawn.
fn most_entering<F>(prices: &Prices<'_, F>, route: usize, size: u64) -> Option<i128> {
    let known = prices.routes.get(route).copied().flatten()?;
    let through = prices.d.saturating_sub(PROBE_SLACK);
    if through == 0 {
        return None;
    }
    if size <= prices.d {
        return Some(i128::from(known.at_probe));
    }
    let line = (u128::from(size) * (u128::from(known.at_probe) + 1)).div_ceil(u128::from(through));
    Some(i128::try_from(line).unwrap_or(i128::MAX))
}

/// **A route put in the place of one it does not go with**: each of the
/// [`SWAPS`] steepest routes taking no part that every route taking part
/// but one admits is given that one's amount in its place, and the
/// division refined again; the one that then pays most, where it pays an
/// atom more than the division before, is kept. Whether one was.
fn swap<F: FnMut(usize, u64) -> Option<u64>>(
    prices: &mut Prices<'_, F>,
    division: &mut Division,
    waiting: &[usize],
    most: usize,
    admitted: &impl Fn(usize, usize) -> bool,
) -> bool {
    let with = |a: usize, b: usize| admitted(a.min(b), a.max(b));
    let Some(now) = total(prices, division) else {
        return false;
    };
    // The least a route taking part loses for its last finest part.
    let finest = (prices.x / FINEST).max(1);
    let mut least = u128::MAX;
    for &t in &division.taking {
        let v = division.amounts[t];
        if let Some(loss) = prices.gain(t, v.saturating_sub(finest), v) {
            least = least.min(u128::try_from(loss.max(0)).unwrap_or(0));
        }
    }
    let mut best: Option<(u64, Division)> = None;
    for &route in waiting.iter().take(SWAPS) {
        let mut apart = division.taking.iter().filter(|t| !with(route, **t));
        let (Some(&out), None) = (apart.next(), apart.next()) else {
            continue;
        };
        // On concave curves a route pays at most its line through the
        // probe, and the division refined loses about the same for each
        // finest part taken from any route: a route whose line is not
        // steeper than the least of those losses is not tried.
        let Some(known) = prices.routes.get(route).copied().flatten() else {
            continue;
        };
        let through = u128::from(prices.d.saturating_sub(PROBE_SLACK));
        if through > 0
            && (u128::from(known.at_probe) + 1) * u128::from(finest)
                <= least.saturating_mul(through)
        {
            continue;
        }
        let mut trial = division.clone();
        trial.amounts[route] = trial.amounts[out];
        trial.amounts[out] = 0;
        for taking in trial.taking.iter_mut() {
            if *taking == out {
                *taking = route;
            }
        }
        let entering: Vec<usize> = waiting
            .iter()
            .copied()
            .filter(|r| !trial.taking.contains(r))
            .take(ENTERING)
            .collect();
        refine(prices, &mut trial, &entering, most, admitted);
        let Some(paid) = total(prices, &trial) else {
            continue;
        };
        if paid > now && best.as_ref().is_none_or(|(b, _)| paid > *b) {
            best = Some((paid, trial));
        }
    }
    match best {
        Some((_, better)) => {
            *division = better;
            true
        }
        None => false,
    }
}

/// What the routes taking part pay together: `None` where one refuses
/// its amount, or the sum is no amount.
fn total<F: FnMut(usize, u64) -> Option<u64>>(
    prices: &mut Prices<'_, F>,
    division: &Division,
) -> Option<u64> {
    let mut sum = 0u64;
    for &route in &division.taking {
        sum = sum.checked_add(prices.out(route, division.amounts[route])?)?;
    }
    Some(sum)
}

/// **The best split of `x` found that beats `single`** (see the module).
///
/// - `single` is what the one route the caller would serve pays for `x`;
/// - `routes[i]` is route `i` as the bound sees it: what it pays at
///   [`probe`]`(x)` and, where it was priced there, at `x`. `None` where it
///   does not price at the probe, or where the caller leaves it out: it
///   takes no part;
/// - `most` is the most routes a split takes;
/// - `admitted(i, j)` says whether two routes may go together, asked for
///   `i < j`;
/// - `out(i, v)` is what route `i` pays for `v`, `None` where it refuses.
///   It is asked once for an amount, and only for a share of `x`: never
///   for zero, never for the whole, and never for the probe's own amount,
///   which `routes` states.
///
/// The split answered reaches [`threshold`]`(single)`, and its output is
/// the sum of prices the caller gave: answers of `out`, or a price stated
/// in `routes`. `Err` says why there is none.
pub fn search(
    x: u64,
    single: u64,
    routes: &[Option<Route>],
    most: usize,
    admitted: impl Fn(usize, usize) -> bool,
    out: impl FnMut(usize, u64) -> Option<u64>,
) -> Result<Split, Skip> {
    let live: Vec<usize> = (0..routes.len()).filter(|i| routes[*i].is_some()).collect();
    let any_pair = live
        .iter()
        .enumerate()
        .any(|(at, i)| live[at + 1..].iter().any(|j| admitted(*i, *j)));
    if x < 2 || most < 2 || !any_pair {
        return Err(Skip::NoPair);
    }
    let d = probe(x);
    let floor = threshold(single);
    if bound(x, d, routes, PROBE_SLACK) < floor {
        return Err(Skip::Bound);
    }
    let mut prices = Prices {
        out,
        x,
        d,
        routes,
        memo: HashMap::with_capacity(64),
        asked: 0,
        most: PRICES_MOST,
    };
    let all = live;
    // The routes left once one is kept out, where they divide the amount.
    let fewer_kept: Vec<usize>;
    let mut best: Option<(u64, Division)> = None;
    'divided: {
        // The greedy division; where the routes it gave parts to cannot take
        // the whole amount, again without the last of them to enter, or else
        // without the first: one of them kept out routes that could. Where
        // neither divides it, the parts are given smaller.
        let mut live: &[usize] = &all;
        let mut division = greedy(&mut prices, live, most, &admitted, false);
        if let Err(taking) = &division {
            let mut leaving: Vec<usize> = Vec::with_capacity(2);
            leaving.extend(taking.last());
            leaving.extend(taking.first().filter(|r| Some(*r) != taking.last()));
            for leave in leaving {
                let fewer: Vec<usize> = live.iter().copied().filter(|r| *r != leave).collect();
                if fewer.len() < 2 {
                    continue;
                }
                if let Ok(found) = greedy(&mut prices, &fewer, most, &admitted, false) {
                    division = Ok(found);
                    fewer_kept = fewer;
                    live = &fewer_kept;
                    break;
                }
            }
        }
        if division.is_err() {
            // Nor without them: the routes fill what they take in smaller
            // pieces.
            division = greedy(&mut prices, live, most, &admitted, true);
        }
        let Ok(division) = division else {
            break 'divided;
        };
        let blocked = |alone: usize| {
            live.iter()
                .any(|r| *r != alone && !admitted(alone.min(*r), alone.max(*r)))
        };
        if let [alone] = division.taking[..] {
            // One route took every part, and no route is steeper (`moves`):
            // no split of it pays more than it alone.
            let whole = prices.out(alone, x).map_or(0, u128::from);
            if whole < floor && !blocked(alone) && !moves(&mut prices, alone, live) {
                break 'divided;
            }
        }
        let first_alone = match division.taking[..] {
            [alone] => Some(alone),
            _ => None,
        };
        let settled_alone = divide(
            &mut prices,
            division,
            live,
            most,
            &admitted,
            floor,
            &mut best,
        );
        // A route that pays alone once refined, or took every part at
        // first, where others go with it not: the others divided without
        // it, where their bound passes what is found. Refined, a route
        // alone may be another than the first (put in its place): each.
        let mut alone_routes = [settled_alone, first_alone];
        if alone_routes[0] == alone_routes[1] {
            alone_routes[1] = None;
        }
        for alone in alone_routes.into_iter().flatten() {
            let mut others = routes.to_vec();
            others[alone] = None;
            let passing = best
                .as_ref()
                .map_or(floor, |(b, _)| floor.max(u128::from(*b) + 1));
            if blocked(alone) && bound(x, d, &others, PROBE_SLACK) >= passing {
                let without: Vec<usize> = live.iter().copied().filter(|r| *r != alone).collect();
                if let Ok(again) = greedy(&mut prices, &without, most, &admitted, false) {
                    divide(
                        &mut prices,
                        again,
                        &without,
                        most,
                        &admitted,
                        floor,
                        &mut best,
                    );
                }
            }
        }
    }
    // Routes that are not smooth: the pairs are searched as well, for a
    // split that pays more than any found.
    if rough(&prices) {
        prices.most = prices.asked + PAIR_PRICES;
        if let Some((_, [(a, xa), (b, xb)])) = pair::search(&mut prices, &all, &admitted, floor) {
            let mut two = Division {
                amounts: vec![0; routes.len()],
                taking: vec![a, b],
            };
            two.amounts[a] = xa;
            two.amounts[b] = xb;
            keep(&mut prices, &mut best, two);
        }
    }
    let Some((_, division)) = best else {
        return Err(Skip::NoGain);
    };
    let mut parts = Vec::with_capacity(division.taking.len());
    let mut total = 0u64;
    for &route in &division.taking {
        let amount_in = division.amounts[route];
        let amount_out = prices.out(route, amount_in).ok_or(Skip::NoGain)?;
        total = total.checked_add(amount_out).ok_or(Skip::NoGain)?;
        parts.push(Part {
            route,
            amount_in,
            amount_out,
        });
    }
    if u128::from(total) < floor {
        return Err(Skip::NoGain);
    }
    parts.sort_by_key(|p| (std::cmp::Reverse(p.amount_in), p.route));
    Ok(Split { parts, out: total })
}

/// Whether a route taking no part may gain by taking a part of what
/// `alone` takes, the whole amount: a route taking none gains at most its
/// line for what it is offered, and the route alone loses at least its
/// last finest part's yield for each. Where no line is steeper, no move
/// pays at any size, on concave curves.
fn moves<F: FnMut(usize, u64) -> Option<u64>>(
    prices: &mut Prices<'_, F>,
    alone: usize,
    live: &[usize],
) -> bool {
    let finest = (prices.x / FINEST).max(1);
    let through = u128::from(prices.d.saturating_sub(PROBE_SLACK));
    let loss = prices
        .gain(alone, prices.x - finest, prices.x)
        .unwrap_or(i128::MAX);
    live.iter().any(|r| {
        let Some(route) = prices.routes.get(*r).copied().flatten() else {
            return false;
        };
        *r != alone
            && (through == 0
                || ((u128::from(route.at_probe) + 1) * u128::from(finest)) as i128
                    > loss.saturating_mul(through as i128))
    })
}

/// **A division refined into a split**, kept in `best` where it pays
/// more: refined and its routes swapped ([`settle`]) where a move may
/// pay. Where one route takes every part and pays the threshold alone, as
/// the caller's single route does not, it keeps all but the probe for a
/// route it goes with to take, the [`SWAPS`] steepest, each refined.
fn divide<F: FnMut(usize, u64) -> Option<u64>>(
    prices: &mut Prices<'_, F>,
    mut division: Division,
    live: &[usize],
    most: usize,
    admitted: &impl Fn(usize, usize) -> bool,
    floor: u128,
    best: &mut Option<(u64, Division)>,
) -> Option<usize> {
    let (x, d, routes) = (prices.x, prices.d, prices.routes);
    let still = match division.taking[..] {
        [alone] => !moves(prices, alone, live),
        _ => false,
    };
    if !still {
        settle(prices, &mut division, live, most, admitted);
    }
    let paying = paying_alone(prices, &division);
    let [alone] = division.taking[..] else {
        keep(prices, best, division);
        return paying;
    };
    if prices.out(alone, x).is_none_or(|o| u128::from(o) < floor) {
        return paying;
    }
    let mut beside: Vec<usize> = live
        .iter()
        .copied()
        .filter(|r| *r != alone && admitted(alone.min(*r), alone.max(*r)))
        .collect();
    beside.sort_by_key(|r| std::cmp::Reverse(routes[*r].map_or(0, |route| route.at_probe)));
    for &with in beside.iter().take(SWAPS) {
        let mut trial = Division {
            amounts: vec![0; routes.len()],
            taking: vec![alone, with],
        };
        trial.amounts[alone] = x - d;
        trial.amounts[with] = d;
        if total(prices, &trial).is_some() {
            settle(prices, &mut trial, live, most, admitted);
            keep(prices, best, trial);
        }
    }
    paying
}

/// The one route of `division` that pays anything, where the others pay
/// nothing for what they take: a split in name only.
fn paying_alone<F: FnMut(usize, u64) -> Option<u64>>(
    prices: &mut Prices<'_, F>,
    division: &Division,
) -> Option<usize> {
    let mut paying = None;
    for &route in &division.taking {
        let v = division.amounts[route];
        if v > 0 && prices.out(route, v).is_some_and(|o| o > 0) {
            if paying.is_some() {
                return None;
            }
            paying = Some(route);
        }
    }
    paying
}

/// Under this price at the probe, in atoms, an atom of rounding is more
/// than a basis point of it: the routes are read as not smooth ([`rough`]).
const ROUGH_PROBE: u64 = 10_000;

/// **Whether the routes priced are not smooth**, where a division can end
/// short of a split of two (see [`pair`]): the probe is all rounding
/// ([`PROBE_SLACK`] atoms or fewer, or a route paid nothing for it), a
/// route's price at the probe is under [`ROUGH_PROBE`] atoms (an atom of
/// it more than a basis point, where each part's rounding can outweigh
/// what a move gains), a
/// route refused an amount it was
/// offered, or one paid more per unit for more than for less, past an atom
/// of its output and [`PROBE_SLACK`] of its input.
fn rough<F>(prices: &Prices<'_, F>) -> bool {
    if prices.d <= PROBE_SLACK
        || prices.asked >= prices.most
        || prices.memo.values().any(Option::is_none)
        || prices
            .routes
            .iter()
            .flatten()
            .any(|r| r.at_probe < ROUGH_PROBE)
    {
        return true;
    }
    // Sized once: the prices known, and each route's two from its probe.
    let mut points: Vec<(usize, u64, u64)> =
        Vec::with_capacity(prices.memo.len() + 2 * prices.routes.len());
    points.extend(
        prices
            .memo
            .iter()
            .filter_map(|((route, amount), out)| Some((*route, *amount, (*out)?))),
    );
    for (route, known) in prices.routes.iter().enumerate() {
        if let Some(known) = known {
            points.push((route, prices.d, known.at_probe));
            if let Some(full) = known.at_full {
                points.push((route, prices.x, full));
            }
        }
    }
    points.sort_unstable();
    points.windows(2).any(|w| {
        let ((r, v, o), (s, u, p)) = (w[0], w[1]);
        r == s
            && v > PROBE_SLACK
            && u128::from(p) * u128::from(v - PROBE_SLACK) > (u128::from(o) + 1) * u128::from(u)
    })
}

/// `division` in place of `best` where it is a split and pays more.
fn keep<F: FnMut(usize, u64) -> Option<u64>>(
    prices: &mut Prices<'_, F>,
    best: &mut Option<(u64, Division)>,
    division: Division,
) {
    if division.taking.len() < 2 {
        return;
    }
    let Some(paid) = total(prices, &division) else {
        return;
    };
    if best.as_ref().is_none_or(|(b, _)| paid > *b) {
        *best = Some((paid, division));
    }
}

/// **A division refined, and a route put in the place of one** (see the
/// module): the routes of `live` taking no part are offered amounts, the
/// [`ENTERING`] steepest at the probe, then put in the place of one that
/// keeps them out.
fn settle<F: FnMut(usize, u64) -> Option<u64>>(
    prices: &mut Prices<'_, F>,
    division: &mut Division,
    live: &[usize],
    most: usize,
    admitted: &impl Fn(usize, usize) -> bool,
) {
    let routes = prices.routes;
    let steepest = |division: &Division| {
        let mut them: Vec<usize> = live
            .iter()
            .copied()
            .filter(|r| !division.taking.contains(r))
            .collect();
        them.sort_by_key(|r| std::cmp::Reverse(routes[*r].map_or(0, |route| route.at_probe)));
        them
    };
    let mut entering = steepest(division);
    entering.truncate(ENTERING);
    refine(prices, division, &entering, most, admitted);
    let waiting = steepest(division);
    swap(prices, division, &waiting, most, admitted);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A deterministic generator: xorshift64, no dependency.
    struct Xorshift(u64);

    impl Xorshift {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        /// A number of up to `bits` bits, of any size under that.
        fn sized(&mut self, bits: u32) -> u64 {
            let width = 1 + self.next() % u64::from(bits);
            self.next() >> (64 - width)
        }
    }

    /// A pool for the tests: a constant product with its own reserves each
    /// side, a fee in bps taken from the input, and an amount past which it
    /// refuses.
    #[derive(Debug, Clone, Copy)]
    struct Pool {
        reserve_in: u128,
        reserve_out: u128,
        fee_bps: u64,
        most: u64,
    }

    impl Pool {
        fn out(&self, v: u64) -> Option<u64> {
            if v > self.most {
                return None;
            }
            let net = u128::from(v) * u128::from(10_000 - self.fee_bps) / 10_000;
            u64::try_from(self.reserve_out.checked_mul(net)? / (self.reserve_in + net)).ok()
        }

        fn any(rng: &mut Xorshift, x: u64) -> Pool {
            // Reserves around the amount, from a hundredth of it to a
            // thousand times.
            let scale = |rng: &mut Xorshift| {
                (u128::from(x) * u128::from(1 + rng.next() % 100_000) / 100).max(1)
            };
            Pool {
                reserve_in: scale(rng),
                reserve_out: scale(rng),
                fee_bps: [0, 1, 25, 30, 100, 1_000][(rng.next() % 6) as usize],
                most: if rng.next().is_multiple_of(4) {
                    x / 10 * (1 + rng.next() % 9)
                } else {
                    u64::MAX
                },
            }
        }
    }

    fn pool(reserve: u128, fee_bps: u64, most: u64) -> Pool {
        Pool {
            reserve_in: reserve,
            reserve_out: reserve,
            fee_bps,
            most,
        }
    }

    /// The routes of `pools` as the bound sees them at `x`.
    fn routes(pools: &[Pool], x: u64) -> Vec<Option<Route>> {
        let d = probe(x);
        pools
            .iter()
            .map(|p| {
                Some(Route {
                    at_probe: p.out(d)?,
                    at_full: p.out(x),
                })
            })
            .collect()
    }

    /// What the best pool pays alone for `x`.
    fn single(pools: &[Pool], x: u64) -> Option<u64> {
        pools.iter().filter_map(|p| p.out(x)).max()
    }

    /// The best division of `x` over every pool, in steps of `x/grid`:
    /// what a search with no limit on its prices would find.
    fn best_of_grid(pools: &[Pool], x: u64, grid: u64) -> u64 {
        fn go(pools: &[Pool], x: u64, grid: u64, left: u64, at: usize) -> Option<u64> {
            let amount = |u: u64| (u128::from(x) * u128::from(u) / u128::from(grid)) as u64;
            if at + 1 == pools.len() {
                return pools[at].out(amount(left) + x - amount(grid));
            }
            (0..=left)
                .filter_map(|u| {
                    let here = pools[at].out(amount(u))?;
                    here.checked_add(go(pools, x, grid, left - u, at + 1)?)
                })
                .max()
        }
        go(pools, x, grid, grid, 0).unwrap_or(0)
    }

    fn all(_: usize, _: usize) -> bool {
        true
    }

    /// **The threshold is a basis point over the single route, and an atom
    /// at least.**
    #[test]
    fn the_threshold_is_a_bps_and_at_least_an_atom() {
        assert_eq!(threshold(0), 1);
        assert_eq!(threshold(1), 2);
        assert_eq!(threshold(10_000), 10_001);
        assert_eq!(threshold(10_001), 10_003);
        assert_eq!(threshold(1_000_000), 1_000_100);
        assert_eq!(
            threshold(u64::MAX),
            u128::from(u64::MAX) * 10_001 / 10_000 + 1
        );
        assert_eq!(gain_bps(10_001, 10_000), 1);
        assert_eq!(gain_bps(9_000, 10_000), 0);
    }

    /// **The bound is never under a division** of concave curves: two to
    /// four constant products, every division on a grid of the amount.
    #[test]
    fn the_bound_is_over_every_division_of_concave_curves() {
        let mut rng = Xorshift(0x5eed_0000_0000_0011);
        for _ in 0..300 {
            let x = rng.sized(48).max(1_024);
            let n = 2 + (rng.next() % 3) as usize;
            let pools: Vec<Pool> = (0..n).map(|_| Pool::any(&mut rng, x)).collect();
            let r = routes(&pools, x);
            if r.iter().any(Option::is_none) {
                continue;
            }
            let grid = [0, 0, 64, 24, 12][n];
            let best = best_of_grid(&pools, x, grid);
            assert!(
                bound(x, probe(x), &r, PROBE_SLACK) >= u128::from(best),
                "{x} {pools:?}"
            );
        }
    }

    /// **Two pools alike split at half**, and three alike in thirds: each
    /// pays more than the division into fewer.
    #[test]
    fn pools_alike_take_equal_shares() {
        let x = 1_000_000_000;
        for n in [2usize, 3, 4] {
            let pools = vec![pool(10 * u128::from(x), 30, u64::MAX); n];
            let found = search(
                x,
                single(&pools, x).unwrap(),
                &routes(&pools, x),
                4,
                all,
                |i, v| pools[i].out(v),
            )
            .unwrap();
            assert_eq!(found.parts.len(), n, "{found:?}");
            for part in &found.parts {
                let even = x / n as u64;
                assert!(part.amount_in.abs_diff(even) <= x / 512, "{found:?}");
            }
            let fewer = best_of_grid(&pools[..n - 1], x, 64);
            assert!(found.out > fewer, "{n}: {} {fewer}", found.out);
        }
    }

    /// **At most `most` routes**: four pools alike, two at most.
    #[test]
    fn no_more_routes_than_most() {
        let x = 1_000_000_000;
        let pools = vec![pool(10 * u128::from(x), 30, u64::MAX); 4];
        let found = search(
            x,
            single(&pools, x).unwrap(),
            &routes(&pools, x),
            2,
            all,
            |i, v| pools[i].out(v),
        )
        .unwrap();
        assert_eq!(found.parts.len(), 2, "{found:?}");
        assert_eq!(
            search(x, 1, &routes(&pools, x), 1, all, |i, v| pools[i].out(v)),
            Err(Skip::NoPair)
        );
    }

    /// **A pool that fills less than a part still takes a share.** A deep
    /// pool and one that refuses past a fiftieth of the amount, at a better
    /// price: the shallow one takes what it fills, close to its most, and
    /// the two pay more than the deep one alone.
    #[test]
    fn a_pool_that_fills_less_than_a_part_still_takes_a_share() {
        let x = 1_000_000_000_000;
        let deep = Pool {
            reserve_in: 50 * u128::from(x),
            reserve_out: 50 * u128::from(x),
            fee_bps: 30,
            most: u64::MAX,
        };
        let shallow = Pool {
            reserve_in: 10 * u128::from(x),
            reserve_out: 10 * u128::from(x),
            fee_bps: 1,
            most: x / 50,
        };
        let pools = [deep, shallow];
        let r = routes(&pools, x);
        assert_eq!(r[1].unwrap().at_full, None);
        let alone = deep.out(x).unwrap();
        let found = search(x, alone, &r, 4, all, |i, v| pools[i].out(v)).unwrap();
        assert_eq!(found.parts.len(), 2, "{found:?}");
        let took = found.parts.iter().find(|p| p.route == 1).unwrap().amount_in;
        assert!(took <= x / 50 && took >= x / 50 - x / FINEST, "{took}");
        assert!(u128::from(found.out) >= threshold(alone));
    }

    /// **Routes not admitted together are not split**, and those that are
    /// go together.
    #[test]
    fn routes_not_admitted_together_are_not_split() {
        let x = 1_000_000_000;
        let pools = vec![pool(10 * u128::from(x), 30, u64::MAX); 3];
        let r = routes(&pools, x);
        let one = single(&pools, x).unwrap();
        assert_eq!(
            search(x, one, &r, 4, |_, _| false, |i, v| pools[i].out(v)),
            Err(Skip::NoPair)
        );
        // 0 goes with neither: 1 and 2 split.
        let found = search(x, one, &r, 4, |i, _| i != 0, |i, v| pools[i].out(v)).unwrap();
        let mut taken: Vec<usize> = found.parts.iter().map(|p| p.route).collect();
        taken.sort_unstable();
        assert_eq!(taken, [1, 2]);
    }

    /// A constant product with its own reserves, its fee and the most it
    /// takes, for the cases of capped routes.
    fn product(reserve_in: u128, reserve_out: u128, fee_bps: u64, most: u64) -> Pool {
        Pool {
            reserve_in,
            reserve_out,
            fee_bps,
            most,
        }
    }

    /// **A capped route that keeps out every other is left out, and the
    /// two that go together split**: the steepest route takes at most half
    /// the amount and goes with neither other, the third takes at most
    /// 30,000 and goes with the first. The greedy division gives the
    /// steepest route all it takes and then no route may take the rest;
    /// without it, the first and the third split, the third at its edge,
    /// as the section over the share of the pair finds (70,000 and 30,000
    /// for 8,207 and 19,387, 27,594).
    #[test]
    fn a_capped_route_that_keeps_out_the_others_is_left_out() {
        let x = 100_000;
        let pools = [
            product(99_697_000, 11_699_000, 1, u64::MAX),
            product(63_446_000, 99_910_000, 100, 50_000),
            product(89_227_000, 57_828_000, 25, 30_000),
        ];
        let d = probe(x);
        let r: Vec<Option<Route>> = pools
            .iter()
            .map(|p| {
                Some(Route {
                    at_probe: p.out(d)?,
                    at_full: p.out(x),
                })
            })
            .collect();
        assert_eq!(r[1].unwrap().at_full, None);
        let one = pools[0].out(x).unwrap();
        assert_eq!(one, 11_721);
        let found = search(
            x,
            one,
            &r,
            4,
            |i, j| (i, j) == (0, 2),
            |i, v| pools[i].out(v),
        )
        .unwrap();
        let taken: Vec<(usize, u64)> = found.parts.iter().map(|p| (p.route, p.amount_in)).collect();
        assert_eq!(taken, [(0, 70_000), (2, 30_000)], "{found:?}");
        assert_eq!(found.out, 27_594);
    }

    /// **The route that pays alone in a split in name only is left out for
    /// the others to be divided**: route 0 is steepest at the probe and goes with route 2
    /// only; the greedy division gives it and route 2 parts, and refined
    /// route 2 keeps one atom that pays nothing. Route 1, the best alone,
    /// goes with 3 and 4: without route 0 the division finds 1 and 3, over
    /// the two-route section's 18,862,991,526,307.
    #[test]
    fn a_split_in_name_only_leaves_its_route_out() {
        let x: u64 = 8_259_532_692_658;
        let pools = [
            product(477_235_798_981_779, 1_219_107_025_436_320, 1_000, u64::MAX),
            product(3_430_596_903_895_500, 7_879_511_593_468_805, 30, u64::MAX),
            product(
                916_725_533_558_111,
                1_640_673_574_069_585,
                30,
                2_477_859_807_795,
            ),
            product(
                951_993_738_155_761,
                1_531_069_575_238_013,
                30,
                3_303_813_077_060,
            ),
            product(
                6_459_945_709_581_674,
                700_243_181_683_545,
                25,
                825_953_269_265,
            ),
        ];
        // Each route priced at the whole amount alone.
        let r: Vec<Option<Route>> = [
            (18_543_864_410, None),
            (18_470_526_182, Some(18_868_571_308_760)),
            (14_392_284_110, None),
            (12_933_255_113, None),
            (872_143_410, None),
        ]
        .into_iter()
        .map(|(at_probe, at_full)| Some(Route { at_probe, at_full }))
        .collect();
        let admitted = |i: usize, j: usize| !(i * 3 + j + 3).is_multiple_of(4);
        let found = search(x, 15_459, &r, 4, admitted, |i, v| pools[i].out(v)).unwrap();
        let mut taken: Vec<usize> = found.parts.iter().map(|p| p.route).collect();
        taken.sort_unstable();
        assert_eq!(taken, [1, 3], "{found:?}");
        assert!(found.out > 18_862_991_526_307, "{found:?}");
    }

    /// **A probe paid in few atoms is rough**:
    /// at 19,567 the routes pay 15 and 16 atoms at the probe, and every
    /// move of the refinement loses an atom to rounding while a quarter of
    /// the amount moved at once gains two: the pairs are searched, and
    /// routes 2 and 3 split for 16,688, the threshold over route 2's 16,686.
    #[test]
    fn a_probe_paid_in_few_atoms_searches_the_pairs() {
        let x: u64 = 19_567;
        let pools = [
            product(16_713_348, 6_487_047, 25, u64::MAX),
            product(18_454_811, 9_622_854, 1_000, u64::MAX),
            product(18_424_482, 15_768_653, 25, u64::MAX),
            product(13_535_667, 12_825_385, 1_000, u64::MAX),
        ];
        let r: Vec<Option<Route>> = [
            (6, Some(7_566)),
            (8, None),
            (15, Some(16_686)),
            (16, Some(16_664)),
        ]
        .into_iter()
        .map(|(at_probe, at_full)| Some(Route { at_probe, at_full }))
        .collect();
        let admitted = |i: usize, j: usize| !(i * 3 + j + 1).is_multiple_of(4);
        let found = search(x, 16_686, &r, 4, admitted, |i, v| pools[i].out(v)).unwrap();
        let mut taken: Vec<usize> = found.parts.iter().map(|p| p.route).collect();
        taken.sort_unstable();
        assert_eq!(taken, [2, 3], "{found:?}");
        assert!(u128::from(found.out) >= threshold(16_686), "{found:?}");
    }

    /// **A route put in the place of the one that took every part is left
    /// out as well**: the greedy division gives
    /// route 2 every part, and route 1, which pays more alone and goes with
    /// neither other, is put in its place. Without route 1, route 2 keeps
    /// all but a part for route 0, the one route it goes with: over the
    /// threshold of a single route that pays far less, as the section finds.
    #[test]
    fn a_route_put_in_the_place_of_the_first_is_left_out_too() {
        let x: u64 = 7_640_082_071_648;
        let pools = [
            product(
                2_369_647_855_342_343,
                134_389_043_640_288,
                0,
                6_112_065_657_312,
            ),
            product(5_627_073_247_410_184, 7_545_650_657_242_430, 0, u64::MAX),
            product(4_404_048_909_380_773, 5_925_112_849_025_173, 30, u64::MAX),
        ];
        let r: Vec<Option<Route>> = [
            (423_132_857, None),
            (10_004_873_865, Some(10_231_113_267_765)),
            (10_007_762_375, Some(10_230_271_891_960)),
        ]
        .into_iter()
        .map(|(at_probe, at_full)| Some(Route { at_probe, at_full }))
        .collect();
        let admitted = |i: usize, j: usize| !(i * 3 + j + 3).is_multiple_of(4);
        let found = search(x, 1_733_999_223, &r, 4, admitted, |i, v| pools[i].out(v)).unwrap();
        let mut taken: Vec<usize> = found.parts.iter().map(|p| p.route).collect();
        taken.sort_unstable();
        assert_eq!(taken, [0, 2], "{found:?}");
        assert!(found.out >= 10_202_889_649_726, "{found:?}");
    }

    /// **A route alone that pays the threshold keeps a split**: where the
    /// caller's single route pays less than the steepest route alone, every
    /// part goes back to that route, and it keeps all but the probe for a
    /// route it goes with: a split that beats the single route is answered.
    #[test]
    fn a_route_alone_over_the_single_keeps_a_split() {
        let x = 1_000_000;
        let pools = [
            pool(1_000_000_000_000, 30, u64::MAX),
            pool(1_000_000_000, 30, u64::MAX),
        ];
        let one = pools[1].out(x).unwrap();
        let found = search(x, one, &routes(&pools, x), 4, all, |i, v| pools[i].out(v)).unwrap();
        assert_eq!(found.parts.len(), 2, "{found:?}");
        assert_eq!(found.parts[0].route, 0);
        assert!(found.out > pools[0].out(x - probe(x)).unwrap());
    }

    /// **A small amount on deep pools is not split**: the bound says so
    /// before anything is priced.
    #[test]
    fn a_small_amount_on_deep_pools_is_bounded_out() {
        let x = 1_000_000_000_000;
        let pools = vec![pool(1_000_000_000_000_000_000_000, 30, u64::MAX); 3];
        let mut asked = 0;
        let found = search(
            x,
            single(&pools, x).unwrap(),
            &routes(&pools, x),
            4,
            all,
            |i, v| {
                asked += 1;
                pools[i].out(v)
            },
        );
        assert_eq!((found, asked), (Err(Skip::Bound), 0));
    }

    /// **Every split answered is priced, and beats the single route**: its
    /// amounts are the whole, its outputs are what the caller's own prices
    /// say for them, their sum reaches the threshold, its routes go
    /// together, the largest first. The caller is asked once for an amount,
    /// and never for nothing, for the whole or for the probe's own amount.
    #[test]
    fn every_split_answered_is_what_the_caller_priced() {
        let mut rng = Xorshift(0x5eed_0000_0000_0003);
        let (mut splits, mut skips, mut most_asked) = (0u32, [0u32; 3], 0usize);
        for round in 0..20_000 {
            let x = if round % 2 == 0 {
                rng.sized(40).max(2)
            } else {
                rng.sized(64).max(2)
            };
            let n = 2 + (rng.next() % 5) as usize;
            let pools: Vec<Pool> = (0..n).map(|_| Pool::any(&mut rng, x)).collect();
            let Some(one) = single(&pools, x) else {
                continue;
            };
            let r = routes(&pools, x);
            let most = 2 + round % 3;
            let admitted = |i: usize, j: usize| i < j && !(i + j + round).is_multiple_of(5);
            let mut asked = std::collections::HashSet::new();
            let answer = search(x, one, &r, most, admitted, |i, v| {
                assert!(asked.insert((i, v)), "{x}: route {i} asked twice for {v}");
                assert!(v > 0 && v < x, "{x}: route {i} asked for {v}");
                assert_ne!(v, probe(x), "{x}: route {i} asked for the probe");
                pools[i].out(v)
            });
            most_asked = most_asked.max(asked.len());
            let found = match answer {
                Ok(found) => found,
                Err(skip) => {
                    skips[Skip::ALL.iter().position(|s| *s == skip).unwrap()] += 1;
                    continue;
                }
            };
            splits += 1;
            assert!((2..=most).contains(&found.parts.len()), "{found:?}");
            let taken: u64 = found.parts.iter().map(|p| p.amount_in).sum();
            assert_eq!(taken, x, "{found:?}");
            let mut paid = 0u64;
            for (at, p) in found.parts.iter().enumerate() {
                assert!(p.amount_in > 0);
                assert_eq!(pools[p.route].out(p.amount_in), Some(p.amount_out), "{p:?}");
                paid += p.amount_out;
                for q in &found.parts[at + 1..] {
                    assert!(
                        p.route != q.route && admitted(p.route.min(q.route), p.route.max(q.route))
                    );
                    assert!(p.amount_in >= q.amount_in);
                }
            }
            assert_eq!(paid, found.out);
            assert!(u128::from(found.out) >= threshold(one), "{one}: {found:?}");
        }
        assert_eq!(
            (splits, skips, most_asked),
            (3_997, [940, 442, 13_858], PRICES_MOST + PAIR_PRICES),
            "splits, skips by kind, the most prices one search asked for"
        );
    }

    /// **On curves that never refuse, the split is within a hundred
    /// thousandth of the best division** of two or three pools, on a fine
    /// grid.
    #[test]
    fn on_curves_that_never_refuse_the_split_is_close_to_the_best() {
        let mut rng = Xorshift(0x5eed_0000_0000_0004);
        let (mut splits, mut worst) = (0u32, 0f64);
        for round in 0..600 {
            let x = rng.sized(40).saturating_add(1_000_000);
            let n = 2 + round % 2;
            // Pools at about one price, of sizes of their own: where the
            // amount moves the price of any, they share it.
            let pools: Vec<Pool> = (0..n)
                .map(|_| {
                    let reserve = u128::from(x) * u128::from(1 + rng.next() % 1_000);
                    Pool {
                        reserve_in: reserve,
                        reserve_out: reserve * u128::from(9_900 + rng.next() % 200) / 10_000,
                        fee_bps: [1, 25, 30, 100][(rng.next() % 4) as usize],
                        most: u64::MAX,
                    }
                })
                .collect();
            let Some(one) = single(&pools, x) else {
                continue;
            };
            let Ok(found) = search(x, one, &routes(&pools, x), 4, all, |i, v| pools[i].out(v))
            else {
                continue;
            };
            splits += 1;
            let best = best_of_grid(&pools, x, if n == 2 { 4_096 } else { 256 });
            let short = best.saturating_sub(found.out) as f64 / best as f64;
            worst = worst.max(short);
        }
        assert!(splits > 50, "{splits}");
        assert!(worst < 1e-5, "{worst}");
    }

    #[test]
    fn the_skips_are_labelled() {
        let labels: Vec<&str> = Skip::ALL.iter().map(|s| s.label()).collect();
        assert_eq!(labels, ["no_pair", "bound", "no_gain"]);
    }

    /// **No input makes the search panic**: amounts at the ends of a u64,
    /// prices that do not fit together, routes that refuse everything.
    #[test]
    fn no_input_makes_the_search_panic() {
        let mut rng = Xorshift(0x5eed_0000_0000_0009);
        for _ in 0..5_000 {
            let x = rng.sized(64);
            let n = (rng.next() % 6) as usize;
            let r: Vec<Option<Route>> = (0..n)
                .map(|_| {
                    (!rng.next().is_multiple_of(5)).then(|| Route {
                        at_probe: rng.sized(64),
                        at_full: (!rng.next().is_multiple_of(3)).then(|| rng.sized(64)),
                    })
                })
                .collect();
            let seed = rng.next();
            let _ = search(
                x,
                rng.sized(64),
                &r,
                1 + (seed % 5) as usize,
                all,
                |i, v| {
                    let h = (seed ^ (i as u64) ^ v).wrapping_mul(0x9e37_79b9_7f4a_7c15);
                    (!h.is_multiple_of(7)).then_some(h >> (h % 64))
                },
            );
        }
    }

    /// **A route kept out by the one that took the first parts is put in
    /// its place where it pays more.** A deep pool A; B, shallow and at a
    /// tenth better a price, takes the first part; C, deeper, does not go
    /// with B. A and C pay about fifty basis points more than A and B.
    /// The split is A and C, within a tenth of a basis point of the best
    /// division of the two, and more than the best of A and B.
    #[test]
    fn a_route_kept_out_takes_the_place_of_the_one_that_kept_it() {
        let x = 1_000_000_000;
        let a = pool(20 * u128::from(x), 30, u64::MAX);
        let b = Pool {
            reserve_in: u128::from(x),
            reserve_out: u128::from(x) * 11 / 10,
            fee_bps: 1,
            most: u64::MAX,
        };
        let c = pool(8 * u128::from(x), 5, u64::MAX);
        let pools = [a, b, c];
        let apart = |i: usize, j: usize| (i, j) != (1, 2);
        let one = single(&pools, x).unwrap();
        let found = search(x, one, &routes(&pools, x), 4, apart, |i, v| pools[i].out(v)).unwrap();
        let mut taken: Vec<usize> = found.parts.iter().map(|p| p.route).collect();
        taken.sort_unstable();
        assert_eq!(taken, [0, 2], "{found:?}");
        let with_c = best_of_grid(&[a, c], x, 4_096);
        let with_b = best_of_grid(&[a, b], x, 4_096);
        assert!(found.out > with_b, "{} {with_b}", found.out);
        assert!(
            found.out as f64 >= with_c as f64 * (1.0 - 1e-5),
            "{} {with_c}",
            found.out
        );
    }
}
