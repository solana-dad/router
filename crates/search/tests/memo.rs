//! **The route memo, held to its rules**: what a hit serves is what it
//! priced on the state of its moment; an entry holds while the epochs of
//! its ends and of its middles that are not hubs hold, for eight slots;
//! a larger amount is served from it only within its yield; the memo
//! forgets its least fresh entry to keep a new one and says so; two
//! engines share nothing; with no clock there is no quote, memo or not.
//! Made-up pools of the kit's vaults' venue, on a market held in memory.

#![forbid(unsafe_code)]

use std::sync::Arc;

use dad_search::cache::{Question, RouteCache, ENTRY_BYTES};
use dad_search::guard::Limits;
use dad_search::market::memory::{MemoryMarket, MemoryPin};
use dad_search::market::{Edges, Looked, Market, MintId, MintInfo, PoolId, TOP};
use dad_search::route::{quote, Answer, Ask, Buildable, NoAnswer, Route, Scratch, Shape, VenueSet};
use dad_testkit::accounts::{address, Chain};
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::{CLOCK, KIT_VAULTS};
use dad_venue::{Address, Mode, Registry, Venue};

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

fn mint(name: &str) -> Address {
    address(&format!("memo mint {name}"))
}

/// The hubs: three core ones.
fn hubs() -> [Address; 3] {
    [mint("hub one"), mint("hub two"), mint("hub three")]
}

/// **Made-up pools of vaults on a made-up chain**, and the market of
/// them: its clock the kit's, its head 100, the hubs of [`hubs`].
#[derive(Clone, Default)]
struct World {
    chain: Chain,
    pools: Vec<VaultsSpec>,
}

impl World {
    /// A pool of `a` against `b` holding `held`, at 30 bps: its address.
    fn pool(&mut self, a: Address, b: Address, held: [u64; 2]) -> Address {
        self.pool_fee(a, b, held, 30)
    }

    /// A pool of `a` against `b` holding `held`, at `fee` bps.
    fn pool_fee(&mut self, a: Address, b: Address, held: [u64; 2], fee: u16) -> Address {
        let key = address(&format!("memo pool {}", self.pools.len()));
        let spec = VaultsSpec::new(key, a, b, held).fee(fee);
        spec.put(&mut self.chain);
        self.pools.push(spec);
        key
    }

    /// The pool at `key` holding `held` from now on.
    fn hold(&mut self, key: Address, held: [u64; 2]) {
        let spec = self.pools.iter_mut().find(|s| s.key == key).unwrap();
        spec.reserves = held;
        spec.put(&mut self.chain);
    }

    /// The pool at `key` at a fee of `fee` bps from now on.
    fn set_fee(&mut self, key: Address, fee: u16) {
        let spec = self.pools.iter_mut().find(|s| s.key == key).unwrap();
        spec.state.fee_bps = fee;
        spec.put(&mut self.chain);
    }

