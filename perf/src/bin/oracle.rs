//! **Our search against every route, on a router's snapshot**: how much
//! of what an ask could pay on the state a router held the search leaves.
//!
//! ```text
//! cargo run --release --bin oracle -- <snapshot> <asks> [--steps N] [--routes N] [--parts N] [--experimental] [--ours-only] [--verbose]
//! ```
//!
//! The snapshot is the file a router saves in its `state.dir`
//! ([the snapshot](../../docs/snapshot.md)), of a router of the public
//! modules, the experimental ones too with `--experimental`. Its accounts
//! are put in a store as the router's load puts them, every pool among
//! them is opened by its module into a market in memory, and the clock is
//! the save's: its slot and its time.
//!
//! The asks, one a line: the input mint, the output mint, the amount in
//! atoms of the input and a name, apart by blanks; `#` begins a comment.
//! For each, one line of JSON:
//!
//! - `ours`: what the search serves, asked as the router asks a quote
//!   with no option (four steps, a split allowed, the default limits and
//!   work), every route taken as one that builds;
//! - `every`: the best single route of one to `--steps` steps (3 by
//!   default) through any middle the market holds, each leg on the pool
//!   that pays most for what it is given: the best route through those
//!   middles, as a leg pays more for more;
//! - `split`: the best division of the amount over routes that share no
//!   pool, at most four (`split4`) and at most `--routes` (8 by default),
//!   and at most four under the search's own rule for a split, no two
//!   routes of more than three steps together (`split4_rule`): among the
//!   best routes into the output through each last pool, found for the
//!   whole amount, a quarter and a sixteenth of it, the 48 that pay most at
//!   a sixteenth, the amount in `--parts` parts (512), each given to the
//!   route it adds most to, where the routes taking parts cannot take them
//!   all again without the last that could take no more. Every step of a
//!   split is priced at the walk of a route of two steps, as the search
//!   prices a split's.
//!
//! The last line sums them up: what the search left, in bps of the best
//! found, of the best of four routes, of the best under the search's rule
//! and of the best single route, on average and over the asks.
//!
//! The market in memory works out each busy mint's rates when a search
//! asks for them, where a router's index keeps them: the time `ours`
//! takes here is not a router's.
//!
//! `--ours-only` asks the search alone; `--verbose` writes each split's
//! candidates to the standard error.
//!
//! Exact in only. Of the search, nothing is shared but the modules'
//! quotes and the walk a route of its length is priced at. The snapshot
//! holds what the router held when it saved: a pool missing an account it
//! reads is not priced, by either.

#![forbid(unsafe_code)]

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;

use dad_budget::Ledger;
use dad_search::guard::Limits;
use dad_search::market::memory::{MemoryMarket, Moment};
use dad_search::market::{Market, MintId, Pinned, PoolId, Status};
use dad_search::route::{self, Ask, Buildable, Route, Scratch, Shape, VenueSet};
use dad_source::{AccountWrite, WriteOrder};
use dad_store::snapshot::{self, Load, Outcome, Pool as Kept};
use dad_store::{Origin, Store, BALANCES, PARTS};
use dad_token::address::{
    CLOCK_SYSVAR, RENT_SYSVAR, SYSTEM_PROGRAM, TOKEN_2022_PROGRAM, TOKEN_PROGRAM,
};
use dad_venue::{Accounts, Address, Candidate, Clock, Held, Mode, Query, Registry, Role};
use serde_json::json;

/// Mainnet's genesis hash: the chain a router's snapshot is of.
const MAINNET: Address = Address::from_str_const("5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d");

/// The owner of the chain's sysvar accounts.
const SYSVAR_OWNER: Address =
    Address::from_str_const("Sysvar1111111111111111111111111111111111111");

/// The hubs a router routes through with no setting (`route.hubs`).
const HUBS: [&str; 5] = [
    "So11111111111111111111111111111111111111112",
    "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
    "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB",
    "J1toso1uCk3RLmjorhTtrVwY9HJ7X8V9yYac6Y7kGCPn",
    "mSoLzYCxHdYgdzU2g81QPfoGhUqx6sxu7vmfRBs4WmY",
];

/// The routes a split is looked for among.
const CANDIDATES: usize = 48;

/// The walk every step of a split is priced at: that of a route of two
/// steps or more, as the search prices a split's (its routes share the
/// transaction's keys).
const SPLIT_WALK: usize = 2;

