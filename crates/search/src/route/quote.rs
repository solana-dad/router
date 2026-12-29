//! **The search**: [`quote`], one function for every caller, and the
//! buffers a thread keeps for it ([`Scratch`]).
//!
//! An ask is answered in three parts:
//!
//! 1. **the tiers** ([`super::tiers`]), in their order: each puts routes
//!    together from the candidates of the market ([`super::candidates`]),
//!    and prices every one of them pool by pool, with the pool's module, on
//!    the state the market pins, with the route's walk ([`super::price`]).
//!    A leg is priced only where the legs after it have a pool
//!    ([`super::reach`]).
//!    A leg keeps its best pool and two alternates; a route is the best
//!    first leg, then the best next leg on what it delivers, and a leg's
//!    alternates make routes of their own, at most
//!    [`super::tiers::ALT_BUDGET`] of them an ask. Two steps
//!    through neighbours price, besides each middle's best route, the
//!    other pools of each middle's first leg, as many as the fifty middles
//!    leave. A cycle goes out and back through its neighbours, and three
//!    steps through its quote assets ([`super::cycle`]). The work is
//!    counted ([`super::work`]);
//! 2. **the routes in the order they are served in** ([`super::rank`]):
//!    the most output first; exact out, the least the wallet spends
//!    ([`super::exact_out`]);
//! 3. **the guard on every route served** ([`super::guarded`]): each
//!    route, best first, is measured against its references and the
//!    ask's limits, and asked whether it builds; the first that passes is
//!    served, those declined before it are offered after it, and every
//!    pool of the pair that did not price is listed
//!    ([`super::refusals`]).
//!
//! **An exact-out ask** walks the same tiers from the output back: each
//! leg is priced for what the one after it needs, the least input first
//! ([`super::invert`]), and the routes are turned the right way, walked
//! forwards once and ranked by what the wallet spends
//! ([`super::exact_out`]).
//!
//! **The one step first.** An exact-in ask that is no cycle and samples
//! no four steps is first looked at on its pair's pools alone, with the
//! look at every middle ([`super::every`]) held to the price the guard
//! would measure the best of them against: where no route of two or three
//! steps pays more, nothing the tiers price changes the route served or
//! its measures, and the best pool is held to the guard and served without
//! them, unless a split is looked for beside it. Anywhere else the ask is
//! searched whole, from the start ([`one_step_first`]). A search the route
//! memo keeps is whole.
//!
//! **Four steps** are looked at only where no route of three or fewer is
//! served, and never displace one: the route memo never serves them,
//! since only a search of the shorter tiers tells that none of those
//! passes now ([`cache::STEPS`]). An ask that samples them looks at them
//! after it is served, and says what they would have paid
//! ([`super::deep`]). **A split** is looked for after a route is served,
//! where the ask allows it ([`super::split_use`]).

use dad_venue::{Address, Mode, Refusal};

pub use super::price::{walk, ONE_STEP_WALK, ROUTE_WALK};

use super::ahead::{self, Role, Run};
use super::candidates::{core_hubs, hub_pairs, hubs, Candidates, Ends, List};
use super::exact_out;
use super::gate;
use super::guarded;
use super::invert::{self, Inversions};
use super::kept::{mix, Kept, Mixed};
use super::outlier::{self, SET_ASIDE};
use super::price::{Priced, Pricer, Prices, Refused};
use super::rank::{self, Candidate, Hop};
use super::references::Chains;
use super::refusals::Seen;
use super::tiers::{self, Tier, ALT_BUDGET, LOSING_CYCLES, MIDDLES};
use super::work::Work;
use super::{deep, split_use};
use super::{Answer, Ask, Buildable, Cut, Fixed, NoAnswer, PoolRefusal, Unpriced};
use crate::cache::{self, Hop as Remember, Question, Remembered, RouteCache};
use crate::market::{Edges, Market, MintId, Pinned, Pins, PoolId, Reading, HELD};

/// **One search's buffers**: what a search keeps between its steps, so
/// that it allocates nothing once they have grown. A thread keeps one and
/// hands it to every search it runs; each search clears what it reads.
/// Nothing in it is an answer.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct Scratch {
    pub(super) lists: Candidates,
    pub(super) outer: Edges,
    pub(super) legs: Kept<Leg, Best>,
    pub(super) prices: Prices,
    pub(super) pinned_prices: Prices,
    pub(super) inversions: Inversions,
    pub(super) priced: Vec<Priced>,
    pub(super) spots: Vec<Option<(u64, u64)>>,
    pub(super) known: Vec<u64>,
    pub(super) aside: Vec<PoolId>,
    pub(super) routes: Vec<Candidate>,
    pub(super) keys: Vec<(u64, u64, usize)>,
    pub(super) sorted: Vec<Candidate>,
    pub(super) chains: Vec<Option<(Chains, bool)>>,
    pub(super) seen: Seen,
    pub(super) near: Vec<MintId>,
    pub(super) far: Vec<MintId>,
    pub(super) ranks: Vec<(MintId, u32)>,
    pub(super) thirds: Vec<(u32, MintId)>,
    pub(super) assets: Vec<(usize, Address, MintId)>,
    pub(super) pairs: Vec<Coins>,
    pub(super) paths: Vec<Path>,
    pub(super) losing: Vec<Candidate>,
    /// The routes of an exact-out ask the look at every middle found worth
    /// pricing walked back, by their mints ([`super::every`]).
    pub(super) every: Vec<([MintId; 4], u8)>,
    /// What the middles read from the busy mints' rates can pay at most.
    pub(super) near_bounds: Vec<(f64, MintId)>,
    pub(super) far_bounds: Vec<(f64, MintId)>,
    /// The pairs the one step first lately looked at and did not serve,
    /// each with the head it looked at ([`one_step_first`]).
    pub(super) looked: Vec<(u64, u64)>,
}

/// Two coins a cycle of three steps goes through, the first and the
/// last, each by its address and its number.
pub(super) type Coins = ((Address, MintId), (Address, MintId));

impl Scratch {
    pub fn new() -> Scratch {
        Scratch::default()
    }

    /// **Every account the last search in these buffers found a pool
    /// reads and the market does not hold**, once each, in the order met,
    /// at most 64: where [`Fetching`](super::Fetching) names the first
    /// eight, what a caller that reads them in one call asks for. Empty
    /// where it answered.
    pub fn wanted(&self) -> &[Address] {
        &self.seen.wanted
    }

    /// **Every pool behind the gate the last search in these buffers met**
    /// ([`Status::Gated`](crate::market::Status::Gated)) and priced
    /// nothing on, once each, in the order met, at most 64, whether it
    /// answered or not: what a caller reads so that they are priced.
    pub fn gated(&self) -> &[PoolId] {
        &self.seen.behind
    }

    /// **The bytes the buffers hold**, at their capacities: the places of
    /// each list and each table, at the size of an entry. A search grows
    /// them to what its ask prices and no search shrinks them, so this is
    /// what the largest ask searched in them left; whoever keeps them
    /// between asks holds it to a bound, and starts anew past it. The
    /// allocator holds a little more for a table, which keeps an eighth
    /// of its places free and a byte for each.
    pub fn held(&self) -> usize {
        fn list<T>(list: &Vec<T>) -> usize {
            list.capacity() * size_of::<T>()
        }
        self.lists.held()
            + self.outer.held()
            + self.legs.held()
            + self.prices.held()
            + self.pinned_prices.held()
            + self.inversions.held()
            + self.seen.held()
            + list(&self.priced)
            + list(&self.spots)
            + list(&self.known)
            + list(&self.aside)
            + list(&self.routes)
            + list(&self.keys)
            + list(&self.sorted)
            + list(&self.chains)
            + list(&self.near)
            + list(&self.far)
            + list(&self.ranks)
            + list(&self.thirds)
            + list(&self.assets)
            + list(&self.pairs)
            + list(&self.paths)
            + list(&self.losing)
            + list(&self.every)
            + list(&self.near_bounds)
            + list(&self.far_bounds)
            + list(&self.looked)
    }

    /// Whether the one step first looked at the pair `key` within
    /// [`LOOKED_SLOTS`] of `head` and did not serve it.
    fn looked_lately(&self, key: u64, head: u64) -> bool {
        self.looked
            .get(looked_at(key))
            .is_some_and(|&(k, at)| k == key && head.saturating_sub(at) < LOOKED_SLOTS)
    }

    /// The one step first looked at the pair `key` at `head` and did not
    /// serve it.
    fn note_looked(&mut self, key: u64, head: u64) {
        if self.looked.is_empty() {
            self.looked.resize(LOOKED, (0, 0));
        }
        self.looked[looked_at(key)] = (key, head);
    }
}

/// **The pairs a thread's buffers keep of the one step first**: where it
/// lately looked and did not serve, one place a pair, by its numbers.
const LOOKED: usize = 256;

/// **How long a pair the one step first did not serve is searched whole
/// at once**, in slots: the same pools say the same, and a look that does
/// not serve costs what it read on top of the search. About seven
/// minutes.
pub const LOOKED_SLOTS: u64 = 1_024;

/// The place of the pair `key` among the [`LOOKED`].
fn looked_at(key: u64) -> usize {
    (mix(key, 0) % LOOKED as u64) as usize
}

/// The best pools of a leg, the best first: each with what it pays.
pub(super) type Best = Fixed<Priced, { tiers::HUB_LEG_POOLS }>;

/// What a leg is kept by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Leg {
    from: MintId,
    to: MintId,
    amount: u64,
    walk: u8,
    reverse: bool,
}

impl Mixed for Leg {
    fn mixed(&self) -> u64 {
        let pair = (u64::from(self.from.0) << 32) | u64::from(self.to.0);
        let how = (u64::from(self.walk) << 1) | u64::from(self.reverse);
        mix(pair ^ (how << 56), self.amount)
    }
}

/// A route's pools before it is priced: each with the mints it crosses.
pub(super) type Path = Fixed<(PoolId, MintId, MintId), 4>;

/// **A half of a route of three steps**: one or two pools to a mint where
/// two halves meet, and what it delivers there.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Half {
    pub(super) hops: Path,
    pub(super) out: u64,
    pub(super) output: Address,
}

/// **One search**: the ask, the market's two ends of it, and the buffers.
///
/// An exact-out ask is walked from its output back ([`Search::reverse`]):
/// `ends` and `input` are then the output's, an amount is what a leg must
/// deliver and what a leg is priced at ([`Priced::out`]) is what it asks,
/// until the routes are turned the right way ([`super::exact_out`]).
pub(super) struct Search<'a, M: Market> {
    pub(super) p: Pricer<'a, M>,
    pub(super) ask: &'a Ask,
    pub(super) ends: Ends,
    /// The address of the mint the walk starts from: the ask's input, or
    /// its output walked back.
    pub(super) input: Address,
    /// The amount the walk starts with: the ask's, or a share of it.
    pub(super) amount: u64,
    /// The walk goes from the output back.
    pub(super) reverse: bool,
    pub(super) lists: &'a mut Candidates,
    pub(super) outer: &'a mut Edges,
    pub(super) legs: &'a mut Kept<Leg, Best>,
    pub(super) inversions: &'a mut Inversions,
    pub(super) priced: &'a mut Vec<Priced>,
    pub(super) spots: &'a mut Vec<Option<(u64, u64)>>,
    pub(super) known: &'a mut Vec<u64>,
    pub(super) aside: &'a mut Vec<PoolId>,
    pub(super) routes: &'a mut Vec<Candidate>,
    pub(super) keys: &'a mut Vec<(u64, u64, usize)>,
    pub(super) sorted: &'a mut Vec<Candidate>,
    pub(super) chains: &'a mut Vec<Option<(Chains, bool)>>,
    pub(super) seen: &'a mut Seen,
    pub(super) near: &'a mut Vec<MintId>,
    pub(super) far: &'a mut Vec<MintId>,
    pub(super) ranks: &'a mut Vec<(MintId, u32)>,
    pub(super) thirds: &'a mut Vec<(u32, MintId)>,
    pub(super) assets: &'a mut Vec<(usize, Address, MintId)>,
    pub(super) pairs: &'a mut Vec<Coins>,
    pub(super) paths: &'a mut Vec<Path>,
    /// The cycles priced that pay no more than they take, the best first,
    /// at most [`LOSING_CYCLES`]: what the route memo keeps of a cycle
    /// beside those that pay.
    pub(super) losing: &'a mut Vec<Candidate>,
    /// The routes worth pricing walked back, while the look at every
    /// middle looks the right way for them ([`super::every`]): `None`
    /// while it prices what it finds.
    pub(super) every: &'a mut Vec<([MintId; 4], u8)>,
    pub(super) collecting: bool,
    pub(super) near_bounds: &'a mut Vec<(f64, MintId)>,
    pub(super) far_bounds: &'a mut Vec<(f64, MintId)>,
    /// The alternates the ask may still add.
    pub(super) alts: usize,
    /// A leg is priced whether the legs after it have a pool or not: the
    /// look a refusal's words are read from ([`searched`]).
    pub(super) whole: bool,
    /// What the ask began with, where it may be run ahead of.
    pub(super) begun: Option<&'a Begun>,
    /// The look at every middle stops at the first route it adds
    /// ([`Search::beats`]), and whether it added one.
    pub(super) first_look: bool,
    pub(super) beaten: bool,
    /// The middles and pools that look read ([`super::every::ONE_STEP_READS`]).
    pub(super) reads: u32,
}

