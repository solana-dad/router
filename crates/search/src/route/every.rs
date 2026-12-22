//! **Every route**: the routes of two and three steps through any middle
//! the market holds, hub or not, each looked at where it can beat the best
//! route priced before it, and none left out by a count.
//!
//! The tiers before this one ([`super::tiers`]) find the routes most asks
//! are served on: through the hubs, the deepest neighbours, the quote
//! assets. Each reads a list cut at a fixed length, so a better route
//! through a middle past the cut, or through two middles none of which is
//! a hub or a quote asset, was never priced. This tier is the search's
//! guarantee that it was not missed: it reads every middle of the ask and
//! prices a route through it only where what the route can pay at most,
//! its **ceiling**, is above the best route priced so far.
//!
//! **A ceiling** is read from what the modules promise, never from a
//! guess: a swap of a pool pays no more than its spot answer for the
//! amount plus its small-trade bound ([`Pool::at_spot`],
//! [`Pool::small_trade_bound`]), nor more than the vault of the output
//! holds ([`Market::depth`]; a pool whose account names no vault has no
//! such cap). A leg's ceiling is its pools' best, and a route's the
//! ceilings of its legs one after the other. A route whose ceiling is not
//! above the best priced cannot be served before it, and is passed over.
//! The depth of the last leg is read first: it needs no pool's arithmetic.
//!
//! A route of fixed middles is priced as the tiers price theirs: the best
//! pool of each leg on what the one before delivers ([`Search::leg`]).
//! With every leg's best pool taken, that is the best route through those
//! middles: what a leg pays only grows with what it is given.
//!
//! **Which middles are read.** Two steps: every neighbour of the end with
//! fewer pools that has a pool with the other. Three steps: walking from
//! the end with fewer pools, every neighbour of it, and for each every
//! second middle among the neighbours of whichever of it and the far end
//! has fewer pools. A hub is a middle like any other mint. **Between two
//! busy mints** ([`BUSY`](crate::market::BUSY) pools or more each, the hubs
//! and the coins most traded) their common neighbours are tens of
//! thousands: the middles are read from what the market keeps of each busy
//! mint's pools ([`Market::rates`]), the two lists walked together, and
//! only those whose two legs can pay more are looked at. A market that
//! keeps none (the router's index with `route.between_busy` off) has
//! the hubs tried there. A busy end's own
//! neighbours are as many: next to a busy end the middle is a hub, and
//! where both ends are busy the look is made from each, so that a route of
//! three steps through a hub and any other mint is seen either way; one
//! through two mints neither of which is a hub, between two busy ends, is
//! not.
//!
//! **What a ceiling reads**: first what the market published, the depth
//! of the pool's vault of the output and its spot ([`Market::spot`]), a
//! word each, which pass over most middles; only a pool that passes them
//! is read, for its spot answer now. Walked from the output, each last
//! middle says once the least of it its last leg needs to beat the best
//! ([`Search::least_in`]), and a first middle whose pools with it hold
//! less is passed over on its depth alone.
//!
//! A ceiling costs the arithmetic of a spot answer for each pool it reads,
//! once an ask; it prices nothing, and is not counted as work
//! ([`super::work`]). A route priced here is priced as the tiers price,
//! within the ask's work: where the work ran out, the search is marked
//! cut, as it is in a tier. The ask's deadline is read between two
//! middles.
//!
//! **A cycle** is looked at the same way, out and back through every
//! neighbour and around every two, held to paying more than it takes;
//! out and back through a mint, the leg back takes the best pool of the
//! pair but the one out ([`Search::every_route`]). **Exact out** is looked
//! at the right way for the least input the tiers found
//! ([`Search::every_back`]): a route that takes less pays the amount asked
//! for that much, so the ceilings pick the routes worth pricing, and each
//! is priced walked back.
//!
//! [`Pool::at_spot`]: dad_venue::Pool::at_spot
//! [`Pool::small_trade_bound`]: dad_venue::Pool::small_trade_bound
//! [`Market::depth`]: crate::market::Market::depth
//! [`Market::spot`]: crate::market::Market::spot
//! [`Market::rates`]: crate::market::Market::rates

use dad_venue::Address;

use super::candidates::Ends;
use super::exact_out;
use super::price::walk;
use super::quote::Search;
use super::tiers::{steps, SHALLOW_STEPS};
use crate::market::{Market, MintId};

/// A ceiling no vault caps: the pool's account names none for the mint.
const OPEN: u64 = u64::MAX;

/// The steps of a route the deep look prices, for the walk of its legs.
const STEPS_DEEP: usize = 4;

/// How many middles are read between two looks at the ask's deadline.
const DEADLINE_EVERY: usize = 64;

/// **The most middles and pools the look at the one step first reads**
/// ([`Search::beats`]), its ceilings not counted as work: past them it
/// stops, and the ask is searched whole.
pub const ONE_STEP_READS: u32 = 1_024;

impl<'a, M: Market> Search<'a, M> {
    /// **Every route of two and three steps that can beat the best priced**
    /// (see the [module](self)), each priced and added to the routes.
    pub(super) fn every(&mut self) {
        let most = steps(self.ask.max_steps).min(SHALLOW_STEPS);
        if most < 2 {
            return;
        }
        if self.reverse {
            self.every_back(most);
            return;
        }
        // A cycle is served only where it pays more than it takes.
        let floor = if self.ends.cycle() { self.amount } else { 0 };
        let best = self
            .routes
            .iter()
            .map(|route| route.out())
            .max()
            .unwrap_or(0)
            .max(floor);
        self.every_from(most, best);
    }

    /// **Whether a route of two or three steps pays more than `best`**,
    /// exact in and no cycle, whatever the routes priced pay: the look at
    /// every middle from `best`, which stops at the first route it prices
    /// that does, and adds it to the routes, or at the first pool it meets
    /// that misses an account ([`Prices::met_unheld`]). What the one step
    /// first reads ([`super::quote`]).
    ///
    /// [`Prices::met_unheld`]: super::price::Prices::met_unheld
    pub(super) fn beats(&mut self, best: u64) -> bool {
        let most = steps(self.ask.max_steps).min(SHALLOW_STEPS);
        if most < 2 || self.reverse {
            return false;
        }
        self.first_look = true;
        self.reads = 0;
        self.every_from(most, best);
        self.first_look = false;
        std::mem::take(&mut self.beaten)
    }

    /// **Whether the look at the one step first read more than it may**
    /// ([`ONE_STEP_READS`]): it stopped short, and saw only part of the
    /// middles.
    pub(super) fn read_past(&self) -> bool {
        self.reads > ONE_STEP_READS
    }

    /// Whether the look at the one step first has its answer: a route
    /// that pays more, or a pool it cannot bound ([`Search::beats`]).
    fn done(&mut self) -> bool {
        if !self.first_look {
            return false;
        }
        self.reads += 1;
        self.beaten || self.reads > ONE_STEP_READS || self.p.prices.met_unheld()
    }

    /// [`Search::every`] from `best`, for routes of at most `most` steps.
    fn every_from(&mut self, most: u8, mut best: u64) {
        self.every_two(&mut best);
        if most >= 3 && !self.done() && !self.p.work.late() {
            self.every_three(&mut best);
        }
    }

    /// **Exact out**: a route that takes less than the least the tiers
    /// found, `least`, pays the amount asked for `least`, as what a route
    /// pays only grows with what it is given. So the look is made the
    /// right way, for `least` in, held to paying more than one atom under
    /// the amount asked: the routes it would price are kept by their mints
    /// and priced walked back, each served where it takes less than the
    /// least so far. With no route of the tiers, for as much of the input
    /// as a ceiling reads: every route that can pay the amount at all.
    fn every_back(&mut self, most: u8) {
        let least = self
            .routes
            .iter()
            .map(|route| route.out())
            .min()
            .unwrap_or(u64::MAX >> 8);
        let asked = self.amount;
        exact_out::face(self, false);
        self.amount = least;
        self.collecting = true;
        self.every.clear();
        let mut best = asked.saturating_sub(1);
        self.every_two(&mut best);
        if most >= 3 && !self.p.work.late() {
            self.every_three(&mut best);
        }
        self.collecting = false;
        exact_out::face(self, true);
        self.amount = asked;
        let mut least = least;
        for at in 0..self.every.len() {
            let (mints, len) = self.every[at];
            // Walked back: from the output asked to the input.
            let mut back = mints;
            back[..len as usize].reverse();
            self.every_route(&back[..len as usize], &mut least);
        }
    }

