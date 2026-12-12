//! **Readers under a burst**: what a search on the index takes while the
//! writer publishes at many times the feed's rate, against what it takes
//! with the writer idle, and what a write takes to be seen.
//!
//! The graph: a hub and [`COINS`] coins, each coin with [`PER_PAIR`]
//! pools of vaults to the hub. Each reader asks routes of two steps from
//! one coin to another through the hub, one after the other, on its own
//! thread, with its own buffers ([`Burst::shared`]: every reader on the
//! same two coins, so that every reader pins the same pools, the hub's
//! reference counts the ones they share). The writer, on its own thread,
//! writes the two vaults of one pool a transaction, round the pools, at
//! [`Burst::writes_per_second`], each transaction then its boundary, as
//! the loop does; the head moves a slot every 400 transactions, the
//! clock with it.
//!
//! **What is measured** ([`Figures`]): each search's time, and its 50th,
//! 99th and 99.9th percentiles; each reader's longest wait between two
//! searches it finished; each transaction's time from when it was due
//! (its place at the rate asked) to the end of its boundary, the write
//! published: what a reader waits to see it, the writer's lag included.
//!
//! The figures are the machine's, read by `--ignored` tests of
//! `perf/tests/router_burst.rs` ([`run`]); what the gate holds is what
//! the harness's calls allocate ([`ops`]).
//!
//! **Read on the machine of the change that wrote this page**, 16 cores
//! busy with other builds (a load of 21), 14 readers, three seconds a
//! run, release: a search's median 43 µs idle and 45 at 30,000 writes a
//! second with every reader on one pair, 38 and 40 each on its own; its
//! 99.9th percentile 8.1 ms in all four, which is the machine's
//! scheduling, not a wait; the longest wait of a reader 16 to 32 ms, the
//! same idle and busy; a write seen at 1.1 ms median and 8.2 ms at the
//! 99th percentile with the readers on the cells the writer replaces,
//! 52 µs and 7.8 ms with them elsewhere. **The hub's reference counts**:
//! readers sharing one pair's pools take 13 % longer at the median than
//! readers each on their own, idle as busy, and the writer replacing the
//! cells they load falls behind its rate by a millisecond at the median;
//! a copy of the hub's states a serve thread is not taken on that
//! figure, and is the remedy where a quiet machine says otherwise.

use std::hint::black_box;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dad_budget::Ledger;
use dad_cold::memory::{MemoryDirectory, PART as NOTES};
use dad_index::{Index, IndexFollower, IndexSettings};
use dad_ingest::{AccountWrite, Follower, SlotSeen, SlotStatus, WriteOrder, Writer};
use dad_search::guard::Limits;
use dad_search::market::{Edges, Market, Pinned, PoolId, RANKED, TOP};
use dad_search::route::{quote, Ask, Scratch, VenueSet};
use dad_store::{Origin, Store};
use dad_testkit::accounts::{account, address, token_account, Chain};
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::KIT_VAULTS;
use dad_token::address::{CLOCK_SYSVAR, TOKEN_PROGRAM};
use dad_venue::{Account, Accounts, Address, Held, Mode, Registry, Venue};

use crate::measure::quantile;
use crate::ops::Op;
use crate::router::search::Builds;

/// The coins of the graph.
pub const COINS: usize = 16;
/// The pools between each coin and the hub.
pub const PER_PAIR: usize = 4;
/// The transactions of one slot.
const PER_SLOT: u64 = 400;
/// The sysvars' owner.
const SYSVARS: Address = Address::from_str_const("Sysvar1111111111111111111111111111111111111");

/// **A burst to run.**
#[derive(Debug, Clone, Copy)]
pub struct Burst {
    pub readers: usize,
    /// Vault writes a second, two a transaction; 0: the writer idle.
    pub writes_per_second: u64,
    pub length: Duration,
    /// Every reader on the same two coins.
    pub shared: bool,
}