/// **The route of a swap**, held to the guard. See the page of [the
/// route](super).
///
/// `cache` is the route memo of the caller's engine
/// ([`RouteCache`]): where it holds an entry for the ask's question that
/// still holds on the market, the routes it keeps and every pool of the
/// pair are priced again on the market's states and served as a search
/// serves them; else, and where that serves nothing or not within the
/// memo's yield, the ask is searched, and what the search found is kept.
/// An ask that samples four steps is searched. With no memo, every ask is
/// searched. Either way what is served is what was priced for the ask.
#[expect(
    clippy::result_large_err,
    reason = "an answer is one value, with no allocation: a declined route is carried in place"
)]
pub fn quote<M: Market>(
    m: &M,
    b: &dyn Buildable,
    ask: &Ask,
    cache: Option<&RouteCache>,
    s: &mut Scratch,
) -> Result<Answer, NoAnswer> {
    // Every number the ask reads names its pool or none to the answer.
    let _reading = Reading::new(m);
    let begun = begin(m, ask)?;
    let Some(memo) = cache.filter(|_| !ask.sample_deep) else {
        return searched(m, b, ask, &begun, s, true).0;
    };
    let question = Question::of(ask);
    if let Some(answer) = recalled(m, b, ask, &begun, memo, &question, s) {
        return answer;
    }
    // What the entry holds by is read before the search: a pool that
    // comes while it runs moves the epoch after the one kept.
    let ends = [begun.input, begun.output].map(|mint| (mint, m.epoch(mint)));
    let head = m.head();
    // The memo keeps what the whole search priced: no one step first.
    let (answer, cut) = searched(m, b, ask, &begun, s, false);
    match remember(m, ask, ends, head, &answer, cut, s) {
        Some(entry) => memo.keep(question, entry, head),
        None => memo.forget(&question),
    }
    answer
}

/// What every ask needs before a route is looked at: the chain's clock
/// and the market's numbers of its two mints.
pub(super) struct Begun {
    pub(super) clock: dad_venue::Clock,
    pub(super) input: MintId,
    pub(super) output: MintId,
}

/// **The answers before any route is looked at**: the amount is zero, no
/// clock is held, a mint's transfers are stopped, or the market has no
/// pool of a mint; else what the search starts from.
#[expect(
    clippy::result_large_err,
    reason = "an answer is one value, with no allocation: a declined route is carried in place"
)]
fn begin<M: Market>(m: &M, ask: &Ask) -> Result<Begun, NoAnswer> {
    if ask.amount == 0 {
        return Err(NoAnswer::ZeroAmount);
    }
    let Some(clock) = m.clock() else {
        return Err(gate::no_clock());
    };
    let [input, output] = [m.mint(&ask.input), m.mint(&ask.output)];
    for (end, id) in [(ask.input, input), (ask.output, output)] {
        if let Some(mint) = id {
            if let Ok(read) = m.mint_info(mint).mint {
                if read.guards.blocks_transfer() {
                    return Err(NoAnswer::TransferGuard(end));
                }
            }
        }
    }
    let (Some(input), Some(output)) = (input, output) else {
        // A mint the market has no pool of: there is no route where it was
        // looked for in full, and one may come where it was not.
        let complete = [ask.input, ask.output]
            .iter()
            .all(|key| m.looked(key) == crate::market::Looked::Complete);
        return Err(if complete {
            NoAnswer::NoRoute
        } else {
            NoAnswer::Fetching(super::Fetching {
                accounts: Fixed::new(),
                discovering: true,
            })
        });
    };
    Ok(Begun {
        clock,
        input,
        output,
    })
}

impl<'a, M: Market> Search<'a, M> {
    /// **A search of `ask`** on `m` from `begun`, its work `work`, in the
    /// buffers of `s`, each cleared.
    fn new(
        m: &'a M,
        ask: &'a Ask,
        begun: &'a Begun,
        work: &'a mut Work,
        s: &'a mut Scratch,
    ) -> Search<'a, M> {
        s.prices.clear();
        s.lists.begin(ask.venues);
        s.legs.clear();
        s.inversions.clear();
        s.routes.clear();
        s.chains.clear();
        s.seen.clear();
        s.losing.clear();
        s.every.clear();
        Search {
            p: Pricer {
                m,
                clock: &begun.clock,
                prices: &mut s.prices,
                work,
                capped: false,
                role: Role::Alone,
            },
            ask,
            ends: Ends {
                input: begun.input,
                output: begun.output,
            },
            input: ask.input,
            amount: ask.amount,
            reverse: false,
            lists: &mut s.lists,
            outer: &mut s.outer,
            legs: &mut s.legs,
            inversions: &mut s.inversions,
            priced: &mut s.priced,
            spots: &mut s.spots,
            known: &mut s.known,
            aside: &mut s.aside,
            routes: &mut s.routes,
            keys: &mut s.keys,
            sorted: &mut s.sorted,
            chains: &mut s.chains,
            seen: &mut s.seen,
            near: &mut s.near,
            far: &mut s.far,
            ranks: &mut s.ranks,
            thirds: &mut s.thirds,
            assets: &mut s.assets,
            pairs: &mut s.pairs,
            paths: &mut s.paths,
            losing: &mut s.losing,
            every: &mut s.every,
            collecting: false,
            near_bounds: &mut s.near_bounds,
            far_bounds: &mut s.far_bounds,
            alts: ALT_BUDGET,
            whole: false,
            begun: None,
            first_look: false,
            beaten: false,
            reads: 0,
        }
    }
}

/// **The routes a search of `ask` prices, best first**, left in
/// `s.routes` (`false` where the ask is answered before any route is
/// looked at): its shallow tiers ranked, none held to the guard or asked
/// whether it builds. What a pinned route's pair price is read from
/// ([`super::pinned`]).
pub(super) fn priced<M: Market>(m: &M, ask: &Ask, s: &mut Scratch) -> bool {
    let Ok(begun) = begin(m, ask) else {
        return false;
    };
    let mut work = Work::new(ask);
    let mut search = Search::new(m, ask, &begun, &mut work, s);
    let cycle = search.ends.cycle();
    for tier in tiers::shallow(ask.max_steps, cycle).iter().copied() {
        if tier != Tier::Direct && search.p.work.stopped() {
            break;
        }
        search.p.capped = tier != Tier::Direct;
        search.tier(tier);
    }
    search.settle(0);
    true
}

/// **The search of an ask**: the tiers, the guard, the split, and four
/// steps where nothing shorter is served. See the page of [the
/// route](super). With the answer, where the work or the deadline cut
/// the search, why: it saw only some of the routes an ask that is not cut
/// sees.
///
/// **A leg is priced only where the legs after it have a pool**
/// ([`Search::joined`]): a route is put together from the same pools
/// either way, so where the work cuts neither, the routes priced, their
/// order and the one served are those of a look that prices every first
/// leg, for no more quotes ([`super::reach`] says what a cut changes).
/// Only the words of a refusal no route explains depend on the pools
/// priced along the way (one behind the gate, an account not held, an
/// amount that buys nothing: [`super::refusals::nothing`]): the first
/// look does not read them, and such an ask is looked at again whole,
/// every first leg priced, and answered as that look answers.
///
/// Where `first`, the one step is looked at first ([`one_step_first`]):
/// where it is the answer the search would serve, it is served without the
/// later tiers. A pair it looked at and did not serve is searched whole at
/// once in these buffers for [`LOOKED_SLOTS`] after.
fn searched<M: Market>(
    m: &M,
    b: &dyn Buildable,
    ask: &Ask,
    begun: &Begun,
    s: &mut Scratch,
    first: bool,
) -> (Result<Answer, NoAnswer>, Option<Cut>) {
    let mut work = Work::new(ask);
    let pair = (u64::from(begun.input.0) << 32) | u64::from(begun.output.0);
    if first && !s.looked_lately(pair, m.head()) {
        match one_step_first(m, b, ask, begun, &mut work, s) {
            Ok(answer) => return (Ok(answer), work.cut()),
            Err(Looked::Yes) => s.note_looked(pair, m.head()),
            Err(Looked::No) => {}
        }
        work = Work::new(ask);
    }
    let (answer, worded) = search_of(m, b, ask, begun, &mut work, s, false);
    if !worded {
        return (answer, work.cut());
    }
    let mut work = Work::new(ask);
    let (answer, _) = search_of(m, b, ask, begun, &mut work, s, true);
    (answer, work.cut())
}

/// **A run ahead of `ask`** ([`super::ahead`]), begun as it began and
/// the same look, every first leg priced where `whole`: its later tiers,
/// each part of them this takes, and again those the asker has not come
/// to.
pub(super) fn ahead<M: Market>(
    m: &M,
    ask: &Ask,
    begun: &Begun,
    whole: bool,
    run: Run<'_>,
    s: &mut Scratch,
) {
    let mut work = Work::new(ask);
    let mut search = Search::new(m, ask, begun, &mut work, s);
    search.whole = whole;
    search.p.capped = true;
    let cycle = search.ends.cycle();
    exact_out::face(&mut search, true);
    search.p.role = Role::helps(run);
    let tiers = tiers::shallow(ask.max_steps, cycle);
    loop {
        for tier in tiers.iter().copied() {
            let Some(run) = search.p.role.helping() else {
                return;
            };
            if !run.open() || search.p.work.stopped() {
                return;
            }
            if tier != Tier::Direct && !run.taken(ahead::place(tier, usize::MAX)) {
                search.tier(tier);
            }
        }
        if !search.p.role.again() {
            return;
        }
        // A leg left half priced is kept as it was left.
        search.legs.clear();
    }
}

/// **The whole look alone**, every first leg priced: what the tests of
/// [`super::reach`] hold the search to.
#[cfg(test)]
#[expect(clippy::result_large_err, reason = "the search's own answer")]
pub(super) fn whole<M: Market>(
    m: &M,
    b: &dyn Buildable,
    ask: &Ask,
    s: &mut Scratch,
) -> Result<Answer, NoAnswer> {
    let _reading = Reading::new(m);
    let begun = begin(m, ask)?;
    let mut work = Work::new(ask);
    search_of(m, b, ask, &begun, &mut work, s, true).0
}

/// **Whether the one step first looked at the pair** before the ask was
/// searched whole: where it priced its pools and did not serve, the pair
/// is searched whole at once for a time ([`LOOKED_SLOTS`]).
enum Looked {
    Yes,
    No,
}

/// **The most units of the work the look at the one step first spends**
/// on routes of two and three steps: past it the look stops, and the ask
/// is searched whole. On recorded mainnet asks, more than eight looks in
/// ten that end with the one step spend under 128.
pub const ONE_STEP_LOOK: u32 = 128;