    /// Two steps through every middle of the ends.
    fn every_two(&mut self, best: &mut u64) {
        let Ends { input, output } = self.ends;
        let m = self.p.m;
        let read = middles(
            (self.near, self.near_bounds),
            m,
            (input, output),
            self.amount,
            *best,
        );
        // The rates of each middle as the book of the two ends keeps them,
        // where the market keeps ladders.
        let book = if m.keeps_ladders() {
            m.middles_of(input, output)
        } else {
            None
        };
        let input_low = input < output;
        for at in 0..read {
            if self.done() {
                return;
            }
            if at % DEADLINE_EVERY == DEADLINE_EVERY - 1 && self.p.work.late() {
                return;
            }
            // Read from the busy mints' rates, the most first: none after
            // the first that cannot beat the best now.
            if self
                .near_bounds
                .get(at)
                .is_some_and(|&(bound, _)| bound <= *best as f64)
            {
                break;
            }
            let middle = self.near[at];
            if self.ends.has(middle) {
                continue;
            }
            if !(self.joined(input, middle) && self.joined(middle, output)) {
                continue;
            }
            let (in_rate, out_rate) = match book.as_deref().and_then(|b| b.of_middle(middle)) {
                Some((low, high)) if input_low => (Some(*low), Some(*high)),
                Some((low, high)) => (Some(*high), Some(*low)),
                None => (None, None),
            };
            let depth = match &out_rate {
                Some(rate) => rate.leg_depth(false),
                None => self.depth_ceiling(middle, output),
            };
            if depth <= *best {
                continue;
            }
            let first = match in_rate
                .as_ref()
                .and_then(|rate| rate.leg_ceiling(true, self.amount))
            {
                Some(first) => first,
                None => self.ceiling(input, self.input, middle, self.amount),
            };
            if first == 0 {
                continue;
            }
            let key = m.mint_key(middle);
            let last = self.rate_ceiling(
                out_rate.as_ref(),
                false,
                (middle, key, output),
                first,
                *best,
            );
            if last <= *best {
                continue;
            }
            self.every_route(&[input, middle, output], best);
        }
    }

    /// Three steps through every two middles of the ends, walked from the
    /// end with fewer pools: each of its neighbours, then each mint that
    /// joins that neighbour to the far end.
    fn every_three(&mut self, best: &mut u64) {
        let Ends { input, output } = self.ends;
        let m = self.p.m;
        let busy = |mint| m.degree(mint) > crate::market::BUSY;
        if busy(input) && busy(output) && !self.ends.cycle() {
            // Both ends busy: the middle next to each end is a hub, so the
            // look is made from each, every middle beside a hub read
            // between it and the far end ([`between`]).
            self.every_three_from(true, best);
            self.every_three_from(false, best);
            self.every_three_plain(best);
        } else {
            self.every_three_from(m.degree(input) <= m.degree(output), best);
        }
    }

    /// **Three steps between two busy ends through two mints neither of
    /// which is a hub**: each neighbour `b` of the output, from the
    /// output's rates (`Market::rates`): the least of it its last leg needs
    /// to beat the best, from its rate; then each neighbour `a` of `b`,
    /// read from `b`'s pools where `b` is not busy, else from the two
    /// rates walked together, held to what the input's rate to it and
    /// `b`'s pools with it can bring. Where the market keeps no rates,
    /// nothing: the hubs were looked at.
    fn every_three_plain(&mut self, best: &mut u64) {
        let Ends { input, output } = self.ends;
        let m = self.p.m;
        let (Some(from), Some(to)) = (m.rates(input), m.rates(output)) else {
            return;
        };
        let hubs = m.hubs();
        for place in 0..to.ids.len() {
            if self.done() {
                return;
            }
            if place % DEADLINE_EVERY == DEADLINE_EVERY - 1 && self.p.work.late() {
                return;
            }
            // The work spent, no leg is priced any more: a route whose
            // legs were all priced before was itself priced before, on the
            // same amounts.
            if self.p.work.cut().is_some() {
                return;
            }
            let b = to.ids[place];
            if self.ends.has(b) || hubs.contains(&b) {
                continue;
            }
            let last = to.rates[place];
            // The least of `b` its last leg needs: past it the leg can
            // beat the best.
            let over = *best as f64;
            if last.back_ceiling(f64::MAX) <= over {
                continue;
            }
            // Worked out from the rate's bounds, checked, else halved.
            let mut low = last.back_least(over);
            if !low.is_finite() || last.back_ceiling(low) > over {
                let (mut under, mut high) = (0.0f64, 1.0f64);
                while last.back_ceiling(high) <= over && high < 1e30 {
                    high *= 2.0;
                }
                for _ in 0..64 {
                    let mid = (under + high) / 2.0;
                    if last.back_ceiling(mid) <= over {
                        under = mid;
                    } else {
                        high = mid;
                    }
                }
                low = under;
            }
            let mut needed = low.floor().max(0.0) as u64;
            if !self.joined(b, output) {
                continue;
            }
            // The last leg priced once a route through `b` reaches it, as
            // walked from the output ([`Search::least_paid`]).
            let mut paid_read = false;
            let read = if m.degree(b) > crate::market::BUSY {
                middles(
                    (self.far, self.far_bounds),
                    m,
                    (input, b),
                    self.amount,
                    needed,
                )
            } else {
                // Each read: no order is needed, and no depth is read.
                self.far_bounds.clear();
                read_near_any(self.far, m, b)
            };
            let b_key = m.mint_key(b);
            // The book of the input and `b`, where `b` is busy: the rates of
            // each middle read there.
            let ladders = m.keeps_ladders();
            let book = if ladders && m.degree(b) > crate::market::BUSY {
                m.middles_of(input, b)
            } else {
                None
            };
            let input_low = input < b;
            for at in 0..read {
                if self.done() {
                    return;
                }
                if self
                    .far_bounds
                    .get(at)
                    .is_some_and(|&(bound, _)| bound <= needed as f64)
                {
                    break;
                }
                let a = self.far[at];
                if a == b || self.ends.has(a) || hubs.contains(&a) {
                    continue;
                }
                // What the input's pools with `a` can bring of it, and the
                // rate `b` keeps of `a`.
                let (in_rate, b_rate) = match book.as_deref().and_then(|bk| bk.of_middle(a)) {
                    Some((low, high)) if input_low => (*low, Some(*high)),
                    Some((low, high)) => (*high, Some(*low)),
                    None => match from.ids.binary_search(&a) {
                        Ok(found) => (from.rates[found], None),
                        Err(_) => continue,
                    },
                };
                let one = in_rate.out_ceiling(self.amount as f64);
                if one <= 0.0 || !self.joined(a, b) {
                    continue;
                }
                let one = if one >= u64::MAX as f64 {
                    u64::MAX
                } else {
                    one.ceil() as u64
                };
                let a_key = m.mint_key(a);
                let two = self.rate_ceiling(b_rate.as_ref(), false, (a, a_key, b), one, needed);
                if two <= needed {
                    continue;
                }
                if !paid_read {
                    paid_read = true;
                    match self.least_paid(b, b_key, output, *best) {
                        Some(Some(paid)) => needed = needed.max(paid),
                        Some(None) => break,
                        None => {}
                    }
                    if two <= needed {
                        continue;
                    }
                }
                let rate = ladders.then_some(&last);
                let paid = self.rate_ceiling(rate, false, (b, b_key, output), two, *best);
                if paid <= *best || !self.joined(input, a) {
                    continue;
                }
                self.every_route(&[input, a, b, output], best);
            }
        }
    }

    /// **Four steps through every mint two steps from the input**, where
    /// the shorter tiers served nothing (`super::deep`): for each, the best
    /// half of two steps to it through every middle and the best half on
    /// from what it brings, as one route. Exact in, within the ask's work.
    pub(super) fn every_deep(&mut self) {
        if self.reverse || self.ends.cycle() {
            return;
        }
        let Ends { input, output } = self.ends;
        // A meeting point is two steps from both ends: a half to a mint
        // nothing leaves for the output is not priced.
        let from_input = self.two_steps_from(input);
        let from_output = self.two_steps_from(output);
        let meets: Vec<MintId> = from_input
            .into_iter()
            .filter(|meet| from_output.binary_search(meet).is_ok())
            .collect();
        for (at, &meet) in meets.iter().enumerate() {
            if at % DEADLINE_EVERY == DEADLINE_EVERY - 1
                && (self.p.work.late() || self.p.work.cut().is_some())
            {
                return;
            }
            let Some(left) = self.every_half(input, self.input, meet, self.amount) else {
                continue;
            };
            if let Some(right) = self.every_half(meet, left.output, output, left.out) {
                self.compose(&left, &right);
            }
        }
    }

    /// **The mints two steps from `end`**, neither end of the ask, sorted:
    /// each neighbour's neighbours ([`middles`]), the hubs past a busy one.
    fn two_steps_from(&mut self, end: MintId) -> Vec<MintId> {
        let m = self.p.m;
        let mut two: Vec<MintId> = Vec::new();
        let read = middles((self.near, self.near_bounds), m, (end, end), 0, 0);
        for at in 0..read {
            let a = self.near[at];
            if self.ends.has(a) {
                continue;
            }
            let read2 = middles((self.far, self.far_bounds), m, (a, a), 0, 0);
            two.extend(
                self.far[..read2]
                    .iter()
                    .copied()
                    .filter(|b| !self.ends.has(*b) && *b != a),
            );
        }
        two.sort_unstable();
        two.dedup();
        two
    }