/// **What a burst measured.**
#[derive(Debug, Clone, Default)]
pub struct Figures {
    pub searches: u64,
    /// A search's time, in microseconds: 50th, 99th and 99.9th
    /// percentiles.
    pub search_us: [f64; 3],
    /// Each reader's longest wait between two searches, in milliseconds.
    pub longest_ms: Vec<f64>,
    pub writes: u64,
    /// From a transaction's due time to its write published, in
    /// microseconds: 50th and 99th percentiles.
    pub visible_us: [f64; 2],
}

/// The graph: the store, the index, the chain, every pool's spec, the
/// coins and the hub.
pub struct Graph {
    pub store: Arc<Store>,
    pub index: Arc<Index>,
    pub chain: Chain,
    pub pools: Vec<VaultsSpec>,
    pub coins: Vec<Address>,
    pub hub: Address,
}

/// The `Clock` sysvar at `slot`.
fn clock(slot: u64) -> Account {
    let mut bytes = vec![0u8; 40];
    bytes[..8].copy_from_slice(&slot.to_le_bytes());
    bytes[16..24].copy_from_slice(&dad_testkit::CLOCK.epoch.to_le_bytes());
    bytes[32..40].copy_from_slice(&dad_testkit::CLOCK.unix_timestamp.to_le_bytes());
    account(SYSVARS, bytes, 1)
}

fn write(key: Address, account: &Account, slot: u64) -> AccountWrite {
    AccountWrite {
        key,
        owner: account.owner,
        lamports: account.lamports,
        data: account.data.clone(),
        slot,
        order: WriteOrder::UNKNOWN,
        cause: None,
    }
}

/// Writes `writes` as one transaction, then its boundary.
fn transaction(
    w: &mut Writer<'_>,
    f: &mut IndexFollower,
    writes: &[(Address, Account)],
    slot: u64,
) {
    for (key, account) in writes {
        let write = write(*key, account, slot);
        let role = f.role(&write);
        let put = w.put(write.clone(), role, Origin::Feed);
        f.written(w, &put, &write);
    }
    f.boundary(w);
}

/// Moves the head to `slot`, the clock with it.
fn slot(w: &mut Writer<'_>, f: &mut IndexFollower, slot: u64) {
    w.slot(&SlotSeen {
        slot,
        parent: None,
        status: SlotStatus::Processed,
    });
    transaction(w, f, &[(CLOCK_SYSVAR, clock(slot))], slot);
}

