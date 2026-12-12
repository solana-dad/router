//! **What a search costs on a market of real size**: the search of
//! [`crate::router::search`] on a made-up market shaped as a busy one is,
//! where most of what a search could price leads nowhere.
//!
//! The market, on five hubs (S, U, T, J, M; the first three core):
//!
//! - **the hubs trade with each other on many pools** ([`HUB_PAIRS`]):
//!   S and U on 174, S and T on 53, U and T on 31, ranked pairs all
//!   three; the others on a few;
//! - **S has [`NEIGHBOURS`] deep neighbours**, coins with one pool to it
//!   or dozens ([`TO_FIRST`], fifteen at the mean), most of which trade
//!   with U too ([`TO_SECOND`]) and a few with T. They are deeper than
//!   any coin asked for, so that a route of three steps from S goes
//!   through them first;
//! - **the coins asked for**: `one`, with one pool, to S, as most coins
//!   are; `curve`, on its launch curve; `two`, with a pool to S and one to
//!   U; and `every`, with a pool to each of the five hubs, reachable
//!   through every hub: the most a search of a coin legitimately prices.
//!
//! Every pool but the curve is of one venue: what a search spends is
//! counted in pools, whatever their venues.
//!
//! The asks are a buy of each coin with S and a sale of `one` and `every`
//! for S, exact in, at four steps at most, with the router's work.
//!
//! What is held (`perf/tests/router_market.rs`) is the pool quotes and
//! spot answers each ask spends, exactly, under a bound a request is held
//! to; that a question asked again is answered from the route memo, for
//! the quotes of the routes kept; and that neither allocates once its
//! buffers have grown. A wall time is read by `micro` (`market.*`) and,
//! by hand, by the ignored test of that file.

use std::hint::black_box;
use std::sync::Arc;

use dad_search::cache::RouteCache;
use dad_search::guard::Limits;
use dad_search::market::memory::MemoryMarket;
use dad_search::route::{quote, Answer, Ask, NoAnswer, Scratch, VenueSet};
use dad_testkit::accounts::{address, Chain};
use dad_testkit::curve::CurveSpec;
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::{CLOCK, KIT_CURVE, KIT_VAULTS, KIT_WALK};
use dad_venue::{Address, Candidate, Mode, Registry, Venue};

use crate::ops::Op;
use crate::router::search::{hubs, Builds, Frozen};

/// **The pools between two hubs**, by their places among the hubs: the
/// first three pairs are ranked.
pub const HUB_PAIRS: [(usize, usize, u64); 6] = [
    (0, 1, 174),
    (0, 2, 53),
    (1, 2, 31),
    (0, 3, 11),
    (1, 3, 9),
    (0, 4, 3),
];

/// The deep neighbours of the first hub.
pub const NEIGHBOURS: usize = 50;

/// **The pools each neighbour has with the first hub**, the list read
/// round: one pool, a few, dozens.
pub const TO_FIRST: [u64; 10] = [5, 15, 11, 47, 3, 16, 2, 20, 28, 1];

/// **The pools each neighbour has with the second hub**, the list read
/// round: three in ten have none.
pub const TO_SECOND: [u64; 10] = [3, 10, 4, 11, 0, 6, 0, 6, 27, 0];

/// **The most pool quotes and spot answers a request of this market
/// spends**: the router's work (`route.work`), which cuts no ask of
/// [`asks`], the coin reachable through every hub among them.
pub const BOUND: u32 = 1_024;

/// **The most a request for a coin with one pool spends**: the pool's
/// quote and the guard's answers.
pub const BOUND_ONE_POOL: u32 = 4;

fn mint(name: &str) -> Address {
    address(&format!("market perf mint {name}"))
}

/// The coins asked for: `one`, `curve`, `two`, `every`.
pub fn coins() -> [Address; 4] {
    [mint("one"), mint("curve"), mint("two"), mint("every")]
}

