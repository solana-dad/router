//! **What a search costs**: `dad_search::route::quote` on a made-up market
//! of the kit's pools, from one step to three, cold (no memo) and warm (its
//! buffers grown): what it allocates once its buffers have grown (nothing),
//! and how many pool quotes and spot answers it spends (`Spent::quotes`,
//! counted the way the ask's work is), which the tests hold exactly.
//!
//! The market is the search's in-memory one with its lists written down
//! once ([`Frozen`]): the in-memory market computes each list when asked,
//! which allocates, and the index a router reads does not. What is
//! measured is the search, not the market that answers it.
//!
//! The graph, on five hubs (S, U, T, J, M):
//!
//! - a ranked pair of two hubs, S and U, of thirty pools: one step prices
//!   every one of them, and between two hubs reads each one's spot answer
//!   for the outlier check;
//! - two coins A and B, each with a pool to S and to U, and twelve coins
//!   between them, middles of two steps;
//! - a coin X with [`BUSY_NEIGHBOURS`] neighbours, and the copy of its
//!   whole depth list a search of two steps from it makes
//!   (`search.near.busy`);
//! - a coin W with one walking pool to S, whose module pins no output: an
//!   exact-out leg on it is searched on its exact-in quotes.
//!
//! The asks exact out are B bought with A, in two steps and in three (every
//! pool pins its output: one quote a leg), and S bought with W on the
//! walking pool (one leg by search).
//!
//! **With the route memo**, each ask twice more: answered from a memo that
//! holds its question (a hit: the pair's pools and the routes kept priced
//! again), and searched and kept into a memo of one entry that holds
//! another question, which it forgets (an evicting keep). Neither
//! allocates once its buffers have grown, and each spends the quotes the
//! tests hold.

use std::collections::HashMap;
use std::hint::black_box;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use dad_search::cache::RouteCache;
use dad_search::guard::Limits;
use dad_search::market::memory::MemoryMarket;
use dad_search::market::{
    order, text_order, Edge, Edges, Looked, Market, MintId, MintInfo, Pinned, Pins, PoolId, RANKED,
    RANK_AMOUNTS, TOP,
};
use dad_search::route::{
    quote, Ahead, AheadCounts, Answer, Ask, Buildable, NoAnswer, Route, Scratch, Shape, VenueSet,
};
use dad_testkit::accounts::{address, Chain};
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::walk::WalkSpec;
use dad_testkit::{CLOCK, KIT_CURVE, KIT_VAULTS, KIT_WALK};
use dad_token::address::WRAPPED_SOL_MINT;
use dad_venue::{Address, Candidate, Clock, Mode, Registry, Venue};

use crate::ops::Op;

/// The neighbours of the busy coin.
pub const BUSY_NEIGHBOURS: usize = 4_096;

/// **How often a market was read**: the pools of a pair
/// ([`Market::pair`]), its ranks ([`Market::top`]), a mint's neighbours
/// ([`Market::near`]) and the state of a pool pinned ([`Market::pool`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Reads {
    pub pairs: u32,
    pub ranks: u32,
    pub nears: u32,
    pub pins: u32,
    /// The pools held before they were priced ([`Market::hold`]).
    pub held: u32,
}

/// **The in-memory market, its lists written down once**: every list a
/// search reads is a copy of what the in-memory market answers, so that
/// reading one allocates nothing; every other answer is the in-memory
/// market's own.
pub struct Frozen {
    market: MemoryMarket,
    edges: Vec<Vec<Edge>>,
    pairs: HashMap<(MintId, MintId), Vec<Edge>>,
    near: Vec<Vec<MintId>>,
    ranks: HashMap<(MintId, MintId, MintId, u8), Vec<PoolId>>,
    read: [AtomicU32; 5],
    crew: Option<(Ahead, Mutex<Scratch>)>,
}