/// **The graph, fed**, its follower and the store's writer on the caller.
pub fn made() -> (Graph, IndexFollower) {
    let registry = Arc::new(Registry::new([&KIT_VAULTS as &'static dyn Venue]).expect("one venue"));
    let mut specs = dad_store::PARTS.to_vec();
    specs.extend(dad_index::PARTS);
    let ledger = Arc::new(Ledger::new(None, &specs).expect("the parts").0);
    let (notes, ids) = Ledger::new(None, &[NOTES]).expect("the notes' part");
    let dir = Arc::new(MemoryDirectory::new(Arc::new(notes), ids[0]));
    let store = Arc::new(Store::new(ledger.clone(), &[], 64));
    let hub = address("perf burst hub");
    let settings = IndexSettings {
        hubs: vec![hub],
        ..IndexSettings::default()
    };
    let index = Index::new(registry, store.clone(), ledger, dir, &settings);
    let follower = index.follower().expect("the follower");
    let coins: Vec<Address> = (0..COINS)
        .map(|n| address(&format!("perf burst coin {n}")))
        .collect();
    let mut chain = Chain::new();
    let mut pools = Vec::new();
    for (c, coin) in coins.iter().enumerate() {
        for p in 0..PER_PAIR {
            let depth = 1_000_000_000_000 * (1 + (c + p) as u64 % 5);
            let spec = VaultsSpec::new(
                address(&format!("perf burst pool {c} {p}")),
                *coin,
                hub,
                [depth, depth],
            )
            .fee(10 * p as u16);
            spec.put(&mut chain);
            pools.push(spec);
        }
    }
    (
        Graph {
            store,
            index,
            chain,
            pools,
            coins,
            hub,
        },
        follower,
    )
}

impl Graph {
    /// Every account of every pool, written at slot 1.
    pub fn feed(&self, w: &mut Writer<'_>, f: &mut IndexFollower) {
        slot(w, f, 1);
        let writes: Vec<(Address, Account)> = self
            .pools
            .iter()
            .flat_map(|spec| {
                let s = spec.state;
                [spec.key, s.base, s.quote, s.base_vault, s.quote_vault]
            })
            .filter_map(|key| match Accounts::get(&self.chain, &key) {
                Held::Present(account) => Some((key, account)),
                _ => None,
            })
            .collect();
        transaction(w, f, &writes, 1);
    }

    /// The ask of a reader: two steps from one coin to another.
    pub fn ask(&self, reader: usize, shared: bool) -> Ask {
        let from = if shared { 0 } else { reader % COINS };
        Ask {
            input: self.coins[from],
            output: self.coins[(from + 1) % COINS],
            amount: 1_000_000,
            mode: Mode::ExactIn,
            slippage_bps: 50,
            max_steps: 2,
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
}

/// **Runs `b`** (see the [module](self)).
pub fn run(b: &Burst) -> Figures {
    let (g, mut f) = made();
    let mut w = g.store.writer().expect("the writer");
    g.feed(&mut w, &mut f);
    let stop = AtomicBool::new(false);
    let mut figures = Figures::default();
    std::thread::scope(|s| {
        let readers: Vec<_> = (0..b.readers)
            .map(|r| {
                let (g, stop) = (&g, &stop);
                s.spawn(move || {
                    let ask = g.ask(r, b.shared);
                    let mut scratch = Scratch::new();
                    let mut times = Vec::with_capacity(1 << 16);
                    let mut longest = Duration::ZERO;
                    let mut last = Instant::now();
                    while !stop.load(Ordering::Relaxed) {
                        let start = Instant::now();
                        let answer = quote(&*g.index, &Builds, &ask, None, &mut scratch);
                        black_box(answer.is_ok());
                        let end = Instant::now();
                        times.push((end - start).as_nanos() as f64 / 1_000.0);
                        longest = longest.max(end - last);
                        last = end;
                    }
                    (times, longest)
                })
            })
            .collect();
        let started = Instant::now();
        let mut visible = Vec::new();
        let mut n: u64 = 0;
        let mut head = 1;
        while started.elapsed() < b.length {
            if b.writes_per_second == 0 {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            }
            // The transaction's due time, at the rate asked.
            let due =
                started + Duration::from_secs_f64((2 * n) as f64 / b.writes_per_second as f64);
            while Instant::now() < due {
                std::hint::spin_loop();
            }
            if n.is_multiple_of(PER_SLOT) {
                head += 1;
                slot(&mut w, &mut f, head);
            }
            let spec = &g.pools[(n as usize) % g.pools.len()];
            let s = spec.state;
            let amount = 1_000_000_000_000 + (n % 1_000) * 1_000_000;
            let writes = [
                (
                    s.base_vault,
                    token_account(&s.base, &spec.key, amount, &TOKEN_PROGRAM),
                ),
                (
                    s.quote_vault,
                    token_account(&s.quote, &spec.key, amount + 7, &TOKEN_PROGRAM),
                ),
            ];
            transaction(&mut w, &mut f, &writes, head);
            visible.push(due.elapsed().as_nanos() as f64 / 1_000.0);
            n += 1;
        }
        stop.store(true, Ordering::Relaxed);
        let mut all = Vec::new();
        for r in readers {
            let (times, longest) = r.join().expect("a reader");
            all.extend(times);
            figures.longest_ms.push(longest.as_secs_f64() * 1_000.0);
        }
        all.sort_by(f64::total_cmp);
        visible.sort_by(f64::total_cmp);
        figures.searches = all.len() as u64;
        if !all.is_empty() {
            figures.search_us = [0.5, 0.99, 0.999].map(|q| quantile(&all, q));
        }
        figures.writes = 2 * n;
        if !visible.is_empty() {
            figures.visible_us = [0.5, 0.99].map(|q| quantile(&visible, q));
        }
    });
    figures
}

/// Adds the burst's operations: a reader's pin of a pool every reader
/// shares, a search of two steps through the hub, warm, and a read of the
/// ranks of a pair of [`RANKED`] pools, which a pair beside the burst's
/// graph has.
pub fn ops(ops: &mut Vec<Op>) -> Result<(), String> {
    let (mut g, mut f) = made();
    let mut w = g.store.writer().ok_or("the writer")?;
    g.feed(&mut w, &mut f);
    let ranked = address("perf burst ranked coin");
    let mut keys = Vec::new();
    for p in 0..RANKED {
        let depth = 1_000_000_000 * (1 + p as u64);
        let spec = VaultsSpec::new(
            address(&format!("perf burst ranked pool {p}")),
            ranked,
            g.hub,
            [depth, depth],
        );
        spec.put(&mut g.chain);
        let s = spec.state;
        keys.extend([spec.key, s.base, s.quote, s.base_vault, s.quote_vault]);
    }
    let writes: Vec<(Address, Account)> = keys
        .iter()
        .filter_map(|key| match Accounts::get(&g.chain, key) {
            Held::Present(account) => Some((*key, account)),
            _ => None,
        })
        .collect();
    transaction(&mut w, &mut f, &writes, 1);
    let mut ranker = g.index.ranker().ok_or("the ranker")?;
    if ranker.pass(Instant::now()) != 1 {
        return Err("the pair is not ranked".to_string());
    }
    let (coin, hub) = (
        g.index.mint(&ranked).ok_or("the ranked coin is not held")?,
        g.index.mint(&g.hub).ok_or("the hub is not held")?,
    );
    let mut rank = [PoolId::default(); TOP];
    if g.index.top(coin, hub, coin, 0, &mut rank) != TOP {
        return Err("no rank".to_string());
    }
    let index = g.index.clone();
    ops.push(Op::new(
        "burst.top.ranked",
        "a reader reads the ranks of a pair of many pools: copied, nothing priced",
        move |_| {
            let n = index.top(coin, hub, coin, black_box(0), &mut rank);
            black_box(rank[..n].first().copied());
        },
    ));
    let hub = g.index.mint(&g.hub).ok_or("the hub is not held")?;
    let coin = g.index.mint(&g.coins[0]).ok_or("the coin is not held")?;
    let mut edges = Edges::new();
    g.index.pair(coin, hub, &mut edges);
    let pool: PoolId = edges.first().ok_or("the pair has no pool")?.pool;
    let index = g.index.clone();
    ops.push(Op::new(
        "burst.pin.shared",
        "a reader pins a pool every reader of a hub pins: one reference count",
        move |_| {
            let pin = index.pool(black_box(pool));
            black_box(pin.map(|pin| pin.held().state_slot));
        },
    ));
    let index = g.index.clone();
    let ask = g.ask(0, true);
    let mut scratch = Scratch::new();
    let answer = quote(&*index, &Builds, &ask, None, &mut scratch).map_err(|e| format!("{e:?}"))?;
    if answer.routes.is_empty() {
        return Err("no route through the hub".to_string());
    }
    ops.push(Op::new(
        "burst.route.two-steps",
        "a search of two steps through the hub on the index, its buffers grown",
        move |_| {
            black_box(quote(&*index, &Builds, &ask, None, &mut scratch).is_ok());
        },
    ));
    drop(w);
    Ok(())
}