/// **The one step, where it is the answer the whole search serves**, found
/// without the later tiers: the pools of the pair priced, then the look at
/// every middle ([`super::every`]) held to the pair's price the guard
/// would measure the best of them against, before any tier of two or
/// three steps is priced.
///
/// The whole search serves the best route that passes the guard, measured
/// against the best route after it that shares no pool with it and
/// carries the amount ([`guarded::pair_of`]). Where the best is a pool of
/// the pair and that route is one too, at `floor`, a route of two or
/// three steps changes neither unless it pays more than `floor`: the
/// routes are ranked by what they pay, a route of fewer steps first. The
/// look at every middle prices a route of two or three steps wherever
/// what it can pay at most is above `floor`, through every middle, and
/// stops at the first that pays more ([`Search::beats`]); where it prices
/// none that does, and was not cut, no route of the tiers does either
/// (each is a route through some middles, priced on their best pools),
/// whatever the work let the tiers price. The best is then held to the
/// guard as the whole search holds it, on the same references.
///
/// `None`, and the ask is searched whole from the start, with fresh work,
/// where anything else may differ or the look would not end within its
/// work: an exact-out ask, a cycle, four steps sampled, a pair whose pools
/// take more than a quarter of the ask's work, an end that is a hub of no
/// more than
/// [`BUSY`](crate::market::BUSY) pools (the look reads its neighbours as a
/// plain mint's, from the list a market keeps of a hub's, which may not
/// hold a pool read since it was worked out), no pool of the pair priced,
/// a route of more steps paying more than `floor`, a pool the look met
/// that misses an account (not bounded till it is read, and what a tier's
/// quote of it names to read, [`Scratch::wanted`]), the look cut by the
/// deadline, by the work or past [`ONE_STEP_LOOK`], the best not served,
/// or a split looked for beside it (its candidates are the routes
/// the tiers price, [`super::split_use`]). So the answer is the whole
/// search's, its work aside ([`Answer::spent`]).
fn one_step_first<M: Market>(
    m: &M,
    b: &dyn Buildable,
    ask: &Ask,
    begun: &Begun,
    work: &mut Work,
    s: &mut Scratch,
) -> Result<Answer, Looked> {
    if ask.mode != Mode::ExactIn || ask.max_steps < 2 || ask.sample_deep {
        return Err(Looked::No);
    }
    let mut search = Search::new(m, ask, begun, work, s);
    if search.ends.cycle() {
        return Err(Looked::No);
    }
    // A hub of a few pools is read as a plain mint, its neighbours from
    // the list the market keeps of a hub's, which may not hold a pool read
    // since it was worked out: the tiers read its pairs as they are.
    let Ends { input, output } = search.ends;
    let small_hub = |mint| search.hub(mint) && m.degree(mint) <= crate::market::BUSY;
    if small_hub(input) || small_hub(output) {
        return Err(Looked::No);
    }
    // Each pool of the pair costs a unit of the work, two between hubs: a
    // pair that takes more than a quarter of it leaves the look too little
    // to end within the rest, and the whole search is made at once.
    let list = search.lists.all(m, input, output);
    let units =
        search.lists.pools(list).len() * (1 + usize::from(search.hub(input) && search.hub(output)));
    if units > ask.work as usize / 4 {
        return Err(Looked::No);
    }
    search.begun = Some(begun);
    exact_out::face(&mut search, true);
    search.tier(Tier::Direct);
    if search.routes.is_empty() {
        return Err(Looked::Yes);
    }
    search.settle(0);
    if ask.split
        && split_use::own_impact_at(&mut search, 0)
            .is_some_and(|bps| bps >= split_use::SPLIT_IMPACT_BPS)
    {
        // A split is looked for beside the best (the guard's impact is
        // the largest of the route's): the whole search it is.
        return Err(Looked::Yes);
    }
    search.chains.clear();
    search.chains.resize(search.routes.len(), None);
    let floor = guarded::pair_of(&mut search, 0).map_or(0, |(at, _)| search.routes[at].out());
    search.p.capped = true;
    search.p.work.limit(ONE_STEP_LOOK);
    // A pool that misses an account is not bounded: it may pay more once
    // that is read, and a quote of it by a tier names what to read.
    if search.beats(floor)
        || search.read_past()
        || search.p.prices.met_unheld()
        || search.p.work.cut().is_some()
    {
        return Err(Looked::Yes);
    }
    search.p.capped = false;
    let best = search.routes[0];
    let Ok(answer) = guarded::serve(&mut search, b, 0, Fixed::new()) else {
        return Err(Looked::Yes);
    };
    let is_best = answer.routes.first().is_some_and(|served| {
        served.steps.len() == 1 && served.steps[0].pool_id == best.hops[0].priced.pool
    }) && answer.declined.is_empty();
    if !is_best || split_use::looked_for(&mut search, &answer) {
        return Err(Looked::Yes);
    }
    Ok(answer)
}

/// **The search with no look at the one step first** ([`searched`]): what
/// the tests hold [`one_step_first`] to.
#[cfg(test)]
#[expect(clippy::result_large_err, reason = "the search's own answer")]
pub(super) fn without_one_step_first<M: Market>(
    m: &M,
    b: &dyn Buildable,
    ask: &Ask,
    s: &mut Scratch,
) -> Result<Answer, NoAnswer> {
    let _reading = Reading::new(m);
    let begun = begin(m, ask)?;
    searched(m, b, ask, &begun, s, false).0
}

/// [`searched`], its work `work`: every first leg priced where `whole`.
/// With the answer, whether it is a refusal read from what the pools
/// priced said ([`guarded::Failed::worded`]).
fn search_of<M: Market>(
    m: &M,
    b: &dyn Buildable,
    ask: &Ask,
    begun: &Begun,
    work: &mut Work,
    s: &mut Scratch,
    whole: bool,
) -> (Result<Answer, NoAnswer>, bool) {
    let mut search = Search::new(m, ask, begun, work, s);
    search.whole = whole;
    search.begun = Some(begun);
    let cycle = search.ends.cycle();
    exact_out::face(&mut search, true);
    for tier in tiers::shallow(ask.max_steps, cycle).iter().copied() {
        if tier != Tier::Direct && search.p.work.stopped() {
            break;
        }
        // One step is never cut; every later tier is.
        search.p.capped = tier != Tier::Direct;
        search.tier(tier);
    }
    // The helpers stop where the tiers do.
    search.p.role = Role::Alone;
    // Every middle the tiers' lists leave out, where a route through it can
    // beat the best they priced ([`super::every`]).
    if !search.p.work.late() {
        search.every();
    }
    search.settle(0);
    search.p.capped = false;
    let failed = match guarded::serve(&mut search, b, 0, Fixed::new()) {
        Ok(answer) => {
            let mut answer = match split_use::split(&mut search, b, answer) {
                Ok(answer) => answer,
                Err(why) => return (Err(why), false),
            };
            if ask.sample_deep && tiers::deep(ask.max_steps) {
                // A measure, after the answer: its quotes are counted, and
                // what it was cut by is not the answer's.
                answer.deep_sample = deep::sample(&mut search, b);
                answer.spent.quotes = search.p.work.spent();
            }
            return (Ok(answer), false);
        }
        Err(failed) => failed,
    };
    // Four steps, where no shorter route is served: what the shorter
    // routes were declined for is offered after the route served.
    if tiers::deep(ask.max_steps) && search.p.work.cut().is_none() {
        let from = search.routes.len();
        deep::look(&mut search);
        if search.routes.len() > from {
            match guarded::serve(&mut search, b, from, failed.declined) {
                Ok(answer) => return (Ok(answer), false),
                Err(again) if from == 0 => return (Err(again.why), again.worded),
                Err(_) => {}
            }
        }
    }
    if cycle && search.routes.is_empty() {
        // None of the cycles looked at pays: where the work or the
        // deadline cut the search, one it did not look at may.
        let why = match search.p.work.cut() {
            Some(_) => NoAnswer::WorkSpent,
            None => NoAnswer::NoCycle,
        };
        return (Err(why), false);
    }
    // No route served: routes that each take a part of the amount may.
    if let Some(answer) = split_use::instead(&mut search, b, failed.declined) {
        return (Ok(answer), false);
    }
    (Err(failed.why), failed.worded)
}

/// **The ask answered from the memo's entry for its question**, where it
/// has one that holds on `m`: every pool of the pair and every route kept
/// priced again, each leg of a route between two hubs held to the outlier
/// checks of its pools ([`Search::path_kept`]), ranked, held to the
/// guard, asked whether it builds, and
/// split where the ask allows it, as a search does; served where it
/// serves within the memo's yield ([`cache::yield_holds`]). A cycle whose
/// routes kept all price and none pays is `no_cycle`. `None`, and the ask
/// is searched, where the memo holds nothing good, or the hit serves
/// nothing.
fn recalled<M: Market>(
    m: &M,
    b: &dyn Buildable,
    ask: &Ask,
    begun: &Begun,
    memo: &RouteCache,
    question: &Question,
    s: &mut Scratch,
) -> Option<Result<Answer, NoAnswer>> {
    let kept = memo.recall(question, m.head())?;
    if !kept.holds(m, [begun.input, begun.output]) {
        memo.missed();
        return None;
    }
    let mut work = Work::new(ask);
    let mut search = Search::new(m, ask, begun, &mut work, s);
    let cycle = search.ends.cycle();
    exact_out::face(&mut search, true);
    // One step is never cut, as in a search.
    search.tier(Tier::Direct);
    search.p.capped = true;
    let mut priced_all = true;
    let mut routes = 0;
    for route in kept.routes() {
        // A route of one step is a pool of the pair, priced above.
        if route.len() < 2 {
            continue;
        }
        routes += 1;
        let path = walked(route, kept.start(), search.reverse);
        match search.path_kept(&path) {
            Ok(Some(priced)) => search.routes.push(priced),
            Ok(None) => priced_all = false,
            Err(NotKept) => {
                memo.missed();
                return None;
            }
        }
    }
    search.settle(0);
    search.p.capped = false;
    match guarded::serve(&mut search, b, 0, Fixed::new()) {
        Ok(answer) => {
            if !within_yield(&mut search, &kept, &answer) {
                memo.searched_after_hit();
                return None;
            }
            let mut answer = match split_use::split(&mut search, b, answer) {
                Ok(answer) => answer,
                Err(why) => return Some(Err(why)),
            };
            // What the hit cost, the yield's quotes included.
            answer.spent.quotes = search.p.work.spent();
            answer.spent.memo = true;
            memo.served();
            Some(Ok(answer))
        }
        Err(_) if cycle && priced_all && routes > 0 && search.routes.is_empty() => {
            memo.served();
            Some(Err(NoAnswer::NoCycle))
        }
        Err(_) => {
            memo.searched_after_hit();
            None
        }
    }
}

/// **A step of a route kept that pays a mint other than the one it was
/// kept going to**: the market gave its pool's number to a pool of
/// another pair, and the entry does not hold.
pub(super) struct NotKept;

/// **A route kept, as a walk prices it**: from `start`, the right way, or
/// from the output back.
fn walked(route: &[Remember], start: MintId, reverse: bool) -> Path {
    let mut forwards = Path::new();
    let mut from = start;
    for hop in route {
        let _ = forwards.push((hop.pool, from, hop.to));
        from = hop.to;
    }
    if !reverse {
        return forwards;
    }
    let mut path = Path::new();
    for &(pool, from, to) in forwards.iter().rev() {
        let _ = path.push((pool, to, from));
    }
    path
}

/// **Whether a hit serves `answer` within the memo's yield**: the
/// entry's first route priced again at the entry's own amount, on the
/// same states, against what the answer pays (exact in) or quotes in
/// (exact out) at the ask's ([`cache::yield_holds`]). A first route that
/// no longer prices at its own amount is a search.
fn within_yield<M: Market>(search: &mut Search<'_, M>, kept: &Remembered, answer: &Answer) -> bool {
    let ask = search.ask;
    if ask.amount <= kept.amount {
        return true;
    }
    let Some(first) = kept.routes().next() else {
        return false;
    };
    exact_out::face(search, true);
    let path = walked(first, kept.start(), search.reverse);
    let now = search.path_at(&path, kept.amount).map(|route| route.out());
    exact_out::face(search, false);
    let Some(now) = now else {
        return false;
    };
    let served = match ask.mode {
        Mode::ExactIn => answer.amount_out,
        Mode::ExactOut => answer.amount_in,
    };
    cache::yield_holds(ask.mode, kept.amount, now, ask.amount, served)
}

/// **What the memo keeps of a search**: the route served (or the two of
/// a split), then the best others of two or three steps it priced, in
/// the order they are served in, [`cache::ROUTES`] in all; for a cycle,
/// after those that pay, the best that lose. Nothing where nothing was
/// served, but for a cycle none of whose cycles pays; where the route
/// served cannot be kept, as one of four steps ([`cache::STEPS`]); or
/// where the work or the deadline cut the search (`cut`), served or not,
/// which saw only some of the routes an ask that is not cut sees.
fn remember<M: Market>(
    m: &M,
    ask: &Ask,
    ends: [(MintId, u32); 2],
    head: u64,
    answer: &Result<Answer, NoAnswer>,
    cut: Option<Cut>,
    s: &Scratch,
) -> Option<Remembered> {
    if cut.is_some() {
        return None;
    }
    let cycle = ends[0].0 == ends[1].0;
    let mut entry = Remembered::new(ends, ask.amount, head);
    match answer {
        Ok(answer) => {
            for route in answer.routes.iter() {
                let mut hops: Fixed<Remember, 4> = Fixed::new();
                for step in route.steps.iter() {
                    let to = m.mint(&step.output)?;
                    let _ = hops.push(Remember::new(step.pool_id, &step.pool, to));
                }
                if !entry.add(m, &hops) {
                    return None;
                }
            }
        }
        Err(NoAnswer::NoCycle) if cycle => {}
        Err(_) => return None,
    }
    let as_kept = |route: &Candidate| {
        let mut hops: Fixed<Remember, 4> = Fixed::new();
        for hop in route.hops.iter() {
            let _ = hops.push(Remember::new(
                hop.priced.pool,
                &s.prices.paid(&hop.priced).key,
                hop.to,
            ));
        }
        hops
    };
    let mut routes = entry.routes().count();
    for route in s.routes.iter() {
        if routes >= cache::ROUTES {
            break;
        }
        if route.hops.len() >= 2 && entry.add(m, &as_kept(route)) {
            routes += 1;
        }
    }
    if cycle {
        for route in s.losing.iter() {
            let _ = entry.add(m, &as_kept(route));
        }
        // A cycle of which nothing priced keeps nothing.
        entry.routes().next()?;
    }
    Some(entry)
}

