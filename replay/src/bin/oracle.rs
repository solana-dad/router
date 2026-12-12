//! `dad-router-oracle`: the search's oracle. For an ask, every route of up
//! to four steps a market holds, each priced by its pools' modules, the
//! best kept; then the search's own answer beside it, and where the
//! search served less, the tier that lost the oracle's route and why.
//!
//! ```text
//! dad-router-oracle planted
//! dad-router-oracle sample [--seed <n>] [--asks <n>]
//! ```
//!
//! - `planted`: made-up markets, each with its best route just outside
//!   one of the search's cuts, and one just inside, one line each;
//! - `sample`: a made-up market drawn from the seed, and asks drawn from
//!   it, the losses counted by tier, and those of two steps through
//!   neighbours by the balance of the ends' sides and by how far down the
//!   depth list the middle was.
//!
//! **The oracle shares nothing of the search but the contract and the
//! walk a route's legs are priced with**: it lists every pool of every
//! mint from the pools the market holds, goes down every path of one to
//! four steps that crosses no pool twice and no mint twice (but a
//! cycle's return), and prices each step with its pool's module, every
//! step at the walk of a route of its length. It knows the search's cuts
//! only to say which one a route lost by. Exact in: the most output.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::process::ExitCode;
use std::sync::Arc;

use dad_search::guard::Limits;
use dad_search::market::memory::MemoryMarket;
use dad_search::market::{Market, MintId, Pinned, PoolId, Status};
use dad_search::route::{self, Ask, Buildable, Route, Scratch, Shape, VenueSet};
use dad_testkit::accounts::{address, Chain};
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::{CLOCK, KIT_VAULTS};
use dad_venue::{Address, Mode, Query, Registry, Venue};

/// The search's cuts, as the oracle names them: the middles of two
/// steps, the neighbours tried of three, the pools of a leg through a
/// hub, the core hubs. Its own copies: a cut changed in the search and
/// not here is a loss named by the wrong number, never one not seen.
const MIDDLES: usize = 50;
const NEIGHBOURS_TRIED: usize = 25;
const NEIGHBOUR_SCAN: usize = 50;
const HUB_LEG_POOLS: usize = 3;
const CORE_HUBS: usize = 3;
const DEAD_END: usize = 2;

/// A build that takes every route: the oracle judges what the search
/// finds, not what the assembler builds.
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

/// **A made-up market**: pools of vaults on a made-up chain, and its hubs.
#[derive(Default)]
struct World {
    chain: Chain,
    pools: Vec<VaultsSpec>,
    hubs: Vec<Address>,
}

impl World {
    fn pool(&mut self, label: &str, a: Address, b: Address, held: [u64; 2], bps: u16) {
        let spec = VaultsSpec::new(address(label), a, b, held).fee(bps);
        spec.put(&mut self.chain);
        self.pools.push(spec);
    }

    /// The market of the world, and the number of every pool it holds,
    /// in the order of the pools' addresses.
    fn market(&self) -> (MemoryMarket, Vec<PoolId>) {
        let registry = Registry::new([&KIT_VAULTS as &'static dyn Venue]).expect("one venue");
        let mut market = MemoryMarket::new(&registry, Arc::new(self.chain.clone()));
        market.set_clock(Some(CLOCK));
        market.set_head(100);
        let mut keys: Vec<Address> = self.pools.iter().map(|spec| spec.key).collect();
        keys.sort_unstable();
        let pools = keys
            .iter()
            .filter_map(|key| {
                let spec = self.pools.iter().find(|spec| spec.key == *key)?;
                market.open(spec.candidate()).ok()
            })
            .collect();
        market.set_hubs(&self.hubs);
        (market, pools)
    }
}

/// **The oracle's graph**: for each mint, every pool the market holds that
/// trades, with the mint on its other side, in the order of the pools'
/// addresses.
struct Graph {
    pools: BTreeMap<MintId, Vec<(PoolId, MintId)>>,
}

impl Graph {
    fn of<M: Market>(m: &M, pools: &[PoolId]) -> Graph {
        let mut graph = Graph {
            pools: BTreeMap::new(),
        };
        for &pool in pools {
            let Some(pin) = m.pool(pool) else { continue };
            let held = pin.held();
            if !matches!(held.status, Status::Trades | Status::Narrowed) {
                continue;
            }
            let pair = held.pool.pair();
            let (Some(a), Some(b)) = (m.mint(&pair.base.mint), m.mint(&pair.quote.mint)) else {
                continue;
            };
            graph.pools.entry(a).or_default().push((pool, b));
            graph.pools.entry(b).or_default().push((pool, a));
        }
        graph
    }
}

/// **A route the oracle found**: its steps (pool, from, to) and what it
/// pays.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Found {
    hops: Vec<(PoolId, MintId, MintId)>,
    out: u64,
}

/// One way down the graph: the route so far.
struct Walk<'a, M: Market> {
    m: &'a M,
    graph: &'a Graph,
    ask: &'a Ask,
    output: MintId,
    steps: usize,
    best: Option<Found>,
    priced: u64,
}

