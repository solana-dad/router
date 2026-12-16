//! **Four steps**: two halves of at most two steps each, meeting in a core
//! hub or a quote asset of an end ([`Candidates::meets`]), then in every
//! mint two steps from the input, each half through every middle
//! ([`super::every`]).
//!
//! A route of four steps **never displaces a route of fewer that is
//! served**: the deep tier is looked at only where the shallow tiers
//! served nothing, whether they priced nothing or the guard declined all
//! they priced. Then the routes of four steps are held to the guard after
//! those, measured against them too, and the first that passes is served
//! with what the shorter routes were declined for offered after it.
//!
//! **A sample** ([`Ask::sample_deep`](super::Ask::sample_deep)): an ask
//! that is served on fewer steps and asks for it looks at four steps all
//! the same, holds them to the guard and the build, serves none of them,
//! and answers what the best that passed would have paid, or exact out
//! what the wallet would have spent on it
//! ([`Answer::deep_sample`](super::Answer::deep_sample)): what a caller
//! counts on a sample of its asks to measure what the rule costs.
//!
//! [`Candidates::meets`]: super::candidates::Candidates::meets

use dad_venue::Mode;

use super::candidates::Ends;
use super::exact_out;
use super::guarded;
use super::quote::Search;
use super::tiers::Tier;
use super::Buildable;
use crate::market::Market;

impl<M: Market> Search<'_, M> {
    /// **The routes of four steps**: for each mint where two halves meet,
    /// the best half of two steps to it and the best half of two steps on
    /// from what it delivers, as one route with its alternates.
    pub(super) fn deep(&mut self) {
        let Ends { input, output } = self.ends;
        let m = self.p.m;
        let meets = self.lists.meets(m, self.ends, true);
        for &meet in meets.iter() {
            if !self.half_joined(meet, output) {
                continue;
            }
            let Some(left) = self.half_two(input, self.input, meet, self.amount) else {
                continue;
            };
            if let Some(right) = self.half_two(meet, left.output, output, left.out) {
                self.compose(&left, &right);
            }
        }
    }
}

/// **Looks at four steps**: the deep tier, walked as the ask is, each
/// later unit of work capped; its routes added after those of the shallow
/// tiers and settled among themselves ([`Search::settle`]).
pub(super) fn look<M: Market>(search: &mut Search<'_, M>) {
    let from = search.routes.len();
    exact_out::face(search, true);
    if !search.p.work.stopped() {
        search.p.capped = true;
        search.tier(Tier::Deep);
        // Every mint two steps from the input a meeting point, every
        // middle a half's ([`super::every`]).
        if !search.p.work.stopped() {
            search.every_deep();
        }
    }
    search.settle(from);
    search.p.capped = false;
}

/// **The sample of an ask served on fewer steps**: what the best route of
/// four steps that passes the guard and builds pays (exact in), or what the
/// wallet spends on it as it is built (exact out, the number it is ranked
/// by), none served; the routes looked at are let go.
pub(super) fn sample<M: Market>(search: &mut Search<'_, M>, b: &dyn Buildable) -> Option<u64> {
    let from = search.routes.len();
    look(search);
    let mut paid = None;
    for at in from..search.routes.len() {
        if guarded::passes(search, b, at) {
            let route = search.routes[at];
            paid = Some(if search.ask.mode == Mode::ExactOut {
                let ask = search.ask;
                let said = route.said(search.p.prices, ask.input, ask.output);
                exact_out::spend(search.p.m, &said, ask.slippage_bps)
            } else {
                route.out()
            });
            break;
        }
    }
    search.routes.truncate(from);
    paid
}

#[cfg(test)]
mod tests {
    use super::super::quote::kit::{self, ask, mint, pools, Kit};
    use super::super::{Ask, NoAnswer};
    use crate::guard::Declined;

    const E15: u64 = 1_000_000_000_000_000;

    /// A market where A reaches B on one pool of its own, and through four
    /// steps, A → C → S → D → B, on pools of a basis point each, and on no
    /// route of two or three steps: the address of the pool of the pair,
    /// and the four of the long route.
    fn four_steps(bps: u16, held: [u64; 2]) -> (Kit, Address, [Address; 4]) {
        let [s, ..] = kit::hubs();
        let (a, b, c, d) = (mint("a"), mint("b"), mint("c"), mint("d"));
        let mut kit = Kit::default();
        let direct = kit.pool(a, b, held, bps);
        let long = [
            kit.pool(a, c, [E15, E15], 1),
            kit.pool(c, s, [E15, E15], 1),
            kit.pool(s, d, [E15, E15], 1),
            kit.pool(d, b, [E15, E15], 1),
        ];
        (kit, direct, long)
    }