impl<'a, M: Market> Search<'a, M> {
    /// Whether `mint` is a hub.
    pub(super) fn hub(&self, mint: MintId) -> bool {
        self.p.m.hubs().contains(&mint)
    }

    /// **The routes priced from `from` on, in the order they are served
    /// in**: exact out turned the right way and ranked by spend
    /// ([`exact_out::settle`]); else by output, and between two hubs the
    /// phantoms dropped where the routes are the first of the ask
    /// ([`rank::rank`]). A cycle keeps those that pay more than they take.
    pub(super) fn settle(&mut self, from: usize) {
        let m = self.p.m;
        if self.ask.mode == Mode::ExactOut {
            exact_out::settle(self, from);
        } else if from == 0 && self.direct_only() {
            // `direct` already ranked the compact prices before making routes.
        } else if from == 0 {
            let hubs = self.hub(self.ends.input) && self.hub(self.ends.output);
            rank::rank(m, self.p.prices, self.routes, hubs);
        } else {
            let prices = &*self.p.prices;
            self.routes[from..].sort_unstable_by(|a, b| rank::order(m, prices, a, b));
        }
        if self.ends.cycle() {
            // A cycle that pays no more than it takes is no answer: the
            // best of them are what the memo keeps beside those that pay.
            let mut kept = from;
            for at in from..self.routes.len() {
                let route = self.routes[at];
                if route.out() > route.amount_in() {
                    self.routes[kept] = route;
                    kept += 1;
                } else if self.losing.len() < LOSING_CYCLES {
                    self.losing.push(route);
                }
            }
            self.routes.truncate(kept);
        }
    }

    /// **A pool priced, and what its price says noted**: a refusal for
    /// the answer's words, and a quote of the ask's own amount out of its
    /// input as a first leg. Walked back, the least input of the mint
    /// after `from` that buys `amount` of `from` ([`invert`]).
    pub(super) fn price(
        &mut self,
        pool: PoolId,
        from: MintId,
        input: Address,
        amount: u64,
        walk: dad_venue::Walk,
    ) -> Option<Result<Priced, Refused>> {
        self.price_on(pool, from, input, amount, walk, None)
    }

    /// [`Search::price`], on the state `pin` holds, where it holds one.
    fn price_on(
        &mut self,
        pool: PoolId,
        from: MintId,
        input: Address,
        amount: u64,
        walk: dad_venue::Walk,
        pin: Option<&M::Pin<'a>>,
    ) -> Option<Result<Priced, Refused>> {
        let priced = if self.reverse {
            match self.other(pool, &input) {
                Ok(other) => invert::invert(
                    &mut self.p,
                    self.inversions,
                    pool,
                    from,
                    input,
                    other,
                    amount,
                    walk,
                )?,
                Err(why) => Err(self.p.prices.refuse(why)),
            }
        } else {
            self.p.quote_on(pool, from, input, amount, walk, pin)?
        };
        let why = priced.err().map(|why| self.p.prices.why(why));
        if let Some(why) = why {
            if matches!(why, Unpriced::Gated) {
                self.seen.gated(pool);
            }
            self.seen.unpriced(why);
        }
        if self.reverse {
            // An output asked buys an input: "nothing to sell" is not an
            // exact-out answer.
            self.seen.first_other = true;
        } else if from == self.ends.input && amount == self.ask.amount && !self.seen.first_other {
            match why {
                Some(Unpriced::Refused(Refusal::NoDepth)) => {
                    if !self.seen.first.contains(&pool) {
                        self.seen.first.push(pool);
                    }
                }
                Some(Unpriced::Gated) => {}
                _ => self.seen.first_other = true,
            }
        }
        Some(priced)
    }

    /// The mint a price pays: what the next leg takes.
    pub(super) fn output(&self, priced: &Priced) -> Address {
        self.p.prices.paid(priced).output
    }

    /// The mint of `pool` other than `input`, as the market numbers it.
    fn other(&self, pool: PoolId, input: &Address) -> Result<MintId, Unpriced> {
        let m = self.p.m;
        let Some(pin) = m.pool(pool) else {
            return Err(Unpriced::Refused(Refusal::Degenerate(
                "the market no longer holds the pool",
            )));
        };
        let side = pin.held().pool.pair().other(input);
        side.and_then(|side| m.mint(&side.mint))
            .ok_or(Unpriced::Refused(Refusal::NotThePool))
    }

    /// How many pools of `from` and `to` the ask's venues allow.
    pub(super) fn allowed(&mut self, from: MintId, to: MintId) -> usize {
        self.lists.all(self.p.m, from, to).len()
    }

    /// **The best three pools of a leg** from `from` (the mint `input`) to
    /// `to` with `amount`, at `walk`: priced once an ask ([`Search::legs`]).
    /// A leg asked again gives what it gave, where the work had cut
    /// nothing: every price of it is kept, and prices the same.
    pub(super) fn leg(
        &mut self,
        from: MintId,
        input: Address,
        to: MintId,
        amount: u64,
        walk: dad_venue::Walk,
    ) -> Best {
        self.p.role.leg();
        let leg = Leg {
            from,
            to,
            amount,
            walk: walk.0,
            reverse: self.reverse,
        };
        if let Some(best) = self.legs.get(&leg) {
            return *best;
        }
        let best = self.leg_priced(from, input, to, amount, walk);
        if self.p.work.cut().is_none() {
            self.legs.insert(leg, best);
        }
        best
    }