impl Frozen {
    /// The market's asks run ahead of to the end, on their own thread, as
    /// they open a job: from their first unit on, in buffers kept.
    pub fn run_ahead(&mut self) {
        self.crew = Some((Ahead::from_units(0), Mutex::default()));
    }

    /// What was told and taken since ([`Frozen::run_ahead`]).
    pub fn ahead_counts(&self) -> AheadCounts {
        let crew = self.crew.as_ref();
        crew.map_or(AheadCounts::default(), |(ahead, _)| ahead.counts())
    }

    /// The lists of `market`, whose pools are `pools` and mints `mints`:
    /// each pair's pools and each mint's in the fixed order, as the
    /// in-memory market writes them, each mint's neighbours as it writes
    /// them, and the ranks of a pair of many pools.
    pub fn new(market: MemoryMarket, pools: &[Address], mints: &[Address]) -> Frozen {
        let ids: Vec<MintId> = mints.iter().filter_map(|key| market.mint(key)).collect();
        let most = ids
            .iter()
            .map(|&id| id.0 as usize)
            .max()
            .map_or(0, |n| n + 1);
        let mut pairs: HashMap<(MintId, MintId), Vec<(Edge, String)>> = HashMap::new();
        for key in pools {
            let Some(id) = market.pool_id(key) else {
                continue;
            };
            let Some(pin) = market.pool(id) else {
                continue;
            };
            let held = pin.held();
            let pair = held.pool.pair();
            let (Some(a), Some(b)) = (market.mint(&pair.base.mint), market.mint(&pair.quote.mint))
            else {
                continue;
            };
            for (from, to) in [(a, b), (b, a)] {
                let edge = Edge {
                    other: to,
                    pool: id,
                    venue: held.venue,
                    order: order(held.text),
                };
                pairs
                    .entry((from, to))
                    .or_default()
                    .push((edge, held.text.to_string()));
            }
        }
        let mut edges = vec![Vec::new(); most];
        let mut written = HashMap::new();
        let mut ranks = HashMap::new();
        for ((a, b), mut list) in pairs {
            list.sort_by(|(x, tx), (y, ty)| text_order((x.order, tx), (y.order, ty)));
            let list: Vec<Edge> = list.into_iter().map(|(edge, _)| edge).collect();
            if list.len() >= RANKED {
                for band in 0..RANK_AMOUNTS.len() as u8 {
                    let mut rank = [PoolId::default(); TOP];
                    let n = market.top(a, b, a, band, &mut rank);
                    ranks.insert((a, b, a, band), rank[..n].to_vec());
                }
            }
            written.insert((a, b), list);
        }
        let mut list = Edges::new();
        let mut near = vec![Vec::new(); most];
        for &a in &ids {
            market.edges(a, &mut list);
            edges[a.0 as usize] = list.to_vec();
            let mut deepest = vec![MintId::default(); market.degree(a)];
            let n = market.near(a, &mut deepest);
            deepest.truncate(n);
            near[a.0 as usize] = deepest;
        }
        Frozen {
            market,
            edges,
            pairs: written,
            near,
            ranks,
            read: Default::default(),
            crew: None,
        }
    }

    /// How often it was read since this was last asked.
    pub fn reads(&self) -> Reads {
        let [pairs, ranks, nears, pins, held] = &self.read;
        let taken = |count: &AtomicU32| count.swap(0, Ordering::Relaxed);
        Reads {
            pairs: taken(pairs),
            ranks: taken(ranks),
            nears: taken(nears),
            pins: taken(pins),
            held: taken(held),
        }
    }

    /// One read of the kind `at`, in the order [`Reads`] names them.
    fn reading(&self, at: usize) {
        self.read[at].fetch_add(1, Ordering::Relaxed);
    }
}

fn write(list: &[Edge], out: &mut Edges) -> usize {
    out.clear();
    for edge in list {
        out.push(*edge);
    }
    out.len()
}

