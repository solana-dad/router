//! **The tiers of a search**: which routes it looks at for a route of so
//! many steps, in the order it looks at them, and the limits of each.
//!
//! | Steps | Routes looked at | Limits |
//! |---|---|---|
//! | 1 | every pool of the pair | none, and never cut: a pair of `n` pools costs `n` units of the ask's work, `2 n` between two hubs |
//! | 2 | through each hub; through the deepest neighbours of the end with fewer pools, its whole depth list read, that touch the other | [`MIDDLES`] middles; [`HUB_LEG_POOLS`] × [`HUB_LEG_POOLS`] pools through a hub |
//! | 3 | both orders of two core hubs; a neighbour then a core hub, a core hub then a neighbour; one step and two, and two and one, through the quote assets near both ends | [`NEIGHBOURS_TRIED`] neighbours a side of the first [`NEIGHBOUR_SCAN`], dead ends passed over; [`QUOTE_ASSETS`] quote assets an end of at most [`QUOTE_END_POOLS`] pools |
//! | 4 | two halves of at most two steps meeting in a core hub or a quote asset | [`HALF_MIDDLES`] small-side middles a half; looked at only where no shorter route is served |
//! | cycles | out and back through a neighbour; three steps through two | [`CYCLE_MIDDLES`] neighbours, [`CYCLE_THIRDS`] a quote asset of [`CYCLE_QUOTE_ASSETS`]; a losing cycle is `no_cycle`, and the [`LOSING_CYCLES`] best are for the route memo to keep |
//! | every | after the tiers, two and three steps through every middle the market holds, hub or not ([`super::every`]); before them where the one step may be the answer ([`super::quote`]) | none: a route is priced where what it can pay at most beats the best the tiers priced; between two busy mints, the hubs |
//!
//! The limits of the tiers above say which routes are priced first, not
//! which are seen: after them every middle of the ask is read, and a route
//! through it priced wherever what its pools promise at most, their spot
//! answers and their vaults, is above the best priced so far. A leg of a
//! ranked pair prices, besides the pools its ranks hold, every other pool
//! of the pair that can pay more than the best of them.
//!
//! The hubs are the market's ([`Market::hubs`](crate::market::Market::hubs)),
//! as the settings name them; the first [`CORE_HUBS`] are the core ones. A
//! leg of a pair of many pools is priced on the pools its ranks hold
//! around the amount; and on every pool of the pair the ask allows where
//! the ranks hold none of the pair's pools, or hold one of a venue the ask
//! leaves out ([`super::candidates`]).
//!
//! **A leg is priced only where its route can reach the other end**
//! ([`super::reach`]): a tier reads whether the legs after a leg have a
//! pool the ask's venues allow before it prices the leg. A coin with one
//! pool, to a hub, costs that pool and the guard's answers, whatever the
//! steps asked: the hub's legs to the other hubs and to its neighbours are
//! priced for the coins they lead to, and for no other.
//!
//! **One step prices every pool of the pair**, ranked or not, so that
//! the direct price is exact, and it is never cut by the ask's work
//! ([`Ask::work`](crate::route::Ask::work)): a pair of `n` pools costs `n`
//! units of it, and `2 n` between two hubs, where each pool's spot answer
//! is read for the outlier check ([`super::outlier`]). What it spent is
//! counted, and a pair of more pools than the work leaves the later tiers
//! nothing: between two hubs of a few hundred pools, a search of a small
//! work answers on one step, marked cut ([`super::work`]).
//!
//! **The middles of two steps are read from the whole depth list** of
//! their end, however many neighbours it has
//! ([`Market::near`](crate::market::Market::near)): where both ends are
//! busy, the one mint that touches both can lie past any depth, and a
//! market keeps a busy mint's list whole for it. The list is copied whole
//! for each search of two steps: 0.39 µs for a coin of 4,096 neighbours
//! (`perf`, `search.near.busy`), against 150 µs for the search.
//!
//! **The second round of the neighbours of two steps** is the pricing's
//! ([`mod@super::quote`]): with what the fifty middles leave, every other
//! pool of each middle's first pair that the ask's venues allow, ranked or
//! not, each with the best second leg.
//!
//! Each number here decides which routes are looked at, and so which one
//! is served: each is pinned by a test, and a change to one is a change of
//! behaviour, made with its reason.

use crate::route::Fixed;

/// The most steps a route takes: the deep tier's.
pub const STEPS_MAX: u8 = 4;

/// The most steps of the shallow tiers. A route of [`STEPS_MAX`] steps is
/// looked at only where no route of this many or fewer is served, so that
/// it never displaces a shorter one.
pub const SHALLOW_STEPS: u8 = 3;

