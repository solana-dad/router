//! **A route a client pins, held to the guard on the market's states**:
//! what the guard reads of it is what its pools' modules say now, never
//! what the client sent. Made-up pools of the kit's vaults' venue, on a
//! market held in memory.

#![forbid(unsafe_code)]

use std::sync::Arc;

use dad_search::guard::{Declined, Limits};
use dad_search::market::memory::MemoryMarket;
use dad_search::market::{Market, PoolId};
use dad_search::route::{
    judge, quote, walk, Ask, Buildable, Fixed, Flags, Route, Scratch, Shape, Step, Unjudged,
    VenueSet,
};
use dad_testkit::accounts::{address, Chain};
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::{CLOCK, KIT_VAULTS};
use dad_venue::{Address, Mode, Registry, Venue};

const E9: u64 = 1_000_000_000;

fn mint(name: &str) -> Address {
    address(&format!("pinned mint {name}"))
}

/// Pools of the kit's vaults on a made-up chain, and the market of them.
#[derive(Default)]
struct World {
    chain: Chain,
    pools: Vec<VaultsSpec>,
}

impl World {
    fn pool(&mut self, a: Address, b: Address, held: [u64; 2], fee: u16) -> Address {
        let key = address(&format!("pinned pool {}", self.pools.len()));
        let spec = VaultsSpec::new(key, a, b, held).fee(fee);
        spec.put(&mut self.chain);
        self.pools.push(spec);
        key
    }