impl Market for Frozen {
    type Pin<'m> = <MemoryMarket as Market>::Pin<'m>;

    fn ahead(&self) -> Option<&Ahead> {
        self.crew.as_ref().map(|(ahead, _)| ahead)
    }

    fn ahead_opened(&self) {
        if let Some((ahead, buffers)) = &self.crew {
            let mut buffers = buffers.lock().expect("one ask at a time");
            ahead.help(self, ahead.open(), &mut buffers);
        }
    }

    fn mint(&self, key: &Address) -> Option<MintId> {
        self.market.mint(key)
    }

    fn mint_info(&self, mint: MintId) -> MintInfo {
        self.market.mint_info(mint)
    }

    fn edges(&self, mint: MintId, out: &mut Edges) -> usize {
        write(
            self.edges.get(mint.0 as usize).map_or(&[], Vec::as_slice),
            out,
        )
    }

    fn pair(&self, a: MintId, b: MintId, out: &mut Edges) -> usize {
        self.reading(0);
        write(self.pairs.get(&(a, b)).map_or(&[], Vec::as_slice), out)
    }

    fn top(&self, a: MintId, b: MintId, input: MintId, band: u8, out: &mut [PoolId; TOP]) -> usize {
        self.reading(1);
        let rank = self
            .ranks
            .get(&(a, b, input, band))
            .map_or(&[][..], Vec::as_slice);
        for (place, pool) in out.iter_mut().zip(rank) {
            *place = *pool;
        }
        rank.len().min(TOP)
    }

    fn near(&self, mint: MintId, out: &mut [MintId]) -> usize {
        self.reading(2);
        let near = self
            .near
            .get(mint.0 as usize)
            .map_or(&[][..], Vec::as_slice);
        let n = near.len().min(out.len());
        out[..n].copy_from_slice(&near[..n]);
        n
    }

    fn degree(&self, mint: MintId) -> usize {
        self.market.degree(mint)
    }

    fn hubs(&self) -> &[MintId] {
        self.market.hubs()
    }

    fn pool(&self, at: PoolId) -> Option<Self::Pin<'_>> {
        self.reading(3);
        self.market.pool(at)
    }

    fn hold<'m>(
        &'m self,
        pools: &[PoolId],
        from: MintId,
        amount: u64,
        pins: &mut Pins<Self::Pin<'m>>,
    ) {
        self.read[4].fetch_add(pools.len() as u32, Ordering::Relaxed);
        self.market.hold(pools, from, amount, pins);
    }

    fn looked(&self, mint: &Address) -> Looked {
        self.market.looked(mint)
    }

    fn stopped(&self, a: MintId, b: MintId) -> Option<Self::Pin<'_>> {
        self.market.stopped(a, b)
    }

    fn migrating(&self, mint: MintId) -> bool {
        self.market.migrating(mint)
    }

    fn epoch(&self, mint: MintId) -> u32 {
        self.market.epoch(mint)
    }

    fn clock(&self) -> Option<Clock> {
        self.market.clock()
    }

    fn head(&self) -> u64 {
        self.market.head()
    }

    fn used(&self, pool: PoolId) {
        self.market.used(pool);
    }

    fn read_begin(&self) -> u64 {
        self.market.read_begin()
    }

    fn read_done(&self, begun: u64) {
        self.market.read_done(begun);
    }
}

/// A build that takes every route.
pub struct Builds;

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

fn mint(name: &str) -> Address {
    address(&format!("search perf mint {name}"))
}

/// The hubs, wrapped SOL first.
pub fn hubs() -> [Address; 5] {
    [
        WRAPPED_SOL_MINT,
        mint("hub u"),
        mint("hub t"),
        mint("hub j"),
        mint("hub m"),
    ]
}