    fn market(&self) -> MemoryMarket {
        let registry = Registry::new([&KIT_VAULTS as &'static dyn Venue]).unwrap();
        let mut market = MemoryMarket::new(&registry, Arc::new(self.chain.clone()));
        market.set_clock(Some(CLOCK));
        market.set_head(100);
        for spec in &self.pools {
            market.open(spec.candidate()).unwrap();
        }
        market.set_hubs(&hubs());
        market
    }

    /// The market of the world as it is now, for the same pools: their
    /// statuses unchanged, no epoch moves.
    fn now(&self, market: &mut MemoryMarket) {
        market.set_accounts(Arc::new(self.chain.clone()));
    }

    /// Opens a pool made since the market was.
    fn open(&self, market: &mut MemoryMarket, key: Address) {
        let spec = self.pools.iter().find(|s| s.key == key).unwrap();
        market.set_accounts(Arc::new(self.chain.clone()));
        market.open(spec.candidate()).unwrap();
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

#[expect(clippy::result_large_err, reason = "the search's own answer")]
fn asked(m: &MemoryMarket, ask: &Ask, memo: Option<&RouteCache>) -> Result<Answer, NoAnswer> {
    quote(m, &Builds, ask, memo, &mut Scratch::new())
}

/// The pools of an answer's first route.
fn pools(answer: &Answer) -> Vec<Address> {
    answer.routes[0].steps.iter().map(|s| s.pool).collect()
}

/// An answer with what it cost let go: what a hit and a search of the
/// same state answer alike.
fn served(answer: &Answer) -> Answer {
    let mut answer = answer.clone();
    answer.spent = Default::default();
    answer.declined = Default::default();
    answer
}

const E9: u64 = 1_000_000_000;

/// Two coins with no pool between them, one middle that joins them.
fn two_steps() -> (World, [Address; 2], [Address; 2]) {
    let (a, m, b) = (mint("a"), mint("m"), mint("b"));
    let mut world = World::default();
    let first = world.pool(a, m, [1_000 * E9, 1_000 * E9]);
    let second = world.pool(m, b, [1_000 * E9, 1_000 * E9]);
    (world, [a, b], [first, second])
}

/// **A hit prices what the memo kept on the state of its moment**, and
/// answers as a search of that state does: the second ask of a question is
/// a hit, costs fewer quotes, and after the pools' reserves move pays what
/// they pay now, never what they paid.
#[test]
fn a_hit_prices_the_routes_kept_on_the_state_of_its_moment() {
    let (mut world, [a, b], [_, second]) = two_steps();
    // Twenty middles more, each of a route that pays less: a search
    // prices each, a hit the eight best.
    for n in 0..20 {
        let middle = mint(&format!("worse middle {n}"));
        world.pool(a, middle, [1_000 * E9, 900 * E9]);
        world.pool(middle, b, [1_000 * E9, 1_000 * E9]);
    }
    let mut market = world.market();
    let memo = RouteCache::new(64);
    let ask = ask(a, b, E9, 3);
    let searched = asked(&market, &ask, Some(&memo)).unwrap();
    assert!(!searched.spent.memo);
    let hit = asked(&market, &ask, Some(&memo)).unwrap();
    assert!(hit.spent.memo, "{hit:?}");
    assert_eq!(served(&hit), served(&searched));
    assert!(
        hit.spent.quotes < searched.spent.quotes,
        "{} {}",
        hit.spent.quotes,
        searched.spent.quotes
    );
    // The reserves move; no status changes and no epoch moves.
    world.hold(second, [1_000 * E9, 800 * E9]);
    world.now(&mut market);
    let hit = asked(&market, &ask, Some(&memo)).unwrap();
    assert!(hit.spent.memo);
    let fresh = asked(&market, &ask, None).unwrap();
    assert_eq!(served(&hit), served(&fresh));
    assert!(hit.amount_out < searched.amount_out);
    let report = memo.report(market.head());
    assert_eq!((report.hits, report.misses, report.entries), (2, 1, 1));
    // Exact out, the same.
    let out = Ask {
        mode: Mode::ExactOut,
        amount: E9 / 2,
        ..ask
    };
    let searched = asked(&market, &out, Some(&memo)).unwrap();
    let hit = asked(&market, &out, Some(&memo)).unwrap();
    assert!(!searched.spent.memo && hit.spent.memo);
    assert_eq!(served(&hit), served(&searched));
}

/// **Every route kept is held to the pools of its legs between two hubs**,
/// whatever leg was priced before it: two routes kept that share two such
/// legs and end on two pools; the one that paid less pays more since, and
/// a hit serves it, as a search does.
#[test]
fn a_hit_holds_every_route_kept_to_its_legs_between_hubs() {
    let [one, two, three] = hubs();
    let b = mint("b");
    let mut world = World::default();
    let first = world.pool(one, two, [1_000 * E9, 1_000 * E9]);
    let second = world.pool(two, three, [1_000 * E9, 1_000 * E9]);
    let best = world.pool(three, b, [1_000 * E9, 1_000 * E9]);
    let next = world.pool(three, b, [1_000 * E9, 990 * E9]);
    let mut market = world.market();
    let memo = RouteCache::new(64);
    let ask = ask(one, b, E9, 3);
    let searched = asked(&market, &ask, Some(&memo)).unwrap();
    assert_eq!(pools(&searched), [first, second, best]);
    // The reserves move; no status changes and no epoch moves.
    world.hold(best, [1_000 * E9, 900 * E9]);
    world.now(&mut market);
    let hit = asked(&market, &ask, Some(&memo)).unwrap();
    assert!(hit.spent.memo);
    assert_eq!(pools(&hit), [first, second, next]);
    let fresh = asked(&market, &ask, None).unwrap();
    assert_eq!(served(&hit), served(&fresh));
}

/// **An entry does not outlive its epochs.** A route kept through one
/// middle, and a better one through a middle that came since: the ends'
/// epochs moved, and the ask is searched and served the better route. A
/// route of three steps through a middle that is not a hub, and a better
/// pool of that middle since: its epoch moved, and the ask is searched.
#[test]
fn an_entry_does_not_outlive_its_epochs() {
    let (mut world, [a, b], [first, second]) = two_steps();
    let mut market = world.market();
    let memo = RouteCache::new(64);
    let ask = ask(a, b, E9, 3);
    let kept = asked(&market, &ask, Some(&memo)).unwrap();
    assert_eq!(pools(&kept), [first, second]);
    // A better middle: a pool of each end.
    let n = mint("n");
    let third = world.pool(a, n, [100 * E9, 200 * E9]);
    let fourth = world.pool(n, b, [100 * E9, 100 * E9]);
    world.open(&mut market, third);
    world.open(&mut market, fourth);
    let better = asked(&market, &ask, Some(&memo)).unwrap();
    assert!(!better.spent.memo, "an entry outlived its ends' epochs");
    assert_eq!(pools(&better), [third, fourth]);

    // Three steps: a neighbour of the input, then a core hub.
    let [one, two, _] = hubs();
    let (c, d, m) = (mint("c"), mint("d"), mint("c's neighbour"));
    let mut world = World::default();
    let to_m = world.pool(c, m, [100 * E9, 100 * E9]);
    let m_one = world.pool(m, one, [100 * E9, 100 * E9]);
    let one_d = world.pool(one, d, [100 * E9, 100 * E9]);
    let _two_d = world.pool(two, d, [100 * E9, 100 * E9]);
    let mut market = world.market();
    let memo = RouteCache::new(64);
    let ask = Ask {
        input: c,
        output: d,
        ..ask
    };
    let kept = asked(&market, &ask, Some(&memo)).unwrap();
    assert_eq!(pools(&kept), [to_m, m_one, one_d]);
    assert!(asked(&market, &ask, Some(&memo)).unwrap().spent.memo);
    // A pool of the middle and the other core hub, paying more: neither
    // end's epoch moves, the middle's does.
    let (c_epoch, d_epoch) = (market.epoch(id(&market, c)), market.epoch(id(&market, d)));
    let m_two = world.pool(m, two, [100 * E9, 150 * E9]);
    world.open(&mut market, m_two);
    assert_eq!(market.epoch(id(&market, c)), c_epoch);
    assert_eq!(market.epoch(id(&market, d)), d_epoch);
    let better = asked(&market, &ask, Some(&memo)).unwrap();
    assert!(!better.spent.memo, "an entry outlived its middle's epoch");
    assert_eq!(pools(&better), pools(&asked(&market, &ask, None).unwrap()));
    assert_eq!(pools(&better)[1], m_two);
}

fn id(market: &MemoryMarket, key: Address) -> dad_search::market::MintId {
    market.mint(&key).unwrap()
}

/// **A search the work cut is not kept**: it saw only some of the routes
/// a search that is not cut sees, and the next ask with more work is
/// searched.
#[test]
fn a_search_cut_short_is_not_kept() {
    let (mut world, [a, b], _) = two_steps();
    for n in 0..20 {
        let middle = mint(&format!("cut middle {n}"));
        world.pool(a, middle, [1_000 * E9, 900 * E9]);
        world.pool(middle, b, [1_000 * E9, 1_000 * E9]);
    }
    let market = world.market();
    let memo = RouteCache::new(64);
    let short = Ask {
        work: 4,
        ..ask(a, b, E9, 3)
    };
    let cut = asked(&market, &short, Some(&memo)).unwrap();
    assert!(cut.spent.cut.is_some(), "{cut:?}");
    assert!(!memo.holds(&Question::of(&short)));
    let whole = Ask {
        work: 1_024,
        ..short
    };
    assert!(!asked(&market, &whole, Some(&memo)).unwrap().spent.memo);
    assert!(asked(&market, &whole, Some(&memo)).unwrap().spent.memo);
}

/// **An entry holds for eight slots**: at its head and eight past it a
/// hit, at nine a search. The head, never a clock of the wall.
#[test]
fn an_entry_holds_for_eight_slots() {
    let (world, [a, b], _) = two_steps();
    let mut market = world.market();
    let memo = RouteCache::new(64);
    let ask = ask(a, b, E9, 3);
    assert!(!asked(&market, &ask, Some(&memo)).unwrap().spent.memo);
    market.set_head(108);
    assert!(asked(&market, &ask, Some(&memo)).unwrap().spent.memo);
    market.set_head(109);
    let searched = asked(&market, &ask, Some(&memo)).unwrap();
    assert!(!searched.spent.memo);
    // Searched again at 109, it is kept from there.
    market.set_head(117);
    assert!(asked(&market, &ask, Some(&memo)).unwrap().spent.memo);
}

/// **No clock, no quote.** An ask the memo holds an entry for
/// is answered, with no clock held, that the clock's account is read:
/// no default clock prices it.
#[test]
fn with_no_clock_nothing_is_quoted_memo_or_not() {
    let (world, [a, b], _) = two_steps();
    let mut market = world.market();
    let memo = RouteCache::new(64);
    let ask = ask(a, b, E9, 3);
    let kept = asked(&market, &ask, Some(&memo)).unwrap();
    // The trade's impact is in whole basis points.
    let bps: Option<u16> = kept.measured.impact.map(|impact| impact.bps);
    assert!(bps.is_some());
    market.set_clock(None);
    for memo in [Some(&memo), None] {
        match asked(&market, &ask, memo) {
            Err(NoAnswer::Fetching(fetching)) => {
                assert_eq!(&fetching.accounts[..], &[dad_token::address::CLOCK_SYSVAR]);
                assert!(!fetching.discovering);
            }
            other => panic!("{other:?}"),
        }
    }
    assert!(memo.holds(&Question::of(&ask)));
}

/// **A larger amount is served from the memo only within its yield.** At
/// an amount a little larger than the entry's, in its band, on deep pools
/// the yield per unit holds and the hit serves; on pools thin enough that
/// the larger amount loses more than ten basis points a unit, the ask is
/// searched.
#[test]
fn a_larger_amount_is_served_from_the_memo_only_within_its_yield() {
    let (world, [a, b], _) = two_steps();
    let market = world.market();
    let memo = RouteCache::new(64);
    // The band of 2³⁰ to 2^30.125 atoms: 1.08 times the first is in it.
    let small = ask(a, b, (1 << 30) + 1, 3);
    let larger = Ask {
        amount: small.amount / 100 * 108,
        ..small
    };
    assert_eq!(Question::of(&small), Question::of(&larger));
    assert!(!asked(&market, &small, Some(&memo)).unwrap().spent.memo);
    let hit = asked(&market, &larger, Some(&memo)).unwrap();
    assert!(hit.spent.memo, "deep pools: within the yield");
    // The hit for more priced the entry's first route again at the
    // entry's own amount: its two quotes are counted.
    let again = asked(&market, &small, Some(&memo)).unwrap();
    assert!(again.spent.memo);
    assert_eq!(hit.spent.quotes, again.spent.quotes + 2);

    // Thin pools: 1 SOL of 30 moves the price.
    let (c, m, d) = (mint("thin c"), mint("thin m"), mint("thin d"));
    let mut world = World::default();
    world.pool(c, m, [30 * E9, 30 * E9]);
    world.pool(m, d, [30 * E9, 30 * E9]);
    let market = world.market();
    let memo = RouteCache::new(64);
    let small = Ask {
        input: c,
        output: d,
        ..small
    };
    let larger = Ask {
        amount: small.amount / 100 * 108,
        ..small
    };
    assert!(!asked(&market, &small, Some(&memo)).unwrap().spent.memo);
    let searched = asked(&market, &larger, Some(&memo)).unwrap();
    assert!(!searched.spent.memo, "thin pools: past the yield");
    assert_eq!(memo.report(100).searched_after_hit, 1);
    assert_eq!(
        served(&searched),
        served(&asked(&market, &larger, None).unwrap())
    );
    // Kept again at the larger amount: an ask under it is the memo's,
    // however thin the pools.
    let under = Ask {
        amount: larger.amount - 1,
        ..larger
    };
    assert!(asked(&market, &under, Some(&memo)).unwrap().spent.memo);

    // Exact out, the same: what is quoted in per unit, against the
    // entry's first route at its own amount.
    let memo = RouteCache::new(64);
    let small = Ask {
        mode: Mode::ExactOut,
        ..small
    };
    let larger = Ask {
        amount: small.amount / 100 * 108,
        ..small
    };
    assert!(!asked(&market, &small, Some(&memo)).unwrap().spent.memo);
    let searched = asked(&market, &larger, Some(&memo)).unwrap();
    assert!(
        !searched.spent.memo,
        "thin pools, exact out: past the yield"
    );
    assert_eq!(
        served(&searched),
        served(&asked(&market, &larger, None).unwrap())
    );
    let (world, [a, b], _) = two_steps();
    let market = world.market();
    let memo = RouteCache::new(64);
    let small = Ask {
        input: a,
        output: b,
        ..small
    };
    let larger = Ask {
        amount: small.amount / 100 * 108,
        ..small
    };
    assert!(!asked(&market, &small, Some(&memo)).unwrap().spent.memo);
    let hit = asked(&market, &larger, Some(&memo)).unwrap();
    assert!(hit.spent.memo, "deep pools, exact out: within the yield");
}

/// **A market that gave a number to another pool or mint**: the market
/// in memory, but the number `given` answers the pool numbered `to`, as
/// an index that let a pool go and numbered a new one with its number
/// would, and the mint at `mint.0` is numbered `mint.1`; no epoch moved.
struct Renumbered<'m> {
    inner: &'m MemoryMarket,
    given: PoolId,
    to: PoolId,
    mint: Option<(Address, MintId)>,
}

impl Market for Renumbered<'_> {
    type Pin<'p>
        = MemoryPin<'p>
    where
        Self: 'p;

    fn mint(&self, key: &Address) -> Option<MintId> {
        match self.mint {
            Some((renumbered, now)) if renumbered == *key => Some(now),
            _ => self.inner.mint(key),
        }
    }

    fn mint_info(&self, mint: MintId) -> MintInfo {
        self.inner.mint_info(mint)
    }

    fn edges(&self, mint: MintId, out: &mut Edges) -> usize {
        self.inner.edges(mint, out)
    }

    fn pair(&self, a: MintId, b: MintId, out: &mut Edges) -> usize {
        self.inner.pair(a, b, out)
    }

    fn top(&self, a: MintId, b: MintId, input: MintId, band: u8, out: &mut [PoolId; TOP]) -> usize {
        self.inner.top(a, b, input, band, out)
    }

    fn near(&self, mint: MintId, out: &mut [MintId]) -> usize {
        self.inner.near(mint, out)
    }

    fn depth(&self, pool: PoolId, mint: MintId) -> u64 {
        self.inner.depth(pool, mint)
    }

    fn degree(&self, mint: MintId) -> usize {
        self.inner.degree(mint)
    }

    fn hubs(&self) -> &[MintId] {
        self.inner.hubs()
    }

    fn pool(&self, at: PoolId) -> Option<MemoryPin<'_>> {
        self.inner.pool(if at == self.given { self.to } else { at })
    }

    fn looked(&self, mint: &Address) -> Looked {
        self.inner.looked(mint)
    }

    fn stopped(&self, a: MintId, b: MintId) -> Option<MemoryPin<'_>> {
        self.inner.stopped(a, b)
    }