    /// **The best half of two steps from `from` (the mint `input`) to
    /// `to` with `amount`**, through every middle ([`middles`]): each priced
    /// as a leg and the leg on from it.
    fn every_half(
        &mut self,
        from: MintId,
        input: Address,
        to: MintId,
        amount: u64,
    ) -> Option<super::quote::Half> {
        let m = self.p.m;
        let walk = walk(STEPS_DEEP);
        let read = middles((self.far, self.far_bounds), m, (from, to), amount, 0);
        let mut best: Option<super::quote::Half> = None;
        for at in 0..read {
            let middle = self.far[at];
            if middle == from || middle == to {
                continue;
            }
            if !(self.joined(from, middle) && self.joined(middle, to)) {
                continue;
            }
            let Some(&first) = self.leg(from, input, middle, amount, walk).first() else {
                continue;
            };
            let next = self.output(&first);
            let Some(&second) = self.leg(middle, next, to, first.out, walk).first() else {
                continue;
            };
            if best.as_ref().is_none_or(|half| second.out > half.out) {
                let mut hops = super::quote::Path::new();
                let _ = hops.push((first.pool, from, middle));
                let _ = hops.push((second.pool, middle, to));
                best = Some(super::quote::Half {
                    hops,
                    out: second.out,
                    output: self.output(&second),
                });
            }
        }
        best
    }

    /// [`Search::every_three`] from one end: the input `forward`, else
    /// the output.
    fn every_three_from(&mut self, forward: bool, best: &mut u64) {
        let Ends { input, output } = self.ends;
        let m = self.p.m;
        let (end, far) = if forward {
            (input, output)
        } else {
            (output, input)
        };
        // A busy end: the middle next to it is a hub.
        let read = middles((self.near, self.near_bounds), m, (end, end), 0, 0);
        let mut looked = 0;
        for at in 0..read {
            if self.done() {
                return;
            }
            let near = self.near[at];
            if self.ends.has(near) {
                continue;
            }
            // Forward, what the first leg can deliver; walked from the
            // output, whether its last leg can beat the best at all.
            let first = if forward {
                if !self.joined(input, near) {
                    continue;
                }
                self.ceiling(input, self.input, near, self.amount)
            } else {
                if !self.joined(near, output) || self.depth_ceiling(near, output) <= *best {
                    continue;
                }
                OPEN
            };
            if first == 0 {
                continue;
            }
            // Walked from the output, the least of `near` its last leg needs
            // to beat the best: a first leg and a middle one that cannot
            // bring that much are passed over, the depth of the middle one
            // read first.
            let needed = if forward {
                0
            } else {
                let key = m.mint_key(near);
                let Some(needed) = self.least_in(near, key, output, *best) else {
                    continue;
                };
                needed
            };
            let mut needed = needed;
            // Walked from the output, the last leg priced, once a route
            // through `near` reaches it: the same for every first middle, it
            // holds them to what its pools pay, impact and all.
            let mut paid_read = forward;
            let near_key = m.mint_key(near);
            // The middles between the neighbour and the far end, for what
            // the route brings to the first to pay more than the last
            // needs: forward, the first leg's ceiling at the neighbour and
            // the best at the output; back, the ask's amount at the input
            // and the least the neighbour needs.
            // The rates of each middle as the book of the two busy mints
            // keeps them, where the market keeps ladders: what the legs
            // through it pay and hold, no pool read where as tight.
            let book = if m.keeps_ladders() {
                m.middles_of(near, far)
            } else {
                None
            };
            let near_low = near < far;
            // Walked from the output, what the last leg can hold, once.
            let near_depth = if forward {
                0
            } else {
                self.depth_ceiling(near, output)
            };
            let (read2, over) = if forward {
                let read = middles((self.far, self.far_bounds), m, (near, far), first, *best);
                (read, None)
            } else {
                let read = middles(
                    (self.far, self.far_bounds),
                    m,
                    (far, near),
                    self.amount,
                    needed,
                );
                (read, Some(needed))
            };
            for at2 in 0..read2 {
                if self.done() {
                    return;
                }
                looked += 1;
                if looked % DEADLINE_EVERY == 0 && self.p.work.late() {
                    return;
                }
                // Read from the busy mints' rates, the most first: none
                // after the first that cannot beat what is needed now.
                let needed_now = if over.is_some() { needed } else { *best } as f64;
                if self
                    .far_bounds
                    .get(at2)
                    .is_some_and(|&(bound, _)| bound <= needed_now)
                {
                    break;
                }
                let other = self.far[at2];
                if other == near || self.ends.has(other) {
                    continue;
                }
                // The middles in the order of the route.
                let (a, b) = if forward {
                    (near, other)
                } else {
                    (other, near)
                };
                if !(self.joined(input, a) && self.joined(a, b) && self.joined(b, output)) {
                    continue;
                }
                // The neighbour's rate of the middle and the far end's.
                let (near_rate, far_rate) = match book.as_deref().and_then(|b| b.of_middle(other)) {
                    Some((low, high)) if near_low => (Some(*low), Some(*high)),
                    Some((low, high)) => (Some(*high), Some(*low)),
                    None => (None, None),
                };
                // Forward the route is near, other, far; back far, other,
                // near: the near rate's side out is the leg from near.
                let last_depth = if forward {
                    match &far_rate {
                        Some(rate) => rate.leg_depth(false),
                        None => self.depth_ceiling(b, output),
                    }
                } else {
                    near_depth
                };
                let mid_depth = match &near_rate {
                    Some(rate) => rate.leg_depth(forward),
                    None => self.depth_ceiling(a, b),
                };
                if last_depth <= *best || mid_depth <= needed {
                    continue;
                }
                let one = if forward {
                    first
                } else {
                    match far_rate
                        .as_ref()
                        .and_then(|rate| rate.leg_ceiling(true, self.amount))
                    {
                        Some(one) => one,
                        None => self.ceiling(input, self.input, a, self.amount),
                    }
                };
                if one == 0 {
                    continue;
                }
                let (a_key, b_key) = if forward {
                    (near_key, m.mint_key(b))
                } else {
                    (m.mint_key(a), near_key)
                };
                let two =
                    self.rate_ceiling(near_rate.as_ref(), forward, (a, a_key, b), one, needed);
                if two <= needed {
                    continue;
                }
                if !paid_read {
                    paid_read = true;
                    match self.least_paid(b, b_key, output, *best) {
                        Some(Some(paid)) => needed = needed.max(paid),
                        Some(None) => break,
                        None => {}
                    }
                    if two <= needed {
                        continue;
                    }
                }
                let rate = far_rate.as_ref().filter(|_| forward);
                let last = self.rate_ceiling(rate, false, (b, b_key, output), two, *best);
                if last <= *best {
                    continue;
                }
                self.every_route(&[input, a, b, output], best);
            }
        }
    }

    /// **The route through `mints`, priced**: the best pool of each leg on
    /// what the one before delivers, added where it prices and beats
    /// `best`, which it moves: more paid, or walked back less taken. A leg
    /// takes no pool the route took before it: out and back through a mint
    /// of a cycle, the leg back takes the pair's best pool but the one out,
    /// and the route out on the pair's second best is priced too, as the
    /// best back may be the best out. While the look only collects
    /// ([`Search::every_back`]), the mints are kept and nothing priced.
    fn every_route(&mut self, mints: &[MintId], best: &mut u64) {
        if self.collecting {
            let mut kept = [MintId::default(); 4];
            kept[..mints.len()].copy_from_slice(mints);
            if !self.every.contains(&(kept, mints.len() as u8)) {
                self.every.push((kept, mints.len() as u8));
            }
            return;
        }
        let firsts = if self.ends.cycle() { 2 } else { 1 };
        for first in 0..firsts {
            self.every_route_from(mints, first, best);
        }
    }

    /// [`Search::every_route`], its first leg on the pool of that place
    /// among the leg's best.
    fn every_route_from(&mut self, mints: &[MintId], first: usize, best: &mut u64) {
        let walk = walk(mints.len() - 1);
        let mut hops: [(crate::market::PoolId, MintId, MintId); 3] = Default::default();
        let mut input = self.input;
        let mut amount = self.amount;
        for (at, pair) in mints.windows(2).enumerate() {
            let legs = self.leg(pair[0], input, pair[1], amount, walk);
            let used = &hops[..at];
            let mut free = legs
                .iter()
                .filter(|priced| used.iter().all(|hop| hop.0 != priced.pool));
            let pick = if at == 0 {
                free.nth(first)
            } else {
                free.next()
            };
            let Some(&priced) = pick else {
                return;
            };
            hops[at] = (priced.pool, pair[0], pair[1]);
            input = self.output(&priced);
            amount = priced.out;
        }
        let beats = if self.reverse {
            amount < *best
        } else {
            amount > *best
        };
        if !beats {
            return;
        }
        if let Some(route) = self.path(&hops[..mints.len() - 1]) {
            *best = route.out();
            self.routes.push(route);
            self.beaten = self.first_look;
        }
    }