/// The graph of the [module](self), and its mints.
pub fn market() -> (Frozen, Vec<Address>) {
    let [s, u, t, ..] = hubs();
    let (a, b, x) = (mint("a"), mint("b"), mint("x"));
    let mut chain = Chain::new();
    let mut opened: Vec<Candidate> = Vec::new();
    let mut pool = |chain: &mut Chain, base: Address, quote: Address, held: [u64; 2], bps: u16| {
        let key = address(&format!("search perf pool {}", opened.len()));
        let spec = VaultsSpec::new(key, base, quote, held).fee(bps);
        spec.put(chain);
        opened.push(spec.candidate());
    };
    let e12 = 1_000_000_000_000u64;
    for k in 0..30u64 {
        let depth = e12 + k * 10_000_000_000;
        pool(&mut chain, s, u, [depth, depth], 30);
    }
    pool(&mut chain, s, t, [e12, e12], 30);
    pool(&mut chain, t, u, [e12, e12], 30);
    let mut mints = vec![s, u, t, a, b, x];
    for (end, depth) in [(a, e12), (b, 2 * e12)] {
        pool(&mut chain, end, s, [depth, depth], 30);
        pool(&mut chain, end, u, [depth, depth], 25);
    }
    for k in 0..12u64 {
        let middle = mint(&format!("middle {k}"));
        pool(&mut chain, a, middle, [e12 / 2 + k * 1_000_000, e12], 30);
        pool(&mut chain, middle, b, [e12, e12 + k * 1_000_000], 30);
        mints.push(middle);
    }
    for k in 0..BUSY_NEIGHBOURS as u64 {
        let coin = mint(&format!("neighbour {k}"));
        pool(&mut chain, x, coin, [1_000_000 + k, 1_000_000], 30);
        mints.push(coin);
    }
    let w = mint("w");
    let walking = WalkSpec::new(address("search perf walking pool"), w, s);
    walking.put(&mut chain);
    opened.push(walking.candidate());
    mints.push(w);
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
    market.set_hubs(&hubs());
    (Frozen::new(market, &pools, &mints), mints)
}

/// **The asks measured**, each with its name: one step between two hubs,
/// and A to B in at most two and three steps.
pub fn asks() -> Vec<(&'static str, Ask)> {
    let [s, u, ..] = hubs();
    let (a, b) = (mint("a"), mint("b"));
    let ask = |input, output, amount, steps| Ask {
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
    };
    let exact_out = |input, output, amount, steps| Ask {
        mode: Mode::ExactOut,
        ..ask(input, output, amount, steps)
    };
    vec![
        (
            "search.quote.one-step.hub-pair",
            ask(s, u, 1_000_000_000, 1),
        ),
        ("search.quote.two-steps", ask(a, b, 1_000_000_000, 2)),
        ("search.quote.three-steps", ask(a, b, 1_000_000_000, 3)),
        (
            "search.quote.exact-out.two-steps",
            exact_out(a, b, 1_000_000_000, 2),
        ),
        (
            "search.quote.exact-out.three-steps",
            exact_out(a, b, 1_000_000_000, 3),
        ),
        (
            "search.quote.exact-out.one-leg-searched",
            exact_out(mint("w"), s, 3_000_000_000, 1),
        ),
    ]
}

/// The search's answer to `ask` on `market`, with a scratch of its own.
#[expect(clippy::result_large_err, reason = "the search's own answer")]
pub fn answer(market: &Frozen, ask: &Ask) -> Result<Answer, NoAnswer> {
    quote(market, &Builds, ask, None, &mut Scratch::new())
}

/// The search's answer to `ask` on `market` with `memo`, with a scratch
/// of its own.
#[expect(clippy::result_large_err, reason = "the search's own answer")]
pub fn answer_with(market: &Frozen, ask: &Ask, memo: &RouteCache) -> Result<Answer, NoAnswer> {
    quote(market, &Builds, ask, Some(memo), &mut Scratch::new())
}

