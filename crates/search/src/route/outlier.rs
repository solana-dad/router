//! **The outlier checks of a leg between two hubs**: two hubs trade near
//! one price on every honest pool, and a pool far above them is a pool
//! whose state is not the pair's.
//!
//! On a leg between two hubs with at least [`OUTLIER_POOLS`] pools priced,
//! each pool's price at no size is read: its spot answer for the leg's
//! amount ([`Pool::at_spot`](dad_venue::Pool::at_spot)), where the depth
//! of a pool does not count. Then:
//!
//! 1. **the anchor** is the best spot answer that has a twin, another
//!    within [`TWIN_BPS`] under it: two pools that agree. A pool whose spot
//!    answer is over [`ABOVE_BPS`] above the anchor is set aside. With no
//!    twin there is no consensus, and nothing is set aside by price;
//! 2. **a pool paying more per unit at size than at no size** is set
//!    aside: an honest price only gets worse as a swap grows, so a quote
//!    over the spot answer and the pool's small-trade bound
//!    ([`Pool::small_trade_bound`](dad_venue::Pool::small_trade_bound)),
//!    by more than [`MONOTONE_SLACK_BPS`], is a state that is not the
//!    chain's.
//!
//! A pool whose module has no spot answer is kept: nothing is known
//! against it, and a price under the others loses the leg by itself. A
//! pool set aside is `degenerate`, and listed where it is a pool of the
//! ask's pair.
//!
//! The check is never cut by the ask's work, as the guard is not: its
//! spot answers are counted and always read. A leg between two hubs whose
//! pools the work did not all price is not checked, and not used
//! ([`super::quote`]).
//!
//! The spot answer is the price a probe of a small amount reads, without
//! the probe: no amount to choose for each hub, no rounding of a few atoms
//! to allow for, and the price the guard itself measures a route against.
//! Each answer read is one unit of work ([`super::work`]): a leg of `n`
//! pools between two hubs, at least [`OUTLIER_POOLS`] of them priced,
//! costs `2 n`.

use dad_venue::{Address, Refusal};

use super::price::{Priced, Pricer};
use crate::market::{Market, MintId, PoolId};

/// The fewest pools priced on a leg between two hubs for the checks.
pub const OUTLIER_POOLS: usize = 3;

/// Two spot answers within this many bps of each other agree.
pub const TWIN_BPS: u64 = 50;

/// How far above the anchor a pool's spot answer may be.
pub const ABOVE_BPS: u64 = 150;

/// How much more per unit than at no size a quote may pay.
pub const MONOTONE_SLACK_BPS: u64 = 10;

/// The refusal a pool set aside is listed with.
pub const SET_ASIDE: Refusal = Refusal::Degenerate("priced far from the pair's other pools");

/// **The checks of one leg** from `input` (the mint `from`) at `amount`:
/// every pool of `priced` set aside is taken out of it and handed to
/// `aside`. `spots` and `known` are the caller's buffers.
#[expect(
    clippy::too_many_arguments,
    reason = "a leg, the pricer it is read with, and two buffers the caller keeps"
)]
pub(super) fn check<M: Market>(
    p: &mut Pricer<'_, M>,
    from: MintId,
    input: Address,
    amount: u64,
    priced: &mut Vec<Priced>,
    spots: &mut Vec<Option<(u64, u64)>>,
    known: &mut Vec<u64>,
    aside: &mut dyn FnMut(PoolId),
) {
    if priced.len() < OUTLIER_POOLS {
        return;
    }
    // The check is the guard's, and never cut: its answers are counted
    // whatever the cap.
    let capped = std::mem::replace(&mut p.capped, false);
    spots.clear();
    known.clear();
    let (mut low, mut high) = (u64::MAX, 0);
    for at_size in priced.iter() {
        let at_size_scaled = u128::from(at_size.out) * 10_000;
        let spot = match p.spot_bound(at_size.pool, from, input, amount, amount, |answer| {
            // The bound is nonnegative, so it only matters to a quote
            // that would fail the check without it.
            at_size_scaled > u128::from(answer) * u128::from(10_000 + MONOTONE_SLACK_BPS)
        }) {
            Some(Ok(answer)) => Some(answer),
            Some(Err(_)) | None => None,
        };
        spots.push(spot);
        if let Some((answer, _)) = spot {
            low = low.min(answer);
            high = high.max(answer);
            known.push(answer);
        }
    }
    p.capped = capped;
    let twins =
        |low, high| u128::from(low) * 10_000 >= u128::from(high) * u128::from(10_000 - TWIN_BPS);
    let cap = if twins(low, high) {
        // The highest price cannot be above its own anchor.
        None
    } else {
        known.sort_unstable_by(|a, b| b.cmp(a));
        known
            .windows(2)
            .find(|w| twins(w[1], w[0]))
            .map(|w| u128::from(w[0]) * u128::from(10_000 + ABOVE_BPS) / 10_000)
    };
    let mut at = 0;
    priced.retain(|at_size| {
        let spot = spots.get(at).copied().flatten();
        at += 1;
        let Some((answer, bound)) = spot else {
            return true;
        };
        let agrees = cap.is_none_or(|cap| u128::from(answer) <= cap);
        // The most a swap of the amount is paid at no size: the answer and
        // the bound together.
        let most = u128::from(answer) + u128::from(bound);
        let monotone =
            u128::from(at_size.out) * 10_000 <= most * u128::from(10_000 + MONOTONE_SLACK_BPS);
        let kept = agrees && monotone;
        if !kept {
            aside(at_size.pool);
        }
        kept
    });
}