    /// **The most a leg from `from` (the mint `input`) to `to` can pay for
    /// `amount`**: of the pools of the pair the ask allows, the most any
    /// pays at most, its spot answer and its small-trade bound, capped by
    /// what its vault of `to` holds. Nothing where none has a spot answer.
    pub(super) fn ceiling(&mut self, from: MintId, input: Address, to: MintId, amount: u64) -> u64 {
        if amount == 0 {
            return 0;
        }
        let m = self.p.m;
        let list = self.lists.all(m, from, to);
        let mut most = 0;
        for at in 0..list.len() {
            let pool = self.lists.pool(list, at).pool;
            if let Some(ceiling) = self.pool_ceiling(pool, (from, input), to, amount, most) {
                most = most.max(ceiling);
            }
        }
        most
    }

    /// **The most `pool` can pay for `amount` of `from` (the mint
    /// `input`)**, capped by its vault of `to`: its spot as the market
    /// published it with the state ([`Market::spot`]), read from the pool
    /// ([`Pricer::ceiling`](super::price::Pricer::ceiling)) where none was.
    /// `None` where it has no spot answer, or cannot pay more than `over`.
    pub(super) fn pool_ceiling(
        &mut self,
        pool: crate::market::PoolId,
        (from, input): (MintId, Address),
        to: MintId,
        amount: u64,
        over: u64,
    ) -> Option<u64> {
        let m = self.p.m;
        self.reads += 1;
        let cap = depth_cap(m.depth(pool, to));
        if cap <= over {
            return None;
        }
        // The spot the market published bounds the pool as well as one
        // read now, the same state's, where it does not move with time; the
        // pool is read where it does (a fee that falls with time, which a
        // published spot takes at its least), or where none was published.
        let spot = m.spot(pool, from);
        let published = published_ceiling(m, pool, from, spot, amount, over);
        if published.is_some_and(|ceiling| ceiling.min(cap) <= over) {
            return None;
        }
        let ceiling = match published {
            Some(ceiling) if !spot.moves() => ceiling,
            _ => self.p.ceiling(pool, from, input, amount)?,
        };
        let ceiling = ceiling.min(cap);
        (ceiling > over).then_some(ceiling)
    }

    /// **What a leg from `from` (the mint `input`) to `to` can pay at most
    /// for `amount`**, where it must pay more than `over`: from `rate`, the
    /// rate a busy mint keeps of the pair (`out`: from the busy mint),
    /// where it bounds the pools as tightly as their own bounds
    /// ([`Rate::leg_ceiling`]) or already cannot pay more than `over`;
    /// else read from the pools ([`Search::ceiling`]).
    ///
    /// [`Rate::leg_ceiling`]: crate::market::Rate::leg_ceiling
    fn rate_ceiling(
        &mut self,
        rate: Option<&crate::market::Rate>,
        out: bool,
        (from, input, to): (MintId, Address, MintId),
        amount: u64,
        over: u64,
    ) -> u64 {
        if let Some(rate) = rate {
            if let Some(ceiling) = rate.leg_ceiling(out, amount) {
                return ceiling;
            }
            let bound = rate.leg_bound(out, amount);
            if bound <= over {
                return bound;
            }
        }
        self.ceiling(from, input, to, amount)
    }

    /// [`Search::pool_ceiling`], the pool read where its published spot
    /// passes: a leg of a ranked pair holds the pools its ranks left out
    /// to their spot answers now, a bound a little tighter, so that pools
    /// near the best are not priced for the published bound's slack.
    pub(super) fn pool_ceiling_read(
        &mut self,
        pool: crate::market::PoolId,
        (from, input): (MintId, Address),
        to: MintId,
        amount: u64,
        over: u64,
    ) -> Option<u64> {
        let m = self.p.m;
        let cap = depth_cap(m.depth(pool, to));
        if cap <= over
            || published_ceiling(m, pool, from, m.spot(pool, from), amount, over)
                .is_some_and(|ceiling| ceiling.min(cap) <= over)
        {
            return None;
        }
        Some(self.p.ceiling(pool, from, input, amount)?.min(cap))
    }

    /// **The most of `from` (the mint `input`) whose leg to `to` cannot
    /// pay more than `best`**, or a little less: what a route through `from`
    /// must bring to it, and more. From each pool's spot as the market
    /// published it, the amount its ceiling reaches `best` at, worked out
    /// and checked against the leg's ceiling ([`Search::loose_ceiling`]), a
    /// bound no lower than the pools', so the amount found is no more than
    /// the least that pays more. `None` where no pool of the pair can pay
    /// more than `best` at any amount: its vault of `to` holds no more, or
    /// it has no spot answer.
    fn least_in(&mut self, from: MintId, input: Address, to: MintId, best: u64) -> Option<u64> {
        let m = self.p.m;
        let list = self.lists.all(m, from, to);
        // Each pool that can pay more than `best`: from its published spot,
        // the amount its ceiling reaches `best` at, a little under; read
        // from the pools where one has none.
        let mut under: Option<u64> = None;
        let mut read = false;
        for at in 0..list.len() {
            let pool = self.lists.pool(list, at).pool;
            if depth_cap(m.depth(pool, to)) <= best {
                continue;
            }
            let spot = m.spot(pool, from);
            if spot == crate::market::Spot::NOTHING {
                continue;
            }
            if !spot.known() {
                // Refused at the ask's clock, it pays nothing at any
                // amount. Else the ceiling is read, from this amount on.
                read |= self.p.ceiling(pool, from, input, u64::MAX).is_some();
                continue;
            }
            let rate = spot.worth() as f64 / (1u64 << spot.shift()) as f64;
            let paid = (best as f64 - 2.0 * rate.ceil() - 3.0).max(0.0);
            let amount = (paid / (rate * (1.0 + 2e-4)) - 2.0).max(0.0);
            let amount = if amount >= (1u64 << spot.shift()) as f64 {
                1u64 << spot.shift()
            } else {
                amount as u64
            };
            under = Some(under.map_or(amount, |under| under.min(amount)));
        }
        if read {
            return self.least_in_read(from, input, to, best);
        }
        let mut under = under?;
        // Held to the ceiling, which rounds and adds what a swap keeps.
        while under > 0 && self.loose_ceiling(from, input, to, under) > best {
            under /= 2;
        }
        // Raised where the pools' ladders say the swap's impact takes
        // more: doubled while the ceiling holds, then halved between.
        if under > 0
            && m.keeps_ladders()
            && (0..list.len()).any(|at| m.ladder(self.lists.pool(list, at).pool, from).known())
        {
            let mut over = under;
            while over < 1 << 62 && self.loose_ceiling(from, input, to, over * 2) <= best {
                under = over * 2;
                over = under;
            }
            let mut over = over.saturating_mul(2);
            for _ in 0..12 {
                if over - under <= under / 256 + 1 {
                    break;
                }
                let mid = under + (over - under) / 2;
                if self.loose_ceiling(from, input, to, mid) <= best {
                    under = mid;
                } else {
                    over = mid;
                }
            }
        }
        Some(under)
    }

    /// [`Search::least_in`] where a pool of the pair has no published spot:
    /// found by halving the amounts on the ceiling, which grows with the
    /// amount.
    fn least_in_read(
        &mut self,
        from: MintId,
        input: Address,
        to: MintId,
        best: u64,
    ) -> Option<u64> {
        if self.loose_ceiling(from, input, to, u64::MAX) <= best {
            return None;
        }
        let (mut under, mut over) = (0u64, 1u64 << 48);
        if self.loose_ceiling(from, input, to, over) <= best {
            (under, over) = (over, u64::MAX);
        }
        while over - under > 1 {
            let mid = under + (over - under) / 2;
            if self.loose_ceiling(from, input, to, mid) <= best {
                under = mid;
            } else {
                over = mid;
            }
        }
        Some(under)
    }