/// The most steps two routes of a split take together, under the
/// search's own rule (`split4_rule`).
const RULE_STEPS: usize = 3;

/// A build that takes every route: what is judged is what the search
/// finds, not what a transaction holds.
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

struct Options {
    snapshot: PathBuf,
    asks: PathBuf,
    steps: usize,
    routes: usize,
    parts: u64,
    experimental: bool,
    verbose: bool,
    ours_only: bool,
}

fn options() -> Result<Options, String> {
    let mut args = std::env::args().skip(1);
    let mut files = Vec::new();
    let mut o = Options {
        snapshot: PathBuf::new(),
        asks: PathBuf::new(),
        steps: 3,
        routes: 8,
        parts: 512,
        experimental: false,
        verbose: false,
        ours_only: false,
    };
    while let Some(arg) = args.next() {
        let mut number = |name: &str| -> Result<u64, String> {
            args.next()
                .and_then(|v| v.parse().ok())
                .ok_or(format!("{name} takes a number"))
        };
        match arg.as_str() {
            "--steps" => o.steps = number("--steps")?.clamp(1, 4) as usize,
            "--routes" => o.routes = number("--routes")?.max(1) as usize,
            "--parts" => o.parts = number("--parts")?.max(1),
            "--experimental" => o.experimental = true,
            "--verbose" => o.verbose = true,
            "--ours-only" => o.ours_only = true,
            _ if arg.starts_with("--") => return Err(format!("{arg}: no such option")),
            _ => files.push(PathBuf::from(arg)),
        }
    }
    let [snapshot, asks] =
        <[PathBuf; 2]>::try_from(files).map_err(|_| "a snapshot and the asks".to_string())?;
    o.snapshot = snapshot;
    o.asks = asks;
    Ok(o)
}

/// What a router's snapshot is written with, of its registry: each
/// module's number, program and name, in order (the router's
/// `tasks::snapshot::fingerprint`).
fn fingerprint(registry: &Registry) -> [u8; 32] {
    let mut parts: Vec<Vec<u8>> = vec![b"dad-router registry".to_vec()];
    for venue in registry.venues() {
        let info = venue.info();
        let mut part = info.id.0.to_le_bytes().to_vec();
        part.extend_from_slice(info.program.as_ref());
        part.extend_from_slice(&(info.name.len() as u64).to_le_bytes());
        part.extend_from_slice(info.name.as_bytes());
        parts.push(part);
    }
    let parts: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
    dad_wire::pda::sha256v(&parts)
}

/// The owners a router's store numbers (the router's `start::owners`).
fn owners(registry: &Registry) -> Vec<Address> {
    let mut out: Vec<Address> = Vec::new();
    let loaders = [
        dad_wire::consts::BPF_LOADER_UPGRADEABLE,
        dad_wire::consts::BPF_LOADER,
        dad_wire::consts::BPF_LOADER_DEPRECATED,
    ]
    .map(Address::new_from_array);
    let programs = registry.venues().iter().flat_map(|v| {
        let info = v.info();
        std::iter::once(info.program).chain(info.also_loads.iter().map(|(p, _)| *p))
    });
    for owner in programs
        .chain([TOKEN_PROGRAM, TOKEN_2022_PROGRAM, SYSTEM_PROGRAM])
        .chain(loaders)
        .chain([SYSVAR_OWNER])
    {
        if !out.contains(&owner) {
            out.push(owner);
        }
    }
    out
}

