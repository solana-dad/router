//! **The same pools and the same asks give the same answers, byte for
//! byte**, whatever the thread, the hash seed or the time: ten thousand
//! asks, each answered on two threads, each thread with a market of its
//! own made of the same pools (its maps of other seeds), a memo of its
//! own and buffers of its own. Exact in and exact out, one step to four,
//! cycles, splits, venues left out, keys reserved; pools that tie, pools
//! that stop, a walking pool and a curve. The memo answers many of them.

#![forbid(unsafe_code)]

use std::sync::Arc;
use std::thread;

use dad_search::cache::RouteCache;
use dad_search::guard::Limits;
use dad_search::market::memory::MemoryMarket;
use dad_search::market::{Market, Status, VenueIx};
use dad_search::route::{quote, Answer, Ask, Buildable, NoAnswer, Route, Scratch, Shape, VenueSet};
use dad_testkit::accounts::{address, Chain};
use dad_testkit::curve::{CurveSpec, CurveState};
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::walk::WalkSpec;
use dad_testkit::{CLOCK, KIT_CURVE, KIT_VAULTS, KIT_WALK};
use dad_token::address::WRAPPED_SOL_MINT;
use dad_venue::{Address, Candidate, Mode, Registry, Venue};

/// The asks answered on each thread.
const ASKS: usize = 10_000;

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

fn mint(n: usize) -> Address {
    address(&format!("determinism mint {n:02}"))
}

/// The hubs: wrapped SOL and two more core ones, two others.
fn hubs() -> [Address; 5] {
    [
        WRAPPED_SOL_MINT,
        address("determinism hub u"),
        address("determinism hub t"),
        address("determinism hub j"),
        address("determinism hub m"),
    ]
}

/// The mints asks are drawn from: the hubs and twelve coins.
fn mints() -> Vec<Address> {
    hubs().into_iter().chain((0..12).map(mint)).collect()
}

/// **The made-up chain**: pools of vaults between the mints, some twins
/// of others (the same reserves and fee: they tie), some stopped; two
/// walking pools; a curve. The pools a market opens, in one order.
fn world() -> (Chain, Vec<Candidate>, Vec<Address>) {
    let mut draw = Draw(0x2545_F491_4F6C_DD1D);
    let mints = mints();
    let mut chain = Chain::new();
    let mut opened = Vec::new();
    let mut stopped = Vec::new();
    for n in 0..48 {
        let a = draw.below(mints.len());
        let b = (a + 1 + draw.below(mints.len() - 1)) % mints.len();
        let scale = 10u64.pow(9 + draw.below(4) as u32);
        let held = [
            scale * (1 + draw.below(9) as u64),
            scale * (1 + draw.below(9) as u64),
        ];
        let fee = [1, 4, 25, 30, 100][draw.below(5)];
        for twin in 0..1 + usize::from(n % 5 == 0) {
            let key = address(&format!("determinism pool {n:02} {twin}"));
            let spec = VaultsSpec::new(key, mints[a], mints[b], held)
                .fee(fee)
                .stopped(n % 11 == 3);
            spec.put(&mut chain);
            opened.push(spec.candidate());
            if n % 11 == 3 {
                stopped.push(key);
            }
        }
    }
    for n in 0..2 {
        let key = address(&format!("determinism walk {n}"));
        let spec = WalkSpec::new(key, mints[5 + n], mints[1]);
        spec.put(&mut chain);
        opened.push(spec.candidate());
    }
    let curve = CurveSpec {
        coin: mint(11),
        state: CurveState::LAUNCH,
    };
    curve.put(&mut chain);
    opened.push(curve.candidate());
    (chain, opened, stopped)
}

/// A market of its own, of the same pools: its maps are of seeds of
/// their own.
fn market(chain: &Chain, opened: &[Candidate]) -> MemoryMarket {
    let registry = Registry::new([
        &KIT_CURVE as &'static dyn Venue,
        &KIT_VAULTS as &'static dyn Venue,
        &KIT_WALK as &'static dyn Venue,
    ])
    .unwrap();
    let mut market = MemoryMarket::new(&registry, Arc::new(chain.clone()));
    market.set_clock(Some(CLOCK));
    market.set_head(1_000);
    for at in opened {
        market.open(*at).unwrap();
    }
    market.set_hubs(&hubs());
    market
}

/// **The asks**: drawn from the mints, a cycle one in twenty.
fn asks() -> Vec<Ask> {
    let mut draw = Draw(0x9E37_79B9_7F4A_7C15);
    let mints = mints();
    // A few questions asked again and again, as a busy router is: the
    // memo answers them.
    let mut asks: Vec<Ask> = Vec::with_capacity(ASKS);
    for _ in 0..ASKS {
        if asks.len() > 16 && draw.odds(40) {
            let again = asks[draw.below(asks.len().min(64))];
            asks.push(again);
            continue;
        }
        let input = mints[draw.below(mints.len())];
        let output = if draw.odds(5) {
            input
        } else {
            mints[draw.below(mints.len())]
        };
        let amount = 10u64.pow(3 + draw.below(10) as u32) * (1 + draw.below(9) as u64);
        let mode = if draw.odds(25) {
            Mode::ExactOut
        } else {
            Mode::ExactIn
        };
        let venues = match draw.below(6) {
            0 => VenueSet::ALL.without(VenueIx(1)),
            1 => VenueSet::NONE.with(VenueIx(1)),
            _ => VenueSet::ALL,
        };
        let limits = if draw.odds(10) {
            Limits {
                fee_bps: 10_000,
                impact_bps: 10_000,
                ..Limits::DEFAULT
            }
        } else {
            Limits::DEFAULT
        };
        asks.push(Ask {
            input,
            output,
            amount,
            mode,
            slippage_bps: 50,
            max_steps: 1 + draw.below(4) as u8,
            venues,
            split: draw.odds(20),
            deposit: None,
            reserve_keys: draw.below(3) as u8,
            limits,
            work: [64, 1_024][draw.below(2)],
            until: None,
            sample_deep: draw.odds(2),
        });
    }
    asks
}