    /// **The most of `from` (the mint `input`) whose leg to the ask's
    /// output pays no more than `best`, its pools priced**: the least each
    /// pool takes for one atom more than `best` (its exact-out inversion,
    /// [`super::invert`]), the least of them, less one; held only where
    /// every pool of the leg, priced exact in at that amount, pays no more
    /// than `best` (a leg pays more only for more), so that it holds
    /// whatever the inversions found. `Some(None)` where no pool pays more
    /// than `best` at any amount; `None` where it does not hold, or the
    /// work ran out, and the ceiling's amount is all that is known.
    fn least_paid(
        &mut self,
        from: MintId,
        input: Address,
        to: MintId,
        best: u64,
    ) -> Option<Option<u64>> {
        let m = self.p.m;
        let walk = walk(3);
        let output = self.ask.output;
        let target = best.checked_add(1)?;
        let list = self.lists.all(m, from, to);
        let mut least: Option<u64> = None;
        for at in 0..list.len() {
            let pool = self.lists.pool(list, at).pool;
            if depth_cap(m.depth(pool, to)) <= best {
                continue;
            }
            let found = super::invert::invert(
                &mut self.p,
                self.inversions,
                pool,
                to,
                output,
                from,
                target,
                walk,
            )?;
            if let Ok(priced) = found {
                least = Some(least.map_or(priced.out, |least| least.min(priced.out)));
            }
        }
        let Some(least) = least else {
            return Some(None);
        };
        let under = least.checked_sub(1)?;
        for at in 0..list.len() {
            let pool = self.lists.pool(list, at).pool;
            match self.price(pool, from, input, under, walk)? {
                Ok(priced) if priced.out > best => return None,
                _ => {}
            }
        }
        Some(Some(under))
    }

    /// **[`Search::ceiling`], from the spots the market published**
    /// ([`Market::spot`]) where they bound the amount, each capped by its
    /// vault of `to`; the pool read where none does. No lower than the
    /// ceiling, and read with no pool's arithmetic.
    fn loose_ceiling(&mut self, from: MintId, input: Address, to: MintId, amount: u64) -> u64 {
        let m = self.p.m;
        let list = self.lists.all(m, from, to);
        let mut most = 0;
        for at in 0..list.len() {
            let pool = self.lists.pool(list, at).pool;
            let cap = depth_cap(m.depth(pool, to));
            if cap <= most {
                continue;
            }
            let ceiling = match published_ceiling(m, pool, from, m.spot(pool, from), amount, most) {
                Some(ceiling) => Some(ceiling),
                None => self.p.ceiling(pool, from, input, amount),
            };
            if let Some(ceiling) = ceiling {
                most = most.max(ceiling.min(cap));
            }
        }
        most
    }

    /// **The most any pool of the pair the ask allows holds of `to`**:
    /// what a route that ends with a leg of the pair pays at most, read
    /// with no arithmetic. [`OPEN`] where a pool names no vault of it.
    pub(super) fn depth_ceiling(&mut self, from: MintId, to: MintId) -> u64 {
        let m = self.p.m;
        let list = self.lists.all(m, from, to);
        let mut most = 0;
        for at in 0..list.len() {
            let pool = self.lists.pool(list, at).pool;
            most = most.max(depth_cap(m.depth(pool, to)));
        }
        most
    }
}

/// **The most `pool` pays for `amount` of `from` as the market published
/// it**: the least of its spot's ceiling ([`Spot::ceiling`]) and its
/// ladder's, with the impact of the swap
/// ([`Ladder::ceiling`](crate::market::Ladder::ceiling)); `None` where
/// neither bounds the amount, and the pool is read. The ladder is read
/// only where the spot's ceiling is over `over`: under it, the pool pays
/// no more than `over` either way.
///
/// [`Spot::ceiling`]: crate::market::Spot::ceiling
fn published_ceiling<M: Market>(
    m: &M,
    pool: crate::market::PoolId,
    from: MintId,
    spot: crate::market::Spot,
    amount: u64,
    over: u64,
) -> Option<u64> {
    let spot = spot.ceiling(amount);
    if !m.keeps_ladders() || spot.is_some_and(|spot| spot <= over) {
        return spot;
    }
    match (spot, m.ladder(pool, from).ceiling(amount)) {
        (Some(spot), Some(ladder)) => Some(spot.min(ladder)),
        (spot, ladder) => spot.or(ladder),
    }
}

/// What a pool's depth caps a swap's output at: [`OPEN`] where the market
/// says none.
pub(super) const fn depth_cap(depth: u64) -> u64 {
    if depth == 0 {
        OPEN
    } else {
        depth
    }
}

/// **The mints a search tries between `a` and `b`**, for `amount` of `a`
/// to pay more than `over` of `b` through them: read into `near`, which
/// grows to hold them, how many. Every neighbour of the one with fewer
/// pools, deepest first, where it is not busy
/// ([`BUSY`](crate::market::BUSY)). Between two busy mints, the
/// neighbours of both whose pools can pay more than `over`, read from what
/// the market keeps of each busy mint's pools ([`Market::rates`]): no
/// pool is read; where it keeps none, the hubs. `a` and `b` the same: its
/// neighbours, or the hubs where it is busy.
fn middles<M: Market>(
    (near, bounds): (&mut Vec<MintId>, &mut Vec<(f64, MintId)>),
    market: &M,
    (a, b): (MintId, MintId),
    amount: u64,
    over: u64,
) -> usize {
    bounds.clear();
    let scan = if market.degree(a) <= market.degree(b) {
        a
    } else {
        b
    };
    if market.degree(scan) <= crate::market::BUSY {
        return read_near(near, market, scan);
    }
    near.clear();
    if a != b {
        // The common neighbours the market keeps with the rates; else the
        // two lists walked.
        if let Some(book) = market.middles_of(a, b) {
            from_book((near, bounds), &book, a < b, amount, over);
            return near.len();
        }
        if let (Some(from), Some(to)) = (market.rates(a), market.rates(b)) {
            between((near, bounds), (a, &from), (b, &to), amount, over);
            return near.len();
        }
    }
    near.extend_from_slice(market.hubs());
    near.len()
}

/// **The neighbours of both `a` and `b` whose pools can pay more than
/// `over` of `b` for `amount` of `a`**, into `near`, the most they can pay
/// into `bounds`, the most first: the shorter list of neighbours walked,
/// each found in the longer by galloping on their numbers, four bytes a
/// neighbour, and each common one's rates read. A caller passes over the rest from the first that cannot
/// pay more than what it needs by then.
fn between(
    (near, bounds): (&mut Vec<MintId>, &mut Vec<(f64, MintId)>),
    (a, from): (MintId, &crate::market::Rates),
    (b, to): (MintId, &crate::market::Rates),
    amount: u64,
    over: u64,
) {
    let (amount, over) = (amount as f64, over as f64);
    // The shorter list walked, each neighbour found in the longer by
    // galloping from where the last was, on the numbers alone.
    let from_shorter = from.ids.len() <= to.ids.len();
    let (short, long) = if from_shorter { (from, to) } else { (to, from) };
    let mut at = 0;
    for (place, &x) in short.ids.iter().enumerate() {
        let mut step = 1;
        let mut hi = at;
        while hi < long.ids.len() && long.ids[hi] < x {
            at = hi + 1;
            hi += step;
            step *= 2;
        }
        let hi = hi.min(long.ids.len());
        at += long.ids[at..hi].partition_point(|&y| y < x);
        if at >= long.ids.len() {
            break;
        }
        if long.ids[at] != x || x == a || x == b {
            continue;
        }
        let (first, second) = if from_shorter {
            (&short.rates[place], &long.rates[at])
        } else {
            (&long.rates[at], &short.rates[place])
        };
        let bound = second.back_ceiling(first.out_ceiling(amount));
        if bound > over {
            bounds.push((bound, x));
        }
    }
    // The most first, ties in the neighbours' order.
    bounds.sort_unstable_by(|x, y| y.0.total_cmp(&x.0).then(x.1.cmp(&y.1)));
    near.extend(bounds.iter().map(|(_, middle)| *middle));
}

/// [`between`], from the middles the market keeps ([`Middles`]): each
/// common neighbour's rates read in their places, no list walked. `low`:
/// whether the mint the amount is of is the book's smaller number.
///
/// [`Middles`]: crate::market::Middles
fn from_book(
    (near, bounds): (&mut Vec<MintId>, &mut Vec<(f64, MintId)>),
    book: &crate::market::Middles,
    low: bool,
    amount: u64,
    over: u64,
) {
    let (amount, over) = (amount as f64, over as f64);
    for at in 0..book.places.len() {
        let (x, low_rate, high_rate) = book.at(at);
        let (first, second) = if low {
            (low_rate, high_rate)
        } else {
            (high_rate, low_rate)
        };
        let bound = second.back_ceiling(first.out_ceiling(amount));
        if bound > over {
            bounds.push((bound, x));
        }
    }
    // The most first, ties in the neighbours' order.
    bounds.sort_unstable_by(|x, y| y.0.total_cmp(&x.0).then(x.1.cmp(&y.1)));
    near.extend(bounds.iter().map(|(_, middle)| *middle));
}

/// **Every neighbour of `mint`**, in no order, read into `near`, which
/// grows to hold them: how many ([`Market::near_any`]).
fn read_near_any<M: Market>(near: &mut Vec<MintId>, market: &M, mint: MintId) -> usize {
    let room = market.degree(mint);
    if near.len() < room {
        near.resize(room, MintId::default());
    }
    market.near_any(mint, &mut near[..room]).min(room)
}