/// **The market of a snapshot**: its accounts in a store, every pool among
/// them opened, the save's clock and the hubs; with the pools opened.
fn market(o: &Options) -> Result<(MemoryMarket, Vec<PoolId>, Clock), String> {
    let modules = dad_modules::public();
    let registry = Registry::new(
        modules
            .iter()
            .filter(|m| o.experimental || !m.is_experimental())
            .map(|m| m.venue()),
    )
    .map_err(|e| format!("the registry: {e:?}"))?;
    let mut parts = PARTS.to_vec();
    parts.push(BALANCES);
    let ledger = Arc::new(
        Ledger::new(None, &parts)
            .map_err(|e| format!("the ledger: {e:?}"))?
            .0,
    );
    let store = Arc::new(Store::new(ledger, &owners(&registry), 64));
    let mut kept = Vec::new();
    let mut w = store.writer().ok_or("the store's writer")?;
    let loaded = snapshot::load(
        &mut w,
        &Load {
            path: &o.snapshot,
            registry: fingerprint(&registry),
            chain: MAINNET.to_bytes(),
        },
        &mut |pool| kept.push(pool),
    );
    if !matches!(loaded.outcome, Outcome::Whole | Outcome::Cut) {
        return Err(format!("the snapshot did not load: {:?}", loaded.outcome));
    }
    let slot = loaded.settled.filter(|s| *s > 0).unwrap_or(store.head());
    let clock = Clock {
        slot,
        unix_timestamp: loaded.unix_s.unwrap_or(0) as i64,
        epoch: slot / 432_000,
    };
    // The sysvars a save leaves out, as the chain holds them at the save's
    // slot: the clock, and mainnet's rent.
    let mut clock_data = Vec::with_capacity(40);
    for word in [
        clock.slot,
        clock.unix_timestamp as u64,
        clock.epoch,
        clock.epoch + 1,
        clock.unix_timestamp as u64,
    ] {
        clock_data.extend_from_slice(&word.to_le_bytes());
    }
    let mut rent_data = 3_480u64.to_le_bytes().to_vec();
    rent_data.extend_from_slice(&2.0f64.to_le_bytes());
    rent_data.push(50);
    for (key, data) in [(CLOCK_SYSVAR, clock_data), (RENT_SYSVAR, rent_data)] {
        let write = AccountWrite {
            key,
            owner: SYSVAR_OWNER,
            lamports: 1_169_280,
            data: Arc::from(data),
            slot,
            order: WriteOrder::UNKNOWN,
            cause: None,
        };
        w.put(write, None, Origin::Read);
    }
    drop(w);
    eprintln!(
        "loaded {} accounts, {} pools kept beside them, slot {slot}, {:?}",
        loaded.accounts, loaded.pools, loaded.outcome
    );
    let moment: Moment = store.clone();
    let mut market = MemoryMarket::new(&registry, moment);
    market.set_clock(Some(clock));
    market.set_head(slot);
    market.set_ladders(true);
    let mut opened = Vec::new();
    let mut tried = HashSet::new();
    for key in store.keys() {
        let Held::Present(account) = Accounts::get(&*store, &key) else {
            continue;
        };
        let pool = registry
            .venues()
            .iter()
            .any(|v| v.info().role(&account.owner, &account.data) == Some(Role::Pool));
        if pool && tried.insert(key) {
            if let Ok(id) = market.open(Candidate::account(key)) {
                opened.push(id);
            }
        }
    }
    for pool in kept {
        if let Kept::Open { address, mint, .. } = pool {
            if tried.insert(address) {
                if let Ok(id) = market.open(Candidate::of_mint(address, mint)) {
                    opened.push(id);
                }
            }
        }
    }
    let hubs: Vec<Address> = HUBS.iter().map(|h| Address::from_str_const(h)).collect();
    market.set_hubs(&hubs);
    eprintln!("opened {} pools", opened.len());
    Ok((market, opened, clock))
}

/// **Every pool that trades, from each mint**: the pool and the mint on
/// its other side.
struct Graph {
    from: HashMap<MintId, Vec<(PoolId, MintId)>>,
}

impl Graph {
    fn of(m: &MemoryMarket, pools: &[PoolId]) -> Graph {
        let mut from: HashMap<MintId, Vec<(PoolId, MintId)>> = HashMap::new();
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
            if a == b {
                continue;
            }
            from.entry(a).or_default().push((pool, b));
            from.entry(b).or_default().push((pool, a));
        }
        Graph { from }
    }

    /// How many steps from each mint to `to`, up to `most`.
    fn steps_to(&self, to: MintId, most: usize) -> HashMap<MintId, usize> {
        let mut seen = HashMap::from([(to, 0)]);
        let mut queue = VecDeque::from([to]);
        while let Some(at) = queue.pop_front() {
            let d = seen[&at];
            if d == most {
                continue;
            }
            for &(_, other) in self.from.get(&at).map_or(&[][..], Vec::as_slice) {
                if let std::collections::hash_map::Entry::Vacant(e) = seen.entry(other) {
                    e.insert(d + 1);
                    queue.push_back(other);
                }
            }
        }
        seen
    }
}

/// A route: its pools, and the mint each step goes to.
type Hops = Vec<(PoolId, MintId)>;

/// **A pricer**: the market and the quotes it took.
struct Pricer<'m> {
    m: &'m MemoryMarket,
    clock: Clock,
    quotes: u64,
}