    fn market(&self) -> MemoryMarket {
        let registry = Registry::new([&KIT_VAULTS as &'static dyn Venue]).unwrap();
        let mut market = MemoryMarket::new(&registry, Arc::new(self.chain.clone()));
        market.set_clock(Some(CLOCK));
        market.set_head(100);
        for spec in &self.pools {
            market.open(spec.candidate()).unwrap();
        }
        market
    }
}

/// **A route as a client sends it back**: its pools, mints and amounts,
/// with what it says each venue kept, which the guard does not read.
fn pinned(m: &MemoryMarket, hops: &[(Address, Address, Address)], amount_in: u64) -> Route {
    let mut steps = Fixed::new();
    for (pool, input, output) in hops {
        steps
            .push(Step {
                pool: *pool,
                pool_id: m.pool_id(pool).unwrap(),
                input: *input,
                output: *output,
                amount_in,
                // What the client says: no fee, and twice what it pays.
                amount_out: amount_in * 2,
                fee_amount: 0,
                walk: walk(hops.len()),
                ..Step::default()
            })
            .unwrap();
    }
    Route {
        steps,
        share_bps: 10_000,
    }
}

/// **A fee left out of what the client sent is still read**: a route
/// through a pool that keeps seven tenths of a trade, sent back with no
/// fee and a made-up output, is declined for its fee under the default
/// limits; raised past it, it passes flagged `fee_over_limit`, priced at
/// what the pool pays now, its step's fee what the pool's module says.
#[test]
fn a_fee_left_out_of_a_pinned_route_is_still_read() {
    let (a, b) = (mint("a"), mint("b"));
    let mut world = World::default();
    let dear = world.pool(a, b, [1_000 * E9, 1_000 * E9], 7_000);
    let market = world.market();
    let route = pinned(&market, &[(dear, a, b)], E9);

    match judge(&market, &[route], Limits::DEFAULT, &mut Scratch::new()) {
        Err(Unjudged::Declined(Declined::Fee { bps, limit, .. }, declined)) => {
            assert!(bps >= 6_900, "{bps}");
            assert_eq!(limit, Limits::DEFAULT.fee_bps);
            assert!(declined.amount_out < E9 / 3, "{}", declined.amount_out);
        }
        other => panic!("not declined for its fee: {other:?}"),
    }
    let raised = Limits {
        fee_bps: 10_000,
        ..Limits::DEFAULT
    };
    let judged = judge(&market, &[route], raised, &mut Scratch::new()).unwrap();
    assert!(
        judged.flags.has(Flags::FEE_OVER_LIMIT),
        "{:?}",
        judged.flags
    );
    assert!(judged.measured.fee_bps >= 6_900);
    let step = judged.routes[0].steps[0];
    assert_eq!(step.amount_in, E9);
    assert!(step.fee_amount > 0, "{step:?}");
    assert!(step.amount_out < E9 / 3, "{step:?}");
    assert_eq!(judged.amount_out, step.amount_out);
}

/// **An honest route passes with no flag**, and a chain of two is priced
/// forward: the second pool fed what the first pays now, whatever the
/// client wrote for it.
#[test]
fn an_honest_chain_passes_priced_forward() {
    let (a, m, b) = (mint("a"), mint("m"), mint("b"));
    let mut world = World::default();
    let first = world.pool(a, m, [1_000 * E9, 1_000 * E9], 30);
    let second = world.pool(m, b, [1_000 * E9, 1_000 * E9], 30);
    let market = world.market();
    let route = pinned(&market, &[(first, a, m), (second, m, b)], E9);
    let judged = judge(&market, &[route], Limits::DEFAULT, &mut Scratch::new()).unwrap();
    assert_eq!(judged.flags, Flags::NONE);
    let [one, two] = [judged.routes[0].steps[0], judged.routes[0].steps[1]];
    assert_eq!(two.amount_in, one.amount_out);
    assert!(judged.amount_out < E9 && judged.amount_out > E9 * 99 / 100);
    assert!(judged.measured.impact.is_some());
}

/// **A trade far past its pool's depth is flagged for its impact**, and
/// declined without the request's word.
#[test]
fn a_trade_past_its_pool_is_held_by_its_impact() {
    let (a, b) = (mint("a"), mint("b"));
    let mut world = World::default();
    let small = world.pool(a, b, [10 * E9, 10 * E9], 30);
    let market = world.market();
    let route = pinned(&market, &[(small, a, b)], 100 * E9);
    assert!(matches!(
        judge(&market, &[route], Limits::DEFAULT, &mut Scratch::new()),
        Err(Unjudged::Declined(Declined::Impact { .. }, _))
    ));
    let judged = judge(&market, &[route], Limits::NONE, &mut Scratch::new()).unwrap();
    assert!(judged.flags.has(Flags::IMPACT_OVER_LIMIT));
}

/// **A pool the market does not hold under the number named is missing**,
/// and so is a step that does not take what the step before it paid.
#[test]
fn a_pool_not_held_is_missing() {
    let (a, b, c) = (mint("a"), mint("b"), mint("c"));
    let mut world = World::default();
    let one = world.pool(a, b, [1_000 * E9, 1_000 * E9], 30);
    let other = world.pool(b, c, [1_000 * E9, 1_000 * E9], 30);
    let market = world.market();
    let mut route = pinned(&market, &[(one, a, b)], E9);
    route.steps[0].pool_id = market.pool_id(&other).unwrap();
    assert_eq!(
        judge(&market, &[route], Limits::DEFAULT, &mut Scratch::new()),
        Err(Unjudged::Missing(one))
    );
    route.steps[0].pool_id = PoolId(u32::MAX);
    assert_eq!(
        judge(&market, &[route], Limits::DEFAULT, &mut Scratch::new()),
        Err(Unjudged::Missing(one))
    );
    let broken = pinned(&market, &[(one, a, b), (other, a, c)], E9);
    assert_eq!(
        judge(&market, &[broken], Limits::DEFAULT, &mut Scratch::new()),
        Err(Unjudged::NotARoute)
    );
    assert_eq!(
        judge(&market, &[], Limits::DEFAULT, &mut Scratch::new()),
        Err(Unjudged::NotARoute)
    );
    let _ = market.head();
}

/// A build that takes every route.
struct Builds;

impl Buildable for Builds {
    fn shape(&self, _routes: &[Route], _ask: &Ask) -> Result<Shape, &'static str> {
        Ok(Shape {
            keys: 20,
            compute_units: 100_000,
            loaded_bytes: 10_000,
            wire_bytes: 600,
            spend: None,
        })
    }
}

/// **A route sent back is measured against the pair, as a search measures
/// it**: of two pools of one pair, a deep one at a price far from the
/// pair's and another at the pair's that carries the trade, a search of a
/// large amount serves the other; the deep one, pinned, is declined for its
/// impact against the pair at the default limits, and flagged with the
/// limit raised. A pool at the pair's price too small for the trade is no
/// price of the pair: beside it alone, the deep pool is served measured
/// against its own price, by the search as by the judge of it pinned.
#[test]
fn a_pinned_route_is_measured_against_the_pair() {
    let (sol, coin) = (mint("sol"), mint("coin"));
    let ask = |limits: Limits| Ask {
        input: sol,
        output: coin,
        amount: 100 * E9,
        mode: Mode::ExactIn,
        slippage_bps: 50,
        max_steps: 1,
        venues: VenueSet::ALL,
        split: false,
        deposit: None,
        reserve_keys: 0,
        limits,
        work: 4_096,
        until: None,
        sample_deep: false,
    };
    let raised = Limits {
        impact_bps: 10_000,
        ..Limits::DEFAULT
    };
    let mut world = World::default();
    // Deep, at 0.4 of the coin a SOL; the pair's, at one for one, deep
    // enough for 100 SOL at a tenth of impact.
    let deep = world.pool(coin, sol, [4_000 * E9, 10_000 * E9], 30);
    let fair = world.pool(coin, sol, [1_000 * E9, 1_000 * E9], 30);
    let market = world.market();
    let searched = quote(
        &market,
        &Builds,
        &ask(Limits::DEFAULT),
        None,
        &mut Scratch::new(),
    )
    .unwrap();
    assert_eq!(searched.routes[0].steps[0].pool, fair);

    let route = pinned(&market, &[(deep, sol, coin)], 100 * E9);
    match judge(&market, &[route], Limits::DEFAULT, &mut Scratch::new()) {
        Err(Unjudged::Declined(Declined::Impact { against, .. }, _)) => {
            assert_eq!(against, dad_search::guard::Against::Pair);
        }
        other => panic!("not declined against the pair: {other:?}"),
    }
    let judged = judge(&market, &[route], raised, &mut Scratch::new()).unwrap();
    assert!(
        judged.flags.has(Flags::IMPACT_OVER_LIMIT),
        "{:?}",
        judged.flags
    );

    // The pair's price on a pool of 10 SOL, too small for 100.
    let mut world = World::default();
    let deep = world.pool(coin, sol, [4_000 * E9, 10_000 * E9], 30);
    world.pool(coin, sol, [10 * E9, 10 * E9], 30);
    let market = world.market();
    let found = quote(
        &market,
        &Builds,
        &ask(Limits::DEFAULT),
        None,
        &mut Scratch::new(),
    )
    .unwrap();
    assert_eq!(found.routes[0].steps[0].pool, deep);
    assert_eq!(
        found.measured.impact.map(|i| i.against),
        Some(dad_search::guard::Against::Own)
    );
    let judged = judge(
        &market,
        &[found.routes[0]],
        Limits::DEFAULT,
        &mut Scratch::new(),
    )
    .unwrap();
    assert_eq!(judged.flags, found.flags);
    assert_eq!(judged.measured.impact, found.measured.impact);
}
