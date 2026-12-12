//! **The candidates of a search**: for each tier ([`super::tiers`]), the
//! mints a route is tried through and the pools a leg is priced on, read
//! from the market in one fixed order.
//!
//! Nothing here prices. A list is the market's order, filtered: a pair's
//! pools in the order of their text, a mint's neighbours deepest first and
//! ties by their addresses, the hubs as the settings name them; only an
//! end's quote assets are sorted again, by their pools and then their
//! addresses. What is
//! taken from a list, and where a list is cut, are the tiers' rules, so
//! the same market and the same ask give the same candidates, whatever
//! order the pools came in, and nothing depends on a hash.
//!
//! A middle is any mint with a pool to the next: the venues an ask
//! leaves out remove pools from its legs ([`Candidates::all`],
//! [`Candidates::leg`]), not middles from its lists.
//!
//! **A list is read once an ask** ([`Candidates::begin`]): a pair's pools,
//! those its ranks keep at an amount's bands, the deepest neighbours of a
//! mint and the middles of a half are kept as they were first read, and
//! every leg and every look whether a leg has a pool is answered from
//! them. A search of three steps through a mint's neighbours asks the
//! pair of the last hub and the output once for each.

use dad_venue::Address;

use super::kept::{mix, Kept, Mixed};
use super::tiers::{
    CORE_HUBS, DEAD_END, HALF_MIDDLES, MIDDLES, NEIGHBOURS_TRIED, NEIGHBOUR_SCAN, QUOTE_ASSETS,
    QUOTE_END_POOLS,
};
use crate::market::{Edges, Market, MintId, PoolId, VenueIx, RANKED, RANK_AMOUNTS, TOP};
use crate::route::{Fixed, VenueSet};

/// The most mints of a list of quote assets: the core hubs, and those of
/// both ends. A cycle's one end is read twice, the second time for the
/// assets the first left.
pub const MEETS: usize = CORE_HUBS + 2 * QUOTE_ASSETS;

/// The most middles of a half: the core hubs and those of the small side.
pub const HALF_MIDS: usize = CORE_HUBS + HALF_MIDDLES;

/// The pairs of two core hubs a route of three steps goes through.
pub const HUB_PAIRS: usize = CORE_HUBS * (CORE_HUBS - 1);

/// **The two mints of an ask**, as the market numbers them: the same mint
/// twice for a cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ends {
    pub input: MintId,
    pub output: MintId,
}

impl Ends {
    pub const fn cycle(self) -> bool {
        self.input.0 == self.output.0
    }

    pub const fn has(self, mint: MintId) -> bool {
        mint.0 == self.input.0 || mint.0 == self.output.0
    }
}

/// A coin a mint's pools are quoted in, with its pools and its address,
/// which order the coins of one end.
#[derive(Debug, Clone, Copy, Default)]
struct Asset {
    pools: usize,
    key: Address,
    mint: MintId,
}

/// **The bands of the ladder whose ranks a leg of `amount` reads**: the
/// highest whose amount is not above it, and the next. Under the ladder,
/// its first band alone; at its top, its last.
pub fn bands(amount: u64) -> (u8, Option<u8>) {
    match RANK_AMOUNTS.iter().rposition(|&rung| rung <= amount) {
        None => (0, None),
        Some(band) if band + 1 < RANK_AMOUNTS.len() => (band as u8, Some(band as u8 + 1)),
        Some(band) => (band as u8, None),
    }
}

/// **The `most` deepest neighbours of `mint`**, and at most all it has
/// ([`Market::near`]), read into `near`, which grows to hold them: how
/// many. A mint has no more neighbours than pools ([`Market::degree`]).
fn deepest<M: Market>(near: &mut Vec<MintId>, market: &M, mint: MintId, most: usize) -> usize {
    let room = most.min(market.degree(mint));
    if near.len() < room {
        near.resize(room, MintId::default());
    }
    market.near(mint, &mut near[..room]).min(room)
}

/// Whether `mint` is one of the market's hubs.
fn is_hub<M: Market>(market: &M, mint: MintId) -> bool {
    market.hubs().contains(&mint)
}

/// **The hubs a route of two steps goes through**, in the settings' order:
/// every hub but the two ends, which are no middle; for a cycle, every
/// hub, the end among them going nowhere.
pub fn hubs<M: Market>(market: &M, ends: Ends) -> impl Iterator<Item = MintId> + '_ {
    market
        .hubs()
        .iter()
        .copied()
        .filter(move |&hub| ends.cycle() || !ends.has(hub))
}

/// **The core hubs a route of three steps goes through**, as [`hubs`].
pub fn core_hubs<M: Market>(market: &M, ends: Ends) -> impl Iterator<Item = MintId> + '_ {
    market
        .hubs()
        .iter()
        .take(CORE_HUBS)
        .copied()
        .filter(move |&hub| ends.cycle() || !ends.has(hub))
}

/// **Three steps through two core hubs**: each pair of them, in both
/// orders, the pairs in the order of the hubs.
pub fn hub_pairs<M: Market>(market: &M, ends: Ends) -> Fixed<(MintId, MintId), HUB_PAIRS> {
    let mut core: Fixed<MintId, CORE_HUBS> = Fixed::new();
    for hub in core_hubs(market, ends) {
        let _ = core.push(hub);
    }
    let mut pairs = Fixed::new();
    for (at, &first) in core.iter().enumerate() {
        for &second in &core[at + 1..] {
            let _ = pairs.push((first, second));
            let _ = pairs.push((second, first));
        }
    }
    pairs
}

/// **The pools two ranks hold**, and a bit for each by its number's last
/// digits: most pools of a pair are in neither, which the bits alone say.
struct Ranked {
    pools: Fixed<PoolId, { 2 * TOP }>,
    bits: u64,
}

impl Ranked {
    fn of(low: &[PoolId], high: &[PoolId]) -> Ranked {
        let mut ranked = Ranked {
            pools: Fixed::new(),
            bits: 0,
        };
        for &pool in low.iter().chain(high) {
            ranked.bits |= 1 << (pool.0 % 64);
            let _ = ranked.pools.push(pool);
        }
        ranked
    }

    fn has(&self, pool: PoolId) -> bool {
        self.bits & (1 << (pool.0 % 64)) != 0 && self.pools.contains(&pool)
    }
}

/// **A pool of a list**, and its venue's place in the registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Listed {
    pub pool: PoolId,
    pub venue: VenueIx,
}

/// **A list of pools read in this ask** ([`Candidates::pools`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct List {
    start: u32,
    len: u32,
    /// How many pools the pair has, whatever their venues.
    pair: u32,
}

impl List {
    /// How many pools the list holds.
    pub fn len(self) -> usize {
        self.len as usize
    }

    /// How many pools the pair has, whatever their venues.
    pub fn of_pair(self) -> usize {
        self.pair as usize
    }
}

/// What a list is kept by: a pair, the smaller number first, and nothing;
/// or a pair the way a leg crosses it, and the bands of its amount, both:
/// the first band is the lower of an amount under the ladder, alone, and
/// of one in it, with the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Asked {
    from: MintId,
    to: MintId,
    bands: Option<(u8, Option<u8>)>,
}

impl Mixed for Asked {
    fn mixed(&self) -> u64 {
        let pair = (u64::from(self.from.0) << 32) | u64::from(self.to.0);
        let bands = self.bands.map_or(0, |(low, high)| {
            1 + u64::from(low) * 256 + high.map_or(255, u64::from)
        });
        mix(pair, bands)
    }
}

/// **What a search reads its candidates into**: the buffers of its lists,
/// which it keeps and hands to each, so that once they have grown nothing
/// is allocated, and the lists of the ask it runs.
#[derive(Debug)]
pub struct Candidates {
    near: Vec<MintId>,
    pair: Edges,
    assets: Fixed<Asset, QUOTE_END_POOLS>,
    /// The venues the ask allows.
    venues: VenueSet,
    /// The lists of pools read in this ask, and their pools.
    lists: Kept<Asked, List>,
    pools: Vec<Listed>,
    /// The mints of a half read in this ask, and their places in `mids`:
    /// none between two hubs.
    halves: Kept<Asked, Option<(u32, u32)>>,
    /// The deepest [`NEIGHBOUR_SCAN`] neighbours of a mint read in this
    /// ask, by their places in `mids`.
    nears: Kept<Asked, (u32, u32)>,
    mids: Vec<MintId>,
}