impl<M: Market> Walk<'_, M> {
    /// What `amount` of the mint `input` pays on `pool`, at the walk of a
    /// route of `self.steps` steps.
    fn price(&mut self, pool: PoolId, input: Address, amount: u64) -> Option<(u64, Address)> {
        let pin = self.m.pool(pool)?;
        let held = pin.held();
        if !self.ask.venues.has(held.venue) {
            return None;
        }
        let clock = self.m.clock()?;
        self.priced += 1;
        let quoted = held
            .pool
            .quote(&Query {
                accounts: held.accounts,
                clock: &clock,
                input,
                amount,
                mode: Mode::ExactIn,
                walk: route::walk(self.steps),
            })
            .ok()?;
        let other = held.pool.pair().other(&input)?.mint;
        (quoted.amount > 0).then_some((quoted.amount, other))
    }

    fn down(
        &mut self,
        at: MintId,
        input: Address,
        amount: u64,
        path: &mut Vec<(PoolId, MintId, MintId)>,
    ) {
        let Some(edges) = self.graph.pools.get(&at) else {
            return;
        };
        for &(pool, other) in edges {
            if path.iter().any(|(p, ..)| *p == pool) {
                continue;
            }
            let last = path.len() + 1 == self.steps;
            let seen = other == path.first().map_or(at, |(_, from, _)| *from)
                || path.iter().any(|(_, _, to)| *to == other);
            if (last && other != self.output) || (!last && other == self.output) {
                continue;
            }
            // No mint twice, but a cycle's return.
            if seen && !(last && other == self.output) {
                continue;
            }
            let Some((out, output)) = self.price(pool, input, amount) else {
                continue;
            };
            path.push((pool, at, other));
            if last {
                let better = self.best.as_ref().is_none_or(|best| out > best.out);
                if better {
                    self.best = Some(Found {
                        hops: path.clone(),
                        out,
                    });
                }
            } else {
                self.down(other, output, out, path);
            }
            path.pop();
        }
    }
}

/// **The best route of the ask**, of every route of one to its steps (at
/// most four): the most output, then the fewer steps, then the first
/// found in the order of the pools' addresses. With the pool quotes it
/// took.
fn oracle<M: Market>(m: &M, graph: &Graph, ask: &Ask) -> (Option<Found>, u64) {
    let (Some(input), Some(output)) = (m.mint(&ask.input), m.mint(&ask.output)) else {
        return (None, 0);
    };
    let mut best: Option<Found> = None;
    let mut priced = 0;
    for steps in 1..=usize::from(ask.max_steps.clamp(1, 4)) {
        let mut walk = Walk {
            m,
            graph,
            ask,
            output,
            steps,
            best: None,
            priced: 0,
        };
        walk.down(input, ask.input, ask.amount, &mut Vec::new());
        priced += walk.priced;
        if let Some(found) = walk.best {
            if best.as_ref().is_none_or(|best| found.out > best.out) {
                best = Some(found);
            }
        }
    }
    (best, priced)
}

/// What the search serves for the ask, at no limit of fee or impact: what
/// it pays, and whether its work was cut.
fn engine<M: Market>(m: &M, ask: &Ask) -> (Option<u64>, bool) {
    let ask = Ask {
        limits: Limits {
            fee_bps: 10_000,
            impact_bps: 10_000,
            unknown_impact: true,
        },
        ..*ask
    };
    match route::quote(m, &Builds, &ask, None, &mut Scratch::new()) {
        Ok(answer) => (Some(answer.amount_out), answer.spent.cut.is_some()),
        Err(_) => (None, false),
    }
}