    fn migrating(&self, mint: MintId) -> bool {
        self.inner.migrating(mint)
    }

    fn epoch(&self, mint: MintId) -> u32 {
        self.inner.epoch(mint)
    }

    fn clock(&self) -> Option<dad_venue::Clock> {
        self.inner.clock()
    }

    fn head(&self) -> u64 {
        self.inner.head()
    }

    fn used(&self, pool: PoolId) {
        self.inner.used(pool);
    }

    fn read_begin(&self) -> u64 {
        self.inner.read_begin()
    }

    fn read_done(&self, begun: u64) {
        self.inner.read_done(begun);
    }
}

/// **A pool kept is the pool of its address, not of its number**: a route
/// kept through the second pool of two steps; the market then gives the
/// second pool's number to another pool of the same two mints, and moves
/// no epoch. The ask is not answered from the memo.
#[test]
fn a_number_the_market_gave_another_pool_is_not_the_pool_kept() {
    let (mut world, [a, b], [_, second]) = two_steps();
    let m = mint("m");
    let other = world.pool(m, b, [1_000 * E9, 900 * E9]);
    let market = world.market();
    let memo = RouteCache::new(64);
    let ask = ask(a, b, E9, 3);
    assert_eq!(
        pools(&asked(&market, &ask, Some(&memo)).unwrap())[1],
        second
    );
    let renumbered = Renumbered {
        inner: &market,
        given: market.pool_id(&second).unwrap(),
        to: market.pool_id(&other).unwrap(),
        mint: None,
    };
    let after = quote(&renumbered, &Builds, &ask, Some(&memo), &mut Scratch::new());
    assert!(after.is_ok_and(|answer| !answer.spent.memo));
    assert_eq!(memo.report(100).hits, 0);
}