impl Default for Candidates {
    fn default() -> Candidates {
        Candidates::new()
    }
}

impl Candidates {
    pub fn new() -> Candidates {
        Candidates {
            near: Vec::new(),
            pair: Edges::new(),
            assets: Fixed::new(),
            venues: VenueSet::ALL,
            lists: Kept::default(),
            pools: Vec::new(),
            halves: Kept::default(),
            nears: Kept::default(),
            mids: Vec::new(),
        }
    }

    /// The bytes the lists hold, at their capacities.
    pub(super) fn held(&self) -> usize {
        self.near.capacity() * size_of::<MintId>()
            + self.pair.held()
            + self.lists.held()
            + self.pools.capacity() * size_of::<Listed>()
            + self.halves.held()
            + self.nears.held()
            + self.mids.capacity() * size_of::<MintId>()
    }

    /// **An ask begins**, whose venues are `venues`: nothing read before
    /// is kept.
    pub fn begin(&mut self, venues: VenueSet) {
        self.venues = venues;
        self.lists.clear();
        self.pools.clear();
        self.halves.clear();
        self.nears.clear();
        self.mids.clear();
    }

    /// The pools of a list read in this ask.
    pub fn pools(&self, list: List) -> &[Listed] {
        let start = list.start as usize;
        &self.pools[start..start + list.len()]
    }

    /// The pool at `at` of a list read in this ask.
    pub fn pool(&self, list: List, at: usize) -> Listed {
        self.pools(list)[at]
    }

    /// The pools put in the list of them since `start`, as a list.
    fn since(&self, start: usize, pair: u32) -> List {
        List {
            start: start as u32,
            len: (self.pools.len() - start) as u32,
            pair,
        }
    }

    /// **Every pool of a pair that the ask's venues allow**, in the fixed
    /// order. The candidates of one step, and what a leg's every pool is
    /// where its ranks do not speak for it.
    pub fn all<M: Market>(&mut self, market: &M, a: MintId, b: MintId) -> List {
        let asked = Asked {
            from: a.min(b),
            to: a.max(b),
            bands: None,
        };
        let free = match self.lists.look(&asked) {
            Ok(known) => return *known,
            Err(free) => free,
        };
        let pair = market.pair(a, b, &mut self.pair) as u32;
        let start = self.pools.len();
        let venues = self.venues;
        self.pools.reserve(self.pair.len());
        self.pools.extend(
            self.pair
                .iter()
                .filter(|edge| venues.has(edge.venue))
                .map(|edge| Listed {
                    pool: edge.pool,
                    venue: edge.venue,
                }),
        );
        let list = self.since(start, pair);
        self.lists.put(free, asked, list);
        list
    }

    /// **How many pools of a pair the ask's venues allow**, not kept: a
    /// pair a cycle passes over.
    pub fn count<M: Market>(&mut self, market: &M, a: MintId, b: MintId) -> usize {
        market.pair(a, b, &mut self.pair);
        let venues = self.venues;
        self.pair
            .iter()
            .filter(|edge| venues.has(edge.venue))
            .count()
    }

    /// **The pools a leg of a longer route is priced on**, crossing from
    /// `from` to `to` with `amount`, in the fixed order.
    ///
    /// A pair of fewer than [`RANKED`] pools gives every pool the ask's
    /// venues allow. A pair of at least that many gives the pools its
    /// ranks hold at the two bands around the amount ([`bands`]), at most
    /// 2 × [`TOP`], those of all its pools that pay most there; and every
    /// pool the venues allow where the ranks hold none of the pair's pools,
    /// or hold one of a venue the ask leaves out, as then they are not the
    /// best of what the ask can take.
    pub fn leg<M: Market>(&mut self, market: &M, from: MintId, to: MintId, amount: u64) -> List {
        let all = self.all(market, from, to);
        if all.of_pair() < RANKED {
            return all;
        }
        let (low, high) = bands(amount);
        let asked = Asked {
            from,
            to,
            bands: Some((low, high)),
        };
        let free = match self.lists.look(&asked) {
            Ok(known) => return *known,
            Err(free) => free,
        };
        let mut rows = [[PoolId::default(); TOP]; 2];
        let lows = market.top(from, to, from, low, &mut rows[0]).min(TOP);
        let highs = high.map_or(0, |high| {
            market.top(from, to, from, high, &mut rows[1]).min(TOP)
        });
        let ranked = Ranked::of(&rows[0][..lows], &rows[1][..highs]);
        let venues = self.venues;
        // A pool the ranks hold of a venue the ask leaves out: where it
        // leaves one out of the pair, the pair is read again whole.
        let left_out = all.len() < all.of_pair() && {
            market.pair(from, to, &mut self.pair);
            self.pair
                .iter()
                .any(|edge| ranked.has(edge.pool) && !venues.has(edge.venue))
        };
        let mut list = all;
        if !left_out {
            let start = self.pools.len();
            self.pools.reserve(2 * TOP);
            for at in 0..all.len() {
                let listed = self.pools[all.start as usize + at];
                if ranked.has(listed.pool) {
                    self.pools.push(listed);
                }
            }
            if self.pools.len() > start {
                list = self.since(start, all.pair);
            }
        }
        self.lists.put(free, asked, list);
        list
    }

    /// The deepest [`NEIGHBOUR_SCAN`] neighbours of `mint`: their places in
    /// [`Candidates::mids`].
    fn deepest_of<M: Market>(&mut self, market: &M, mint: MintId) -> (u32, u32) {
        let asked = Asked {
            from: mint,
            to: mint,
            bands: None,
        };
        if let Some(known) = self.nears.get(&asked) {
            return *known;
        }
        let read = deepest(&mut self.near, market, mint, NEIGHBOUR_SCAN);
        let start = self.mids.len();
        self.mids.extend_from_slice(&self.near[..read]);
        let places = (start as u32, read as u32);
        self.nears.insert(asked, places);
        places
    }

    /// **Two steps through neighbours**: the middles, at most [`MIDDLES`],
    /// in the order of the neighbours of the end with fewer pools, the
    /// input where both have as many, deepest first; each a mint other
    /// than the ends and the hubs that has a pool with the other end. The
    /// whole list of that end is read, however many neighbours it has,
    /// until the middles are found.
    pub fn middles<M: Market>(&mut self, market: &M, ends: Ends) -> Fixed<MintId, MIDDLES> {
        let (scan, other) = if market.degree(ends.input) <= market.degree(ends.output) {
            (ends.input, ends.output)
        } else {
            (ends.output, ends.input)
        };
        let mut middles = Fixed::new();
        let Candidates { near, pair, .. } = self;
        let read = deepest(near, market, scan, usize::MAX);
        for &middle in &near[..read] {
            if middles.is_full() {
                break;
            }
            if ends.has(middle) || is_hub(market, middle) || middles.contains(&middle) {
                continue;
            }
            if market.pair(middle, other, pair) > 0 {
                let _ = middles.push(middle);
            }
        }
        middles
    }

    /// **Three steps, a neighbour of `end` and a core hub**: the
    /// neighbours, at most [`NEIGHBOURS_TRIED`], among the deepest
    /// [`NEIGHBOUR_SCAN`] of `end`, in that order; each a mint other than
    /// the ends and the core hubs with at least [`DEAD_END`] pools. Of the
    /// input, a route goes to the neighbour and then a core hub; of the
    /// output, to a core hub and then the neighbour.
    pub fn beside<M: Market>(
        &mut self,
        market: &M,
        ends: Ends,
        end: MintId,
    ) -> Fixed<MintId, NEIGHBOURS_TRIED> {
        let mut tried = Fixed::new();
        let (start, read) = self.deepest_of(market, end);
        let near = &self.mids[start as usize..][..read as usize];
        for &middle in near {
            if tried.is_full() {
                break;
            }
            let core = market
                .hubs()
                .iter()
                .take(CORE_HUBS)
                .any(|&hub| hub == middle);
            if ends.has(middle)
                || core
                || market.degree(middle) < DEAD_END
                || tried.contains(&middle)
            {
                continue;
            }
            let _ = tried.push(middle);
        }
        tried
    }