impl Pricer<'_> {
    /// What `amount` of `input` pays on `pool` at the walk of a route of
    /// `steps` steps.
    fn price(&mut self, pool: PoolId, input: MintId, amount: u64, steps: usize) -> Option<u64> {
        if amount == 0 {
            return None;
        }
        let pin = self.m.pool(pool)?;
        let held = pin.held();
        self.quotes += 1;
        let quoted = held
            .pool
            .quote(&Query {
                accounts: held.accounts,
                clock: &self.clock,
                input: self.m.mint_key(input),
                amount,
                mode: Mode::ExactIn,
                walk: route::walk(steps),
            })
            .ok()?;
        (quoted.amount > 0).then_some(quoted.amount)
    }

    /// What a route pays for `amount`, step after step, every step at
    /// the walk of a route of `walk` steps.
    fn route(&mut self, from: MintId, path: &Hops, amount: u64, walk: usize) -> Option<u64> {
        let mut at = (from, amount);
        for &(pool, to) in path {
            at = (to, self.price(pool, at.0, at.1, walk)?);
        }
        Some(at.1)
    }

    /// **The routes of `steps` steps into `to`**, one through each last
    /// pool: what reaches each middle is the most any way there pays,
    /// and each pool into `to` is priced on it.
    fn ending(
        &mut self,
        g: &Graph,
        near: &HashMap<MintId, usize>,
        from: MintId,
        to: MintId,
        amount: u64,
        steps: usize,
    ) -> Vec<(u64, Hops)> {
        let mut layer: HashMap<MintId, (u64, Hops)> = HashMap::from([(from, (amount, Vec::new()))]);
        for k in 1..steps {
            let mut next: HashMap<MintId, (u64, Hops)> = HashMap::new();
            for (&at, (got, path)) in &layer {
                for &(pool, other) in g.from.get(&at).map_or(&[][..], Vec::as_slice) {
                    if other == from
                        || other == to
                        || near.get(&other).is_none_or(|d| *d > steps - k)
                    {
                        continue;
                    }
                    if path.iter().any(|(p, m)| *p == pool || *m == other) {
                        continue;
                    }
                    let Some(out) = self.price(pool, at, *got, steps) else {
                        continue;
                    };
                    if next.get(&other).is_none_or(|(best, _)| out > *best) {
                        let mut longer = path.clone();
                        longer.push((pool, other));
                        next.insert(other, (out, longer));
                    }
                }
            }
            layer = next;
        }
        let mut found = Vec::new();
        for (&at, (got, path)) in &layer {
            for &(pool, other) in g.from.get(&at).map_or(&[][..], Vec::as_slice) {
                if other != to || path.iter().any(|(p, _)| *p == pool) {
                    continue;
                }
                if let Some(out) = self.price(pool, at, *got, steps) {
                    let mut whole = path.clone();
                    whole.push((pool, to));
                    found.push((out, whole));
                }
            }
        }
        found
    }
}

/// **The best division of `amount`** over at most `most` of the routes,
/// none two of which share a pool, given whole parts of `curves` (what
/// each route pays for 0 to `parts` parts, `None` where it pays nothing):
/// each part to the route it adds most to. Where the routes taking parts
/// cannot take them all, the division is made again without the last of
/// them that could take no more.
fn divide(
    paths: &[Hops],
    curves: &[Vec<Option<u64>>],
    parts: usize,
    most: usize,
    rule: bool,
) -> (u64, Vec<(usize, usize)>) {
    let mut left_out = vec![false; paths.len()];
    for _ in 0..32 {
        let mut given = vec![0usize; paths.len()];
        let mut taking: Vec<usize> = Vec::new();
        for _ in 0..parts {
            let mut best: Option<(u64, usize)> = None;
            for (r, curve) in curves.iter().enumerate() {
                if left_out[r] || (rule && paths[r].len() >= RULE_STEPS) {
                    continue;
                }
                if given[r] == 0 {
                    if taking.len() >= most {
                        continue;
                    }
                    let shares = taking.iter().any(|&t| {
                        (rule && paths[t].len() + paths[r].len() > RULE_STEPS)
                            || paths[t]
                                .iter()
                                .any(|(p, _)| paths[r].iter().any(|(q, _)| p == q))
                    });
                    if shares {
                        continue;
                    }
                }
                let now = curve[given[r]].unwrap_or(0);
                let Some(Some(then)) = curve.get(given[r] + 1) else {
                    continue;
                };
                let gain = then.saturating_sub(now);
                if best.is_none_or(|(g, _)| gain > g) {
                    best = Some((gain, r));
                }
            }
            let Some((_, r)) = best else { break };
            if given[r] == 0 {
                taking.push(r);
            }
            given[r] += 1;
        }
        if given.iter().sum::<usize>() == parts {
            let out = given
                .iter()
                .zip(curves)
                .map(|(g, c)| c[*g].unwrap_or(0))
                .sum();
            return (out, taking.iter().map(|&r| (r, given[r])).collect());
        }
        let full = |r: usize| matches!(curves[r].get(given[r] + 1), None | Some(None));
        match taking.iter().rev().find(|&&r| full(r)) {
            Some(&r) => left_out[r] = true,
            None => break,
        }
    }
    (0, Vec::new())
}