/// **A kept step that pays a mint other than the one kept is not the pool
/// kept**, whatever its life says: the market gives the second pool's
/// number to a pool of the middle and a third coin, and moves no epoch.
/// Were the two lives alike (one in 2⁶⁴), the step would pay the third
/// coin: the entry does not hold, and the ask is not answered from the
/// memo, a miss.
#[test]
fn a_kept_step_that_pays_another_mint_is_not_the_pool_kept() {
    let (mut world, [a, b], [_, second]) = two_steps();
    let third = world.pool(mint("m"), mint("third"), [1_000 * E9, 1_000 * E9]);
    let market = world.market();
    let memo = RouteCache::new(64);
    let ask = ask(a, b, E9, 3);
    assert_eq!(
        pools(&asked(&market, &ask, Some(&memo)).unwrap())[1],
        second
    );
    let renumbered = Renumbered {
        inner: &market,
        given: market.pool_id(&second).unwrap(),
        to: market.pool_id(&third).unwrap(),
        mint: None,
    };
    let _ = quote(&renumbered, &Builds, &ask, Some(&memo), &mut Scratch::new());
    let report = memo.report(100);
    assert_eq!(
        (report.hits, report.searched_after_hit, report.misses),
        (0, 0, 2)
    );
}

/// **An entry is of the numbers its two mints had**: a route kept from a
/// coin; the market then numbers the coin as it numbered the middle (a
/// number given to another mint), and moves no epoch. The ask is not
/// answered from the memo: no hit, no entry recalled.
#[test]
fn a_mint_numbered_again_is_not_the_mint_kept() {
    let (world, [a, b], _) = two_steps();
    let market = world.market();
    let memo = RouteCache::new(64);
    let ask = ask(a, b, E9, 3);
    asked(&market, &ask, Some(&memo)).unwrap();
    let renumbered = Renumbered {
        inner: &market,
        given: PoolId(u32::MAX),
        to: PoolId(u32::MAX),
        mint: Some((a, market.mint(&mint("m")).unwrap())),
    };
    let _ = quote(&renumbered, &Builds, &ask, Some(&memo), &mut Scratch::new());
    let report = memo.report(100);
    assert_eq!((report.hits, report.searched_after_hit), (0, 0));
}