    /// **Where two halves meet.** Three steps (`deep` false): the quote
    /// assets of each end, input first, a route going one step to the
    /// asset and two on, then two and one. Four steps (`deep`): the core
    /// hubs but the ends, then the same quote assets, a route of two steps
    /// to the mint and two on.
    ///
    /// An end's quote assets are the other mints of its pools, in their
    /// order, but the ends, the hubs and those already listed, each with
    /// at least [`DEAD_END`] pools: the [`QUOTE_ASSETS`] with most pools,
    /// ties by their addresses. A hub, or an end of more than
    /// [`QUOTE_END_POOLS`] pools, has none.
    pub fn meets<M: Market>(&mut self, market: &M, ends: Ends, deep: bool) -> Fixed<MintId, MEETS> {
        let mut meets = Fixed::new();
        if deep {
            for &hub in market.hubs().iter().take(CORE_HUBS) {
                if !ends.has(hub) {
                    let _ = meets.push(hub);
                }
            }
        }
        for end in [ends.input, ends.output] {
            if is_hub(market, end) || market.degree(end) > QUOTE_END_POOLS {
                continue;
            }
            let Candidates { pair, assets, .. } = self;
            assets.clear();
            market.edges(end, pair);
            for edge in pair.iter() {
                let coin = edge.other;
                if ends.has(coin)
                    || is_hub(market, coin)
                    || meets.contains(&coin)
                    || assets.iter().any(|asset| asset.mint == coin)
                {
                    continue;
                }
                let pools = market.degree(coin);
                if pools >= DEAD_END {
                    let key = market.mint_info(coin).key;
                    let _ = assets.push(Asset {
                        pools,
                        key,
                        mint: coin,
                    });
                }
            }
            assets.sort_unstable_by(|a, b| b.pools.cmp(&a.pools).then_with(|| a.key.cmp(&b.key)));
            for asset in assets.iter().take(QUOTE_ASSETS) {
                let _ = meets.push(asset.mint);
            }
        }
        meets
    }

    /// **The middles of a half of two steps** from `from` to `to`: the core
    /// hubs but the two, then at most [`HALF_MIDDLES`] of the deepest
    /// [`NEIGHBOUR_SCAN`] neighbours of the one with fewer pools (`from`
    /// where both have as many), each with a pool to the other. None
    /// between two hubs: a coin between two hubs is where a route quotes
    /// a price the pair does not have.
    pub fn half<M: Market>(
        &mut self,
        market: &M,
        from: MintId,
        to: MintId,
    ) -> Option<Fixed<MintId, HALF_MIDS>> {
        let asked = Asked {
            from,
            to,
            bands: None,
        };
        let known = match self.halves.get(&asked) {
            Some(known) => *known,
            None => {
                let middles = self.middles_of_half(market, from, to);
                let places = middles.map(|middles| {
                    let start = self.mids.len() as u32;
                    self.mids.extend_from_slice(&middles);
                    (start, middles.len() as u32)
                });
                self.halves.insert(asked, places);
                places
            }
        };
        let (start, len) = known?;
        let mut middles = Fixed::new();
        for &middle in &self.mids[start as usize..][..len as usize] {
            let _ = middles.push(middle);
        }
        Some(middles)
    }