    use dad_venue::{Address, Mode};

    /// **A bad short route where four steps are good.** The
    /// pair's own pool keeps seventy percent, and pays a fifth more than
    /// four steps all the same, its price four times theirs; the guard
    /// declines it. Four steps are looked at because no
    /// shorter route is served, though one priced: the route of four steps
    /// is served, and the pool of the pair is offered after it with why.
    /// So too exact out.
    #[test]
    fn four_steps_are_served_where_the_short_route_is_declined() {
        let (kit, direct, long) = four_steps(7_000, [E15, 4 * E15]);
        let (a, b) = (mint("a"), mint("b"));
        let market = kit.market();
        let amount = 1_000_000_000;
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            let mut asked = ask(a, b, amount, 4);
            asked.limits = kit::HALF;
            asked.mode = mode;
            let answer =
                kit::quote(&market, &asked).unwrap_or_else(|no| panic!("{mode:?}: {no:?}"));
            assert_eq!(pools(&answer), long, "{mode:?}");
            assert_eq!(answer.declined.len(), 1, "{mode:?}");
            let offered = answer.declined[0];
            assert_eq!(offered.routes[0].steps[0].pool, direct);
            assert!(
                matches!(offered.why, Declined::Fee { .. }),
                "{:?}",
                offered.why
            );
            // Three steps at most: the short route's decline.
            let mut three = asked;
            three.max_steps = 3;
            assert!(matches!(
                kit::quote(&market, &three),
                Err(NoAnswer::Declined(Declined::Fee { .. }, _))
            ));
        }
    }

    /// **Four steps never displace a shorter route served**, even where
    /// they would pay more: the pair's pool at one percent is served. An
    /// ask that samples four steps is served the same, and says what four
    /// steps would have paid; one that does not says nothing.
    #[test]
    fn four_steps_never_displace_a_shorter_route_served_and_a_sample_says_what_they_pay() {
        let (kit, direct, long) = four_steps(100, [E15, E15]);
        let (a, b) = (mint("a"), mint("b"));
        let market = kit.market();
        let amount = 1_000_000_000_000;
        let plain = kit::quote(&market, &ask(a, b, amount, 4)).unwrap();
        assert_eq!(pools(&plain), [direct]);
        assert_eq!(plain.deep_sample, None);
        let mut sampled = ask(a, b, amount, 4);
        sampled.sample_deep = true;
        let answer = kit::quote(&market, &sampled).unwrap();
        assert_eq!(pools(&answer), [direct]);
        let deep = answer.deep_sample.expect("four steps priced");
        assert!(deep > answer.amount_out, "{deep} {}", answer.amount_out);
        // What the four steps pay alone.
        let mut kit = Kit::default();
        let [s, ..] = kit::hubs();
        let (c, d) = (mint("c"), mint("d"));
        for (x, y) in [(a, c), (c, s), (s, d), (d, b)] {
            kit.pool(x, y, [E15, E15], 1);
        }
        let alone = kit::quote(&kit.market(), &ask(a, b, amount, 4)).unwrap();
        assert_eq!(alone.amount_out, deep);
        assert_eq!(alone.routes[0].steps.len(), long.len());
        // Three steps asked: nothing sampled.
        let mut three = sampled;
        three.max_steps = 3;
        assert_eq!(kit::quote(&market, &three).unwrap().deep_sample, None);
        // Exact out, the sample is what the wallet spends on four steps:
        // their quote and the margin of a pinned head, as it is built.
        let mut exact_out = sampled;
        exact_out.mode = Mode::ExactOut;
        let answer = kit::quote(&market, &exact_out).unwrap();
        assert_eq!(pools(&answer), [direct]);
        let alone = kit::quote(
            &kit.market(),
            &Ask {
                sample_deep: false,
                ..exact_out
            },
        )
        .unwrap();
        assert!(!alone.spends_threshold);
        assert_eq!(
            answer.deep_sample,
            Some(dad_venue::max_in(alone.amount_in, 25))
        );
    }
}