/// **Two asks that differ in any field of their question never share an
/// entry**: an ask kept, then the same ask but for one field is not
/// answered from it (no hit, and no entry recalled), each field in turn;
/// exact out the slippage too, and exact in not. An ask that leaves a
/// venue out is never served a pool of it from what an ask that allowed
/// it kept: with the market's one venue left out there is no route, memo
/// or not.
#[test]
fn asks_that_differ_in_any_field_of_their_question_never_share_an_entry() {
    let (world, [a, b], _) = two_steps();
    let market = world.market();
    let base = ask(a, b, E9, 3);
    let out = Ask {
        mode: Mode::ExactOut,
        slippage_bps: 0,
        ..base
    };
    let limits = |limits: Limits| Ask { limits, ..base };
    let pairs = [
        (base, Ask { input: b, ..base }),
        (base, Ask { output: a, ..base }),
        (base, out),
        (
            base,
            Ask {
                amount: 2 * E9,
                ..base
            },
        ),
        (
            base,
            Ask {
                venues: VenueSet::NONE,
                ..base
            },
        ),
        (
            base,
            Ask {
                max_steps: 2,
                ..base
            },
        ),
        (
            base,
            Ask {
                reserve_keys: 1,
                ..base
            },
        ),
        (
            base,
            Ask {
                split: true,
                ..base
            },
        ),
        (
            base,
            limits(Limits {
                fee_bps: 2_000,
                ..Limits::DEFAULT
            }),
        ),
        (
            base,
            limits(Limits {
                impact_bps: 100,
                ..Limits::DEFAULT
            }),
        ),
        (
            base,
            limits(Limits {
                unknown_impact: true,
                ..Limits::DEFAULT
            }),
        ),
        (
            out,
            Ask {
                slippage_bps: 300,
                ..out
            },
        ),
    ];
    for (kept, other) in pairs {
        let memo = RouteCache::new(64);
        let _ = asked(&market, &kept, Some(&memo));
        let _ = asked(&market, &other, Some(&memo));
        let report = memo.report(100);
        assert_eq!(
            (report.hits, report.searched_after_hit),
            (0, 0),
            "{other:?}"
        );
        let _ = asked(&market, &kept, Some(&memo));
        assert_eq!(memo.report(100).hits, 1, "{other:?}");
    }
    // Exact in, the slippage sets only the threshold: the same entry.
    let memo = RouteCache::new(64);
    asked(&market, &base, Some(&memo)).unwrap();
    let wider = Ask {
        slippage_bps: 300,
        ..base
    };
    assert!(asked(&market, &wider, Some(&memo)).unwrap().spent.memo);
    let memo = RouteCache::new(64);
    asked(&market, &base, Some(&memo)).unwrap();
    let none = Ask {
        venues: VenueSet::NONE,
        ..base
    };
    let after = asked(&market, &none, Some(&memo));
    assert!(after.is_err(), "{after:?}");
    assert_eq!(after, asked(&market, &none, None));
}

/// **A route through a pool the market let go is never served from the
/// memo**: the ask is searched on what the market holds.
#[test]
fn a_route_through_a_pool_let_go_is_searched() {
    let (world, [a, b], [_, second]) = two_steps();
    let mut market = world.market();
    let memo = RouteCache::new(64);
    let ask = ask(a, b, E9, 3);
    asked(&market, &ask, Some(&memo)).unwrap();
    assert!(market.remove(&second));
    let after = asked(&market, &ask, Some(&memo));
    assert!(after.is_err(), "{after:?}");
    assert_eq!(after, asked(&market, &ask, None));
    assert_eq!(memo.report(100).hits, 0);
}