/// **Why a route was lost**: the tier, said in words, and for two steps
/// through neighbours the pools of the side the middles were read from
/// and of the other, and how far down that side's depth list the middle
/// was.
struct Lost {
    tier: &'static str,
    why: String,
    sides: Option<(usize, usize)>,
    reach: Option<usize>,
}

impl Lost {
    fn of(tier: &'static str, why: String) -> Lost {
        Lost {
            tier,
            why,
            sides: None,
            reach: None,
        }
    }
}

/// **The tier a route lost in, and why**: by its shape, the tier of the
/// search that puts such routes together, and how far past that tier's
/// cut the route lies.
fn tier_of<M: Market>(m: &M, ask: &Ask, found: &Found) -> Lost {
    let hub = |mint: MintId| m.hubs().contains(&mint);
    let core = |mint: MintId| m.hubs().iter().take(CORE_HUBS).any(|h| *h == mint);
    let (input, output) = (found.hops[0].1, found.hops[found.hops.len() - 1].2);
    match found.hops.len() {
        1 => Lost::of("direct", "every pool of the pair is priced".to_string()),
        2 => {
            let middle = found.hops[0].2;
            if hub(middle) {
                let ranks = [0, 1].map(|leg| leg_rank(m, ask, found, leg));
                Lost::of(
                    "hubs",
                    format!(
                        "the legs' pools rank {} and {} of their pairs (cut {HUB_LEG_POOLS})",
                        ranks[0], ranks[1]
                    ),
                )
            } else {
                let (scan, other) = if m.degree(input) <= m.degree(output) {
                    (input, output)
                } else {
                    (output, input)
                };
                let reach = depth_rank(m, scan, middle, |mint| {
                    mint != input && mint != output && !hub(mint) && pairs(m, mint, other)
                });
                Lost {
                    tier: "neighbours",
                    why: format!(
                        "the middle is the {} deepest of the side of {} pools against {} (cut {MIDDLES})",
                        ordinal(reach),
                        m.degree(scan),
                        m.degree(other)
                    ),
                    sides: Some((m.degree(scan), m.degree(other))),
                    reach: Some(reach),
                }
            }
        }
        3 => {
            let (x, y) = (found.hops[0].2, found.hops[1].2);
            let beside = |end: MintId, mint: MintId| {
                depth_rank(m, end, mint, |n| {
                    n != input && n != output && !core(n) && m.degree(n) >= DEAD_END
                })
            };
            match (core(x), core(y)) {
                (true, true) => Lost::of("hub pairs", "two core hubs, both orders".to_string()),
                (false, true) => {
                    let reach = beside(input, x);
                    Lost::of(
                        "neighbour then hub",
                        format!(
                            "the neighbour is the {} of the input's (cut {NEIGHBOURS_TRIED} of the {NEIGHBOUR_SCAN} deepest)",
                            ordinal(reach)
                        ),
                    )
                }
                (true, false) => {
                    let reach = beside(output, y);
                    Lost::of(
                        "hub then neighbour",
                        format!(
                            "the neighbour is the {} of the output's (cut {NEIGHBOURS_TRIED} of the {NEIGHBOUR_SCAN} deepest)",
                            ordinal(reach)
                        ),
                    )
                }
                (false, false) => Lost::of(
                    "quote assets",
                    "through two coins, one step and two or two and one".to_string(),
                ),
            }
        }
        _ => Lost::of(
            "four steps",
            "looked at only where no route of three steps or fewer is served".to_string(),
        ),
    }
}

/// Whether `a` and `b` have a pool.
fn pairs<M: Market>(m: &M, a: MintId, b: MintId) -> bool {
    m.pair(a, b, &mut dad_search::market::Edges::new()) > 0
}

/// Where `mint` is among the neighbours of `end` that `counts` admits,
/// deepest first, from one; past them all, one more than they are.
fn depth_rank<M: Market>(
    m: &M,
    end: MintId,
    mint: MintId,
    counts: impl Fn(MintId) -> bool,
) -> usize {
    let mut near = vec![MintId::default(); m.degree(end).max(1)];
    let n = m.near(end, &mut near);
    let mut rank = 0;
    for &other in &near[..n] {
        if counts(other) {
            rank += 1;
        }
        if other == mint {
            return rank;
        }
    }
    rank + 1
}

