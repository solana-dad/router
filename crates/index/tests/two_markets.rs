//! **The market held in memory answers as the index.** The search's tests
//! read [`MemoryMarket`] in place of the index: this holds the two to one
//! answer. The same made-up chain is written into a store the index
//! follows, and given to a market in memory; the same asks are answered
//! on each, with no memo and with a memo each; every answer is the same
//! but for the numbers each market gives its pools.
//!
//! What the index says of mints that the market in memory is told by hand
//! is told it as the index says it: every mint not looked for in full,
//! no pair stopped or migrating. Pools of vaults among sixteen mints, a
//! pair of twenty-six pools that is ranked (on the index by its ranker,
//! once, before the asks), twins that tie, a pool that
//! does not trade, walking pools; a curve is not among them: on this
//! index a curve, whose account does not name its coin, is opened by its
//! coin's derivation, which it does not do yet.

#![forbid(unsafe_code)]

use std::sync::Arc;

use dad_budget::Ledger;
use dad_cold::memory::{MemoryDirectory, PART as NOTES};
use dad_index::{Index, IndexSettings};
use dad_ingest::{AccountWrite, Follower, SlotSeen, SlotStatus, WriteOrder};
use dad_search::cache::RouteCache;
use dad_search::guard::Limits;
use dad_search::market::memory::MemoryMarket;
use dad_search::market::{Looked, Market, PoolId, VenueIx};
use dad_search::route::{quote, Answer, Ask, Buildable, NoAnswer, Route, Scratch, Shape, VenueSet};
use dad_store::{Origin, Store};
use dad_testkit::accounts::{account, address, Chain};
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::walk::WalkSpec;
use dad_testkit::{CLOCK, KIT_CURVE, KIT_VAULTS, KIT_WALK};
use dad_token::address::{CLOCK_SYSVAR, WRAPPED_SOL_MINT};
use dad_venue::{Accounts, Address, Candidate, Clock, Held, Mode, Registry, Venue};

/// The slot every account is written at.
const SLOT: u64 = 5_000;

/// The asks answered on each market.
const ASKS: usize = 1_500;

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

    fn odds(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
}

fn hubs() -> Vec<Address> {
    vec![
        WRAPPED_SOL_MINT,
        address("two markets hub u"),
        address("two markets hub t"),
        address("two markets hub j"),
    ]
}

fn mints() -> Vec<Address> {
    let mut mints = hubs();
    mints.extend((0..12).map(|n| address(&format!("two markets coin {n:02}"))));
    mints
}

/// The `Clock` sysvar at `slot`, of the kit's epoch and time.
fn clock_account(slot: u64) -> dad_venue::Account {
    let mut bytes = vec![0u8; 40];
    bytes[..8].copy_from_slice(&slot.to_le_bytes());
    bytes[16..24].copy_from_slice(&CLOCK.epoch.to_le_bytes());
    bytes[32..40].copy_from_slice(&CLOCK.unix_timestamp.to_le_bytes());
    let sysvars = Address::from_str_const("Sysvar1111111111111111111111111111111111111");
    account(sysvars, bytes, 1)
}