/// **A hit holds a kept leg between two hubs to the outlier checks**, as
/// a search does: a coin to hub two through hub one, the pair of the two
/// hubs three pools, two twins and one 1 % over them (within the checks:
/// the route through it is served and kept). Its reserves then move to
/// 3 % over the twins, with no status changed and no epoch moved: a
/// search sets it aside and serves a twin, and so does the hit.
#[test]
fn a_hit_holds_a_kept_leg_between_two_hubs_to_the_outlier_checks() {
    let [one, two, _] = hubs();
    let x = mint("outlier x");
    let mut world = World::default();
    world.pool(x, one, [1_000 * E9, 1_000 * E9]);
    world.pool(one, two, [1_000 * E9, 1_000 * E9]);
    world.pool(one, two, [1_000 * E9, 1_000 * E9]);
    let over = world.pool(one, two, [1_000 * E9, 1_010 * E9]);
    let mut market = world.market();
    let memo = RouteCache::new(64);
    let ask = ask(x, two, E9, 3);
    let searched = asked(&market, &ask, Some(&memo)).unwrap();
    assert_eq!(pools(&searched)[1], over);
    world.hold(over, [1_000 * E9, 1_030 * E9]);
    world.now(&mut market);
    let fresh = asked(&market, &ask, None).unwrap();
    assert_ne!(pools(&fresh)[1], over);
    let hit = asked(&market, &ask, Some(&memo)).unwrap();
    assert!(hit.spent.memo);
    assert_eq!(served(&hit), served(&fresh));
}

/// The steps of an answer's first route.
fn steps(answer: &Answer) -> usize {
    answer.routes[0].steps.len()
}

/// A coin X that reaches Y through four steps, X → P → hub one → Q → Y,
/// and on one pool of its own at a fee of 20 %, over the default limit
/// of 10 %, holding `direct` of Y for 1,000 of X: the pool of the pair.
fn four_steps(direct: u64) -> (World, [Address; 2], Address) {
    let [one, _, _] = hubs();
    let (x, y, p, q) = (
        mint("deep x"),
        mint("deep y"),
        mint("deep p"),
        mint("deep q"),
    );
    let mut world = World::default();
    world.pool(x, p, [1_000 * E9, 1_000 * E9]);
    world.pool(p, one, [1_000 * E9, 1_000 * E9]);
    world.pool(one, q, [1_000 * E9, 1_000 * E9]);
    world.pool(q, y, [1_000 * E9, 1_000 * E9]);
    let pair = world.pool_fee(x, y, [1_000 * E9, direct], 2_000);
    (world, [x, y], pair)
}

/// **The limits an ask is held to are a part of its question**: an ask
/// held to the default limits is served four steps, its pair's own pool
/// over the fee limit; the same ask with the fee limit raised is served
/// that pool, as a search of it is, and never what the other was. Exact
/// out, the slippage is a part of the question too; exact in, it is not.
#[test]
fn the_limits_and_exact_out_the_slippage_are_a_part_of_the_question() {
    let (world, [x, y], pair) = four_steps(1_000 * E9);
    let market = world.market();
    let memo = RouteCache::new(64);
    let strict = ask(x, y, E9, 4);
    assert_eq!(steps(&asked(&market, &strict, Some(&memo)).unwrap()), 4);
    let lax = Ask {
        limits: Limits {
            fee_bps: 10_000,
            ..Limits::DEFAULT
        },
        ..strict
    };
    let fresh = asked(&market, &lax, None).unwrap();
    assert_eq!(pools(&fresh), [pair]);
    let after = asked(&market, &lax, Some(&memo)).unwrap();
    assert_eq!(served(&after), served(&fresh));
    assert_ne!(Question::of(&lax), Question::of(&strict));
    let wider = |ask: Ask| Ask {
        slippage_bps: 300,
        ..ask
    };
    assert_eq!(Question::of(&wider(strict)), Question::of(&strict));
    let out = Ask {
        mode: Mode::ExactOut,
        ..strict
    };
    assert_ne!(Question::of(&wider(out)), Question::of(&out));
}

/// **Four steps are never served from the memo**, as a search serves
/// them only where no shorter route passes: an ask served
/// four steps, its pair's own pool over the fee limit and 5 % under them.
/// The pool's fee then falls to 30 bps, with no status changed and no
/// epoch moved: a search serves the pool, and so does the next ask.
#[test]
fn four_steps_are_never_served_from_the_memo() {
    let (mut world, [x, y], pair) = four_steps(950 * E9);
    let mut market = world.market();
    let memo = RouteCache::new(64);
    let ask = ask(x, y, E9, 4);
    assert_eq!(steps(&asked(&market, &ask, Some(&memo)).unwrap()), 4);
    world.set_fee(pair, 30);
    world.now(&mut market);
    let fresh = asked(&market, &ask, None).unwrap();
    assert_eq!(pools(&fresh), [pair]);
    let after = asked(&market, &ask, Some(&memo)).unwrap();
    assert_eq!(served(&after), served(&fresh));
    assert_eq!(memo.report(100).hits, 0);
}

