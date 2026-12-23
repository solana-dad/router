//! **A venue served by the pool**: what the searches, the plans and the
//! builds read of the venues on their own proof ([`super::Trial::own`]),
//! and the market as such a venue is served in it.

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use dad_search::market::{
    Edges, Held, Ladder, Looked, Market, Middles, MintId, MintInfo, Pinned, Pins, PoolId, Rates,
    Spot, Status, VenueIx, HELD, TOP,
};
use dad_search::route::{Route, Step, VenueSet};
use dad_venue::{Address, Clock};

/// Why a pool that has not shown it trades on its program's build is
/// priced nothing on.
pub(crate) const NOT_SHOWN: &str = "not shown to trade on its program's new build";

/// One venue served: its place, and the pools in.
type OfVenue<'a> = (usize, &'a BTreeSet<Address>);

/// **The venues whose build no list names, and their pools in**: what is
/// served of each once the guard accepts its build.
#[derive(Debug)]
pub(crate) struct Own {
    /// What it was made of.
    of: Vec<(usize, BTreeSet<Address>)>,
    pub venues: VenueSet,
    pools: HashSet<Address>,
}

impl Own {
    /// `None` where no venue is served so.
    pub fn of(served: &[OfVenue<'_>]) -> Option<Own> {
        let mut own = Own {
            of: Vec::new(),
            venues: VenueSet::NONE,
            pools: HashSet::new(),
        };
        for (place, pools) in served {
            own.of.push((*place, (*pools).clone()));
            let ix = VenueIx(u16::try_from(*place).unwrap_or(u16::MAX));
            own.venues = own.venues.with(ix);
            own.pools.extend(pools.iter().copied());
        }
        (!served.is_empty()).then_some(own)
    }

    /// Whether `own` is what [`Own::of`] makes of `served`.
    pub fn is_of(own: Option<&Own>, served: &[OfVenue<'_>]) -> bool {
        let of = own.map_or(&[][..], |own| &own.of);
        of.len() == served.len()
            && (of.iter().zip(served)).all(|((place, pools), b)| (*place, pools) == *b)
    }

    /// Whether the pool at `key`, of the venue at `venue`, is served.
    pub fn serves(&self, venue: VenueIx, key: &Address) -> bool {
        !self.venues.has(venue) || self.pools.contains(key)
    }

    /// The first step of `routes` through a pool that is not served.
    pub fn not_served<'r>(&self, routes: &'r [Route]) -> Option<&'r Step> {
        (routes.iter().flat_map(|route| route.steps.iter()))
            .find(|step| !self.serves(step.venue, &step.pool))
    }
}

/// **`market` with the pools `own` does not serve stopped**: each is read
/// as one that does not trade ([`Status::Stopped`]), whatever the market
/// says of it, so that nothing is priced on it and it is asked for by no
/// one. Nobody runs ahead of a search of it ([`Market::ahead`]): who does
/// reads the index itself, and would tell the price of any pool.
pub(crate) struct Served<'a, M> {
    pub market: &'a M,
    pub own: &'a Own,
}

/// A state read through [`Served`], and whether its pool is served.
pub(crate) struct ServedPin<P> {
    pin: P,
    served: bool,
}

impl<P: Pinned> Pinned for ServedPin<P> {
    fn held(&self) -> Held<'_> {
        let mut held = self.pin.held();
        if !self.served {
            held.status = &Status::Stopped(NOT_SHOWN);
        }
        held
    }
}

impl<M: Market> Served<'_, M> {
    fn pin<P: Pinned>(&self, pin: P) -> ServedPin<P> {
        let served = {
            let held = pin.held();
            self.own.serves(held.venue, &held.key)
        };
        ServedPin { pin, served }
    }
}

impl<M: Market> Market for Served<'_, M> {
    type Pin<'m>
        = ServedPin<M::Pin<'m>>
    where
        Self: 'm;

    fn mint(&self, key: &Address) -> Option<MintId> {
        self.market.mint(key)
    }

    fn mint_info(&self, mint: MintId) -> MintInfo {
        self.market.mint_info(mint)
    }

    fn edges(&self, mint: MintId, out: &mut Edges) -> usize {
        self.market.edges(mint, out)
    }

    fn pair(&self, a: MintId, b: MintId, out: &mut Edges) -> usize {
        self.market.pair(a, b, out)
    }

    /// **Ranks that hold a pool not served rank nothing**: the search then
    /// reads every pool of the pair, those served below the ranks with
    /// them.
    fn top(&self, a: MintId, b: MintId, input: MintId, band: u8, out: &mut [PoolId; TOP]) -> usize {
        let n = self.market.top(a, b, input, band, out).min(TOP);
        let stopped = |at: &PoolId| {
            let pin = self.market.pool(*at);
            pin.is_some_and(|pin| !self.pin(pin).served)
        };
        match out[..n].iter().any(stopped) {
            true => 0,
            false => n,
        }
    }

    fn near(&self, mint: MintId, out: &mut [MintId]) -> usize {
        self.market.near(mint, out)
    }

    fn near_any(&self, mint: MintId, out: &mut [MintId]) -> usize {
        self.market.near_any(mint, out)
    }

    fn depth(&self, pool: PoolId, mint: MintId) -> u64 {
        self.market.depth(pool, mint)
    }

    fn mint_key(&self, mint: MintId) -> Address {
        self.market.mint_key(mint)
    }

    // What a pool pays at most: a pool that is not served is priced
    // nothing on whatever its ceiling.
    fn spot(&self, pool: PoolId, input: MintId) -> Spot {
        self.market.spot(pool, input)
    }

    fn ladder(&self, pool: PoolId, input: MintId) -> Ladder {
        self.market.ladder(pool, input)
    }

    fn keeps_ladders(&self) -> bool {
        self.market.keeps_ladders()
    }

    fn rates(&self, mint: MintId) -> Option<Arc<Rates>> {
        self.market.rates(mint)
    }

    fn middles_of(&self, a: MintId, b: MintId) -> Option<Arc<Middles>> {
        self.market.middles_of(a, b)
    }

    fn degree(&self, mint: MintId) -> usize {
        self.market.degree(mint)
    }

    fn hubs(&self) -> &[MintId] {
        self.market.hubs()
    }

    fn pool(&self, at: PoolId) -> Option<ServedPin<M::Pin<'_>>> {
        self.market.pool(at).map(|pin| self.pin(pin))
    }

    fn hold<'m>(
        &'m self,
        pools: &[PoolId],
        from: MintId,
        amount: u64,
        pins: &mut Pins<ServedPin<M::Pin<'m>>>,
    ) {
        let mut held: Pins<M::Pin<'m>> = [const { None }; HELD];
        self.market.hold(pools, from, amount, &mut held);
        for (pin, held) in pins.iter_mut().zip(held) {
            *pin = held.map(|held| self.pin(held));
        }
    }

    fn looked(&self, mint: &Address) -> Looked {
        self.market.looked(mint)
    }

    /// A pool the chain stopped says the pair's price whether or not it is
    /// served: nothing is traded on it.
    fn stopped(&self, a: MintId, b: MintId) -> Option<ServedPin<M::Pin<'_>>> {
        let pin = self.market.stopped(a, b)?;
        Some(ServedPin { pin, served: true })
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