/// **The made-up chain**, and the pools on it.
fn world() -> (Chain, Vec<Candidate>) {
    let mut draw = Draw(0xA076_1D64_78BD_642F);
    let mints = mints();
    let mut chain = Chain::new();
    let mut pools = Vec::new();
    let mut vaults = |chain: &mut Chain, spec: VaultsSpec| {
        spec.put(chain);
        pools.push(spec.candidate());
    };
    for n in 0..40 {
        let a = draw.below(mints.len());
        let b = (a + 1 + draw.below(mints.len() - 1)) % mints.len();
        let scale = 10u64.pow(9 + draw.below(4) as u32);
        let held = [
            scale * (1 + draw.below(9) as u64),
            scale * (1 + draw.below(9) as u64),
        ];
        let fee = [1, 4, 25, 30, 100][draw.below(5)];
        for twin in 0..1 + usize::from(n % 6 == 0) {
            let key = address(&format!("two markets pool {n:02} {twin}"));
            let spec = VaultsSpec::new(key, mints[a], mints[b], held)
                .fee(fee)
                .stopped(n % 13 == 4);
            vaults(&mut chain, spec);
        }
    }
    // A pair of hubs with enough pools to be ranked.
    for n in 0..26 {
        let key = address(&format!("two markets ranked {n:02}"));
        let held = [
            10u64.pow(12) * (1 + n % 7),
            10u64.pow(12) * (1 + (n * 3) % 5),
        ];
        let spec = VaultsSpec::new(key, mints[0], mints[1], held).fee([1, 30][n as usize % 2]);
        vaults(&mut chain, spec);
    }
    let mut walks = Vec::new();
    for n in 0..3 {
        let key = address(&format!("two markets walk {n}"));
        let spec = WalkSpec::new(key, mints[4 + n], mints[n % 2]);
        spec.put(&mut chain);
        walks.push(spec.candidate());
    }
    pools.extend(walks);
    chain.put(CLOCK_SYSVAR, clock_account(SLOT));
    (chain, pools)
}

fn registry() -> Arc<Registry> {
    Arc::new(
        Registry::new([
            &KIT_CURVE as &'static dyn Venue,
            &KIT_VAULTS as &'static dyn Venue,
            &KIT_WALK as &'static dyn Venue,
        ])
        .unwrap(),
    )
}

/// **The index of the chain**: every account written into a store at
/// [`SLOT`], the pools' own first, each in the order of the addresses,
/// then one boundary, the neighbours of the busy mints brought up to
/// date.
fn index_of(chain: &Chain) -> (Arc<Index>, Arc<Store>) {
    let ledger = Arc::new(Ledger::new(None, &dad_store::PARTS).unwrap().0);
    let (notes, ids) = Ledger::new(None, &[NOTES]).unwrap();
    let dir = Arc::new(MemoryDirectory::new(Arc::new(notes), ids[0]));
    let store = Arc::new(Store::new(ledger.clone(), &[], 8));
    let index = Index::new(
        registry(),
        store.clone(),
        ledger,
        dir,
        &IndexSettings {
            hubs: hubs(),
            ..IndexSettings::default()
        },
    );
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    // The pools' own accounts first, then what they read, as a feed
    // brings them: an account nobody wants yet is not kept.
    let programs: Vec<Address> = registry()
        .venues()
        .iter()
        .map(|v| v.info().program)
        .collect();
    let mut keys: Vec<(bool, Address)> = chain
        .iter()
        .map(|(key, account)| (!programs.contains(&account.owner), *key))
        .collect();
    keys.sort_unstable();
    for (_, key) in keys {
        let Held::Present(account) = chain.get(&key) else {
            continue;
        };
        let write = AccountWrite {
            key,
            owner: account.owner,
            lamports: account.lamports,
            data: account.data.clone(),
            slot: SLOT,
            order: WriteOrder::UNKNOWN,
            cause: None,
        };
        let role = f.role(&write);
        let put = w.put(write.clone(), role, Origin::Feed);
        f.written(&mut w, &put, &write);
    }
    w.slot(&SlotSeen {
        slot: SLOT,
        parent: None,
        status: SlotStatus::Processed,
    });
    index.settle();
    f.boundary(&mut w);
    drop(f);
    // The ranks of the pair of many pools, made as a router's ranker
    // makes them, before any ask.
    let mut ranker = index.ranker().expect("the ranker");
    assert_eq!(ranker.pass(std::time::Instant::now()), 1, "the ranked pair");
    (index, store)
}

/// **The market in memory of the chain**, told what the index says of
/// what it works out alone: the clock as the chain's, the head, the hubs,
/// no mint but a hub looked for in full (no request looked at a coin).
fn memory_of(chain: &Chain, pools: &[Candidate]) -> MemoryMarket {
    let registry = registry();
    let mut market = MemoryMarket::new(&registry, Arc::new(chain.clone()));
    market.set_clock(Some(Clock {
        slot: SLOT,
        ..CLOCK
    }));
    market.set_head(SLOT);
    for at in pools {
        market.open(*at).unwrap();
    }
    market.set_hubs(&hubs());
    for mint in mints().into_iter().filter(|mint| !hubs().contains(mint)) {
        market.set_looked(mint, Looked::Unknown);
    }
    market
}