/// **A cycle search the work cut is `work_spent`, and not kept**: a cycle
/// through twelve deep neighbours whose twin pools lose, and one
/// shallower whose two pools part by 5 %, out and back through it paying.
/// At a work of six quotes the search is cut before it: `work_spent`, as
/// any search cut with nothing served, never `no_cycle`, and nothing is
/// kept. The next ask of the question, with its whole work, is searched
/// and served the cycle that pays.
#[test]
fn a_cycle_search_the_work_cut_is_work_spent_and_not_kept() {
    let a = mint("cut cycle a");
    let mut world = World::default();
    for n in 0..12 {
        let deep = mint(&format!("cut cycle deep {n}"));
        world.pool(a, deep, [1_000 * E9, 1_000 * E9]);
        world.pool(a, deep, [1_000 * E9, 1_000 * E9]);
    }
    let z = mint("cut cycle z");
    world.pool(a, z, [10 * E9, 10 * E9]);
    world.pool(a, z, [10 * E9, 95 * E9 / 10]);
    let market = world.market();
    let memo = RouteCache::new(64);
    let whole = ask(a, a, E9 / 100, 2);
    let short = Ask { work: 6, ..whole };
    assert_eq!(
        asked(&market, &short, Some(&memo)),
        Err(NoAnswer::WorkSpent)
    );
    assert!(!memo.holds(&Question::of(&short)));
    let after = asked(&market, &whole, Some(&memo)).unwrap();
    assert!(!after.spent.memo);
    assert!(after.amount_out > after.amount_in);
    assert_eq!(memo.report(100).hits, 0);
}

/// **A losing cycle answers `no_cycle` from the memo**, and the cycles it
/// kept are what the next ask prices: once the two pools part, the cycle
/// that pays is served from them.
#[test]
fn a_losing_cycle_answers_no_cycle_from_the_memo() {
    let (a, m) = (mint("cycle a"), mint("cycle m"));
    let mut world = World::default();
    world.pool(a, m, [100 * E9, 100 * E9]);
    let other = world.pool(a, m, [100 * E9, 100 * E9]);
    let mut market = world.market();
    let memo = RouteCache::new(64);
    let cycle = ask(a, a, E9, 2);
    assert_eq!(asked(&market, &cycle, Some(&memo)), Err(NoAnswer::NoCycle));
    assert!(memo.holds(&Question::of(&cycle)));
    assert_eq!(asked(&market, &cycle, Some(&memo)), Err(NoAnswer::NoCycle));
    assert_eq!(memo.report(100).hits, 1);
    // The other pool pays 5 % more of the middle: out through the first
    // and back through it pays.
    world.hold(other, [100 * E9, 95 * E9]);
    world.now(&mut market);
    let paid = asked(&market, &cycle, Some(&memo)).unwrap();
    assert!(paid.spent.memo);
    assert!(paid.amount_out > paid.amount_in);
    assert_eq!(
        served(&paid),
        served(&asked(&market, &cycle, None).unwrap())
    );
}

/// **`no_cycle` is answered from the memo only where every cycle kept
/// priced**: three twin pools of a coin and a middle, the cycles kept out
/// through the first and back through the two others, all losing. Then
/// the second pool is emptied, and the third pays 5 % more of the middle,
/// with no status changed and no epoch moved: the cycle kept through the
/// second does not price, and the ask is searched, served out through
/// the third and back through the first, a cycle the memo did not keep.
#[test]
fn a_cycle_kept_that_does_not_price_is_searched() {
    let (a, m) = (mint("cycle a"), mint("cycle m"));
    let mut world = World::default();
    world.pool(a, m, [100 * E9, 100 * E9]);
    let second = world.pool(a, m, [100 * E9, 100 * E9]);
    let third = world.pool(a, m, [100 * E9, 100 * E9]);
    let mut market = world.market();
    let memo = RouteCache::new(64);
    let cycle = ask(a, a, E9, 2);
    assert_eq!(asked(&market, &cycle, Some(&memo)), Err(NoAnswer::NoCycle));
    world.hold(second, [1, 1]);
    world.hold(third, [100 * E9, 105 * E9]);
    world.now(&mut market);
    let fresh = asked(&market, &cycle, None).unwrap();
    assert_eq!(pools(&fresh)[0], third);
    let after = asked(&market, &cycle, Some(&memo)).unwrap();
    assert!(!after.spent.memo);
    assert_eq!(served(&after), served(&fresh));
    assert_eq!(memo.report(100).hits, 0);
}

/// **At twice its bound the memo keeps its freshest half**, and
/// says so: each entry past the bound forgets the least fresh, never all
/// of them; an entry used since is fresher than one kept since.
#[test]
fn at_twice_its_bound_the_memo_keeps_its_freshest_half_and_says_so() {
    let (world, [a, b], _) = two_steps();
    let mut market = world.market();
    const BOUND: usize = 32;
    let memo = RouteCache::new(BOUND);
    assert_eq!(memo.capacity(), BOUND);
    // An ask a band: 2^(k/8) times a thousand atoms.
    let asks: Vec<Ask> = (0..2 * BOUND as u32)
        .map(|k| {
            ask(
                a,
                b,
                (1_000.0 * 2f64.powf(f64::from(k) / 8.0)).ceil() as u64,
                3,
            )
        })
        .collect();
    for (k, ask) in asks.iter().enumerate() {
        market.set_head(1_000 + k as u64);
        asked(&market, ask, Some(&memo)).unwrap();
        let report = memo.report(market.head());
        let held = (k + 1).min(BOUND);
        assert_eq!(report.entries, held as u64, "after {k}");
        assert_eq!(report.evicted, (k + 1 - held) as u64);
        assert_eq!(report.bytes, held as u64 * ENTRY_BYTES);
        assert_eq!(report.bound_entries, BOUND as u64);
        assert_eq!(report.bound_bytes, BOUND as u64 * ENTRY_BYTES);
        for (j, older) in asks[..=k].iter().enumerate() {
            assert_eq!(
                memo.holds(&Question::of(older)),
                j + BOUND > k,
                "after {k}, entry {j}"
            );
        }
    }
    let report = memo.report(market.head());
    assert_eq!(report.oldest_slots, Some(BOUND as u64 - 1));

    // A memo of two: the first entry, used by a hit after the second was
    // kept, outlives the second when a third is kept.
    let memo = RouteCache::new(2);
    let [first, second, third] = [E9, 2 * E9, 4 * E9].map(|amount| ask(a, b, amount, 3));
    market.set_head(10);
    asked(&market, &first, Some(&memo)).unwrap();
    market.set_head(11);
    asked(&market, &second, Some(&memo)).unwrap();
    market.set_head(12);
    assert!(asked(&market, &first, Some(&memo)).unwrap().spent.memo);
    market.set_head(13);
    asked(&market, &third, Some(&memo)).unwrap();
    assert!(memo.holds(&Question::of(&first)));
    assert!(!memo.holds(&Question::of(&second)));
    assert!(memo.holds(&Question::of(&third)));
    assert_eq!(memo.report(13).evicted, 1);
}