/// The hubs that are core: the first this many of the market's hubs. Two
/// of them make a route of three steps; one, or a quote asset, is where
/// two halves of a deep route meet.
pub const CORE_HUBS: usize = 3;

/// Two steps through a hub: each leg's best this many pools, each pair of
/// them a route; the best and two alternates.
pub const HUB_LEG_POOLS: usize = 3;

/// Two steps through neighbours: the most middles, distinct mints taken
/// deepest first from the whole depth list of the end with fewer pools,
/// each touching the other end.
pub const MIDDLES: usize = 50;

/// The deepest neighbours of an end that a route of three steps, or a half
/// of a deep route, reads for its middles.
pub const NEIGHBOUR_SCAN: usize = 50;

/// Three steps, a neighbour then a core hub (or a core hub then a
/// neighbour): the most neighbours tried a side. A dead end is passed over
/// without being counted.
pub const NEIGHBOURS_TRIED: usize = 25;

/// A middle with fewer pools than this is a dead end: its one pool goes
/// back where the route came from. It is also the fewest pools a quote
/// asset has.
pub const DEAD_END: usize = 2;

/// Three steps through quote assets: the most taken an end, the coins its
/// pools are quoted in, those with most pools first.
pub const QUOTE_ASSETS: usize = 4;

/// An end with more pools than this has no quote assets of its own: it is
/// one, and its neighbours are the coins quoted in it.
pub const QUOTE_END_POOLS: usize = 64;

/// A half of two steps of a deep route: the most middles, besides the core
/// hubs, from the side with fewer pools.
pub const HALF_MIDDLES: usize = 8;

/// The routes a search may add as alternates: a route with another pool on
/// one of its legs, for a pool chosen that does not serve. Spent in the
/// order of the tiers, so first on the shorter routes.
pub const ALT_BUDGET: usize = 24;

/// A cycle out and back: the most neighbours it goes through, each with at
/// least two pools to the mint it starts from, the deepest first, a
/// neighbour as deep as its deepest pool to the mint (the market says no
/// more), among the mint's deepest neighbours that a cycle reads
/// ([`super::cycle::CYCLE_SCAN`]).
pub const CYCLE_MIDDLES: usize = 512;

/// A cycle of three steps: the most quote assets of the mint it starts
/// from, those with most pools first.
pub const CYCLE_QUOTE_ASSETS: usize = 64;

/// A cycle of three steps: the most coins a quote asset it goes through,
/// those deepest towards the mint it starts from first, among the mint's
/// deepest neighbours that a cycle reads ([`super::cycle::CYCLE_SCAN`]).
pub const CYCLE_THIRDS: usize = 128;

/// The losing cycles a search hands over beside those that pay, the best
/// first: declined, they are what the next ask prices instead of a search
/// (the route memo's [`LOSING_CYCLES`](crate::cache::LOSING_CYCLES)).
pub const LOSING_CYCLES: usize = crate::cache::LOSING_CYCLES;

/// **A tier**: one way of putting routes together, of so many steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Tier {
    /// One step: every pool of the pair, ranked or not.
    #[default]
    Direct,
    /// Two steps through each hub but the ends.
    Hubs,
    /// Two steps through the neighbours of the end with fewer pools that
    /// touch the other.
    Neighbours,
    /// A cycle of two steps, out and back through a neighbour.
    CycleOutAndBack,
    /// Three steps through two core hubs, in both orders.
    HubPairs,
    /// Three steps: a neighbour of the input, then a core hub.
    NeighbourThenHub,
    /// Three steps: a core hub, then a neighbour of the output.
    HubThenNeighbour,
    /// Three steps through a quote asset of an end: one step and two, two
    /// and one.
    QuoteAssets,
    /// A cycle of three steps through two coins.
    CycleThree,
    /// Four steps: two halves of two steps meeting in a core hub or a
    /// quote asset.
    Deep,
}

impl Tier {
    /// The steps of the routes of the tier: the most, for those that put
    /// halves together.
    pub const fn steps(self) -> u8 {
        match self {
            Tier::Direct => 1,
            Tier::Hubs | Tier::Neighbours | Tier::CycleOutAndBack => 2,
            Tier::HubPairs
            | Tier::NeighbourThenHub
            | Tier::HubThenNeighbour
            | Tier::QuoteAssets
            | Tier::CycleThree => 3,
            Tier::Deep => STEPS_MAX,
        }
    }

    /// Whether the tier is looked at for a cycle only.
    pub const fn cycle_only(self) -> bool {
        matches!(self, Tier::CycleOutAndBack | Tier::CycleThree)
    }
}