/// **Every neighbour of `mint`**, deepest first, read into `near`, which
/// grows to hold them: how many.
fn read_near<M: Market>(near: &mut Vec<MintId>, market: &M, mint: MintId) -> usize {
    let room = market.degree(mint);
    if near.len() < room {
        near.resize(room, MintId::default());
    }
    market.near(mint, &mut near[..room]).min(room)
}

#[cfg(test)]
mod tests {
    use super::super::quote::kit::{self, ask, mint, pools, Kit};
    use crate::market::Market;

    const E12: u64 = 1_000_000_000_000;

    /// **A better route through a middle past the fifty of two steps is
    /// served.** Two coins share fifty-one middles, none a hub. The fifty
    /// deepest towards the input pay a tenth less on their second leg;
    /// the fifty-first, the shallowest, pays the price. The tier of
    /// neighbours prices the fifty deepest and no more.
    ///
    /// Red before the look at every middle: a route through one of the
    /// fifty, a tenth under.
    #[test]
    fn a_better_route_through_the_fifty_first_middle_is_served() {
        let (a, b) = (mint("every a"), mint("every b"));
        let mut kit = Kit::default();
        for at in 0..50 {
            let middle = mint(&format!("e2 deep {at}"));
            kit.pool(a, middle, [10 * E12, 10 * E12], 30);
            kit.pool(middle, b, [10 * E12, 9 * E12], 30);
        }
        let shallow = mint("every shallow middle");
        let first = kit.pool(a, shallow, [E12, E12], 30);
        let second = kit.pool(shallow, b, [E12, E12], 30);
        let market = kit.market();
        let amount = 1_000_000;
        let answer = kit::quote(&market, &ask(a, b, amount, 2)).unwrap();
        assert_eq!(pools(&answer), [first, second]);
        assert!(
            answer.amount_out > amount * 99 / 100,
            "{}",
            answer.amount_out
        );
    }

    /// **A route of three steps through two coins, neither a hub nor a
    /// quote asset of an end, is served where it pays most.** `a` and `b`
    /// each have a pool with SOL, at 1% each, and four other neighbours
    /// with more pools than the middle `x` (of `a`) or `y` (of `b`), so
    /// that their quote assets are those; `a -> x -> y -> b` pays at a
    /// hundredth of a percent a leg.
    ///
    /// Red before the look at every middle: the route through SOL, about
    /// two percent under.
    #[test]
    fn a_route_through_two_coins_that_are_no_hub_is_served() {
        let [sol, ..] = kit::hubs();
        let (a, b) = (mint("every three a"), mint("every three b"));
        let (x, y) = (mint("every three x"), mint("every three y"));
        let mut kit = Kit::default();
        kit.pool(a, sol, [E12, E12], 100);
        kit.pool(sol, b, [E12, E12], 100);
        let one = kit.pool(a, x, [E12, E12], 1);
        let two = kit.pool(x, y, [E12, E12], 1);
        let three = kit.pool(y, b, [E12, E12], 1);
        // Four neighbours of each end with three pools each, more than the
        // middles' two: the ends' quote assets.
        for (end, side) in [(a, "a"), (b, "b")] {
            for at in 0..4 {
                let busy = mint(&format!("e3 {side} busy {at}"));
                kit.pool(end, busy, [E12, E12], 30);
                for far in 0..2 {
                    let dead = mint(&format!("e3 {side} {at} far {far}"));
                    kit.pool(busy, dead, [E12, E12], 30);
                }
            }
        }
        let market = kit.market();
        let amount = 1_000_000;
        let answer = kit::quote(&market, &ask(a, b, amount, 3)).unwrap();
        assert_eq!(pools(&answer), [one, two, three]);
    }

    /// **A leg of a ranked pair prices a pool its ranks leave out where
    /// it pays more at the amount.** A coin `c` has one pool, with SOL;
    /// SOL and `u` have twenty-five, so a leg between them is priced on
    /// its ranks at the two rungs around its amount. Eight pools with no
    /// fee and shallow vaults pay most at the lower rung, eight deep ones
    /// at 10 basis points at the upper, and the pool between them, at 3
    /// basis points, pays most at the amount asked, four times the lower
    /// rung, and ranks at neither.
    ///
    /// Red before: the deep pool at 10 basis points.
    #[test]
    fn a_pool_the_ranks_leave_out_is_priced_where_it_pays_more() {
        let [sol, ..] = kit::hubs();
        let (c, u) = (mint("every ranked c"), mint("every ranked u"));
        let mut kit = Kit::default();
        kit.pool(c, sol, [1 << 62, 1 << 62], 0);
        for _ in 0..8 {
            kit.pool(sol, u, [E12, E12], 0);
            kit.pool(sol, u, [100 * E12, 100 * E12], 10);
            kit.pool(sol, u, [E12 / 10, E12 / 10], 100);
        }
        let between = kit.pool(sol, u, [5 * E12, 5 * E12], 3);
        let market = kit.market();
        // Four times the rung 16^7, under the next, 16^8.
        let amount = 4 << 28;
        let answer = kit::quote(&market, &ask(c, u, amount, 2)).unwrap();
        assert_eq!(pools(&answer)[1], between);
    }

    /// **Exact out: a route through the fifty-first middle that takes less
    /// is served.** The market of the fifty-first middle, asked for what
    /// the shallow middle pays for a million.
    ///
    /// Red before the look at every middle walked back: a route through one
    /// of the fifty, about a tenth more taken.
    #[test]
    fn exact_out_through_the_fifty_first_middle_takes_least() {
        let (a, b) = (mint("every a"), mint("every b"));
        let mut kit = Kit::default();
        for at in 0..50 {
            let middle = mint(&format!("e2 deep {at}"));
            kit.pool(a, middle, [10 * E12, 10 * E12], 30);
            kit.pool(middle, b, [10 * E12, 9 * E12], 30);
        }
        let shallow = mint("every shallow middle");
        let first = kit.pool(a, shallow, [E12, E12], 30);
        let second = kit.pool(shallow, b, [E12, E12], 30);
        let market = kit.market();
        let mut asked = ask(a, b, 990_000, 2);
        asked.mode = dad_venue::Mode::ExactOut;
        let answer = kit::quote(&market, &asked).unwrap();
        assert_eq!(pools(&answer), [first, second]);
        assert!(answer.amount_in < 1_000_000, "{}", answer.amount_in);
    }

    /// **A cycle around two coins that are neither its quote assets nor
    /// out-and-back neighbours is served where it pays.** `x` has
    /// sixty-five neighbours of three pools each, which its cycles of three
    /// steps read first, and one pool each with `a` and `b`, which have two;
    /// `x -> a -> b -> x` pays a tenth more than it takes.
    ///
    /// Red before: no cycle.
    #[test]
    fn a_cycle_around_two_coins_past_the_quote_assets_is_served() {
        let x = mint("cycle x");
        let (a, b) = (mint("cycle a"), mint("cycle b"));
        let mut kit = Kit::default();
        for at in 0..65 {
            let busy = mint(&format!("cy busy {at}"));
            kit.pool(x, busy, [E12, E12], 30);
            for far in 0..2 {
                kit.pool(busy, mint(&format!("cy {at} far {far}")), [E12, E12], 30);
            }
        }
        let one = kit.pool(x, a, [E12, 11 * E12 / 10], 1);
        let two = kit.pool(a, b, [E12, E12], 1);
        let three = kit.pool(b, x, [E12, E12], 1);
        let market = kit.market();
        let answer = kit::quote(&market, &ask(x, x, 1_000_000, 3)).unwrap();
        assert_eq!(pools(&answer), [one, two, three]);
        assert!(answer.amount_out > 1_090_000, "{}", answer.amount_out);
    }

    /// **Between two busy coins, a better middle past the fifty deepest is
    /// served.** `x` and `y` have more than 256 pools each, sixty deep
    /// neighbours in common at the price, and a shallow one, `m`, that pays
    /// a tenth more; neither is a hub. The neighbours of two steps read the
    /// fifty deepest; the look at every middle between two busy coins reads
    /// what each one's pools pay ([`Market::rates`]).
    ///
    /// Red where only the hubs are tried between two busy coins: a route
    /// through one of the sixty.
    #[test]
    fn between_two_busy_coins_a_better_middle_is_served() {
        let (x, y) = (mint("busy x"), mint("busy y"));
        let mut kit = Kit::default();
        for at in 0..60 {
            let common = mint(&format!("busy common {at}"));
            kit.pool(x, common, [10 * E12, 10 * E12], 30);
            kit.pool(common, y, [10 * E12, 10 * E12], 30);
        }
        let m = mint("busy middle");
        let first = kit.pool(x, m, [E12, 11 * E12 / 10], 30);
        let second = kit.pool(m, y, [E12, E12], 30);
        for (end, side) in [(x, "x"), (y, "y")] {
            for at in 0..200 {
                kit.pool(end, mint(&format!("bz {side} {at}")), [E12, E12], 30);
            }
        }
        let market = kit.market();
        assert!(market.degree(kit::id(&market, x)) > crate::market::BUSY);
        assert!(market.degree(kit::id(&market, y)) > crate::market::BUSY);
        let answer = kit::quote(&market, &ask(x, y, 1_000_000, 2)).unwrap();
        assert_eq!(pools(&answer), [first, second]);
    }