/// **Two engines in a process never share routes.** What one
/// memo kept, the other does not hold.
#[test]
fn two_engines_in_a_process_never_share_routes() {
    let (world, [a, b], _) = two_steps();
    let market = world.market();
    let (one, two) = (RouteCache::new(64), RouteCache::new(64));
    let ask = ask(a, b, E9, 3);
    asked(&market, &ask, Some(&one)).unwrap();
    assert!(asked(&market, &ask, Some(&one)).unwrap().spent.memo);
    assert!(!two.holds(&Question::of(&ask)));
    assert!(!asked(&market, &ask, Some(&two)).unwrap().spent.memo);
    assert_eq!((one.report(100).hits, two.report(100).hits), (1, 0));
    assert_eq!((one.report(100).entries, two.report(100).entries), (1, 1));
}

/// **The memo is a part of the ledger** (`search.routes`): it holds as
/// many entries as the part's bound, charges each, and reports what it
/// forgot.
#[cfg(feature = "cache")]
#[test]
fn the_memo_is_a_part_of_the_ledger() {
    use dad_budget::{Ledger, Limit};
    use dad_search::cache::PART;

    let limit = Limit::parse("memory.max_gb", "1").unwrap();
    let (ledger, _) = Ledger::new(Some(limit), &[PART]).unwrap();
    let ledger = Arc::new(ledger);
    let memo = RouteCache::counted(ledger.clone());
    let part = ledger.part(PART.name).unwrap();
    let bound = ledger.bound(part);
    assert_eq!(memo.capacity() as u64, bound / ENTRY_BYTES);
    let (world, [a, b], _) = two_steps();
    let market = world.market();
    asked(&market, &ask(a, b, E9, 3), Some(&memo)).unwrap();
    asked(&market, &ask(a, b, 2 * E9, 3), Some(&memo)).unwrap();
    let report = ledger.report();
    let part = report.part(PART.name).unwrap();
    assert_eq!((part.entries, part.bytes), (2, 2 * ENTRY_BYTES));
    assert_eq!(part.evicted, 0);
    assert!(ledger.undeclared().is_empty());
    // An entry let go (its search kept nothing) leaves its place written:
    // still charged, and an entry kept into it is not charged again.
    let gone = Ask {
        input: b,
        output: a,
        ..ask(a, b, E9, 3)
    };
    asked(&market, &gone, Some(&memo)).unwrap();
    let mut shrunk = world.market();
    assert!(shrunk.remove(&world.pools[1].key));
    asked(&shrunk, &gone, Some(&memo)).unwrap_err();
    let held = memo.report(100);
    assert_eq!((held.entries, held.bytes), (2, 3 * ENTRY_BYTES));
    let report = ledger.report();
    let part = report.part(PART.name).unwrap();
    assert_eq!((part.entries, part.bytes), (3, 3 * ENTRY_BYTES));
    asked(&market, &ask(a, b, 4 * E9, 3), Some(&memo)).unwrap();
    let report = ledger.report();
    let part = report.part(PART.name).unwrap();
    assert_eq!((part.entries, part.bytes), (3, 3 * ENTRY_BYTES));
    let held = memo.report(100);
    assert_eq!((held.entries, held.bytes), (3, 3 * ENTRY_BYTES));

    // A memo of two entries: the third forgets one, counted.
    let small = dad_budget::PartSpec {
        bound: dad_budget::Bound::Share {
            bps: 1,
            max: Some(2 * ENTRY_BYTES),
        },
        ..PART
    };
    let (ledger, _) = Ledger::new(Some(limit), &[small]).unwrap();
    let ledger = Arc::new(ledger);
    let memo = RouteCache::counted(ledger.clone());
    assert_eq!(memo.capacity(), 2);
    for amount in [E9, 2 * E9, 4 * E9] {
        asked(&market, &ask(a, b, amount, 3), Some(&memo)).unwrap();
    }
    let report = ledger.report();
    let part = report.part(PART.name).unwrap();
    assert_eq!((part.entries, part.bytes), (2, 2 * ENTRY_BYTES));
    assert_eq!((part.evicted, part.evicted_bytes), (1, ENTRY_BYTES));
    assert_eq!(part.refused, 0);
    // A ledger without the part: a memo of its own bound, and the part
    // named as asked for.
    let (ledger, _) = Ledger::new(None, &[]).unwrap();
    let ledger = Arc::new(ledger);
    let memo = RouteCache::counted(ledger.clone());
    assert_eq!(memo.capacity(), dad_search::cache::DEFAULT_ENTRIES);
    assert_eq!(ledger.undeclared(), ["search.routes"]);
}