fn asks() -> Vec<Ask> {
    let mut draw = Draw(0xE703_7ED1_A0B4_28DB);
    let mints = mints();
    let mut asks: Vec<Ask> = Vec::with_capacity(ASKS);
    for _ in 0..ASKS {
        // A question asked again, one in three.
        if asks.len() > 8 && draw.odds(33) {
            let again = asks[draw.below(asks.len().min(32))];
            asks.push(again);
            continue;
        }
        asks.push({
            let input = mints[draw.below(mints.len())];
            let output = if draw.odds(5) {
                input
            } else {
                mints[draw.below(mints.len())]
            };
            Ask {
                input,
                output,
                amount: 10u64.pow(3 + draw.below(10) as u32) * (1 + draw.below(9) as u64),
                mode: if draw.odds(25) {
                    Mode::ExactOut
                } else {
                    Mode::ExactIn
                },
                slippage_bps: 50,
                max_steps: 1 + draw.below(4) as u8,
                venues: if draw.odds(15) {
                    VenueSet::ALL.without(VenueIx(2))
                } else {
                    VenueSet::ALL
                },
                split: draw.odds(20),
                deposit: None,
                reserve_keys: 0,
                limits: Limits::DEFAULT,
                work: 1_024,
                until: None,
                sample_deep: false,
            }
        });
    }
    asks
}

/// The numbers a market gives its pools, let go: each market numbers its
/// own.
fn unnumbered(answer: Result<Answer, NoAnswer>) -> String {
    let plain = |routes: &mut [Route]| {
        for route in routes {
            for step in route.steps.iter_mut() {
                step.pool_id = PoolId::default();
            }
        }
    };
    let answer = match answer {
        Ok(mut answer) => {
            plain(&mut answer.routes);
            for declined in answer.declined.iter_mut() {
                plain(&mut declined.routes);
            }
            Ok(answer)
        }
        Err(NoAnswer::Declined(why, mut route)) => {
            plain(&mut route.routes);
            Err(NoAnswer::Declined(why, route))
        }
        Err(other) => Err(other),
    };
    format!("{answer:?}")
}

/// **The same asks, the same answers, on the index and in memory.**
#[test]
fn the_market_in_memory_answers_as_the_index() {
    let (chain, pools) = world();
    let (index, _store) = index_of(&chain);
    let memory = memory_of(&chain, &pools);
    // Both hold every pool, at the same slot, with the same clock.
    assert_eq!(index.census().pools.len(), pools.len());
    assert_eq!((index.head(), memory.head()), (SLOT, SLOT));
    assert_eq!(index.clock(), memory.clock());
    let asks = asks();
    let mut served = 0;
    for with_memo in [false, true] {
        let (on_index, in_memory) = (RouteCache::new(256), RouteCache::new(256));
        let (mut a, mut b) = (Scratch::new(), Scratch::new());
        for (n, ask) in asks.iter().enumerate() {
            let (memo_a, memo_b) = if with_memo {
                (Some(&on_index), Some(&in_memory))
            } else {
                (None, None)
            };
            let x = quote(&*index, &Builds, ask, memo_a, &mut a);
            let y = quote(&memory, &Builds, ask, memo_b, &mut b);
            served += usize::from(x.is_ok());
            let (x, y) = (unnumbered(x), unnumbered(y));
            assert_eq!(x, y, "ask {n} ({ask:?}), memo {with_memo}");
        }
        if with_memo {
            let (x, y) = (on_index.report(SLOT), in_memory.report(SLOT));
            assert_eq!(x, y);
            assert!(x.hits > ASKS as u64 / 10, "{x:?}");
        }
    }
    println!("{served} of {} answers served", 2 * ASKS);
    assert!(served > ASKS / 2, "{served}");
}