fn bps(best: u64, got: u64) -> f64 {
    if best == 0 {
        return 0.0;
    }
    (best.saturating_sub(got)) as f64 * 10_000.0 / best as f64
}

fn main() -> ExitCode {
    let o = match options() {
        Ok(o) => o,
        Err(why) => {
            eprintln!("oracle: {why}");
            return ExitCode::from(2);
        }
    };
    let (market, pools, clock) = match market(&o) {
        Ok(made) => made,
        Err(why) => {
            eprintln!("oracle: {why}");
            return ExitCode::from(2);
        }
    };
    let graph = Graph::of(&market, &pools);
    let asks = match std::fs::read_to_string(&o.asks) {
        Ok(text) => text,
        Err(e) => {
            eprintln!("oracle: {}: {e}", o.asks.display());
            return ExitCode::from(2);
        }
    };
    let mut scratch = Scratch::new();
    let mut sums = [0.0f64; 4];
    let mut counted = 0u32;
    let mut over = [0u32; 4];
    for line in asks.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let words: Vec<&str> = line.split_whitespace().collect();
        let [input, output, amount, name @ ..] = words.as_slice() else {
            continue;
        };
        let (Ok(input), Ok(output), Ok(amount)) = (
            input.parse::<Address>(),
            output.parse::<Address>(),
            amount.parse::<u64>(),
        ) else {
            eprintln!("oracle: a line that does not read: {line}");
            continue;
        };
        let name = name.first().copied().unwrap_or("");
        let ask = Ask {
            input,
            output,
            amount,
            mode: Mode::ExactIn,
            slippage_bps: 50,
            max_steps: 4,
            venues: VenueSet::ALL,
            split: true,
            deposit: None,
            reserve_keys: 0,
            limits: Limits::DEFAULT,
            work: 1_024,
            until: None,
            sample_deep: false,
        };
        let began = Instant::now();
        let ours = route::quote(&market, &Builds, &ask, None, &mut scratch);
        let ours_us = began.elapsed().as_micros() as u64;
        let ours_json = match &ours {
            Ok(a) => json!({
                "out": a.amount_out,
                "routes": a.routes.len(),
                "steps": a.routes.iter().map(|r| r.steps.len()).collect::<Vec<_>>(),
                "shares": a.routes.iter().map(|r| r.share_bps).collect::<Vec<_>>(),
                "pools": a.routes.iter().flat_map(|r| r.steps.iter().map(|s| s.pool.to_string())).collect::<Vec<_>>(),
                "quotes": a.spent.quotes,
                "cut": a.spent.cut.is_some(),
                "us": ours_us,
            }),
            Err(why) => json!({ "refused": format!("{why:?}"), "us": ours_us }),
        };
        let ours_out = ours.as_ref().map_or(0, |a| a.amount_out);
        if o.ours_only {
            println!(
                "{}",
                json!({ "name": name, "amount": amount, "ours": ours_json })
            );
            continue;
        }
        let (Some(from), Some(to)) = (market.mint(&input), market.mint(&output)) else {
            println!(
                "{}",
                json!({ "name": name, "ours": ours_json, "every": null })
            );
            continue;
        };
        let began = Instant::now();
        let near = graph.steps_to(to, o.steps);
        let mut p = Pricer {
            m: &market,
            clock,
            quotes: 0,
        };
        let mut best: Option<(u64, Hops)> = None;
        let mut candidates: HashMap<Vec<PoolId>, (u64, Hops)> = HashMap::new();
        for probe in [amount, amount / 4, amount / 16] {
            for steps in 1..=o.steps {
                for (out, path) in p.ending(&graph, &near, from, to, probe, steps) {
                    if probe == amount && best.as_ref().is_none_or(|(b, _)| out > *b) {
                        best = Some((out, path.clone()));
                    }
                    let key: Vec<PoolId> = path.iter().map(|(pool, _)| *pool).collect();
                    candidates.entry(key).or_insert((0, path));
                }
            }
        }
        let every_us = began.elapsed().as_micros() as u64;
        let every_quotes = p.quotes;
        // The candidates by what they pay at a sixteenth.
        let sixteenth = (amount / 16).max(1);
        let mut ranked: Vec<(u64, Hops)> = candidates
            .into_values()
            .filter_map(|(_, path)| Some((p.route(from, &path, sixteenth, SPLIT_WALK)?, path)))
            .collect();
        ranked.sort_by_key(|a| std::cmp::Reverse(a.0));
        ranked.truncate(CANDIDATES);
        let parts = o.parts as usize;
        let paths: Vec<Hops> = ranked.into_iter().map(|(_, path)| path).collect();
        let curves: Vec<Vec<Option<u64>>> = paths
            .iter()
            .map(|path| {
                let mut curve = vec![Some(0)];
                for k in 1..=parts {
                    let at = (u128::from(amount) * k as u128 / parts as u128) as u64;
                    let paid = match curve.last() {
                        Some(None) => None,
                        _ => p.route(from, path, at, SPLIT_WALK),
                    };
                    curve.push(paid);
                }
                curve
            })
            .collect();
        if o.verbose {
            for (path, curve) in paths.iter().zip(&curves) {
                let takes = curve.iter().take_while(|c| c.is_some()).count() - 1;
                eprintln!(
                    "{name}: {} steps, takes {takes} of {parts} parts, pays {:?} at a sixteenth, {:?} whole",
                    path.len(),
                    curve.get(parts / 16).copied().flatten(),
                    curve.last().copied().flatten()
                );
            }
        }
        let (split4, took4) = divide(&paths, &curves, parts, 4, false);
        let (rule4, took_rule) = divide(&paths, &curves, parts, 4, true);
        let (split, took) = divide(&paths, &curves, parts, o.routes, false);
        let key = |pool: PoolId| {
            market
                .pool(pool)
                .map(|pin| pin.held().pool.key().to_string())
        };
        let shown = |took: &[(usize, usize)]| {
            took.iter()
                .map(|&(r, given)| {
                    json!({
                        "parts": given,
                        "pools": paths[r].iter().map(|(pool, _)| key(*pool)).collect::<Vec<_>>(),
                    })
                })
                .collect::<Vec<_>>()
        };
        let split_us = began.elapsed().as_micros() as u64;
        let every_out = best.as_ref().map_or(0, |(b, _)| *b);
        let top = ours_out.max(every_out).max(split4).max(split).max(rule4);
        let gaps = [
            bps(top, ours_out),
            bps(split4.max(rule4).max(every_out), ours_out),
            bps(rule4.max(every_out), ours_out),
            bps(every_out, ours_out),
        ];
        if ours_out > 0 {
            counted += 1;
            for (i, g) in gaps.iter().enumerate() {
                sums[i] += g;
                if *g > 10.0 {
                    over[i] += 1;
                }
            }
        }
        println!(
            "{}",
            json!({
                "name": name,
                "amount": amount,
                "ours": ours_json,
                "every": {
                    "out": every_out,
                    "steps": best.as_ref().map_or(0, |(_, path)| path.len()),
                    "pools": best.as_ref().map(|(_, path)| path.iter().map(|(pool, _)| key(*pool)).collect::<Vec<_>>()),
                    "quotes": every_quotes,
                    "us": every_us,
                },
                "split4": { "out": split4, "routes": shown(&took4) },
                "split4_rule": { "out": rule4, "routes": shown(&took_rule) },
                "split": { "out": split, "routes": shown(&took), "candidates": paths.len(), "quotes": p.quotes, "us": split_us },
                "left_bps": { "best": gaps[0], "split4": gaps[1], "split4_rule": gaps[2], "every": gaps[3] },
            })
        );
    }
    let n = f64::from(counted.max(1));
    println!(
        "{}",
        json!({
            "asks": counted,
            "mean_left_bps": { "best": sums[0] / n, "split4": sums[1] / n, "split4_rule": sums[2] / n, "every": sums[3] / n },
            "over_10_bps": { "best": over[0], "split4": over[1], "split4_rule": over[2], "every": over[3] },
        })
    );
    ExitCode::SUCCESS
}