    /// [`Candidates::half`], read from the market.
    fn middles_of_half<M: Market>(
        &mut self,
        market: &M,
        from: MintId,
        to: MintId,
    ) -> Option<Fixed<MintId, HALF_MIDS>> {
        if is_hub(market, from) && is_hub(market, to) {
            return None;
        }
        let mut middles = Fixed::new();
        for &hub in market.hubs().iter().take(CORE_HUBS) {
            if hub != from && hub != to {
                let _ = middles.push(hub);
            }
        }
        let (scan, other) = if market.degree(from) <= market.degree(to) {
            (from, to)
        } else {
            (to, from)
        };
        let (start, read) = self.deepest_of(market, scan);
        let mut extra = 0;
        for at in start..start + read {
            let middle = self.mids[at as usize];
            if extra >= HALF_MIDDLES {
                break;
            }
            if middle == from || middle == to || middles.contains(&middle) {
                continue;
            }
            if self.all(market, middle, other).of_pair() > 0 {
                let _ = middles.push(middle);
                extra += 1;
            }
        }
        Some(middles)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::Arc;

    use dad_testkit::accounts::{address, Chain};
    use dad_testkit::vaults::VaultsSpec;
    use dad_testkit::walk::WalkSpec;
    use dad_testkit::{CLOCK, KIT_CURVE, KIT_VAULTS, KIT_WALK};
    use dad_venue::{Candidate, Registry, Venue};

    use crate::market::memory::MemoryMarket;
    use crate::market::{Pinned, VenueIx};

    /// The kit's venues: the curve at place 0, the vaults' pools at 1, the
    /// walking pools at 2.
    fn registry() -> Registry {
        Registry::new([
            &KIT_CURVE as &'static dyn Venue,
            &KIT_VAULTS as &'static dyn Venue,
            &KIT_WALK as &'static dyn Venue,
        ])
        .unwrap()
    }

    const CURVE: VenueIx = VenueIx(0);
    const WALK: VenueIx = VenueIx(2);

    fn mint(name: &str) -> Address {
        address(&format!("candidates mint {name}"))
    }

    /// The five hubs, the first three the core ones.
    fn five_hubs() -> [Address; 5] {
        ["hub s", "hub u", "hub t", "hub j", "hub m"].map(mint)
    }

    /// `mints` in the order of their addresses, as bytes.
    fn by_address<const N: usize>(mut mints: [Address; N]) -> [Address; N] {
        mints.sort();
        mints
    }

    /// **A hand-made graph**: pools of the kit, each holding what it is
    /// given of its two mints.
    #[derive(Clone, Default)]
    struct Graph {
        vaults: Vec<VaultsSpec>,
        walks: Vec<WalkSpec>,
    }

    impl Graph {
        fn key(&self) -> Address {
            address(&format!(
                "candidates pool {}",
                self.vaults.len() + self.walks.len()
            ))
        }

        /// A pool of `a` against `b`, holding `held[0]` of `a` and
        /// `held[1]` of `b`.
        fn pool(&mut self, a: Address, b: Address, held: [u64; 2]) {
            self.pool_at(a, b, held, 30);
        }

        /// The same, at a fee of `bps`.
        fn pool_at(&mut self, a: Address, b: Address, held: [u64; 2], bps: u16) {
            let spec = VaultsSpec::new(self.key(), a, b, held).fee(bps);
            self.vaults.push(spec);
        }

        /// A walking pool of `a` against `b`, deep on both sides.
        fn walk(&mut self, a: Address, b: Address) {
            let spec = WalkSpec::new(self.key(), a, b);
            self.walks.push(spec);
        }

        /// A market of the pools, opened in the order they were made, or
        /// the reverse, with the five hubs.
        fn market(&self, reverse: bool) -> MemoryMarket {
            let mut chain = Chain::new();
            let mut opened: Vec<Candidate> = Vec::new();
            for spec in &self.vaults {
                spec.put(&mut chain);
                opened.push(spec.candidate());
            }
            for spec in &self.walks {
                spec.put(&mut chain);
                opened.push(spec.candidate());
            }
            if reverse {
                opened.reverse();
            }
            let mut market = MemoryMarket::new(&registry(), Arc::new(chain));
            market.set_clock(Some(CLOCK));
            market.set_head(100);
            if reverse {
                // Mints numbered in another order too.
                market.set_hubs(&five_hubs());
            }
            for at in opened {
                market.open(at).unwrap();
            }
            market.set_hubs(&five_hubs());
            market
        }
    }

    impl Candidates {
        /// An ask of `venues` that reads every pool of a pair alone: the
        /// pools, into `out`, and how many.
        fn pools_of<M: Market>(
            &mut self,
            market: &M,
            from: MintId,
            to: MintId,
            venues: VenueSet,
            out: &mut Vec<Listed>,
        ) -> usize {
            self.begin(venues);
            let list = self.all(market, from, to);
            out.clear();
            out.extend_from_slice(self.pools(list));
            out.len()
        }

        /// An ask of `venues` that reads a leg alone: its pools, into
        /// `out`, and how many. Asked again, it answers the same.
        fn leg_of<M: Market>(
            &mut self,
            market: &M,
            from: MintId,
            to: MintId,
            amount: u64,
            venues: VenueSet,
            out: &mut Vec<Listed>,
        ) -> usize {
            self.begin(venues);
            let list = self.leg(market, from, to, amount);
            assert_eq!(self.leg(market, from, to, amount), list);
            out.clear();
            out.extend_from_slice(self.pools(list));
            out.len()
        }
    }

    fn id(market: &MemoryMarket, key: Address) -> MintId {
        market.mint(&key).unwrap()
    }

    fn ends(market: &MemoryMarket, input: Address, output: Address) -> Ends {
        Ends {
            input: id(market, input),
            output: id(market, output),
        }
    }

    fn keys(market: &MemoryMarket, mints: &[MintId]) -> Vec<Address> {
        mints.iter().map(|&m| market.mint_info(m).key).collect()
    }

    fn pool_keys(market: &MemoryMarket, pools: &[Listed]) -> Vec<Address> {
        pools
            .iter()
            .map(|e| market.pool(e.pool).unwrap().held().key)
            .collect()
    }

    /// **Every list of an ask**, by address: what a search of it reads.
    #[derive(Debug, PartialEq)]
    struct Seen {
        hubs: Vec<Address>,
        core: Vec<Address>,
        hub_pairs: Vec<(Address, Address)>,
        middles: Vec<Address>,
        after_input: Vec<Address>,
        before_output: Vec<Address>,
        meets: Vec<Address>,
        deep: Vec<Address>,
        halves: Vec<Option<Vec<Address>>>,
        direct: Vec<Address>,
        legs: Vec<Vec<Address>>,
    }

    fn seen(
        market: &MemoryMarket,
        lists: &mut Candidates,
        input: Address,
        output: Address,
    ) -> Seen {
        let e = ends(market, input, output);
        let key = |m: MintId| market.mint_info(m).key;
        let deep = lists.meets(market, e, true);
        let mut halves = Vec::new();
        for &meet in deep.iter() {
            for (from, to) in [(e.input, meet), (meet, e.output)] {
                halves.push(lists.half(market, from, to).map(|h| keys(market, &h)));
            }
        }
        let mut out = Vec::new();
        lists.pools_of(market, e.input, e.output, VenueSet::ALL, &mut out);
        let direct = pool_keys(market, &out);
        let mut legs = Vec::new();
        for amount in [1, 5_000, 300_000_000, u64::MAX] {
            lists.leg_of(market, e.input, e.output, amount, VenueSet::ALL, &mut out);
            legs.push(pool_keys(market, &out));
        }
        Seen {
            hubs: hubs_of(market, e),
            core: core_hubs(market, e).map(key).collect(),
            hub_pairs: hub_pairs(market, e)
                .iter()
                .map(|&(a, b)| (key(a), key(b)))
                .collect(),
            middles: keys(market, &lists.middles(market, e)),
            after_input: keys(market, &lists.beside(market, e, e.input)),
            before_output: keys(market, &lists.beside(market, e, e.output)),
            meets: keys(market, &lists.meets(market, e, false)),
            deep: keys(market, &deep),
            halves,
            direct,
            legs,
        }
    }

    fn hubs_of(market: &MemoryMarket, e: Ends) -> Vec<Address> {
        hubs(market, e).map(|m| market.mint_info(m).key).collect()
    }

    /// **The same twice in a row**, and the same on a market that opened
    /// the pools the other way and numbered the mints otherwise: no list
    /// depends on the order pools came in, a number, or a hash.
    fn the_same_twice(graph: &Graph, asks: &[(Address, Address)]) {
        let forward = graph.market(false);
        let reversed = graph.market(true);
        let mut lists = Candidates::new();
        let mut other = Candidates::default();
        for &(input, output) in asks {
            let first = seen(&forward, &mut lists, input, output);
            assert_eq!(first, seen(&forward, &mut lists, input, output));
            assert_eq!(first, seen(&reversed, &mut other, input, output));
        }
    }

    /// **Graph 1, two steps**: through each hub but the ends, then through
    /// the neighbours of the end with fewer pools, deepest first, each one
    /// touching the other end; a hub, or a mint with no pool to the other
    /// end, is passed over.
    #[test]
    fn two_steps_cross_the_hubs_then_the_deepest_neighbours_of_the_end_with_fewer_pools() {
        let [s, u, t, j, m] = five_hubs();
        let (a, b) = (mint("a"), mint("b"));
        let [x1, x2, x3, x4, y] = ["x1", "x2", "x3", "x4", "y"].map(mint);
        let mut graph = Graph::default();
        // A, seven pools: three hubs, and four coins, of which the two
        // deepest on its side do not touch B.
        for hub in [s, u, j] {
            graph.pool(a, hub, [100, 1]);
        }
        for (coin, depth) in [(x1, 500), (x2, 900), (x3, 100), (x4, 700)] {
            graph.pool(a, coin, [depth, 1]);
        }
        // B, six pools, deepest on its side X3, S, Y, X1, T, J: J, a hub
        // that is not core, touches A too.
        for (other, depth) in [(x3, 800), (s, 600), (y, 500), (x1, 300), (t, 100), (j, 50)] {
            graph.pool(b, other, [depth, 1]);
        }
        let market = graph.market(false);
        let mut lists = Candidates::new();
        let (ia, ib) = (id(&market, a), id(&market, b));
        assert_eq!((market.degree(ia), market.degree(ib)), (7, 6));

        let e = ends(&market, a, b);
        assert_eq!(hubs_of(&market, e), [s, u, t, j, m]);
        // B has fewer pools: its neighbours, deepest first, but S, T and J
        // (hubs, core or not) and Y (no pool with A).
        assert_eq!(keys(&market, &lists.middles(&market, e)), [x3, x1]);
        let back = ends(&market, b, a);
        assert_eq!(keys(&market, &lists.middles(&market, back)), [x3, x1]);

        // An end is no middle; a cycle keeps every hub.
        assert_eq!(hubs_of(&market, ends(&market, s, b)), [u, t, j, m]);
        assert_eq!(hubs_of(&market, ends(&market, a, j)), [s, u, t, m]);
        assert_eq!(hubs_of(&market, ends(&market, a, a)), [s, u, t, j, m]);
        assert_eq!(hubs_of(&market, ends(&market, s, s)), [s, u, t, j, m]);

        // Three more pools of B, to mints A does not touch: A has fewer,
        // and its neighbours are read, deepest first: X2 and X4 do not
        // touch B, and J is a hub.
        let mut more = graph.clone();
        for w in ["w1", "w2", "w3"].map(mint) {
            more.pool(b, w, [5, 1]);
        }
        let market = more.market(false);
        let e = ends(&market, a, b);
        assert_eq!((market.degree(e.input), market.degree(e.output)), (7, 9));
        assert_eq!(keys(&market, &lists.middles(&market, e)), [x1, x3]);

        the_same_twice(&graph, &[(a, b), (b, a), (a, a), (s, b)]);
        the_same_twice(&more, &[(a, b)]);
    }

    /// **Graph 2, the middles stop at fifty**: sixty neighbours touch both
    /// ends; of the end with fewer pools, or the input where both have as
    /// many, the fifty deepest, ties in the order of their addresses.
    #[test]
    fn two_steps_take_fifty_middles_ties_by_address_from_the_end_with_fewer_pools() {
        let (c, d) = (mint("c"), mint("d"));
        let n: Vec<Address> = (0..60).map(|i| mint(&format!("n{i}"))).collect();
        let mut graph = Graph::default();
        for (i, &coin) in n.iter().enumerate() {
            // On C's side two by two as deep, on D's each deeper than the
            // last.
            graph.pool(c, coin, [1_000 - 10 * (i as u64 / 2), 1]);
            graph.pool(d, coin, [100 + i as u64, 1]);
        }
        let market = graph.market(false);
        let mut lists = Candidates::new();
        let e = ends(&market, c, d);
        assert_eq!((market.degree(e.input), market.degree(e.output)), (60, 60));
        // As many: the input's side, the pairs as deep in the order of
        // their addresses.
        let want: Vec<Address> = (0..25)
            .flat_map(|k| by_address([n[2 * k], n[2 * k + 1]]))
            .collect();
        let middles = lists.middles(&market, e);
        assert_eq!(middles.len(), MIDDLES);
        assert_eq!(keys(&market, &middles), want);
        // Asked the other way, D's side: the deepest there are the last.
        let deepest_of_d: Vec<Address> = n.iter().rev().take(50).copied().collect();
        assert_eq!(
            keys(&market, &lists.middles(&market, ends(&market, d, c))),
            deepest_of_d
        );

        // One more pool of C: D has fewer, and its side is read.
        let mut more = graph.clone();
        more.pool(c, mint("z"), [1, 1]);
        let market = more.market(false);
        let e = ends(&market, c, d);
        assert_eq!(market.degree(e.input), 61);
        assert_eq!(keys(&market, &lists.middles(&market, e)), deepest_of_d);

        the_same_twice(&graph, &[(c, d), (d, c)]);
        the_same_twice(&more, &[(c, d)]);
    }

    /// **Graph 3, three steps**: two core hubs both ways; a neighbour of an
    /// end and a core hub, at most twenty-five a side among its fifty
    /// deepest neighbours, a dead end passed over without being counted,
    /// a hub that is not core taken as any coin.
    #[test]
    fn three_steps_cross_two_core_hubs_and_twenty_five_neighbours_a_side() {
        let [s, u, t, j, _] = five_hubs();
        let (e_, f) = (mint("e"), mint("f"));
        let (w, w2) = (mint("w"), mint("w2"));
        let k: Vec<Address> = (0..60).map(|i| mint(&format!("k{i}"))).collect();
        let l: Vec<Address> = (0..55).map(|i| mint(&format!("l{i}"))).collect();
        let mut graph = Graph::default();
        // E's deepest: S (core), J (a hub, not core), F (the output), then
        // sixty coins, every third a dead end.
        graph.pool(e_, s, [1_000, 1]);
        graph.pool(e_, j, [990, 1]);
        graph.pool(j, w, [1, 1]);
        graph.pool(e_, f, [980, 1]);
        for (i, &coin) in k.iter().enumerate() {
            graph.pool(e_, coin, [900 - i as u64, 1]);
            if i % 3 != 0 {
                graph.pool(coin, w, [1, 1]);
            }
        }
        // F's: fifty-five coins, all dead ends but every fifth.
        for (i, &coin) in l.iter().enumerate() {
            graph.pool(f, coin, [800 - i as u64, 1]);
            if i % 5 == 0 {
                graph.pool(coin, w2, [1, 1]);
            }
        }
        let market = graph.market(false);
        let mut lists = Candidates::new();
        let e = ends(&market, e_, f);

        let pairs = |e: Ends| -> Vec<(Address, Address)> {
            hub_pairs(&market, e)
                .iter()
                .map(|&(a, b)| (market.mint_info(a).key, market.mint_info(b).key))
                .collect()
        };
        assert_eq!(pairs(e), [(s, u), (u, s), (s, t), (t, s), (u, t), (t, u)]);
        assert_eq!(pairs(ends(&market, s, f)), [(u, t), (t, u)]);
        assert_eq!(pairs(ends(&market, s, u)), []);
        // A cycle keeps them all, its own end going nowhere.
        assert_eq!(pairs(ends(&market, s, s)), pairs(e));
        let core: Vec<Address> = core_hubs(&market, ends(&market, t, f))
            .map(|m| market.mint_info(m).key)
            .collect();
        assert_eq!(core, [s, u]);

        // Of E: J, then the coins of its fifty deepest that are no dead
        // end, twenty-five in all.
        let mut want = vec![j];
        want.extend((1..=35).filter(|i| i % 3 != 0).map(|i| k[i]));
        assert_eq!(want.len(), NEIGHBOURS_TRIED);
        assert_eq!(keys(&market, &lists.beside(&market, e, e.input)), want);
        // Of F: only fifty are read, and ten of them are not dead ends;
        // L50, the next that is not, is past them.
        let want: Vec<Address> = (0..50).step_by(5).map(|i| l[i]).collect();
        assert_eq!(keys(&market, &lists.beside(&market, e, e.output)), want);

        the_same_twice(&graph, &[(e_, f), (f, e_), (s, f)]);
    }

    /// **Graph 4, quote assets**: the coins an end's pools are quoted in,
    /// with most pools first and ties by address, four an end; none of an
    /// end that is a hub or has more than sixty-four pools; for four steps
    /// the core hubs first.
    #[test]
    fn three_and_four_steps_meet_in_the_quote_assets_of_both_ends() {
        let [s, u, t, ..] = five_hubs();
        let (g, h) = (mint("g"), mint("h"));
        let [q1, q2, q3, q4, q5, d1, r1, r2] =
            ["q1", "q2", "q3", "q4", "q5", "d1", "r1", "r2"].map(mint);
        let others = |n: usize| (0..n).map(|i| mint(&format!("w{i}")));
        let mut graph = Graph::default();
        for coin in [q1, q2, q3, q4, q5, s, h, d1] {
            graph.pool(g, coin, [10, 10]);
        }
        // Q1 and Q3 have five pools, Q5 four, Q2 three, Q4 two, D1 one.
        for (coin, more) in [(q3, 4), (q5, 3), (q2, 2), (q4, 1)] {
            for w in others(more) {
                graph.pool(coin, w, [10, 10]);
            }
        }
        graph.pool(h, q1, [10, 10]);
        for w in others(3) {
            graph.pool(q1, w, [10, 10]);
        }
        // H: G, Q1, R1 of three pools, R2 of two.
        graph.pool(h, r1, [10, 10]);
        graph.pool(h, r2, [10, 10]);
        for w in others(2) {
            graph.pool(r1, w, [10, 10]);
        }
        graph.pool(r2, mint("w0"), [10, 10]);

        let market = graph.market(false);
        let mut lists = Candidates::new();
        let five = by_address([q1, q3]);
        let e = ends(&market, g, h);
        // G's four of five, then H's two: Q1 is G's already.
        let mut want = vec![five[0], five[1], q5, q2, r1, r2];
        assert_eq!(keys(&market, &lists.meets(&market, e, false)), want);
        want.splice(0..0, [s, u, t]);
        assert_eq!(keys(&market, &lists.meets(&market, e, true)), want);

        // A hub has none, and is no meeting point of its own; H, no end
        // now, is one of G's at four pools.
        let four = by_address([q5, h]);
        let gs = vec![five[0], five[1], four[0], four[1]];
        let e = ends(&market, g, s);
        assert_eq!(keys(&market, &lists.meets(&market, e, false)), gs);
        let mut deep = vec![u, t];
        deep.extend(&gs);
        assert_eq!(keys(&market, &lists.meets(&market, e, true)), deep);
        // A cycle reads its end twice: the four, then those left.
        let e = ends(&market, g, g);
        let mut twice = gs.clone();
        twice.extend([q2, q4]);
        assert_eq!(keys(&market, &lists.meets(&market, e, false)), twice);

        // An end of sixty-four pools has quote assets; of sixty-five, none.
        let big = mint("big");
        let z: Vec<Address> = (0..65).map(|i| mint(&format!("z{i}"))).collect();
        let mut at_bound = graph.clone();
        for &coin in &z[..64] {
            at_bound.pool(big, coin, [10, 10]);
        }
        at_bound.pool(z[7], mint("w0"), [10, 10]);
        let market = at_bound.market(false);
        let e = ends(&market, g, big);
        assert_eq!(market.degree(e.output), QUOTE_END_POOLS);
        let mut with_z = gs.clone();
        with_z.push(z[7]);
        assert_eq!(keys(&market, &lists.meets(&market, e, false)), with_z);
        let mut past = at_bound.clone();
        past.pool(big, z[64], [10, 10]);
        let market = past.market(false);
        assert_eq!(
            keys(&market, &lists.meets(&market, ends(&market, g, big), false)),
            gs
        );

        the_same_twice(&graph, &[(g, h), (h, g), (g, s), (g, g)]);
        the_same_twice(&at_bound, &[(g, big)]);
    }

    /// **Graph 5, a half of two steps**: the core hubs but its ends, then
    /// at most eight of the fifty deepest neighbours of its end with fewer
    /// pools that touch the other; none between two hubs.
    #[test]
    fn a_half_crosses_the_core_hubs_then_eight_neighbours_of_its_smaller_end() {
        let [s, u, t, j, m] = five_hubs();
        let (p, p2) = (mint("p"), mint("p2"));
        let v: Vec<Address> = (0..=12).map(|i| mint(&format!("v{i}"))).collect();
        let y: Vec<Address> = (0..51).map(|i| mint(&format!("y{i}"))).collect();
        let mut graph = Graph::default();
        graph.pool(p, u, [990, 1]);
        graph.pool(p, j, [980, 1]);
        graph.pool(j, s, [1, 50]);
        for (i, &coin) in v.iter().enumerate().skip(1) {
            graph.pool(p, coin, [900 - 10 * i as u64, 1]);
            if i != 3 && i <= 10 {
                graph.pool(coin, s, [1, 1]);
            }
        }
        // S, a hub of many pools.
        for i in 0..60 {
            graph.pool(s, mint(&format!("w{i}")), [1, 1]);
        }
        // P2: fifty-one neighbours, only the last of which touches S.
        for (i, &coin) in y.iter().enumerate() {
            graph.pool(p2, coin, [1_000 - i as u64, 1]);
        }
        graph.pool(y[50], s, [1, 1]);
        let market = graph.market(false);
        let mut lists = Candidates::new();
        let half = |lists: &mut Candidates, from: Address, to: Address| {
            lists
                .half(&market, id(&market, from), id(&market, to))
                .map(|h| keys(&market, &h))
        };
        let want = vec![u, t, j, v[1], v[2], v[4], v[5], v[6], v[7], v[8]];
        assert!(market.degree(id(&market, p)) < market.degree(id(&market, s)));
        assert_eq!(half(&mut lists, p, s), Some(want.clone()));
        // From the hub, the same: P is still the side with fewer pools.
        assert_eq!(half(&mut lists, s, p), Some(want));
        // Between two hubs, core or not, none.
        assert_eq!(half(&mut lists, s, u), None);
        assert_eq!(half(&mut lists, j, m), None);
        // From J, of two pools: its neighbours are S, listed, and P, the end.
        assert_eq!(half(&mut lists, j, p), Some(vec![s, u, t]));
        // Past the fifty deepest, nothing is read.
        assert_eq!(half(&mut lists, p2, s), Some(vec![u, t]));

        the_same_twice(&graph, &[(p, s), (s, p), (p, p2), (j, p)]);
    }

    /// **Graph 6, a leg of a pair of many pools**: from twenty-four pools,
    /// the pools the pair's ranks hold at the two bands around the amount,
    /// in the order of their text; every pool the ask allows where the
    /// ranks hold none, or hold one of a venue it leaves out. One step is
    /// every pool of the pair.
    #[test]
    fn a_leg_of_a_pair_of_many_pools_is_its_ranks_around_the_amount() {
        let (a, b) = (mint("a6"), mint("b6"));
        let mut graph = Graph::default();
        // Fifteen pools of no fee, which pay most for little, and fifteen a
        // hundred times deeper at 1 %, which pay most for much: between
        // 16⁷ and 16⁸ the ranks change.
        for i in 0..15u64 {
            let cheap = 100_000_000_000 + i * 1_000_000_000;
            graph.pool_at(a, b, [cheap, cheap], 0);
            let deep = 10_000_000_000_000 + i * 100_000_000_000;
            graph.pool_at(a, b, [deep, deep], 100);
        }
        graph.walk(a, b);
        graph.walk(a, b);
        let market = graph.market(false);
        let mut lists = Candidates::new();
        let (ia, ib) = (id(&market, a), id(&market, b));
        let text = |pool: PoolId| market.pool(pool).unwrap().held().text.to_string();
        let texts =
            |edges: &[Listed]| -> Vec<String> { edges.iter().map(|e| text(e.pool)).collect() };
        let sorted = |mut texts: Vec<String>| {
            texts.sort();
            texts
        };
        let mut out = Vec::new();

        // One step: every pool, in the order of its text.
        assert_eq!(lists.pools_of(&market, ia, ib, VenueSet::ALL, &mut out), 32);
        let every = texts(&out);
        assert_eq!(every, sorted(every.clone()));
        let no_walk = VenueSet::ALL.without(WALK);
        assert_eq!(lists.pools_of(&market, ia, ib, no_walk, &mut out), 30);
        let vaults_only = texts(&out);
        assert!(out.iter().all(|e| e.venue != WALK));

        // 300,000,000 lies between 16⁷ and 16⁸: bands 4 and 5.
        let amount = 300_000_000;
        assert_eq!(bands(amount), (4, Some(5)));
        let mut rows = [[PoolId::default(); TOP]; 2];
        let low = market.top(ia, ib, ia, 4, &mut rows[0]);
        let high = market.top(ia, ib, ia, 5, &mut rows[1]);
        assert_eq!((low, high), (TOP, TOP));
        let mut union: Vec<String> = rows[0].iter().chain(&rows[1]).map(|&p| text(p)).collect();
        union.sort();
        union.dedup();
        assert!(union.len() <= 2 * TOP);
        // Both bands are read: neither holds all the other does.
        assert!(rows[0].iter().any(|p| !rows[1].contains(p)));
        assert!(rows[1].iter().any(|p| !rows[0].contains(p)));
        lists.leg_of(&market, ia, ib, amount, VenueSet::ALL, &mut out);
        assert_eq!(texts(&out), union);
        // The walking pools rank there: an ask without their venue reads
        // every pool it allows, not the ranks less two.
        let walking = out.iter().filter(|e| e.venue == WALK).count();
        assert_eq!(walking, 2, "the deep walking pools pay most");
        lists.leg_of(&market, ia, ib, amount, no_walk, &mut out);
        assert_eq!(texts(&out), vaults_only);
        // A venue the ranks hold none of changes nothing.
        lists.leg_of(
            &market,
            ia,
            ib,
            amount,
            VenueSet::ALL.without(CURVE),
            &mut out,
        );
        assert_eq!(texts(&out), union);
        // The other way, the ranks of that input.
        let low = market.top(ia, ib, ib, 4, &mut rows[0]);
        let high = market.top(ia, ib, ib, 5, &mut rows[1]);
        let mut back: Vec<String> = rows[0][..low]
            .iter()
            .chain(&rows[1][..high])
            .map(|&p| text(p))
            .collect();
        back.sort();
        back.dedup();
        lists.leg_of(&market, ib, ia, amount, VenueSet::ALL, &mut out);
        assert_eq!(texts(&out), back);

        // Ranks that hold none: every pool.
        let mut unranked = graph.market(false);
        unranked.set_clock(None);
        lists.leg_of(&unranked, ia, ib, amount, VenueSet::ALL, &mut out);
        assert_eq!(out.len(), 32);
        // Under twenty-four pools: every pool, at any amount.
        let mut few = Graph::default();
        for i in 0..(RANKED as u64 - 1) {
            few.pool(a, b, [1_000_000 + i, 1_000_000]);
        }
        let market = few.market(false);
        let (ia, ib) = (id(&market, a), id(&market, b));
        for amount in [1, amount, u64::MAX] {
            assert_eq!(
                lists.leg_of(&market, ia, ib, amount, VenueSet::ALL, &mut out),
                RANKED - 1
            );
        }

        the_same_twice(&graph, &[(a, b), (b, a)]);
    }

    /// **Graph 7, two busy ends**: the one mint that touches both lies past
    /// the 256 deepest neighbours of the end with fewer pools. Its whole
    /// depth list is read, and that mint is the middle, whichever way the
    /// pair is asked.
    #[test]
    fn two_steps_read_a_busy_ends_whole_depth_list_for_its_middles() {
        let (a, b) = (mint("busy a"), mint("busy b"));
        let n: Vec<Address> = (0..300).map(|i| mint(&format!("busy n{i}"))).collect();
        let mut graph = Graph::default();
        for (i, &coin) in n.iter().enumerate() {
            graph.pool(a, coin, [10_000 - i as u64, 1]);
        }
        graph.pool(b, n[280], [10, 1]);
        for i in 0..320 {
            graph.pool(b, mint(&format!("busy w{i}")), [10, 1]);
        }
        let market = graph.market(false);
        let mut lists = Candidates::new();
        let e = ends(&market, a, b);
        assert_eq!(
            (market.degree(e.input), market.degree(e.output)),
            (300, 321)
        );
        assert_eq!(market.edges(e.input, &mut Edges::new()), 0, "busy");
        assert_eq!(keys(&market, &lists.middles(&market, e)), [n[280]]);
        let back = ends(&market, b, a);
        assert_eq!(keys(&market, &lists.middles(&market, back)), [n[280]]);

        the_same_twice(&graph, &[(a, b)]);
    }

    /// **Graph 7, a hub**: the same with a hub as the end with fewer pools.
    #[test]
    fn two_steps_read_a_hubs_whole_depth_list_for_its_middles() {
        let [.., m] = five_hubs();
        let x = mint("busy x");
        let n: Vec<Address> = (0..300).map(|i| mint(&format!("hub n{i}"))).collect();
        let mut graph = Graph::default();
        for (i, &coin) in n.iter().enumerate() {
            graph.pool(m, coin, [10_000 - i as u64, 1]);
        }
        graph.pool(x, n[280], [10, 1]);
        for i in 0..400 {
            graph.pool(x, mint(&format!("hub w{i}")), [10, 1]);
        }
        let market = graph.market(false);
        let mut lists = Candidates::new();
        let e = ends(&market, x, m);
        assert_eq!(
            (market.degree(e.input), market.degree(e.output)),
            (401, 300)
        );
        assert_eq!(keys(&market, &lists.middles(&market, e)), [n[280]]);

        the_same_twice(&graph, &[(x, m)]);
    }

    /// **Graph 8, quote assets are coins, each once**: a hub of many pools
    /// among an end's coins is none, and a coin two pools reach is listed
    /// once.
    #[test]
    fn a_quote_asset_is_never_a_hub_and_is_listed_once() {
        let [s, u, t, ..] = five_hubs();
        let (k, l) = (mint("k8"), mint("l8"));
        let (c1, c2) = (mint("c1"), mint("c2"));
        let mut graph = Graph::default();
        graph.pool(k, s, [10, 10]);
        for i in 0..3 {
            graph.pool(s, mint(&format!("a{i}")), [10, 10]);
        }
        // Two pools of K reach C1, of three pools; C2 has two.
        graph.pool(k, c1, [10, 10]);
        graph.pool(k, c1, [20, 20]);
        graph.pool(c1, mint("w8"), [10, 10]);
        graph.pool(k, c2, [10, 10]);
        graph.pool(c2, mint("w8"), [10, 10]);
        // L: one pool, to a dead end.
        graph.pool(l, mint("z8"), [10, 10]);
        let market = graph.market(false);
        let mut lists = Candidates::new();
        let e = ends(&market, k, l);
        assert_eq!(market.degree(id(&market, s)), 4, "S has the most pools");
        assert_eq!(market.degree(id(&market, c1)), 3);
        assert_eq!(keys(&market, &lists.meets(&market, e, false)), [c1, c2]);
        assert_eq!(
            keys(&market, &lists.meets(&market, e, true)),
            [s, u, t, c1, c2]
        );

        the_same_twice(&graph, &[(k, l)]);
    }

    /// **A pair of exactly twenty-four pools is ranked**: its leg is its
    /// ranks around the amount, not its every pool.
    #[test]
    fn a_pair_of_twenty_four_pools_reads_its_ranks() {
        let (a, b) = (mint("r24 a"), mint("r24 b"));
        let mut graph = Graph::default();
        for i in 0..RANKED as u64 {
            let fee = (i % 5) as u16 * 10;
            graph.pool_at(a, b, [1_000_000_000 + i * 7_000_000, 1_000_000_000], fee);
        }
        let market = graph.market(false);
        let mut lists = Candidates::new();
        let (ia, ib) = (id(&market, a), id(&market, b));
        let mut out = Vec::new();
        assert_eq!(market.pair(ia, ib, &mut Edges::new()), RANKED);
        let mut rows = [[PoolId::default(); TOP]; 2];
        let low = market.top(ia, ib, ia, 4, &mut rows[0]);
        let high = market.top(ia, ib, ia, 5, &mut rows[1]);
        let mut union: Vec<PoolId> = rows[0][..low]
            .iter()
            .chain(&rows[1][..high])
            .copied()
            .collect();
        union.sort_unstable();
        union.dedup();
        let n = lists.leg_of(&market, ia, ib, 300_000_000, VenueSet::ALL, &mut out);
        assert!(n < RANKED, "ranked at twenty-four: {n}");
        let mut got: Vec<PoolId> = out.iter().map(|e| e.pool).collect();
        got.sort_unstable();
        assert_eq!(got, union);
    }

    /// **A venue with pools in the pair but none in its ranks changes
    /// nothing**: the leg is the ranks, with the venue or without it.
    #[test]
    fn a_venue_left_out_that_the_ranks_hold_none_of_keeps_the_ranks() {
        let (a, b) = (mint("v a"), mint("v b"));
        let mut graph = Graph::default();
        for i in 0..30u64 {
            let r = 100_000_000_000 + i * 1_000_000_000;
            graph.pool_at(a, b, [r, r], (i % 7) as u16 * 10);
        }
        // A walking pool that does not trade: in the pair, in no rank.
        let key = graph.key();
        graph.walks.push(WalkSpec::new(key, a, b).stopped(true));
        let market = graph.market(false);
        let mut lists = Candidates::new();
        let (ia, ib) = (id(&market, a), id(&market, b));
        let mut out = Vec::new();
        assert_eq!(lists.pools_of(&market, ia, ib, VenueSet::ALL, &mut out), 31);
        lists.leg_of(&market, ia, ib, 300_000_000, VenueSet::ALL, &mut out);
        let ranks = pool_keys(&market, &out);
        assert!(ranks.len() <= 2 * TOP);
        assert!(out.iter().all(|e| e.venue != WALK), "it ranks nowhere");
        let no_walk = VenueSet::ALL.without(WALK);
        lists.leg_of(&market, ia, ib, 300_000_000, no_walk, &mut out);
        assert_eq!(pool_keys(&market, &out), ranks);
    }

    /// **A half whose two ends have as many pools reads `from`'s
    /// neighbours.**
    #[test]
    fn a_half_on_a_tie_reads_the_neighbours_of_from() {
        let [s, u, t, ..] = five_hubs();
        let (p, q) = (mint("half p"), mint("half q"));
        let [x1, x2, y1, y2] = ["hx1", "hx2", "hy1", "hy2"].map(mint);
        let mut graph = Graph::default();
        // P: X1, X2, Y1; Q: Y1, Y2, X1. X1 and Y1 touch both.
        graph.pool(p, x1, [100, 1]);
        graph.pool(p, x2, [90, 1]);
        graph.pool(q, y1, [100, 1]);
        graph.pool(q, y2, [90, 1]);
        graph.pool(x1, q, [1, 1]);
        graph.pool(y1, p, [1, 1]);
        let market = graph.market(false);
        let mut lists = Candidates::new();
        let (ip, iq) = (id(&market, p), id(&market, q));
        assert_eq!((market.degree(ip), market.degree(iq)), (3, 3));
        // P's deepest first: X1, then Y1; from Q, Y1 then X1.
        let half = |lists: &mut Candidates, from, to| {
            lists.half(&market, from, to).map(|h| keys(&market, &h))
        };
        assert_eq!(half(&mut lists, ip, iq), Some(vec![s, u, t, x1, y1]));
        assert_eq!(half(&mut lists, iq, ip), Some(vec![s, u, t, y1, x1]));

        the_same_twice(&graph, &[(p, q)]);
    }

    /// The ladder's bands a leg reads: the band at or under the amount and
    /// the next.
    #[test]
    fn a_leg_reads_the_band_at_or_under_its_amount_and_the_next() {
        assert_eq!(bands(0), (0, None));
        assert_eq!(bands(4_095), (0, None));
        assert_eq!(bands(4_096), (0, Some(1)));
        assert_eq!(bands(65_535), (0, Some(1)));
        assert_eq!(bands(65_536), (1, Some(2)));
        assert_eq!(bands(16u64.pow(12) - 1), (8, Some(9)));
        assert_eq!(bands(16u64.pow(12)), (9, Some(10)));
        assert_eq!(bands(16u64.pow(13)), (10, None));
        assert_eq!(bands(u64::MAX), (10, None));
        assert_eq!((MEETS, HALF_MIDS, HUB_PAIRS), (11, 11, 6));
    }

    /// **A list kept in an ask is the list read alone**: the pools of a
    /// pair either way, those of a leg at the bands of six amounts each
    /// way, the middles of halves and the neighbours beside an end, asked
    /// twice in one ask, in an order that mixes them, each against an ask
    /// that reads nothing else; with every venue allowed and with the
    /// walking pools left out, one ask after the other in the same
    /// buffers, and nothing of the one before kept. The pair's ranks
    /// differ by the way and by the band.
    #[test]
    fn a_list_kept_in_an_ask_is_the_list_read_alone() {
        let [s, u, ..] = five_hubs();
        let (a, b, c) = (mint("kept a"), mint("kept b"), mint("kept c"));
        let mut graph = Graph::default();
        // More pools than a word has bits, so that two numbers share one.
        for i in 0..100u64 {
            let deep = 1_000_000_000 << (i % 12);
            let fee = 5 + (i % 12) as u16 * 20;
            graph.pool_at(a, b, [deep, deep + i * (deep / 50)], fee);
        }
        // Shallow, each way: the best of the first band and not of the next.
        for i in 0..TOP as u64 {
            graph.pool(a, b, [50_000 + i, 80_000]);
            graph.pool(a, b, [80_000 + i, 50_000]);
        }
        graph.walk(a, b);
        for (x, y) in [(a, s), (s, b), (u, b), (a, c), (c, b), (c, s)] {
            graph.pool(x, y, [5_000_000, 4_000_000]);
            graph.walk(x, y);
        }
        let market = graph.market(false);
        let ids = [a, b, c, s, u].map(|key| id(&market, key));
        let pairs: Vec<(MintId, MintId)> = ids
            .iter()
            .flat_map(|&x| ids.iter().map(move |&y| (x, y)))
            .filter(|(x, y)| x != y)
            .collect();
        let amounts = [1, 5_000, 70_000, 9_000_000, 3_000_000_000, u64::MAX];
        let read = |lists: &mut Candidates, (x, y): (MintId, MintId), what: usize| {
            let ends = Ends {
                input: x,
                output: y,
            };
            match what {
                0 => {
                    let list = lists.all(&market, x, y);
                    (lists.pools(list).to_vec(), list.of_pair(), Vec::new())
                }
                1 => {
                    let half = lists.half(&market, x, y);
                    (
                        Vec::new(),
                        usize::from(half.is_some()),
                        half.map_or(Vec::new(), |h| h.to_vec()),
                    )
                }
                2 => (Vec::new(), 0, lists.beside(&market, ends, x).to_vec()),
                _ => {
                    let list = lists.leg(&market, x, y, amounts[what - 3]);
                    (lists.pools(list).to_vec(), list.of_pair(), Vec::new())
                }
            }
        };
        let walks = VenueSet::ALL.without(WALK);
        let mut lists = Candidates::new();
        let mut legs = std::collections::BTreeSet::new();
        for venues in [VenueSet::ALL, walks, VenueSet::ALL] {
            lists.begin(venues);
            for round in 0..2 {
                for what in 0..3 + amounts.len() {
                    for at in 0..pairs.len() {
                        let pair = pairs[(at * 7 + what) % pairs.len()];
                        let mut alone = Candidates::new();
                        alone.begin(venues);
                        let want = read(&mut alone, pair, what);
                        assert_eq!(
                            read(&mut lists, pair, what),
                            want,
                            "{round} {what} {pair:?}"
                        );
                        if pair == (ids[0], ids[1]) || pair == (ids[1], ids[0]) {
                            legs.insert(want.0.iter().map(|l| l.pool).collect::<Vec<_>>());
                        }
                    }
                }
            }
        }
        assert!(legs.len() >= 6, "{} lists of the ranked pair", legs.len());
        // Each of them the pools its ranks hold, and no other.
        for (x, y) in [(ids[0], ids[1]), (ids[1], ids[0])] {
            let mut pair = Edges::new();
            market.pair(x, y, &mut pair);
            for amount in amounts {
                let (low, high) = bands(amount);
                let mut ranked = Vec::new();
                for band in [Some(low), high].into_iter().flatten() {
                    let mut rank = [PoolId::default(); TOP];
                    let n = market.top(x, y, x, band, &mut rank);
                    ranked.extend_from_slice(&rank[..n]);
                }
                let want: Vec<PoolId> = pair
                    .iter()
                    .map(|edge| edge.pool)
                    .filter(|pool| ranked.contains(pool))
                    .collect();
                assert!(want.len() >= TOP && want.len() < pair.len());
                let list = lists.leg(&market, x, y, amount);
                let got: Vec<PoolId> = lists.pools(list).iter().map(|l| l.pool).collect();
                assert_eq!(got, want, "{amount}");
            }
        }
        assert!(lists.held() > 0);
    }

    /// **Nothing a list kept outlives its ask**: the middles of every half
    /// and the neighbours beside every end, read of one market and then of
    /// another of the same mints, deep in the other order, in the same
    /// buffers; each as an ask that reads nothing else answers it.
    #[test]
    fn nothing_kept_in_an_ask_is_read_in_the_next() {
        let [s, u, ..] = five_hubs();
        let (a, b) = (mint("next a"), mint("next b"));
        let market = |rising: bool| {
            let mut graph = Graph::default();
            for i in 0..12u64 {
                let coin = mint(&format!("next {i}"));
                let held = if rising { 100 + i } else { 900 - i };
                graph.pool(a, coin, [held, 1]);
                graph.pool(b, coin, [held, 1]);
                graph.pool(coin, s, [1, 1]);
                graph.pool(coin, u, [1, 1]);
            }
            graph.market(false)
        };
        let markets = [market(true), market(false)];
        let ids = markets
            .each_ref()
            .map(|m| [a, b, s, u].map(|key| id(m, key)));
        assert_eq!(ids[0], ids[1], "the same numbers");
        let mut lists = Candidates::new();
        let mut said = std::collections::BTreeSet::new();
        for (market, ids) in [0, 1, 0].map(|at| (&markets[at], ids[at])) {
            lists.begin(VenueSet::ALL);
            for (input, output) in ids.iter().flat_map(|&x| ids.map(|y| (x, y))) {
                if input == output {
                    continue;
                }
                let read = |lists: &mut Candidates| {
                    let half = lists.half(market, input, output).map(|h| h.to_vec());
                    let ends = Ends { input, output };
                    (half, lists.beside(market, ends, input).to_vec())
                };
                let mut alone = Candidates::new();
                alone.begin(VenueSet::ALL);
                let want = read(&mut alone);
                assert_eq!(read(&mut lists), want);
                said.insert((input, output, format!("{want:?}")));
            }
        }
        assert!(said.len() > 16, "{}", said.len());
    }
}