/// **The answers of one thread**: its market, its memo, its buffers, the
/// asks in their order, the head one slot further every hundred, a
/// stopped pool trading again half way. Each answer as its text.
fn answers(chain: &Chain, opened: &[Candidate], stopped: &[Address], asks: &[Ask]) -> Vec<String> {
    let mut market = market(chain, opened);
    let memo = RouteCache::new(1_024);
    let mut scratch = Scratch::new();
    let mut out = Vec::with_capacity(asks.len());
    for (n, ask) in asks.iter().enumerate() {
        if n % 100 == 99 {
            market.set_head(1_000 + n as u64 / 100);
        }
        if n == asks.len() / 2 {
            if let Some(pool) = stopped.first().and_then(|key| market.pool_id(key)) {
                market.set_status(pool, Status::Trades);
            }
        }
        let answer = quote(&market, &Builds, ask, Some(&memo), &mut scratch);
        out.push(format!("{answer:?}"));
    }
    let report = memo.report(market.head());
    out.push(format!("{report:?}"));
    out
}

/// **Ten thousand asks twice, on two threads: the same bytes.**
/// An answer but what it cost and the routes declined before the one
/// served: a search offers those of all it priced, a hit those of what it
/// kept.
fn served(answer: &Result<Answer, NoAnswer>) -> String {
    match answer {
        Ok(answer) => {
            let mut answer = answer.clone();
            answer.spent = Default::default();
            answer.declined = Default::default();
            format!("{:?}", Ok::<Answer, NoAnswer>(answer))
        }
        Err(no) => format!("{:?}", Err::<Answer, NoAnswer>(no.clone())),
    }
}

/// **A hit answers what a search of the same state answers**: the same
/// asks on one market and one memo, the head moving and a pool starting
/// to trade as above, and every ask the memo answered (served, or
/// `no_cycle`) asked again of a search with no memo on the same state:
/// the same answer, but for what each cost and the routes declined
/// before the one served.
#[test]
fn a_hit_answers_as_a_search_of_the_same_state() {
    let (chain, opened, stopped) = world();
    let asks = asks();
    let mut market = market(&chain, &opened);
    let memo = RouteCache::new(1_024);
    let mut scratch = Scratch::new();
    let (mut hits, mut differ) = (0, Vec::new());
    for (n, ask) in asks.iter().enumerate() {
        if n % 100 == 99 {
            market.set_head(1_000 + n as u64 / 100);
        }
        if n == asks.len() / 2 {
            if let Some(pool) = stopped.first().and_then(|key| market.pool_id(key)) {
                market.set_status(pool, Status::Trades);
            }
        }
        let before = memo.report(0).hits;
        let answer = quote(&market, &Builds, ask, Some(&memo), &mut scratch);
        if memo.report(0).hits == before {
            continue;
        }
        hits += 1;
        let searched = quote(&market, &Builds, ask, None, &mut scratch);
        if served(&answer) != served(&searched) {
            differ.push(n);
        }
    }
    assert!(
        differ.is_empty(),
        "{} of {hits} hits differ, asks {:?}",
        differ.len(),
        &differ[..differ.len().min(16)]
    );
    assert!(hits > 1_000, "{hits}");
}

#[test]
fn ten_thousand_asks_on_two_threads_answer_the_same_bytes() {
    let (chain, opened, stopped) = world();
    let asks = asks();
    let (one, two) = thread::scope(|scope| {
        let one = scope.spawn(|| answers(&chain, &opened, &stopped, &asks));
        let two = scope.spawn(|| answers(&chain, &opened, &stopped, &asks));
        (one.join().unwrap(), two.join().unwrap())
    });
    assert_eq!(one.len(), ASKS + 1);
    if let Some(at) = (0..one.len()).find(|&at| one[at] != two[at]) {
        panic!(
            "ask {at} differs: {:?}\none: {}\ntwo: {}",
            asks.get(at),
            one[at],
            two[at]
        );
    }
    // What the asks met: routes served, from the memo too, and answers
    // that are no route.
    let served = one.iter().filter(|a| a.starts_with("Ok(")).count();
    let from_memo = one.iter().filter(|a| a.contains("memo: true")).count();
    let declined = one.iter().filter(|a| a.starts_with("Err(")).count();
    println!("{served} served ({from_memo} from the memo), {declined} not");
    assert!(served > ASKS / 4, "{served}");
    assert!(from_memo > ASKS / 10, "{from_memo}");
    assert!(declined > ASKS / 20, "{declined}");
    let bytes: usize = one.iter().map(String::len).sum();
    assert!(bytes > ASKS * 100, "{bytes}");
}