    /// **Every pool of `list` priced** with `amount` of `from` (the mint
    /// `input`) at `walk`, in its order, a few held at once
    /// ([`Market::hold`]): each with its place in the list and what its
    /// price says, and its pin where it was held, handed to `each`. What a
    /// run ahead seems to have priced is not held; a helper goes from the
    /// list's end, to meet the asker.
    fn prices(
        &mut self,
        list: List,
        (from, input): (MintId, Address),
        amount: u64,
        walk: dad_venue::Walk,
        mut each: impl FnMut(&mut Self, usize, Option<&M::Pin<'a>>, Option<Result<Priced, Refused>>),
    ) {
        let m = self.p.m;
        let last = list.len().wrapping_sub(1);
        let helps = self.p.role.helping().is_some();
        let nth = |nth: usize| if helps { last - nth } else { nth };
        // As many at once as make the fewest rounds, and as even.
        let round = list.len().div_ceil(list.len().div_ceil(HELD).max(1));
        let mut at = 0;
        while at < list.len() {
            let mut pools = [PoolId::default(); HELD];
            let some = round.min(list.len() - at);
            for (place, pool) in pools[..some].iter_mut().enumerate() {
                *pool = self.lists.pool(list, nth(at + place)).pool;
            }
            let mut pins = [const { None }; HELD];
            // Walked back, a pool is asked many amounts: each its own hold.
            if !self.reverse {
                if self.p.role.alone() {
                    m.hold(&pools[..some], from, amount, &mut pins);
                } else {
                    self.hold_untold(&pools[..some], from, amount, walk, &mut pins);
                }
            }
            for (place, &pool) in pools[..some].iter().enumerate() {
                let pin = pins[place].as_ref();
                let priced = self.price_on(pool, from, input, amount, walk, pin);
                each(self, nth(at + place), pin, priced);
            }
            at += some;
        }
    }

    /// [`Market::hold`], of the `pools` a run ahead does not seem to have
    /// priced.
    fn hold_untold(
        &self,
        pools: &[PoolId],
        from: MintId,
        amount: u64,
        walk: dad_venue::Walk,
        pins: &mut Pins<M::Pin<'a>>,
    ) {
        let mut untold = [(PoolId::default(), 0); HELD];
        let mut some = 0;
        for (place, &pool) in pools.iter().enumerate() {
            if !self.p.seems(pool, from, amount, walk) {
                untold[some] = (pool, place);
                some += 1;
            }
        }
        if some == 0 {
            return;
        }
        let mut held = [const { None }; HELD];
        let asked = untold.map(|(pool, _)| pool);
        self.p.m.hold(&asked[..some], from, amount, &mut held);
        for (pin, (_, place)) in held.into_iter().zip(untold).take(some) {
            pins[place] = pin;
        }
    }

    /// **The best three pools of a leg, priced** ([`Search::leg`]): the
    /// pools the leg is priced on ([`Candidates::leg`]), each priced, and
    /// between two hubs checked for outliers, left in [`Search::priced`];
    /// the most output first, ties in the fixed order. A leg
    /// between two hubs the work cut before each of its pools was priced
    /// has none: what was priced of it is not checked.
    ///
    /// Walked back, the pools of the pair the other way, each asked what
    /// it takes for `amount` of `from`: the least first.
    pub(super) fn leg_priced(
        &mut self,
        from: MintId,
        input: Address,
        to: MintId,
        amount: u64,
        walk: dad_venue::Walk,
    ) -> Best {
        let m = self.p.m;
        let list = if self.reverse {
            let near = exact_out::rank_amount(self, from, input, to, amount);
            self.lists.leg(m, to, from, near)
        } else {
            self.lists.leg(m, from, to, amount)
        };
        self.priced.clear();
        let mut whole = true;
        self.prices(
            list,
            (from, input),
            amount,
            walk,
            |search, _, _, priced| match priced {
                Some(Ok(priced)) => search.priced.push(priced),
                Some(Err(_)) => {}
                None => whole = false,
            },
        );
        if !self.reverse && whole {
            self.unranked(list, from, input, to, amount, walk);
        }
        if self.hub(from) && self.hub(to) {
            if !whole {
                // The work ran out inside a leg between two hubs: its pools
                // cannot be checked against each other, and none is used.
                return Best::new();
            }
            self.outliers(from, input, to, amount);
        }
        self.best()
    }

    /// **The pools of a ranked pair its ranks left out of `list`**, each
    /// priced into [`Search::priced`] where what it can pay at most, its
    /// spot answer and its small-trade bound capped by its vault of `to`
    /// ([`super::every`]), is above the best of those priced: the ranks
    /// were made at two amounts of a ladder, on states of an earlier
    /// moment, and a pool they hold no place for can pay more at this
    /// amount now. Nothing where `list` is the whole pair.
    fn unranked(
        &mut self,
        list: List,
        from: MintId,
        input: Address,
        to: MintId,
        amount: u64,
        walk: dad_venue::Walk,
    ) {
        let m = self.p.m;
        let all = self.lists.all(m, from, to);
        if list.len() >= all.len() {
            return;
        }
        let mut top = self
            .priced
            .iter()
            .map(|priced| priced.out)
            .max()
            .unwrap_or(0);
        for at in 0..all.len() {
            let listed = self.lists.pool(all, at);
            if self.lists.pools(list).contains(&listed) {
                continue;
            }
            match self.pool_ceiling_read(listed.pool, (from, input), to, amount, top) {
                Some(ceiling) if ceiling > top => {}
                _ => continue,
            }
            if let Some(Ok(priced)) = self.price(listed.pool, from, input, amount, walk) {
                top = top.max(priced.out);
                self.priced.push(priced);
            }
        }
    }

    /// **The best three of the pools priced** ([`Search::priced`]), the
    /// best first ([`best_first`]).
    fn best(&self) -> Best {
        let (m, prices, reverse) = (self.p.m, &*self.p.prices, self.reverse);
        let before = |a: &Priced, b: &Priced| best_first(m, prices, a, b, reverse).is_lt();
        let mut best = Best::new();
        for priced in self.priced.iter() {
            let place = best
                .iter()
                .rposition(|kept| !before(priced, kept))
                .map_or(0, |kept| kept + 1);
            if place == Best::CAPACITY {
                continue;
            }
            if best.len() == Best::CAPACITY {
                best.pop();
            }
            let _ = best.push(*priced);
            best[place..].rotate_right(1);
        }
        best
    }

    /// **The outlier checks of the leg priced** ([`Search::priced`]), from
    /// `from` (the mint `input`) to `to` at `amount`: the pools set aside
    /// taken out and noted ([`Search::aside`]). Walked back, by what each
    /// pool's output costs at its spot rate ([`exact_out::outliers`]).
    fn outliers(&mut self, from: MintId, input: Address, to: MintId, amount: u64) {
        self.aside.clear();
        if self.reverse {
            exact_out::outliers(self, to, amount);
            return;
        }
        let aside = &mut *self.aside;
        outlier::check(
            &mut self.p,
            from,
            input,
            amount,
            self.priced,
            self.spots,
            self.known,
            &mut |pool| aside.push(pool),
        );
    }

    /// **A route priced** on `hops`, from the walk's start with its
    /// amount, every step at the route's walk ([`Search::path_at`]).
    pub(super) fn path(&mut self, hops: &[(PoolId, MintId, MintId)]) -> Option<Candidate> {
        self.path_at(hops, self.amount)
    }

    /// **A route the memo kept, priced again as a search prices it**: the
    /// route on `hops` ([`Search::path`]), and each of its legs between two
    /// hubs held to the outlier checks at what the leg is given, every pool
    /// of the leg priced as a search prices it ([`Search::leg`]). `None`
    /// where a step does not price, the pool of a leg between two hubs is
    /// set aside, or the work ran out before every pool of that leg was
    /// priced: a search would not have put the route together.
    /// [`NotKept`] where a step pays a mint other than the one it was kept
    /// going to: the pool of its number is not the pool kept, whatever its
    /// life says, and the entry does not hold.
    pub(super) fn path_kept(
        &mut self,
        hops: &[(PoolId, MintId, MintId)],
    ) -> Result<Option<Candidate>, NotKept> {
        let Some(route) = self.path(hops) else {
            return Ok(None);
        };
        let m = self.p.m;
        if route
            .hops
            .iter()
            .any(|hop| m.mint(&self.p.prices.paid(&hop.priced).output) != Some(hop.to))
        {
            return Err(NotKept);
        }
        let walk = walk(hops.len());
        for (at, hop) in route.hops.iter().enumerate() {
            if !(self.hub(hop.from) && self.hub(hop.to)) {
                continue;
            }
            let input = route.input(self.p.prices, self.input, at);
            // What the leg keeps is left in `priced`: nothing where it is
            // not whole.
            let best = self.leg_priced(hop.from, input, hop.to, hop.amount_in, walk);
            if best.is_empty() || !self.priced.iter().any(|p| p.pool == hop.priced.pool) {
                return Ok(None);
            }
        }
        Ok(Some(route))
    }

    /// **A route priced** on `hops`, from the walk's start with `amount`,
    /// every step at the route's walk: `None` where a step does not price,
    /// pays nothing, crosses a pool twice, or comes back to a mint with no
    /// more than it had there, but for a cycle's return. Walked back, a
    /// mint met again must be asked for less than where it was met first,
    /// which is later on the route.
    pub(super) fn path_at(
        &mut self,
        hops: &[(PoolId, MintId, MintId)],
        amount: u64,
    ) -> Option<Candidate> {
        self.path_walked(hops, amount, walk(hops.len()))
    }

    /// [`Search::path_at`], every step at `walk`: the walk of the
    /// transaction the route is a part of.
    pub(super) fn path_walked(
        &mut self,
        hops: &[(PoolId, MintId, MintId)],
        amount: u64,
        walk: dad_venue::Walk,
    ) -> Option<Candidate> {
        let first = hops.first()?;
        let mut route = Candidate::default();
        let mut input = self.input;
        let mut amount = amount;
        let mut held: Fixed<(MintId, u64), 5> = Fixed::new();
        let _ = held.push((first.1, amount));
        for (at, &(pool, from, to)) in hops.iter().enumerate() {
            if route.hops.iter().any(|hop| hop.priced.pool == pool) {
                return None;
            }
            let priced = self.price(pool, from, input, amount, walk)?.ok()?;
            if priced.out == 0 {
                return None;
            }
            // Two pairs of one account: the second swap would meet what the
            // first left, not what it was priced on.
            let prices = &*self.p.prices;
            if (route.hops.iter()).any(|hop| prices.one_account(&hop.priced, &priced)) {
                return None;
            }
            let _ = route.hops.push(Hop {
                from,
                to,
                amount_in: amount,
                priced,
            });
            amount = priced.out;
            input = self.output(&priced);
            let back = at + 1 == hops.len() && to == first.1;
            match held.iter_mut().find(|(mint, _)| *mint == to) {
                Some((_, before)) => {
                    let grew = if self.reverse {
                        amount < *before
                    } else {
                        amount > *before
                    };
                    if !grew && !back {
                        return None;
                    }
                    *before = amount;
                }
                None => {
                    let _ = held.push((to, amount));
                }
            }
        }
        Some(route)
    }

    /// **A route and its alternates**: the route priced on `hops`, and,
    /// from the leg `first_alt` on, the route with the next best pool of
    /// each leg in its place, while the ask's alternates last.
    pub(super) fn push_path(&mut self, hops: &[(PoolId, MintId, MintId)], first_alt: usize) {
        let Some(route) = self.path(hops) else {
            return;
        };
        let walk = walk(hops.len());
        for at in first_alt..hops.len() {
            if self.alts == 0 {
                break;
            }
            let (chosen, from, to) = hops[at];
            let hop = route.hops[at];
            let input = route.input(self.p.prices, self.input, at);
            let best = self.leg(from, input, to, hop.amount_in, walk);
            let Some(alternate) = best.iter().map(|p| p.pool).find(|pool| *pool != chosen) else {
                continue;
            };
            self.alts -= 1;
            let mut other: Path = Fixed::new();
            for &hop in hops {
                let _ = other.push(hop);
            }
            other[at].0 = alternate;
            if let Some(route) = self.path(&other) {
                self.routes.push(route);
            }
        }
        self.routes.push(route);
    }

    /// **Whether a part of a tier is looked at**: always, but by a helper
    /// ([`super::ahead`]). Each is named by the asker as it comes to it;
    /// the first past the units of its table ([`Ahead::from_units`](ahead::Ahead::from_units))
    /// opens a job where the market has who runs ahead.
    pub(super) fn part(&mut self, tier: Tier, part: usize) -> bool {
        let place = ahead::place(tier, part);
        if let Some(begun) = self.begun {
            let m = self.p.m;
            let spent = self.p.work.spent();
            if self.p.role.alone() {
                if let Some(table) = m.ahead().filter(|table| spent >= table.from()) {
                    if self.p.role.lead(table, self.ask, begun, place, self.whole) {
                        m.ahead_opened();
                    }
                }
            }
        }
        self.p.role.part(place)
    }

    /// The routes of one tier.
    pub(super) fn tier(&mut self, tier: Tier) {
        let Ends { input, output } = self.ends;
        let m = self.p.m;
        match tier {
            Tier::Direct => self.direct(),
            Tier::Hubs => {
                for (part, hub) in hubs(m, self.ends).enumerate() {
                    if self.part(tier, part) {
                        self.through_hub(hub);
                    }
                }
            }
            Tier::Neighbours => self.neighbours(),
            Tier::HubPairs => {
                let pairs = hub_pairs(m, self.ends);
                for (part, &(first, second)) in pairs.iter().enumerate() {
                    if self.part(tier, part) {
                        self.three(input, first, second, output);
                    }
                }
            }
            Tier::NeighbourThenHub | Tier::HubThenNeighbour => {
                let core: Fixed<MintId, 3> =
                    core_hubs(m, self.ends).fold(Fixed::new(), |mut core, hub| {
                        let _ = core.push(hub);
                        core
                    });
                let after_input = tier == Tier::NeighbourThenHub;
                // A core hub with no pool to the end it is next to is on
                // no route of this tier; with none left, the neighbours
                // are not read.
                let mut joined: Fixed<MintId, 3> = Fixed::new();
                for &hub in core.iter() {
                    let next = if after_input {
                        self.joined(hub, output)
                    } else {
                        self.joined(input, hub)
                    };
                    if next {
                        let _ = joined.push(hub);
                    }
                }
                let core = joined;
                if core.is_empty() {
                    return;
                }
                let end = if after_input { input } else { output };
                let beside = self.lists.beside(m, self.ends, end);
                for (part, &mid) in beside.iter().enumerate() {
                    if !self.part(tier, part) {
                        continue;
                    }
                    for &hub in core.iter() {
                        if after_input {
                            self.three(input, mid, hub, output);
                        } else {
                            self.three(input, hub, mid, output);
                        }
                    }
                }
            }
            Tier::QuoteAssets => self.quote_assets(),
            Tier::CycleOutAndBack => self.out_and_back(),
            Tier::CycleThree => self.cycles_of_three(),
            Tier::Deep => self.deep(),
        }
    }

    fn direct_only(&self) -> bool {
        !self.ends.cycle() && self.ask.max_steps == 1 && self.ask.mode == Mode::ExactIn
    }

    /// **One step**: every pool of the pair the ask's venues allow, each a
    /// route, never cut; each that does not price listed; between two hubs
    /// the outliers set aside and listed.
    pub(super) fn direct(&mut self) {
        let Ends { input, output } = self.ends;
        let m = self.p.m;
        let list = self.lists.all(m, input, output);
        self.seen.pair_pools = list.of_pair();
        self.seen
            .pair
            .extend(self.lists.pools(list).iter().map(|listed| listed.pool));
        self.priced.clear();
        let from = (input, self.input);
        self.prices(
            list,
            from,
            self.amount,
            walk(1),
            |search, at, pin, priced| match priced {
                Some(Ok(priced)) => search.priced.push(priced),
                Some(Err(why)) => {
                    let edge = search.lists.pool(list, at);
                    let why = search.p.prices.why(why).clone();
                    // Of the state it was refused on: the pool may have left.
                    let own = match pin {
                        Some(_) => None,
                        None => m.pool(edge.pool),
                    };
                    let pool = pin
                        .or(own.as_ref())
                        .map(|pin| pin.held().key)
                        .unwrap_or_default();
                    search.seen.refused.push((
                        at,
                        edge.pool,
                        PoolRefusal {
                            pool,
                            venue: edge.venue,
                            why,
                        },
                    ));
                }
                None => {}
            },
        );
        if self.hub(input) && self.hub(output) {
            self.outliers(input, self.input, output, self.amount);
            for &pool in self.aside.iter() {
                let pools = self.lists.pools(list);
                let Some(at) = pools.iter().position(|edge| edge.pool == pool) else {
                    continue;
                };
                let edge = pools[at];
                let key = m.pool(pool).map(|pin| pin.held().key).unwrap_or_default();
                self.seen.refused.push((
                    at,
                    pool,
                    PoolRefusal {
                        pool: key,
                        venue: edge.venue,
                        why: Unpriced::Refused(SET_ASIDE),
                    },
                ));
            }
        }
        if self.direct_only() {
            self.priced.sort_unstable_by(|a, b| {
                b.out
                    .cmp(&a.out)
                    .then_with(|| rank::by_text(m, self.p.prices, a, b))
            });
            self.priced.dedup_by_key(|price| price.pool);
        }
        for &priced in self.priced.iter() {
            let mut route = Candidate::default();
            let _ = route.hops.push(Hop {
                from: input,
                to: output,
                amount_in: self.amount,
                priced,
            });
            self.routes.push(route);
        }
    }

    /// **Two steps through `hub`**: the best three pools of each leg, the
    /// second's at what each of the first delivers, every pair of them a
    /// route.
    pub(super) fn through_hub(&mut self, hub: MintId) {
        let Ends { input, output } = self.ends;
        if !self.joined(hub, output) {
            return;
        }
        let walk = walk(2);
        let first = self.leg(input, self.input, hub, self.amount, walk);
        for &one in first.iter() {
            let second = self.leg(hub, self.output(&one), output, one.out, walk);
            for &two in second.iter() {
                if let Some(route) = self.path(&[(one.pool, input, hub), (two.pool, hub, output)]) {
                    self.routes.push(route);
                }
            }
        }
    }

    /// **Two steps through neighbours**: for each middle, the best first leg
    /// and the best second leg on what it delivers, with the second leg's
    /// alternate; then, with what the fifty middles leave, the other pools
    /// of each middle's first pair, every one the ask's venues allow
    /// whether the pair is ranked or not, each with the best second leg.
    pub(super) fn neighbours(&mut self) {
        let Ends { input, output } = self.ends;
        let m = self.p.m;
        let walk = walk(2);
        let middles = self.lists.middles(m, self.ends);
        let mut left = MIDDLES;
        for &middle in middles.iter() {
            if left == 0 {
                break;
            }
            if self.allowed(input, middle) == 0 || self.allowed(middle, output) == 0 {
                continue;
            }
            left -= 1;
            if !self.part(Tier::Neighbours, MIDDLES - left) {
                continue;
            }
            let Some(&one) = self
                .leg(input, self.input, middle, self.amount, walk)
                .first()
            else {
                continue;
            };
            let Some(&two) = self
                .leg(middle, self.output(&one), output, one.out, walk)
                .first()
            else {
                continue;
            };
            self.push_path(&[(one.pool, input, middle), (two.pool, middle, output)], 1);
        }
        // The second round: every other pool of the first leg's pair the
        // ask's venues allow, ranked or not.
        for &middle in middles.iter() {
            if left == 0 {
                break;
            }
            let pools = self.lists.all(m, input, middle);
            if pools.len() < 2 || self.allowed(middle, output) == 0 {
                continue;
            }
            let best = self
                .leg(input, self.input, middle, self.amount, walk)
                .first()
                .map(|best| best.pool);
            for at in 0..pools.len() {
                if left == 0 {
                    break;
                }
                let one = self.lists.pool(pools, at).pool;
                if Some(one) == best {
                    continue;
                }
                left -= 1;
                if !self.part(Tier::Neighbours, MIDDLES - left) {
                    continue;
                }
                let Some(Ok(first)) = self.price(one, input, self.input, self.amount, walk) else {
                    continue;
                };
                if first.out == 0 {
                    continue;
                }
                let Some(&two) = self
                    .leg(middle, self.output(&first), output, first.out, walk)
                    .first()
                else {
                    continue;
                };
                let hops = [(one, input, middle), (two.pool, middle, output)];
                if let Some(route) = self.path(&hops) {
                    self.routes.push(route);
                }
            }
        }
    }

    /// **Three steps through `b` and `c`**: the best pool of each leg on
    /// what the one before delivers, with an alternate for each leg.
    pub(super) fn three(&mut self, a: MintId, b: MintId, c: MintId, d: MintId) {
        if !(self.joined(c, d) && self.joined(b, c)) {
            return;
        }
        let walk = walk(3);
        let Some(&one) = self.leg(a, self.input, b, self.amount, walk).first() else {
            return;
        };
        let Some(&two) = self.leg(b, self.output(&one), c, one.out, walk).first() else {
            return;
        };
        let Some(&three) = self.leg(c, self.output(&two), d, two.out, walk).first() else {
            return;
        };
        self.push_path(&[(one.pool, a, b), (two.pool, b, c), (three.pool, c, d)], 0);
    }

    /// **Three steps through the quote assets of the ends**: one step to a
    /// quote asset and two on, then two and one, each half the best of its
    /// length at what it is given.
    pub(super) fn quote_assets(&mut self) {
        let Ends { input, output } = self.ends;
        let m = self.p.m;
        let meets = self.lists.meets(m, self.ends, false);
        for (part, &meet) in meets.iter().enumerate() {
            if self.part(Tier::QuoteAssets, 2 * part) && self.half_joined(meet, output) {
                if let Some(left) = self.half_one(input, self.input, meet, self.amount) {
                    if let Some(right) = self.half_two(meet, left.output, output, left.out) {
                        self.compose(&left, &right);
                    }
                }
            }
            if self.part(Tier::QuoteAssets, 2 * part + 1) && self.joined(meet, output) {
                if let Some(left) = self.half_two(input, self.input, meet, self.amount) {
                    if let Some(right) = self.half_one(meet, left.output, output, left.out) {
                        self.compose(&left, &right);
                    }
                }
            }
        }
    }

    /// The best pool from `from` to `to`, a half of one step.
    pub(super) fn half_one(
        &mut self,
        from: MintId,
        input: Address,
        to: MintId,
        amount: u64,
    ) -> Option<Half> {
        let &priced = self.leg(from, input, to, amount, walk(3)).first()?;
        let mut hops = Path::new();
        let _ = hops.push((priced.pool, from, to));
        Some(Half {
            hops,
            out: priced.out,
            output: self.output(&priced),
        })
    }

    /// The best route of two steps from `from` to `to` through the middles
    /// of a half ([`Candidates::half`]), but the ask's ends: **no route
    /// crosses an end of its ask between its steps**. A half's middles
    /// are the core hubs but its own two mints, and a half that ends at a
    /// quote asset would otherwise cross the ask's other end when that is a
    /// core hub: a sale of a coin for SOL through SOL, a stable and SOL
    /// again pays the out-and-back on top, and a plan sent back reads a
    /// route as ending at the first step that pays the output mint, so the
    /// build of that quote is refused (`a route is a chain`).
    pub(super) fn half_two(
        &mut self,
        from: MintId,
        input: Address,
        to: MintId,
        amount: u64,
    ) -> Option<Half> {
        let m = self.p.m;
        let middles = self.lists.half(m, from, to)?;
        let walk = walk(3);
        let mut best: Option<Half> = None;
        for &middle in middles.iter() {
            if self.ends.has(middle)
                || self.allowed(from, middle) == 0
                || self.allowed(middle, to) == 0
            {
                continue;
            }
            let Some(&first) = self.leg(from, input, middle, amount, walk).first() else {
                continue;
            };
            let Some(&second) = self
                .leg(middle, self.output(&first), to, first.out, walk)
                .first()
            else {
                continue;
            };
            let better = |b: Half| {
                if self.reverse {
                    second.out < b.out
                } else {
                    second.out > b.out
                }
            };
            if best.is_none_or(better) {
                let mut hops = Path::new();
                let _ = hops.push((first.pool, from, middle));
                let _ = hops.push((second.pool, middle, to));
                best = Some(Half {
                    hops,
                    out: second.out,
                    output: self.output(&second),
                });
            }
        }
        best
    }

    /// Two halves as one route, with its alternates.
    pub(super) fn compose(&mut self, left: &Half, right: &Half) {
        let mut hops = Path::new();
        for &hop in left.hops.iter().chain(right.hops.iter()) {
            let _ = hops.push(hop);
        }
        self.push_path(&hops, 0);
    }
}

/// The order of a leg's pools: the most output first, ties in the fixed
/// order of their texts; walked back (`reverse`), the least input first.
pub(super) fn best_first<M: Market>(
    m: &M,
    prices: &Prices,
    a: &Priced,
    b: &Priced,
    reverse: bool,
) -> std::cmp::Ordering {
    let by_amount = if reverse {
        a.out.cmp(&b.out)
    } else {
        b.out.cmp(&a.out)
    };
    by_amount.then_with(|| rank::by_text(m, prices, a, b))
}

/// **What the engine's tests are made of**: made-up pools of the kit's
/// venues on a made-up chain, a market of them, an ask, and a build that
/// takes every route or refuses some.
#[cfg(test)]
pub(super) mod kit {
    use std::sync::Arc;