/// Every shallow tier, in the order a search looks at them: an ask's are
/// those of at most its steps, the cycles' only for a cycle and the
/// neighbours of two steps only for any other.
pub const SHALLOW: [Tier; 9] = [
    Tier::Direct,
    Tier::Hubs,
    Tier::Neighbours,
    Tier::CycleOutAndBack,
    Tier::HubPairs,
    Tier::NeighbourThenHub,
    Tier::HubThenNeighbour,
    Tier::QuoteAssets,
    Tier::CycleThree,
];

/// The steps a search of an ask of `max_steps` takes: at least one, at
/// most [`STEPS_MAX`].
pub const fn steps(max_steps: u8) -> u8 {
    if max_steps < 1 {
        1
    } else if max_steps > STEPS_MAX {
        STEPS_MAX
    } else {
        max_steps
    }
}

/// **The shallow tiers of an ask** of at most `max_steps` steps, in the
/// order a search looks at them ([`SHALLOW`]). A cycle goes out and back
/// through its neighbours where another ask goes through the neighbours of
/// an end, and adds its cycles of three steps last.
pub fn shallow(max_steps: u8, cycle: bool) -> Fixed<Tier, 8> {
    let most = steps(max_steps).min(SHALLOW_STEPS);
    let mut tiers = Fixed::new();
    for tier in SHALLOW {
        let asked = tier.steps() <= most
            && match tier {
                Tier::Neighbours => !cycle,
                _ => cycle || !tier.cycle_only(),
            };
        if asked {
            // Eight at most: a cycle's, or seven of another ask's.
            let _ = tiers.push(tier);
        }
    }
    tiers
}

/// Whether an ask of at most `max_steps` steps has the deep tier: looked
/// at only where no route of the shallow tiers is served.
pub const fn deep(max_steps: u8) -> bool {
    steps(max_steps) >= STEPS_MAX
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **Each number of the tiers, pinned.** A change to one changes which
    /// routes a search looks at, and so the route it serves.
    #[test]
    fn each_limit_of_the_tiers_is_pinned() {
        assert_eq!((STEPS_MAX, SHALLOW_STEPS), (4, 3));
        assert_eq!(CORE_HUBS, 3);
        assert_eq!(HUB_LEG_POOLS, 3);
        assert_eq!(MIDDLES, 50);
        assert_eq!((NEIGHBOUR_SCAN, NEIGHBOURS_TRIED), (50, 25));
        assert_eq!(DEAD_END, 2);
        assert_eq!((QUOTE_ASSETS, QUOTE_END_POOLS), (4, 64));
        assert_eq!(HALF_MIDDLES, 8);
        assert_eq!(ALT_BUDGET, 24);
        assert_eq!(
            (CYCLE_MIDDLES, CYCLE_QUOTE_ASSETS, CYCLE_THIRDS),
            (512, 64, 128)
        );
        assert_eq!(LOSING_CYCLES, 16);
        // The market's, which the legs read: a pair is ranked from 24
        // pools, and a rank holds 8.
        assert_eq!((crate::market::RANKED, crate::market::TOP), (24, 8));
    }

    #[test]
    fn the_tiers_of_an_ask_are_those_of_its_steps_in_one_order() {
        use Tier::*;
        assert_eq!(&shallow(1, false)[..], &[Direct]);
        assert_eq!(&shallow(2, false)[..], &[Direct, Hubs, Neighbours]);
        let three = [
            Direct,
            Hubs,
            Neighbours,
            HubPairs,
            NeighbourThenHub,
            HubThenNeighbour,
            QuoteAssets,
        ];
        assert_eq!(&shallow(3, false)[..], &three);
        assert_eq!(&shallow(4, false)[..], &three);
        // Out of bounds, the nearest bound.
        assert_eq!(&shallow(0, false)[..], &[Direct]);
        assert_eq!(&shallow(9, false)[..], &three);
        // A cycle: out and back in place of the neighbours, and its cycles
        // of three steps last.
        assert_eq!(&shallow(2, true)[..], &[Direct, Hubs, CycleOutAndBack]);
        assert_eq!(
            &shallow(3, true)[..],
            &[
                Direct,
                Hubs,
                CycleOutAndBack,
                HubPairs,
                NeighbourThenHub,
                HubThenNeighbour,
                QuoteAssets,
                CycleThree,
            ]
        );
        // Four steps only at four, and never among the shallow.
        assert_eq!(
            (0..=9).filter(|&s| deep(s)).collect::<Vec<u8>>(),
            [4, 5, 6, 7, 8, 9]
        );
        assert!(SHALLOW.iter().all(|t| t.steps() <= SHALLOW_STEPS));
        assert_eq!(Deep.steps(), STEPS_MAX);
        assert_eq!(
            SHALLOW.iter().filter(|t| t.cycle_only()).count(),
            2,
            "two tiers of cycles"
        );
        assert_eq!((steps(0), steps(2), steps(200)), (1, 2, 4));
    }
}