/// **Another question of `ask`**: twice its amount, in another band.
pub fn other(ask: &Ask) -> Ask {
    Ask {
        amount: 2 * ask.amount,
        ..*ask
    }
}

/// Adds the search's operations: each ask of [`asks`] on one scratch kept
/// across calls, then answered from a memo that holds its question, and
/// searched and kept into a full memo of one entry; and the copy of the
/// busy coin's depth list.
pub fn ops(ops: &mut Vec<Op>) -> Result<(), String> {
    let (market, _) = market();
    let market = Arc::new(market);
    for (name, ask) in asks() {
        answer(&market, &ask).map_err(|no| format!("{name}: {no:?}"))?;
        let shared = Arc::clone(&market);
        let mut scratch = Scratch::new();
        ops.push(Op::new(
            name,
            format!("{} steps at most, its buffers grown", ask.max_steps),
            move |_| {
                let _ = black_box(quote(&*shared, &Builds, &ask, None, &mut scratch));
            },
        ));
        let shared = Arc::clone(&market);
        let memo = RouteCache::new(4);
        answer_with(&market, &ask, &memo).map_err(|no| format!("{name}: {no:?}"))?;
        let mut scratch = Scratch::new();
        ops.push(Op::new(
            format!("{name}.memo-hit"),
            "answered from a memo that holds its question",
            move |_| {
                let _ = black_box(quote(&*shared, &Builds, &ask, Some(&memo), &mut scratch));
            },
        ));
        let shared = Arc::clone(&market);
        let memo = RouteCache::new(1);
        let asked = [ask, other(&ask)];
        let mut turn = 0;
        let mut scratch = Scratch::new();
        ops.push(Op::new(
            format!("{name}.memo-keep-evicting"),
            "searched and kept into a memo of one entry that holds another question",
            move |_| {
                turn += 1;
                let ask = &asked[turn % 2];
                let _ = black_box(quote(&*shared, &Builds, ask, Some(&memo), &mut scratch));
            },
        ));
    }
    ops.push(split_op()?);
    let x = market
        .mint(&mint("x"))
        .ok_or("the busy coin is in the market")?;
    let mut near = vec![MintId::default(); market.degree(x)];
    ops.push(Op::new(
        "search.near.busy",
        format!("the whole depth list of a coin of {BUSY_NEIGHBOURS} neighbours"),
        move |_| {
            let _ = black_box(market.near(x, &mut near));
        },
    ));
    Ok(())
}

/// A split actually served across two independent pools with price impact.
pub fn split_op() -> Result<Op, String> {
    let (a, b) = (mint("a"), mint("b"));
    let mut chain = Chain::new();
    let mut pools = Vec::new();
    for i in 0..2 {
        let pool = VaultsSpec::new(
            address(&format!("split perf pool {i}")),
            a,
            b,
            [1_000_000_000_000; 2],
        );
        pool.put(&mut chain);
        pools.push(pool.candidate());
    }
    let registry =
        Registry::new([&KIT_VAULTS as &'static dyn Venue]).map_err(|why| why.to_string())?;
    let mut market = MemoryMarket::new(&registry, Arc::new(chain));
    market.set_clock(Some(CLOCK));
    for pool in &pools {
        market.open(*pool).map_err(|why| why.to_string())?;
    }
    let keys: Vec<_> = pools.iter().map(|pool| pool.pool).collect();
    let market = Frozen::new(market, &keys, &[a, b]);
    let mut ask = asks()[1].1;
    ask.amount = 10_000_000_000;
    ask.split = true;
    let mut scratch = Scratch::new();
    let measure = move || {
        let answer =
            quote(&market, &Builds, &ask, None, &mut scratch).expect("the split is served");
        assert_eq!(answer.routes.len(), 2);
        black_box(answer);
    };
    let mut measure = measure;
    measure();
    Ok(Op::new(
        "search.quote.split",
        "a split found and served across two independent pools",
        move |_| measure(),
    ))
}