/// Where the pool of the route's leg `leg` ranks among the pools of its
/// pair, by what each pays for what goes into the leg, from one.
fn leg_rank<M: Market>(m: &M, ask: &Ask, found: &Found, leg: usize) -> usize {
    let (pool, from, to) = found.hops[leg];
    let Some(clock) = m.clock() else { return 0 };
    let mut amount = ask.amount;
    let mut input = ask.input;
    for &(p, ..) in &found.hops[..leg] {
        let Some(pin) = m.pool(p) else { return 0 };
        let held = pin.held();
        let q = held.pool.quote(&Query {
            accounts: held.accounts,
            clock: &clock,
            input,
            amount,
            mode: Mode::ExactIn,
            walk: route::walk(found.hops.len()),
        });
        let (Ok(q), Some(other)) = (q, held.pool.pair().other(&input)) else {
            return 0;
        };
        amount = q.amount;
        input = other.mint;
    }
    let mut edges = dad_search::market::Edges::new();
    m.pair(from, to, &mut edges);
    let paid = |p: PoolId| {
        let pin = m.pool(p)?;
        let held = pin.held();
        held.pool
            .quote(&Query {
                accounts: held.accounts,
                clock: &clock,
                input,
                amount,
                mode: Mode::ExactIn,
                walk: route::walk(found.hops.len()),
            })
            .ok()
            .map(|q| q.amount)
    };
    let mine = paid(pool).unwrap_or(0);
    1 + edges
        .iter()
        .filter(|edge| edge.pool != pool && paid(edge.pool).is_some_and(|out| out > mine))
        .count()
}