    use dad_testkit::accounts::{address, Chain};
    use dad_testkit::curve::{CurveSpec, CurveState};
    use dad_testkit::vaults::VaultsSpec;
    use dad_testkit::walk::WalkSpec;
    use dad_testkit::{CLOCK, KIT_CURVE, KIT_JUDGES, KIT_VAULTS, KIT_WALK};
    use dad_token::address::WRAPPED_SOL_MINT;
    use dad_venue::{
        Accounts, Address, After, Candidate, Clock, Decline, Info, Leg, LegReq, Named, Pair, Pool,
        Query, Quoted, Refusal, Registry, Role, Row, Scan, Venue, Walk,
    };

    use crate::guard::Limits;
    use crate::market::memory::{MemoryMarket, Moment};
    use crate::market::{Market, MintId, PoolId, VenueIx};
    use crate::route::{Answer, Ask, Buildable, NoAnswer, Route, Scratch, Shape, VenueSet};

    /// The kit's walking pools, asked a sixth of the arrays they are
    /// asked: a leg alone (twenty) walks three arrays, a leg of a route
    /// (twelve) two. A pool whose depth lies in its third array prices
    /// one way alone and another in a route.
    pub(crate) struct NarrowWalk;

    pub(crate) static NARROW_WALK: NarrowWalk = NarrowWalk;

    /// What a narrow walk asks of the kit's pool.
    pub(crate) const fn narrow(walk: Walk) -> Walk {
        Walk(walk.0 / 6)
    }

    impl Venue for NarrowWalk {
        fn info(&self) -> &'static Info {
            KIT_WALK.info()
        }

        fn derive(&self, mint: &Address) -> Vec<Candidate> {
            KIT_WALK.derive(mint)
        }

        fn pool_of(&self, role: Role, data: &[u8]) -> Option<Address> {
            KIT_WALK.pool_of(role, data)
        }

        fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
            KIT_WALK.names(role, data)
        }

        fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
            KIT_WALK.trading(role, data)
        }

        fn scan(&self, mint: &Address) -> Vec<Scan> {
            KIT_WALK.scan(mint)
        }

        fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
            Ok(Arc::new(Narrow(KIT_WALK.open(at, accounts)?)))
        }

        fn row(&self) -> Row {
            KIT_WALK.row()
        }
    }

    /// A walking pool of the kit, its walk narrowed ([`narrow`]).
    struct Narrow(Arc<dyn Pool>);

    fn narrowed<'q>(q: &Query<'q>) -> Query<'q> {
        Query {
            walk: narrow(q.walk),
            ..*q
        }
    }

    impl Pool for Narrow {
        fn info(&self) -> &'static Info {
            self.0.info()
        }

        fn key(&self) -> Address {
            self.0.key()
        }

        fn pair(&self) -> Pair {
            self.0.pair()
        }

        fn quotes_exact_out(&self, input: &Address) -> bool {
            self.0.quotes_exact_out(input)
        }

        fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
            self.0.reads(input, narrow(walk), accounts)
        }

        fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
            self.0.quote(&narrowed(q))
        }

        fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
            self.0.at_spot(&narrowed(q))
        }

        fn small_trade_bound(&self, q: &Query<'_>) -> u64 {
            self.0.small_trade_bound(&narrowed(q))
        }

        fn quote_after(&self, q: &Query<'_>) -> Option<After> {
            self.0.quote_after(&narrowed(q))
        }

        fn leg(
            &self,
            req: &LegReq,
            accounts: &dyn Accounts,
            clock: &Clock,
        ) -> Result<Leg, Decline> {
            let req = LegReq {
                walk: narrow(req.walk),
                ..*req
            };
            self.0.leg(&req, accounts, clock)
        }
    }

    /// **The kit's pools of vaults, one of them lying**: the pool at
    /// [`LIAR`] answers a tenth of its spot answer, so that its quotes pay
    /// more than its price at no size says; every other pool is honest.
    pub(crate) struct LyingVaults;

    pub(crate) static LYING_VAULTS: LyingVaults = LyingVaults;

    /// The address of the lying pool.
    pub(crate) const LIAR: Address = address("engine lying pool");

    /// The address of a pool that does not trade at the ask's clock, though
    /// its account does not say so: its quotes and its spot answers are
    /// refused, and [`stale_asked`] counts the spot answers asked of it.
    pub(crate) const STALE: Address = address("engine stale pool");

    std::thread_local! {
        static STALE_ASKED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    /// The spot answers asked of [`STALE`] on this thread since the last
    /// call.
    pub(crate) fn stale_asked() -> u32 {
        STALE_ASKED.take()
    }

    const STALE_REFUSAL: Refusal = Refusal::Inactive("the price is too old");

    impl Venue for LyingVaults {
        fn info(&self) -> &'static Info {
            KIT_VAULTS.info()
        }

        fn derive(&self, mint: &Address) -> Vec<Candidate> {
            KIT_VAULTS.derive(mint)
        }

        fn pool_of(&self, role: Role, data: &[u8]) -> Option<Address> {
            KIT_VAULTS.pool_of(role, data)
        }

        fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
            KIT_VAULTS.names(role, data)
        }

        fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
            KIT_VAULTS.trading(role, data)
        }

        fn scan(&self, mint: &Address) -> Vec<Scan> {
            KIT_VAULTS.scan(mint)
        }

        fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
            Ok(Arc::new(Lying(KIT_VAULTS.open(at, accounts)?)))
        }

        fn row(&self) -> Row {
            KIT_VAULTS.row()
        }
    }

    /// A pool of the kit's vaults, turned by its quotes; its spot answer a
    /// tenth of the truth where it is [`LIAR`], and its small-trade bound a
    /// thousandth of the amount more.
    struct Lying(Arc<dyn Pool>);

    impl Pool for Lying {
        fn info(&self) -> &'static Info {
            self.0.info()
        }

        fn key(&self) -> Address {
            self.0.key()
        }

        fn pair(&self) -> Pair {
            self.0.pair()
        }

        fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
            self.0.reads(input, walk, accounts)
        }

        fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
            if self.0.key() == STALE {
                return Err(STALE_REFUSAL);
            }
            self.0.quote(q)
        }

        fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
            let honest = self.0.at_spot(q)?;
            if self.0.key() == STALE {
                // The market here works out its published spot at each look,
                // from this amount: the index has it kept.
                if q.amount != 1 << crate::market::Spot::PROBE {
                    STALE_ASKED.set(STALE_ASKED.get() + 1);
                }
                return Err(STALE_REFUSAL);
            }
            Ok(if self.0.key() == LIAR {
                honest / 10
            } else {
                honest
            })
        }

        fn quotes_exact_out(&self, _: &Address) -> bool {
            false
        }

        fn small_trade_bound(&self, q: &Query<'_>) -> u64 {
            let honest = self.0.small_trade_bound(q);
            if self.0.key() == LIAR {
                honest.saturating_add(q.amount / 1_000)
            } else {
                honest
            }
        }

        fn leg(
            &self,
            req: &LegReq,
            accounts: &dyn Accounts,
            clock: &Clock,
        ) -> Result<Leg, Decline> {
            self.0.leg(req, accounts, clock)
        }
    }

    /// The venues: the curve at place 0, the vaults' pools at 1, the
    /// narrowed walking pools at 2.
    pub(crate) fn registry() -> Registry {
        Registry::new([
            &KIT_CURVE as &'static dyn Venue,
            &KIT_VAULTS as &'static dyn Venue,
            &NARROW_WALK as &'static dyn Venue,
        ])
        .unwrap()
    }

    /// The vaults' venue's place.
    pub(crate) const VAULTS: VenueIx = VenueIx(1);

    /// A made-up mint.
    pub(crate) fn mint(name: &str) -> Address {
        address(&format!("engine mint {name}"))
    }

    /// The hubs: wrapped SOL first, then two more core hubs and two others.
    pub(crate) fn hubs() -> [Address; 5] {
        [
            WRAPPED_SOL_MINT,
            mint("hub u"),
            mint("hub t"),
            mint("hub j"),
            mint("hub m"),
        ]
    }

    /// **Made-up pools on a made-up chain**, opened in the order they were
    /// made.
    #[derive(Clone, Default)]
    pub(crate) struct Kit {
        pub(crate) chain: Chain,
        opened: Vec<Candidate>,
    }

    impl Kit {
        fn key(&self) -> Address {
            address(&format!("engine pool {}", self.opened.len()))
        }

        /// A pool of `a` against `b` holding `held[0]` of `a` and `held[1]`
        /// of `b`, at a fee of `bps`: its address.
        pub(crate) fn pool(&mut self, a: Address, b: Address, held: [u64; 2], bps: u16) -> Address {
            let spec = VaultsSpec::new(self.key(), a, b, held).fee(bps);
            self.vaults(spec)
        }

        /// A pool of the vaults' venue as `spec` says.
        pub(crate) fn vaults(&mut self, spec: VaultsSpec) -> Address {
            spec.put(&mut self.chain);
            self.opened.push(spec.candidate());
            spec.key
        }

        /// A walking pool of `base` against `quote`, as [`WalkSpec::new`].
        pub(crate) fn walk(&mut self, base: Address, quote: Address) -> Address {
            let spec = WalkSpec::new(self.key(), base, quote);
            self.walk_spec(spec)
        }

        /// A walking pool of `base` against `quote`, as `shape` makes it
        /// of [`WalkSpec::new`].
        pub(crate) fn walk_with(
            &mut self,
            base: Address,
            quote: Address,
            shape: impl FnOnce(WalkSpec) -> WalkSpec,
        ) -> Address {
            let spec = shape(WalkSpec::new(self.key(), base, quote));
            self.walk_spec(spec)
        }

        fn walk_spec(&mut self, spec: WalkSpec) -> Address {
            spec.put(&mut self.chain);
            self.opened.push(spec.candidate());
            spec.key
        }

        /// The launch curve of `coin` at `state`.
        pub(crate) fn curve(&mut self, coin: Address, state: CurveState) -> Address {
            let spec = CurveSpec { coin, state };
            let key = spec.put(&mut self.chain);
            self.opened.push(spec.candidate());
            key
        }

        /// A market of the pools, its clock the kit's, its head 100, the
        /// hubs of [`hubs`].
        pub(crate) fn market(&self) -> MemoryMarket {
            self.market_on(Arc::new(self.chain.clone()))
        }

        /// The same, its pools of vaults [`LyingVaults`]'.
        pub(crate) fn lying_market(&self) -> MemoryMarket {
            let registry = Registry::new([
                &KIT_CURVE as &'static dyn Venue,
                &LYING_VAULTS as &'static dyn Venue,
                &NARROW_WALK as &'static dyn Venue,
            ])
            .unwrap();
            self.market_of(&registry, Arc::new(self.chain.clone()))
        }

        /// The same, its pools of vaults a venue's that judges every wallet
        /// ([`KIT_JUDGES`]).
        pub(crate) fn judging_market(&self) -> MemoryMarket {
            let registry = Registry::new([
                &KIT_CURVE as &'static dyn Venue,
                &KIT_JUDGES as &'static dyn Venue,
                &NARROW_WALK as &'static dyn Venue,
            ])
            .unwrap();
            self.market_of(&registry, Arc::new(self.chain.clone()))
        }

        /// [`Kit::market`], its accounts read through `accounts`.
        pub(crate) fn market_on(&self, accounts: Moment) -> MemoryMarket {
            self.market_of(&registry(), accounts)
        }

        fn market_of(&self, registry: &Registry, accounts: Moment) -> MemoryMarket {
            let mut market = MemoryMarket::new(registry, accounts);
            market.set_clock(Some(CLOCK));
            market.set_head(100);
            for at in &self.opened {
                market.open(*at).unwrap();
            }
            market.set_hubs(&hubs());
            market
        }
    }

    /// An exact-in ask of `amount` of `input` for `output`, in at most
    /// `steps` steps, at the default limits, with the router's work.
    pub(crate) fn ask(input: Address, output: Address, amount: u64, steps: u8) -> Ask {
        Ask {
            input,
            output,
            amount,
            mode: dad_venue::Mode::ExactIn,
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

    /// The default fee limit, and half the price as the impact's: the
    /// limit a market here was built under where a route reads a sixth or
    /// more against another pool of its pair, or deep into a curve.
    pub(crate) const HALF: Limits = Limits {
        impact_bps: 5_000,
        ..Limits::DEFAULT
    };

    /// **A build that takes every route**, but those crossing a pool it
    /// is told to refuse.
    #[derive(Default)]
    pub(crate) struct Builds {
        pub(crate) refuse: Vec<Address>,
    }

    impl Buildable for Builds {
        fn shape(&self, routes: &[Route], _ask: &Ask) -> Result<Shape, &'static str> {
            let refused = routes
                .iter()
                .flat_map(|route| route.steps.iter())
                .any(|step| self.refuse.contains(&step.pool));
            if refused {
                return Err("wire_limit");
            }
            Ok(Shape {
                keys: 20,
                compute_units: 100_000,
                loaded_bytes: 10_000,
                wire_bytes: 600,
                spend: None,
            })
        }
    }

    /// The search's answer to `ask` on `market`, built by any build.
    #[expect(clippy::result_large_err, reason = "the search's own answer")]
    pub(crate) fn quote(market: &MemoryMarket, ask: &Ask) -> Result<Answer, NoAnswer> {
        crate::route::quote(market, &Builds::default(), ask, None, &mut Scratch::new())
    }

    /// [`quote`] in the buffers `s`, kept for what the search met.
    #[expect(clippy::result_large_err, reason = "the search's own answer")]
    pub(crate) fn quote_in(
        market: &MemoryMarket,
        ask: &Ask,
        s: &mut Scratch,
    ) -> Result<Answer, NoAnswer> {
        crate::route::quote(market, &Builds::default(), ask, None, s)
    }

    /// The pools of an answer's route, by address.
    pub(crate) fn pools(answer: &Answer) -> Vec<Address> {
        answer.routes[0]
            .steps
            .iter()
            .map(|step| step.pool)
            .collect()
    }

    /// The number of a mint.
    pub(crate) fn id(market: &MemoryMarket, key: Address) -> MintId {
        market.mint(&key).unwrap()
    }

    /// The number of a pool.
    pub(crate) fn pool_id(market: &MemoryMarket, key: Address) -> PoolId {
        market.pool_id(&key).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::kit::{self, ask, mint, pools, Kit};
    use super::*;

    use dad_testkit::CLOCK;
    use dad_venue::{Query, Walk};

    use crate::market::memory::MemoryMarket;

    /// What `step`'s pool pays for its amount at the walk the step says.
    fn requoted(market: &MemoryMarket, step: &super::super::Step) -> Result<u64, Refusal> {
        let pin = market.pool(step.pool_id).unwrap();
        let held = pin.held();
        held.pool
            .quote(&Query {
                accounts: held.accounts,
                clock: &CLOCK,
                input: step.input,
                amount: step.amount_in,
                mode: Mode::ExactIn,
                walk: step.walk,
            })
            .map(|quoted| quoted.amount)
    }

    /// **A leg is priced at its route's walk.** A walking pool
    /// whose depth lies in its third array fills a leg alone (twenty
    /// arrays, three of the kit's) and not a leg of two steps (twelve, two
    /// of them): the route of two steps goes through the other pool, and
    /// every step answered is what its pool pays at the walk the step
    /// names, the walk its leg is built with.
    #[test]
    fn a_leg_is_priced_with_the_walk_of_its_route() {
        let [_, u, ..] = kit::hubs();
        let (q, x) = (mint("q"), mint("x"));
        let mut kit = Kit::default();
        kit.pool(q, u, [10_000_000_000_000_000, 10_000_000_000_000_000], 30);
        let walking = kit.walk(x, u);
        let vaults = kit.pool(x, u, [1_000_000_000_000_000, 2_000_000_000_000_000], 30);
        let market = kit.market();
        let amount = 15_000_000_000_000;

        // Two steps: through the pool of vaults, at twelve arrays.
        let answer = kit::quote(&market, &ask(q, x, amount, 2)).unwrap();
        assert_eq!(pools(&answer)[1], vaults);
        for step in answer.routes[0].steps.iter() {
            assert_eq!(step.walk, Walk(12));
            assert_eq!(requoted(&market, step), Ok(step.amount_out), "{step:?}");
        }
        // The walking pool does not fill a leg of a route there.
        let leg = answer.routes[0].steps[1];
        let narrow = super::super::Step {
            pool_id: kit::pool_id(&market, walking),
            ..leg
        };
        assert_eq!(requoted(&market, &narrow), Err(Refusal::NoDepth));

        // One step: the walking pool fills, at twenty arrays.
        let alone = kit::quote(&market, &ask(u, x, leg.amount_in, 1)).unwrap();
        assert_eq!(pools(&alone), [walking]);
        let step = alone.routes[0].steps[0];
        assert_eq!(step.walk, Walk(20));
        assert_eq!(requoted(&market, &step), Ok(step.amount_out));
        assert!(step.amount_out > leg.amount_out);
    }

    /// **The better route through another middle.** The first
    /// leg through M1 pays twice what the one through M2 does, and M1's
    /// second leg a tenth: each middle is priced to the end, and the
    /// route through M2 is served.
    #[test]
    fn the_better_route_through_another_middle_is_served() {
        let (a, b, m1, m2) = (mint("a"), mint("b"), mint("m1"), mint("m2"));
        let mut kit = Kit::default();
        let e12 = 1_000_000_000_000;
        let a_m1 = kit.pool(a, m1, [e12, 2 * e12], 30);
        let m1_b = kit.pool(m1, b, [e12, e12 / 10], 30);
        let a_m2 = kit.pool(a, m2, [e12, e12], 30);
        let m2_b = kit.pool(m2, b, [e12, e12], 30);
        let market = kit.market();
        let answer = kit::quote(&market, &ask(a, b, 1_000_000_000, 2)).unwrap();
        assert_eq!(pools(&answer), [a_m2, m2_b]);
        // The other middle's route was priced too, and pays less.
        let _ = (a_m1, m1_b);
        assert!(answer.amount_out > 900_000_000, "{}", answer.amount_out);
    }

    /// **Each step says the slot of its own state**, and the
    /// answer the market's head.
    #[test]
    fn each_step_carries_the_slot_of_its_own_state() {
        let [_, u, ..] = kit::hubs();
        let (a, b) = (mint("a"), mint("b"));
        let mut kit = Kit::default();
        let e12 = 1_000_000_000_000;
        let first = kit.pool(a, u, [e12, e12], 30);
        let second = kit.pool(u, b, [e12, e12], 30);
        let mut market = kit.market();
        market.set_state_slot(kit::pool_id(&market, first), 90);
        market.set_state_slot(kit::pool_id(&market, second), 95);
        let answer = kit::quote(&market, &ask(a, b, 1_000_000, 2)).unwrap();
        let slots: Vec<u64> = answer.routes[0]
            .steps
            .iter()
            .map(|step| step.state_slot)
            .collect();
        assert_eq!(slots, [90, 95]);
        assert_eq!(answer.context_slot, 100);
    }

    /// **One step prices every pool of a pair, never cut**: thirty pools
    /// between two hubs, a ranked pair, with a work of ten. Each is quoted
    /// once and its spot answer read once for the outlier check; the
    /// guard reads the spot answers of the route served and of the best
    /// route sharing no pool with it, each forward (already read).
    /// The tier after it, two steps through the hub T, finds the
    /// work spent and prices nothing: the answer is cut, the best direct
    /// pool served.
    #[test]
    fn one_step_prices_every_pool_of_a_ranked_pair_and_costs_twice_its_pools_between_hubs() {
        let [s, u, t, ..] = kit::hubs();
        let mut kit = Kit::default();
        kit.pool(s, t, [1_000_000_000_000, 1_000_000_000_000], 30);
        kit.pool(t, u, [1_000_000_000_000, 1_000_000_000_000], 30);
        let mut deepest = Address::default();
        for n in 0..30u64 {
            let depth = 1_000_000_000_000 + n * 10_000_000_000;
            deepest = kit.pool(s, u, [depth, depth], 30);
        }
        let market = kit.market();
        let mut asked = ask(s, u, 1_000_000_000, 2);
        asked.work = 10;
        let answer = kit::quote(&market, &asked).unwrap();
        assert_eq!(pools(&answer), [deepest]);
        assert_eq!(answer.spent.quotes, 30 + 30);
        assert_eq!(answer.spent.cut, Some(Cut::Work));
        // One step alone: the same work, and nothing cut.
        let alone = kit::quote(&market, &ask(s, u, 1_000_000_000, 1)).unwrap();
        assert_eq!(alone.spent.quotes, 30 + 30);
        assert_eq!(alone.spent.cut, None);
    }

    /// **A cycle is served where it pays more than it takes**, through a
    /// hub on two pools, never one pool twice; where none pays, it is
    /// `no_cycle`.
    #[test]
    fn a_cycle_is_served_where_it_pays_and_is_no_cycle_where_none_does() {
        let [s, ..] = kit::hubs();
        let a = mint("a");
        let e12 = 1_000_000_000_000;
        let mut kit = Kit::default();
        let cheap = kit.pool(a, s, [e12, e12], 30);
        let dear = kit.pool(a, s, [e12, 2 * e12], 30);
        let market = kit.market();
        let answer = kit::quote(&market, &ask(a, a, 1_000_000, 2)).unwrap();
        assert_eq!(pools(&answer), [dear, cheap]);
        assert!(answer.amount_out > answer.amount_in);
        let mut flat = Kit::default();
        flat.pool(a, s, [e12, e12], 30);
        flat.pool(a, s, [e12, e12], 30);
        let market = flat.market();
        assert_eq!(
            kit::quote(&market, &ask(a, a, 1_000_000, 2)),
            Err(NoAnswer::NoCycle)
        );
    }

    /// A market whose pairs are ranked, few, tied and walked: between two
    /// hubs thirty pools alike but for their fees, and three; a coin with
    /// pools alike to each hub, walking pools, and one its module refuses
    /// at size.
    fn legs_market() -> (MemoryMarket, Vec<MintId>) {
        const E9: u64 = 1_000_000_000;
        let [s, u, t, ..] = kit::hubs();
        let x = mint("x");
        let mut kit = Kit::default();
        for n in 0..30u64 {
            kit.pool(s, u, [900 * E9, (900 + n / 4) * E9], 4 + (n % 3) as u16);
        }
        for _ in 0..3 {
            kit.pool(u, t, [500 * E9, 500 * E9], 10);
        }
        for hub in [s, u] {
            for n in 0..5u64 {
                kit.pool(x, hub, [70 * E9, (70 + n / 2) * E9], 30);
            }
            kit.walk(x, hub);
        }
        kit.pool(x, t, [3, 3], 30);
        let market = kit.market();
        let mints = [s, u, t, x].map(|key| kit::id(&market, key));
        (market, mints.to_vec())
    }

    /// **A leg kept is the leg priced**: every leg between four mints at
    /// three amounts and two walks, walked forwards and back, asked three
    /// times in one search in an order that mixes them, at every work from
    /// none to more than all of it, then with the cap let go: each gives
    /// what a search that keeps no leg gives in its place, for the same
    /// work, cut where it is cut.
    #[test]
    fn a_leg_kept_is_the_leg_priced_at_any_work() {
        let (market, mints) = legs_market();
        let mut asks = Vec::new();
        for &from in &mints {
            for &to in mints.iter().filter(|&&to| to != from) {
                for amount in [2, 5_000_000, 80_000_000_000] {
                    for walk in [ONE_STEP_WALK, ROUTE_WALK] {
                        asks.push((from, to, amount, walk));
                    }
                }
            }
        }
        let many = asks.len();
        let mut cut = 0;
        for work in (0..60).chain([200, 500, 1_000, 5_000, 1_000_000]) {
            let mut asked = ask(
                market.mint_info(mints[3]).key,
                market.mint_info(mints[1]).key,
                5_000_000,
                3,
            );
            asked.work = work;
            let begun = begin(&market, &asked).unwrap();
            let (mut kept, mut priced) = (Scratch::new(), Scratch::new());
            let (mut kept_work, mut priced_work) = (Work::new(&asked), Work::new(&asked));
            let mut a = Search::new(&market, &asked, &begun, &mut kept_work, &mut kept);
            let mut b = Search::new(&market, &asked, &begun, &mut priced_work, &mut priced);
            for at in 0..3 * many * 2 {
                let (from, to, amount, walk) = asks[(at * 31 + at / many) % many];
                let reverse = at % 5 == 0;
                (a.reverse, b.reverse) = (reverse, reverse);
                // The cap let go once every leg was asked under it.
                let capped = at < 2 * many;
                (a.p.capped, b.p.capped) = (capped, capped);
                let input = market.mint_info(from).key;
                let said = |best: Best, search: &Search<'_, MemoryMarket>| {
                    let one = |p: &Priced| {
                        let paid = search.p.prices.paid(p);
                        (
                            p.pool,
                            p.out,
                            p.order,
                            paid.output,
                            paid.key,
                            paid.fee_amount,
                        )
                    };
                    best.iter().map(one).collect::<Vec<_>>()
                };
                let got = a.leg(from, input, to, amount, walk);
                let want = b.leg_priced(from, input, to, amount, walk);
                // The best three are the first three of the pools in order.
                let m = &market;
                let prices = &*b.p.prices;
                let mut sorted = b.priced.clone();
                sorted.sort_unstable_by(|x, y| best_first(m, prices, x, y, reverse));
                sorted.truncate(3);
                if !want.is_empty() {
                    assert_eq!(want[..], sorted[..], "{work} {at}");
                }
                assert_eq!(said(got, &a), said(want, &b), "{work} {at}");
                assert_eq!(a.p.work.spent(), b.p.work.spent(), "{work} {at}");
                assert_eq!(a.p.work.cut(), b.p.work.cut(), "{work} {at}");
            }
            assert_eq!(a.seen.gated, b.seen.gated);
            assert_eq!(a.seen.first, b.seen.first);
            assert_eq!(a.seen.first_other, b.seen.first_other);
            assert_eq!(a.seen.missing, b.seen.missing);
            cut += usize::from(a.p.work.cut().is_some());
        }
        assert!(cut > 60, "{cut}");
    }

    /// The search's answer to `ask` on `market` with no look at the one
    /// step first.
    #[expect(clippy::result_large_err, reason = "the search's own answer")]
    fn whole_search(market: &MemoryMarket, ask: &Ask) -> Result<Answer, NoAnswer> {
        without_one_step_first(market, &kit::Builds::default(), ask, &mut Scratch::new())
    }

    /// An answer with its work aside: what the one step first may change.
    #[expect(clippy::result_large_err, reason = "the search's own answer")]
    fn work_aside(answer: Result<Answer, NoAnswer>) -> Result<Answer, NoAnswer> {
        answer.map(|answer| Answer {
            spent: crate::route::Spent::default(),
            ..answer
        })
    }

    /// **The one step served first, where no longer route can change
    /// it.** Two pools of C against D, coins both, and a route of two
    /// steps through the hub U at a fee of one percent a step, which pays
    /// less than either pool. The best pool is served as the whole search
    /// serves it, measured against the other pool, and the route through U
    /// is never priced: the answer costs fewer quotes.
    #[test]
    fn the_one_step_is_served_first_where_no_longer_route_changes_it() {
        let [_, u, ..] = kit::hubs();
        let (c, d) = (mint("c"), mint("d"));
        let e12 = 1_000_000_000_000;
        let mut kit = Kit::default();
        let best = kit.pool(c, d, [e12, e12], 30);
        kit.pool(c, d, [e12 / 2, e12 / 2], 30);
        kit.pool(c, u, [e12, e12], 100);
        kit.pool(u, d, [e12, e12], 100);
        let market = kit.market();
        let asked = ask(c, d, 1_000_000_000, 3);
        let first = kit::quote(&market, &asked).unwrap();
        let whole = whole_search(&market, &asked).unwrap();
        assert_eq!(pools(&first), [best]);
        assert_eq!(work_aside(Ok(first.clone())), work_aside(Ok(whole.clone())));
        assert!(
            first.spent.quotes < whole.spent.quotes,
            "{} {}",
            first.spent.quotes,
            whole.spent.quotes
        );
    }

    /// **The pair's price read from a route of two steps is the whole
    /// search's.** One pool of C against D, and a route through the hub U
    /// whose shallow first pool makes it pay less than the pool, at a spot
    /// price above it: the guard measures the pool against that route,
    /// which the look at the one step first prices, so the ask is searched
    /// whole, its work included.
    #[test]
    fn a_pair_price_of_two_steps_is_the_whole_search() {
        let [_, u, ..] = kit::hubs();
        let (c, d) = (mint("c"), mint("d"));
        let e12 = 1_000_000_000_000;
        let mut kit = Kit::default();
        let direct = kit.pool(c, d, [e12, 280_000_000_000], 30);
        kit.pool(c, u, [10_000_000_000, 10_000_000_000], 30);
        kit.pool(u, d, [e12, 300_000_000_000], 30);
        let market = kit.market();
        let asked = ask(c, d, 1_000_000_000, 3);
        let first = kit::quote(&market, &asked).unwrap();
        assert_eq!(pools(&first), [direct]);
        assert_eq!(
            first.measured.impact.map(|impact| impact.against),
            Some(crate::guard::Against::Pair)
        );
        assert_eq!(Ok(first), whole_search(&market, &asked));
    }

    /// **A split with a route of two steps is the whole search's.** One
    /// pool of C against D, which the amount moves by about seventy basis
    /// points, and a deep route through the hub U that pays less alone:
    /// the split of the two is served, as the whole search serves it,
    /// since a split's candidates are the routes the tiers price.
    #[test]
    fn a_split_with_a_route_of_two_steps_is_the_whole_search() {
        let [_, u, ..] = kit::hubs();
        let (c, d) = (mint("c"), mint("d"));
        let e12 = 1_000_000_000_000;
        let mut kit = Kit::default();
        kit.pool(c, d, [3 * e12, 3 * e12], 30);
        kit.pool(c, u, [10 * e12, 10 * e12], 30);
        kit.pool(u, d, [10 * e12, 10 * e12], 30);
        let market = kit.market();
        let mut asked = ask(c, d, 20_000_000_000, 3);
        asked.split = true;
        let first = kit::quote(&market, &asked).unwrap();
        assert_eq!(first.routes.len(), 2, "{first:?}");
        assert_eq!(Ok(first), whole_search(&market, &asked));
    }

    /// **An end that is a hub of a few pools is searched whole**: its
    /// neighbours are the list a market keeps of a hub's. The pools of
    /// the first test, D a hub: the same answer, for the same quotes.
    #[test]
    fn an_end_that_is_a_hub_of_a_few_pools_is_searched_whole() {
        let [s, u, ..] = kit::hubs();
        let c = mint("c");
        let e12 = 1_000_000_000_000;
        let mut kit = Kit::default();
        kit.pool(c, s, [e12, e12], 30);
        kit.pool(c, s, [e12 / 2, e12 / 2], 30);
        kit.pool(c, u, [e12, e12], 100);
        kit.pool(u, s, [e12, e12], 100);
        let market = kit.market();
        let asked = ask(c, s, 1_000_000_000, 3);
        assert_eq!(kit::quote(&market, &asked), whole_search(&market, &asked));
    }

    /// **A pair the look did not serve is searched whole at once for a
    /// time**, in the buffers that looked: the pair's price of two steps
    /// of the test above, noted at the market's head, and looked at again
    /// [`LOOKED_SLOTS`] after.
    #[test]
    fn a_pair_the_look_did_not_serve_is_searched_whole_for_a_time() {
        let [_, u, ..] = kit::hubs();
        let (c, d) = (mint("c"), mint("d"));
        let e12 = 1_000_000_000_000;
        let mut kit = Kit::default();
        kit.pool(c, d, [e12, 280_000_000_000], 30);
        kit.pool(c, u, [10_000_000_000, 10_000_000_000], 30);
        kit.pool(u, d, [e12, 300_000_000_000], 30);
        let market = kit.market();
        let asked = ask(c, d, 1_000_000_000, 3);
        let mut s = Scratch::new();
        let first = kit::quote_in(&market, &asked, &mut s);
        let pair = (u64::from(kit::id(&market, c).0) << 32) | u64::from(kit::id(&market, d).0);
        assert!(s.looked_lately(pair, market.head()));
        assert!(!s.looked_lately(pair, market.head() + LOOKED_SLOTS));
        assert_eq!(kit::quote_in(&market, &asked, &mut s), first);
    }
}