/// The market of the [module](self).
pub fn market() -> Frozen {
    let hubs = hubs();
    let [s, u, t, ..] = hubs;
    let [one, curve, two, every] = coins();
    let mut chain = Chain::new();
    let mut opened: Vec<Candidate> = Vec::new();
    let mut pool = |chain: &mut Chain, base: Address, quote: Address, held: [u64; 2], bps: u16| {
        let key = address(&format!("market perf pool {}", opened.len()));
        let spec = VaultsSpec::new(key, base, quote, held).fee(bps);
        spec.put(chain);
        opened.push(spec.candidate());
    };
    let e12 = 1_000_000_000_000u64;
    // The hubs: one price, depths a little apart, three fees.
    for (a, b, pools) in HUB_PAIRS {
        for k in 0..pools {
            let depth = 4 * e12 + k * 10_000_000_000;
            let fee = [1, 4, 25][(k % 3) as usize];
            pool(&mut chain, hubs[a], hubs[b], [depth, depth], fee);
        }
    }
    let mut mints = hubs.to_vec();
    // The deep neighbours of the first hub, deepest first.
    for k in 0..NEIGHBOURS {
        let near = mint(&format!("near {k:02}"));
        let depth = 2 * e12 - k as u64 * 10_000_000_000;
        for twin in 0..TO_FIRST[k % TO_FIRST.len()] {
            pool(&mut chain, near, s, [depth - twin * 1_000_000, depth], 25);
        }
        for twin in 0..TO_SECOND[k % TO_SECOND.len()] {
            pool(&mut chain, near, u, [depth - twin * 1_000_000, depth], 25);
        }
        if k % 7 == 3 {
            pool(&mut chain, near, t, [depth, depth], 25);
        }
        mints.push(near);
    }
    // The coins asked for, each shallower than every neighbour.
    let shallow = e12 / 10;
    pool(&mut chain, one, s, [shallow, shallow], 25);
    pool(&mut chain, two, s, [shallow, shallow], 25);
    pool(&mut chain, two, u, [shallow, shallow], 30);
    for (k, hub) in hubs.iter().enumerate() {
        pool(&mut chain, every, *hub, [shallow, shallow], 25 + k as u16);
    }
    let launch = CurveSpec::new(curve);
    launch.put(&mut chain);
    opened.push(launch.candidate());
    mints.extend(coins());
    let registry = Registry::new([
        &KIT_CURVE as &'static dyn Venue,
        &KIT_VAULTS as &'static dyn Venue,
        &KIT_WALK as &'static dyn Venue,
    ])
    .expect("the kit's venues register");
    let mut market = MemoryMarket::new(&registry, Arc::new(chain));
    market.set_clock(Some(CLOCK));
    market.set_head(100);
    let mut pools = Vec::with_capacity(opened.len());
    for at in opened {
        market.open(at).expect("a made-up pool opens");
        pools.push(at.pool);
    }
    market.set_hubs(&hubs);
    Frozen::new(market, &pools, &mints)
}

/// **The asks measured**, each with its name: each coin bought with the
/// first hub, and `one` and `every` sold for it.
pub fn asks() -> Vec<(&'static str, Ask)> {
    let s = hubs()[0];
    let [one, curve, two, every] = coins();
    let ask = |input, output| Ask {
        input,
        output,
        amount: 10_000_000,
        mode: Mode::ExactIn,
        slippage_bps: 50,
        max_steps: 4,
        venues: VenueSet::ALL,
        split: false,
        deposit: None,
        reserve_keys: 0,
        limits: Limits::DEFAULT,
        work: 1_024,
        until: None,
        sample_deep: false,
    };
    vec![
        ("market.buy.one-pool", ask(s, one)),
        ("market.sell.one-pool", ask(one, s)),
        ("market.buy.curve", ask(s, curve)),
        ("market.buy.two-hubs", ask(s, two)),
        ("market.buy.every-hub", ask(s, every)),
        ("market.sell.every-hub", ask(every, s)),
    ]
}

/// The search's answer to `ask` on `market` with `memo`, in `scratch`.
#[expect(clippy::result_large_err, reason = "the search's own answer")]
pub fn answer(
    market: &Frozen,
    ask: &Ask,
    memo: Option<&RouteCache>,
    scratch: &mut Scratch,
) -> Result<Answer, NoAnswer> {
    quote(market, &Builds, ask, memo, scratch)
}

/// Adds the market's operations: each ask of [`asks`] searched on one
/// scratch kept across calls, and answered from a memo that holds its
/// question.
pub fn ops(ops: &mut Vec<Op>) -> Result<(), String> {
    let market = Arc::new(market());
    for (name, ask) in asks() {
        answer(&market, &ask, None, &mut Scratch::new()).map_err(|no| format!("{name}: {no:?}"))?;
        let shared = Arc::clone(&market);
        let mut scratch = Scratch::new();
        ops.push(Op::new(
            name,
            "searched on a market of real size, its buffers grown",
            move |_| {
                let _ = black_box(quote(&*shared, &Builds, &ask, None, &mut scratch));
            },
        ));
        let shared = Arc::clone(&market);
        let memo = RouteCache::new(4);
        answer(&market, &ask, Some(&memo), &mut Scratch::new())
            .map_err(|no| format!("{name}: {no:?}"))?;
        let mut scratch = Scratch::new();
        ops.push(Op::new(
            format!("{name}.memo-hit"),
            "the same question again, answered from the memo",
            move |_| {
                let _ = black_box(quote(&*shared, &Builds, &ask, Some(&memo), &mut scratch));
            },
        ));
    }
    Ok(())
}