fn ordinal(n: usize) -> String {
    let suffix = match (n % 10, n % 100) {
        (1, 11) | (2, 12) | (3, 13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// **What the oracle says of one ask**: lost, with the tier and why, or
/// not; with what the search and the oracle pay.
struct Verdict {
    lost: Option<Lost>,
    engine: Option<u64>,
    oracle: Option<u64>,
}

fn judge<M: Market>(m: &M, graph: &Graph, ask: &Ask) -> Verdict {
    let (found, _) = oracle(m, graph, ask);
    let (served, cut) = engine(m, ask);
    let lost = match &found {
        Some(found) if served.is_none_or(|served| served < found.out) => Some(if cut {
            Lost::of("work", "the search's work was spent".to_string())
        } else {
            tier_of(m, ask, found)
        }),
        _ => None,
    };
    Verdict {
        lost,
        engine: served,
        oracle: found.map(|found| found.out),
    }
}

fn ask(input: Address, output: Address, amount: u64, steps: u8) -> Ask {
    Ask {
        input,
        output,
        amount,
        mode: Mode::ExactIn,
        slippage_bps: 50,
        max_steps: steps,
        venues: VenueSet::ALL,
        split: false,
        deposit: None,
        reserve_keys: 0,
        limits: Limits::DEFAULT,
        work: 1_024,
        until: None,
        sample_deep: false,
    }
}

const E9: u64 = 1_000_000_000;

fn hubs() -> Vec<Address> {
    vec![
        address("oracle hub one"),
        address("oracle hub two"),
        address("oracle hub three"),
    ]
}

/// **Two steps, the best through the middle `planted` deep** (from one):
/// sixty middles between two coins on the side with fewer pools, each
/// paying one for one but it, which pays two for one. The other coin has
/// eighty pools more, so the first is the side the middles are read from.
fn middles(planted: u64) -> (World, Ask) {
    let (a, b) = (address("oracle coin a"), address("oracle coin b"));
    let mut world = World {
        hubs: hubs(),
        ..World::default()
    };
    for i in 0..60u64 {
        let middle = address(&format!("oracle middle {i:02}"));
        let held = (2_000 - i) * E9;
        let price = if i + 1 == planted { 2 } else { 1 };
        world.pool(
            &format!("oracle a-m {i:02}"),
            a,
            middle,
            [held, price * held],
            30,
        );
        world.pool(
            &format!("oracle m-b {i:02}"),
            middle,
            b,
            [1_000_000 * E9, 1_000_000 * E9],
            30,
        );
    }
    for j in 0..80 {
        let coin = address(&format!("oracle coin of b {j:02}"));
        world.pool(
            &format!("oracle b-j {j:02}"),
            b,
            coin,
            [1_000 * E9, 1_000 * E9],
            30,
        );
    }
    (world, ask(a, b, E9, 2))
}

/// **Three steps, the best through the 26th neighbour of the input** and
/// a core hub: thirty neighbours, each with a pool to the hub, deepest in
/// the input first; the 26th pays two for one into the hub, the others
/// one for one.
fn past_the_neighbours() -> (World, Ask) {
    let (a, b) = (address("oracle coin c"), address("oracle coin d"));
    let hubs = hubs();
    let hub = hubs[0];
    let mut world = World {
        hubs,
        ..World::default()
    };
    for i in 0..30u64 {
        let n = address(&format!("oracle neighbour {i:02}"));
        let held = (2_000 - i) * E9;
        world.pool(&format!("oracle c-n {i:02}"), a, n, [held, held], 30);
        let price = if i == 25 { 2 } else { 1 };
        world.pool(
            &format!("oracle n-h {i:02}"),
            n,
            hub,
            [1_000 * E9, price * 1_000 * E9],
            30,
        );
    }
    world.pool("oracle h-d", hub, b, [1_000_000 * E9, 1_000_000 * E9], 30);
    (world, ask(a, b, E9, 3))
}

/// **Four steps that pay sixteen times a route of two**: four steps are
/// looked at only where nothing shorter is served.
fn four_steps() -> (World, Ask) {
    let (a, b) = (address("oracle coin e"), address("oracle coin f"));
    let (m, x, y) = (
        address("oracle e-f middle"),
        address("oracle e-x coin"),
        address("oracle y-f coin"),
    );
    let hubs = hubs();
    let hub = hubs[0];
    let mut world = World {
        hubs,
        ..World::default()
    };
    let deep = 1_000_000 * E9;
    world.pool("oracle e-m", a, m, [deep, deep], 30);
    world.pool("oracle m-f", m, b, [deep, deep], 30);
    world.pool("oracle e-x", a, x, [deep, 2 * deep], 30);
    world.pool("oracle x-h", x, hub, [deep, 2 * deep], 30);
    world.pool("oracle h-y", hub, y, [deep, 2 * deep], 30);
    world.pool("oracle y-f", y, b, [deep, 2 * deep], 30);
    (world, ask(a, b, E9, 4))
}

/// The planted markets, by name.
fn planted() -> Vec<(&'static str, World, Ask)> {
    let mut cases = Vec::new();
    for (name, (world, ask)) in [
        ("inside the middles", middles(50)),
        ("past the middles", middles(51)),
        ("past the neighbours", past_the_neighbours()),
        ("four steps", four_steps()),
    ] {
        cases.push((name, world, ask));
    }
    cases
}

fn line(name: &str, verdict: &Verdict) -> String {
    let paid = |out: Option<u64>| out.map_or("nothing".to_string(), |out| out.to_string());
    match &verdict.lost {
        Some(Lost { tier, why, .. }) => format!(
            "{name}: lost by the tier {tier}: {why}; the search {}, the oracle {}",
            paid(verdict.engine),
            paid(verdict.oracle)
        ),
        None => format!(
            "{name}: not lost; the search {}, the oracle {}",
            paid(verdict.engine),
            paid(verdict.oracle)
        ),
    }
}

/// A draw: the same numbers for the same seed.
struct Draw(u64);

impl Draw {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// **A made-up market drawn from `seed`**: three hubs and forty coins,
/// each mint worth a price of its own, and pools between two mints drawn,
/// most of them of a hub, each at the two mints' prices within 50 basis
/// points: a market with little to arbitrage, as markets are.
fn drawn(seed: u64) -> (World, Vec<Address>) {
    let mut draw = Draw(seed | 1);
    let hubs = hubs();
    let mut mints = hubs.clone();
    mints.extend((0..40).map(|n| address(&format!("oracle drawn coin {n:02}"))));
    // What a mint is worth, in millionths of a unit of the first hub.
    let worth: Vec<u128> = (0..mints.len())
        .map(|_| 10u128.pow(3 + draw.below(7) as u32) * (1 + draw.below(9) as u128))
        .collect();
    let mut world = World {
        hubs,
        ..World::default()
    };
    for n in 0..160 {
        let a = draw.below(mints.len());
        let b = if draw.below(3) == 0 {
            (a + 1 + draw.below(mints.len() - 1)) % mints.len()
        } else {
            draw.below(3)
        };
        if a == b {
            continue;
        }
        let held_a = 10u128.pow(9 + draw.below(5) as u32) * (1 + draw.below(9) as u128);
        let off = 9_950 + draw.below(101) as u128;
        let held_b = held_a * worth[a] / worth[b] * off / 10_000;
        let (Ok(held_a), Ok(held_b)) = (u64::try_from(held_a), u64::try_from(held_b)) else {
            continue;
        };
        if held_b == 0 {
            continue;
        }
        let fee = [1, 5, 25, 30, 100][draw.below(5)];
        world.pool(
            &format!("oracle drawn pool {n:03}"),
            mints[a],
            mints[b],
            [held_a, held_b],
            fee,
        );
    }
    (world, mints)
}

/// The bucket of a count: 1, 2 to 3, 4 to 7, and so on by doublings.
fn bucket(n: usize) -> String {
    let low = 1usize << n.max(1).ilog2();
    if low == 1 {
        "1".to_string()
    } else {
        format!("{low}-{}", 2 * low - 1)
    }
}

fn sample(seed: u64, asks: usize) {
    let (world, mints) = drawn(seed);
    let (market, pools) = world.market();
    let graph = Graph::of(&market, &pools);
    let mut draw = Draw(seed.rotate_left(17) | 1);
    let mut by_tier: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut by_balance: BTreeMap<String, usize> = BTreeMap::new();
    let mut by_reach: BTreeMap<String, usize> = BTreeMap::new();
    let mut lines = Vec::new();
    let (mut asked, mut lost) = (0, 0);
    for _ in 0..asks {
        let (a, b) = (draw.below(mints.len()), draw.below(mints.len()));
        if a == b {
            continue;
        }
        let amount = 10u64.pow(6 + draw.below(8) as u32);
        let ask = ask(mints[a], mints[b], amount, 1 + draw.below(4) as u8);
        asked += 1;
        let verdict = judge(&market, &graph, &ask);
        if let Some(why) = &verdict.lost {
            lost += 1;
            *by_tier.entry(why.tier).or_default() += 1;
            if let Some((scan, other)) = why.sides {
                let balance = format!("1 to {}", bucket(other.div_ceil(scan.max(1))));
                *by_balance.entry(balance).or_default() += 1;
            }
            if let Some(reach) = why.reach {
                *by_reach.entry(bucket(reach)).or_default() += 1;
            }
            lines.push(line(&format!("ask {asked}"), &verdict));
        }
    }
    println!(
        "{asked} asks on {} pools, seed {seed}: {lost} lost",
        pools.len()
    );
    println!("by tier:");
    for (tier, n) in &by_tier {
        println!("  {tier}: {n}");
    }
    println!("two steps through neighbours, by the sides' pools (read side to other):");
    for (balance, n) in &by_balance {
        println!("  {balance}: {n}");
    }
    println!("two steps through neighbours, by the middle's place in the depth list:");
    for (reach, n) in &by_reach {
        println!("  {reach}: {n}");
    }
    for line in lines {
        println!("{line}");
    }
}

fn run(mut args: impl Iterator<Item = String>) -> Result<(), String> {
    let mode = args.next().ok_or("planted, or sample")?;
    match mode.as_str() {
        "planted" => {
            for (name, world, ask) in planted() {
                let (market, pools) = world.market();
                let graph = Graph::of(&market, &pools);
                println!("{}", line(name, &judge(&market, &graph, &ask)));
            }
            Ok(())
        }
        "sample" => {
            let (mut seed, mut asks) = (1u64, 200usize);
            while let Some(flag) = args.next() {
                let value = args.next().ok_or_else(|| format!("{flag} takes a value"))?;
                let bad = || format!("{flag} takes a number, not {value}");
                match flag.as_str() {
                    "--seed" => seed = value.parse().map_err(|_| bad())?,
                    "--asks" => asks = value.parse().map_err(|_| bad())?,
                    _ => return Err(format!("{flag} is not a flag of this tool")),
                }
            }
            sample(seed, asks);
            Ok(())
        }
        other => Err(format!(
            "{other} is not a mode of this tool: planted, or sample"
        )),
    }
}

fn main() -> ExitCode {
    match run(std::env::args().skip(1)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("dad-router-oracle: {why}");
            ExitCode::FAILURE
        }
    }
}