    /// **Both ends busy, a route through a hub next to one end and any
    /// mint next to the other is served.** `x` and `y` have more than 256
    /// pools each and are no hubs; `x -> a -> SOL -> y` pays most, `a` a
    /// shallow neighbour of `x`, past the twenty-five the tiers try. Looked
    /// at from `x` (the end with fewer pools), only hubs are next to it;
    /// from `y`, SOL is next to it and `a` is read between `x` and SOL from
    /// what each one's pools pay.
    ///
    /// Red where the look is made from one end: the direct pool.
    #[test]
    fn both_ends_busy_a_route_through_a_hub_and_any_mint_is_served() {
        let [sol, ..] = kit::hubs();
        let (x, y) = (mint("both x"), mint("both y"));
        let a = mint("both a");
        let mut kit = Kit::default();
        kit.pool(x, y, [E12, E12 / 2], 30);
        let one = kit.pool(x, a, [E12, E12], 1);
        let two = kit.pool(a, sol, [E12, E12], 1);
        let three = kit.pool(sol, y, [E12, E12], 1);
        for at in 0..260 {
            kit.pool(x, mint(&format!("bx {at}")), [10 * E12, 10 * E12], 30);
        }
        for at in 0..300 {
            kit.pool(y, mint(&format!("by {at}")), [10 * E12, 10 * E12], 30);
        }
        let market = kit.market();
        assert!(market.degree(kit::id(&market, x)) > crate::market::BUSY);
        assert!(market.degree(kit::id(&market, x)) < market.degree(kit::id(&market, y)));
        let answer = kit::quote(&market, &ask(x, y, 1_000_000, 3)).unwrap();
        assert_eq!(pools(&answer), [one, two, three]);
    }

    /// **Both ends busy, a route through two mints neither of which is a
    /// hub is served.** `x` and `y` have more than 256 pools each and are
    /// no hubs; `x -> a -> b -> y` pays most, `a` and `b` shallow
    /// neighbours of their ends, past the lists the tiers read.
    ///
    /// Red without the look through two plain middles: the direct pool.
    #[test]
    fn both_ends_busy_a_route_through_two_plain_mints_is_served() {
        let (x, y) = (mint("plain x"), mint("plain y"));
        let (a, b) = (mint("plain a"), mint("plain b"));
        let mut kit = Kit::default();
        kit.pool(x, y, [E12, E12 / 2], 30);
        let one = kit.pool(x, a, [E12, E12], 1);
        let two = kit.pool(a, b, [E12, E12], 1);
        let three = kit.pool(b, y, [E12, E12], 1);
        for at in 0..260 {
            kit.pool(x, mint(&format!("px {at}")), [10 * E12, 10 * E12], 30);
        }
        for at in 0..300 {
            kit.pool(y, mint(&format!("py {at}")), [10 * E12, 10 * E12], 30);
        }
        let market = kit.market();
        let answer = kit::quote(&market, &ask(x, y, 1_000_000, 3)).unwrap();
        assert_eq!(pools(&answer), [one, two, three]);
    }

    /// **A pool that refuses on the way to the output is not asked at every
    /// amount the look halves to**: the route through a hub and a plain
    /// mint of the test above, with a second pool of the hub and `y` whose
    /// price is too old. It has no published spot, and the least of the hub
    /// its leg needs is found from the pools that answer: the same route.
    ///
    /// Red before: 82 asks.
    #[test]
    fn a_pool_that_refuses_is_not_asked_at_every_amount() {
        let [sol, ..] = kit::hubs();
        let (x, y) = (mint("both x"), mint("both y"));
        let a = mint("both a");
        let mut kit = Kit::default();
        kit.pool(x, y, [E12, E12 / 2], 30);
        let one = kit.pool(x, a, [E12, E12], 1);
        let two = kit.pool(a, sol, [E12, E12], 1);
        let three = kit.pool(sol, y, [E12, E12], 1);
        let stale = dad_testkit::vaults::VaultsSpec::new(kit::STALE, sol, y, [E12, E12]);
        kit.vaults(stale);
        for at in 0..260 {
            kit.pool(x, mint(&format!("bx {at}")), [10 * E12, 10 * E12], 30);
        }
        for at in 0..300 {
            kit.pool(y, mint(&format!("by {at}")), [10 * E12, 10 * E12], 30);
        }
        let market = kit.lying_market();
        kit::stale_asked();
        let answer = kit::quote(&market, &ask(x, y, 1_000_000, 3)).unwrap();
        assert_eq!(pools(&answer), [one, two, three]);
        let asked = kit::stale_asked();
        println!("the refusing pool was asked {asked} times");
        assert!(asked <= 8, "{asked}");
    }

    /// **Once the work is spent, the look through two plain mints stops**:
    /// on the fixture above, an ask of two quotes' work is cut in the
    /// tiers, and the walk of the output's neighbours, which can price
    /// nothing more, reads none of their neighbours; with the router's
    /// work it reads each of them.
    ///
    /// Red before: the walk read every neighbour's neighbours past the cut.
    #[test]
    fn once_the_work_is_spent_the_look_through_two_plain_mints_stops() {
        let (x, y) = (mint("spent x"), mint("spent y"));
        let (a, b) = (mint("spent a"), mint("spent b"));
        let mut kit = Kit::default();
        kit.pool(x, y, [E12, E12 / 2], 30);
        kit.pool(x, a, [E12, E12], 1);
        kit.pool(a, b, [E12, E12], 1);
        kit.pool(b, y, [E12, E12], 1);
        for at in 0..260 {
            kit.pool(x, mint(&format!("sx {at}")), [10 * E12, 10 * E12], 30);
        }
        for at in 0..300 {
            kit.pool(y, mint(&format!("sy {at}")), [10 * E12, 10 * E12], 30);
        }
        let reads = |work: u32| {
            let market = kit.market();
            let asked = super::super::Ask {
                work,
                ..ask(x, y, 1_000_000, 3)
            };
            let answer = kit::quote(&market, &asked).unwrap();
            (answer.spent.cut, market.near_reads())
        };
        let (cut, spent) = reads(2);
        assert_eq!(cut, Some(super::super::Cut::Work));
        let (whole, read) = reads(1_024);
        assert_eq!(whole, None);
        assert!(read > 300, "with the work: {read}");
        assert!(spent < 50, "once spent: {spent}");
    }

    /// **Four steps meeting in a mint that is neither a hub nor a quote
    /// asset of an end are served.** `p -> a -> b -> c -> q` is the only
    /// route, `b` two steps from each end.
    ///
    /// Red with the deep tier's meeting points alone: no route.
    #[test]
    fn four_steps_meeting_in_any_mint_are_served() {
        let (p, q) = (mint("deep p"), mint("deep q"));
        let (a, b, c) = (mint("deep a"), mint("deep b"), mint("deep c"));
        let mut kit = Kit::default();
        let pools_of = [
            kit.pool(p, a, [E12, E12], 30),
            kit.pool(a, b, [E12, E12], 30),
            kit.pool(b, c, [E12, E12], 30),
            kit.pool(c, q, [E12, E12], 30),
        ];
        let market = kit.market();
        let answer = kit::quote(&market, &ask(p, q, 1_000_000, 4)).unwrap();
        assert_eq!(pools(&answer), pools_of);
    }

    /// **A published spot bounds every quote of its state**: on pools of
    /// the vaults' venue at fees from none to one percent and depths from
    /// a thousand atoms to 2^60, each way, at amounts from one atom to
    /// past the depth, no quote pays more than [`Spot::ceiling`] says, and
    /// the bound is within a percent and a few atoms of the spot answer.
    #[test]
    fn a_published_spot_bounds_every_quote_of_its_state() {
        use crate::market::Spot;
        use dad_testkit::CLOCK;
        use dad_venue::{Mode, Query, Walk};
        let (a, b) = (mint("spot a"), mint("spot b"));
        let mut kit = Kit::default();
        let mut keys = Vec::new();
        for (depth_a, depth_b) in [
            (1_000, 3_000),
            (E12, E12),
            (1 << 60, 1 << 40),
            (1 << 30, 1 << 58),
        ] {
            for bps in [0, 1, 25, 100] {
                keys.push(kit.pool(a, b, [depth_a, depth_b], bps));
            }
        }
        let market = kit.market();
        for key in keys {
            let id = kit::pool_id(&market, key);
            let pin = market.pool(id).unwrap();
            let held = crate::market::Pinned::held(&pin);
            for input in [a, b] {
                let spot = market.spot(id, kit::id(&market, input));
                assert!(spot.known() && spot != Spot::NOTHING, "{key} {spot:?}");
                let mut amount = 1u64;
                while amount < 1 << 62 {
                    let q = |mode| Query {
                        accounts: held.accounts,
                        clock: &CLOCK,
                        input,
                        amount,
                        mode,
                        walk: Walk::WIDEST,
                    };
                    if let Some(ceiling) = spot.ceiling(amount) {
                        if let Ok(quoted) = held.pool.quote(&q(Mode::ExactIn)) {
                            assert!(
                                quoted.amount <= ceiling,
                                "{key} {amount}: {} > {ceiling}",
                                quoted.amount
                            );
                        }
                        let worth = held.pool.at_spot(&q(Mode::ExactIn)).unwrap();
                        assert!(
                            ceiling <= worth + worth / 100 + 8 + 4 * (spot.worth() >> spot.shift()),
                            "{key} {amount}: {ceiling} {worth}"
                        );
                    }
                    amount = amount * 3 + 1;
                }
            }
        }
    }