#[cfg(test)]
mod tests {
    use dad_testkit::vaults::VaultsSpec;

    use super::super::quote::kit::{self, ask, pools, Kit};
    use super::super::{NoAnswer, Unpriced};
    use super::*;

    const E12: u64 = 1_000_000_000_000;

    /// **A pool between two hubs priced far over the others is set aside
    /// and listed**, though it pays most: two pools agree on the pair's
    /// price, the third prices it twice as high. With no twin there is no
    /// consensus, and nothing is set aside.
    #[test]
    fn a_pool_between_two_hubs_far_over_two_that_agree_is_set_aside() {
        let [s, u, ..] = kit::hubs();
        let mut kit = Kit::default();
        let deep = kit.pool(s, u, [10 * E12, 10 * E12], 30);
        kit.pool(s, u, [E12, E12], 30);
        let phantom = kit.pool(s, u, [E12, 2 * E12], 30);
        let market = kit.market();
        let answer = kit::quote(&market, &ask(s, u, 1_000_000_000, 1)).unwrap();
        assert_eq!(pools(&answer), [deep]);
        assert_eq!(answer.refusals.len(), 1);
        assert_eq!(answer.refusals[0].pool, phantom);
        assert_eq!(answer.refusals[0].why, Unpriced::Refused(SET_ASIDE));
        // No two that agree: the pool that pays most is served.
        let mut lone = Kit::default();
        lone.pool(s, u, [E12, E12], 30);
        lone.pool(s, u, [E12, 3 * E12 / 2], 30);
        let far = lone.pool(s, u, [E12, 2 * E12], 30);
        let market = lone.market();
        let answer = kit::quote(&market, &ask(s, u, 1_000_000_000, 1)).unwrap();
        assert_eq!(pools(&answer), [far]);
        assert!(answer.refusals.is_empty());
        assert_eq!(
            (OUTLIER_POOLS, TWIN_BPS, ABOVE_BPS, MONOTONE_SLACK_BPS),
            (3, 50, 150, 10)
        );
    }

    /// **The check holds whatever the work**: a coin to U through S, the
    /// leg S to U between two hubs of three pools, one priced twice as high
    /// as the two that agree, the three made in every order (so that each
    /// comes first in the pair's order once). At no work does the route
    /// through it serve: a work that runs out inside the leg leaves the
    /// leg unused, and one that runs out after its quotes still reads the
    /// check's spot answers.
    #[test]
    fn the_check_of_a_leg_between_two_hubs_holds_at_any_work() {
        let [s, u, ..] = kit::hubs();
        let a = kit::mint("a");
        let held = [[10 * E12, 10 * E12], [E12, E12], [E12, 2 * E12]];
        for order in [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ] {
            let mut kit = Kit::default();
            kit.pool(a, s, [10 * E12, 10 * E12], 30);
            let mut made = [Default::default(); 3];
            for at in order {
                made[at] = kit.pool(s, u, held[at], 30);
            }
            let [deep, _, phantom] = made;
            let market = kit.market();
            for work in 0..=12 {
                let mut asked = ask(a, u, 1_000_000_000, 2);
                asked.work = work;
                match kit::quote(&market, &asked) {
                    Ok(answer) => {
                        assert!(!pools(&answer).contains(&phantom), "{order:?} work {work}");
                        assert_eq!(pools(&answer)[1], deep, "{order:?} work {work}");
                    }
                    Err(no) => assert_eq!(no, NoAnswer::WorkSpent, "{order:?} work {work}"),
                }
            }
            let full = kit::quote(&market, &ask(a, u, 1_000_000_000, 2)).unwrap();
            assert_eq!(pools(&full)[1], deep);
        }
    }

    /// **A pool whose quote pays more than its price at no size is set
    /// aside**, with no twin to anchor on: two honest pools half a price
    /// apart, and one whose module answers a tenth of its spot price while
    /// it pays the most. Its own price says nothing against it; its quote
    /// does.
    #[test]
    fn a_pool_paying_more_at_size_than_at_no_size_is_set_aside() {
        let [s, u, ..] = kit::hubs();
        let mut kit = Kit::default();
        kit.pool(s, u, [E12, E12], 30);
        let better = kit.pool(s, u, [E12, 3 * E12 / 2], 30);
        kit.vaults(VaultsSpec::new(kit::LIAR, s, u, [E12, 2 * E12]));
        let market = kit.lying_market();
        let answer = kit::quote(&market, &ask(s, u, 1_000_000_000, 1)).unwrap();
        assert_eq!(pools(&answer), [better]);
        assert_eq!(answer.refusals.len(), 1);
        assert_eq!(answer.refusals[0].pool, kit::LIAR);
        assert_eq!(answer.refusals[0].why, Unpriced::Refused(SET_ASIDE));
    }
}