    /// **A ladder bounds every quote of its state, near what it pays**: on
    /// pools of the vaults' venue at fees from none to one percent and
    /// depths from a thousand atoms to 2^60, each way, at amounts from one
    /// atom to past the depth, no quote pays more than
    /// [`Ladder::ceiling`](crate::market::Ladder::ceiling) says, and from
    /// its first rung on the bound is within 9% and a few atoms of the
    /// quote, where the spot's is not.
    #[test]
    fn a_ladder_bounds_every_quote_of_its_state_near_what_it_pays() {
        use dad_testkit::CLOCK;
        use dad_venue::{Mode, Query, Walk};
        let (a, b) = (mint("ladder a"), mint("ladder b"));
        let mut kit = Kit::default();
        let mut keys = Vec::new();
        for (depth_a, depth_b) in [
            (1_000_000, 3_000_000),
            (E12, E12),
            (1 << 60, 1 << 40),
            (1 << 30, 1 << 58),
        ] {
            for bps in [0, 1, 25, 100] {
                keys.push(kit.pool(a, b, [depth_a, depth_b], bps));
            }
        }
        let mut market = kit.market();
        market.set_ladders(true);
        let mut loose_spot = 0;
        for key in keys {
            let id = kit::pool_id(&market, key);
            let pin = market.pool(id).unwrap();
            let held = crate::market::Pinned::held(&pin);
            for input in [a, b] {
                let ladder = market.ladder(id, kit::id(&market, input));
                assert!(ladder.known(), "{key} {ladder:?}");
                let first = ladder.first_amount();
                let mut amount = 1u64;
                while amount < 1 << 62 {
                    let quoted = held.pool.quote(&Query {
                        accounts: held.accounts,
                        clock: &CLOCK,
                        input,
                        amount,
                        mode: Mode::ExactIn,
                        walk: Walk::WIDEST,
                    });
                    let ceiling = ladder.ceiling(amount).unwrap();
                    if let Ok(quoted) = quoted {
                        assert!(
                            quoted.amount <= ceiling,
                            "{key} {amount}: {} > {ceiling}",
                            quoted.amount
                        );
                        if amount >= first {
                            // Capped as a search caps it, by the vault out.
                            let out = if input == a { b } else { a };
                            let ceiling = ceiling.min(market.depth(id, kit::id(&market, out)));
                            assert!(
                                ceiling as f64 <= quoted.amount as f64 * 1.09 + 16.0,
                                "{key} {amount}: {ceiling} {}",
                                quoted.amount
                            );
                            let spot = market.spot(id, kit::id(&market, input));
                            loose_spot += usize::from(
                                spot.ceiling(amount)
                                    .is_none_or(|spot| spot as f64 > quoted.amount as f64 * 1.5),
                            );
                        }
                    }
                    amount = amount * 3 + 1;
                }
            }
        }
        // Where the swap moves the price, the spot says much more.
        assert!(loose_spot > 100, "{loose_spot}");
    }

    /// **A neighbour's rate with its pools' ladders bounds each pool's
    /// quotes, near what the best pays**: three pools of a pair at depths
    /// a thousand-fold apart, joined into one rate each way: at amounts
    /// from one atom to past the deepest, no pool pays more than the rate
    /// says, and where the swap moves the deepest pool's price the rate
    /// says a fifth less than its spot, or more.
    #[test]
    fn a_rate_with_ladders_bounds_its_pools_near_the_best() {
        use crate::market::Rate;
        use dad_testkit::CLOCK;
        use dad_venue::{Mode, Query, Walk};
        let (a, b) = (mint("rate a"), mint("rate b"));
        let mut kit = Kit::default();
        let keys = [
            kit.pool(a, b, [E12 / 1_000, 2 * E12 / 1_000], 25),
            kit.pool(a, b, [E12, 2 * E12], 30),
            kit.pool(a, b, [1_000 * E12, 2_000 * E12], 100),
        ];
        let mut market = kit.market();
        market.set_ladders(true);
        let (ia, ib) = (kit::id(&market, a), kit::id(&market, b));
        let mut rate = Rate::empty(ib);
        let mut spot_rate = Rate::empty(ib);
        for key in keys {
            let id = kit::pool_id(&market, key);
            let (out, back) = (market.spot(id, ia), market.spot(id, ib));
            let (deep_a, deep_b) = (market.depth(id, ia), market.depth(id, ib));
            rate.join_laddered(
                (out, &market.ladder(id, ia)),
                (back, &market.ladder(id, ib)),
                deep_a,
                deep_b,
            );
            spot_rate.join(out, back, deep_a, deep_b);
        }
        let mut tighter = 0;
        let mut amount = 1u64;
        while amount < 1 << 62 {
            let mut best = 0;
            for key in keys {
                let id = kit::pool_id(&market, key);
                let pin = market.pool(id).unwrap();
                let held = crate::market::Pinned::held(&pin);
                let quoted = held.pool.quote(&Query {
                    accounts: held.accounts,
                    clock: &CLOCK,
                    input: a,
                    amount,
                    mode: Mode::ExactIn,
                    walk: Walk::WIDEST,
                });
                if let Ok(quoted) = quoted {
                    best = best.max(quoted.amount);
                }
            }
            let ceiling = rate.out_ceiling(amount as f64);
            assert!(best as f64 <= ceiling, "{amount}: {best} > {ceiling}");
            // The least back worked out holds: no more than `over` at it,
            // and not far under the amount whose ceiling is `over`.
            let over = rate.back_ceiling(amount as f64);
            if over < rate.back_ceiling(f64::MAX) {
                let least = rate.back_least(over);
                assert!(rate.back_ceiling(least) <= over, "{amount}: {least} {over}");
                assert!(
                    least >= amount as f64 * 0.99 - 2.0,
                    "{amount}: {least} {over}"
                );
            }
            tighter += usize::from(ceiling * 1.2 < spot_rate.out_ceiling(amount as f64));
            amount = amount * 3 + 1;
        }
        assert!(tighter >= 2, "{tighter}");
    }

    /// **The middles a market keeps give what the walk of the two rates
    /// gives**: on two busy mints' rates drawn at random, sharing about a
    /// third of their neighbours, from either mint, at amounts from an
    /// atom to 2^50, the same middles with the same bounds in the same
    /// order.
    #[test]
    fn the_middles_kept_are_the_walk_of_the_two_rates() {
        use super::{between, from_book};
        use crate::market::{Middles, MintId, Rate, Rates, Spot};
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut draw = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let mut rates = |skip: u64| {
            let mut list = Vec::new();
            for id in 10..3_000u32 {
                if draw(3) == skip {
                    continue;
                }
                let mut rate = Rate::empty(MintId(id));
                let (out, back) = (
                    Spot::drawn(draw(1 << 40) + 1, 32),
                    Spot::drawn(draw(1 << 40) + 1, 32),
                );
                rate.join(out, back, draw(1 << 40) + 1, draw(1 << 40) + 1);
                list.push(rate);
            }
            std::sync::Arc::new(Rates::of(list))
        };
        let (low, high) = (rates(0), rates(1));
        let (a, b) = (MintId(1), MintId(2));
        let book = Middles::of(low.clone(), high.clone());
        assert!(!book.places.is_empty());
        for amount in [1u64, 1_000, 1 << 20, 1 << 35, 1 << 50] {
            for over in [0u64, 1 << 10, 1 << 30] {
                for from_low in [true, false] {
                    let (mut n1, mut b1, mut n2, mut b2) =
                        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
                    if from_low {
                        between((&mut n1, &mut b1), (a, &low), (b, &high), amount, over);
                    } else {
                        between((&mut n1, &mut b1), (b, &high), (a, &low), amount, over);
                    }
                    from_book((&mut n2, &mut b2), &book, from_low, amount, over);
                    assert_eq!(n1, n2, "{amount} {over} {from_low}");
                    assert_eq!(b1, b2, "{amount} {over} {from_low}");
                }
            }
        }
    }
}
