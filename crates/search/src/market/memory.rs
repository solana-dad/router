//! **A market held in memory**: pools opened by their modules on accounts
//! a caller gives, kept in hash maps, and answered in the market's fixed
//! order.
//!
//! It is the double of the router's index for the tests of the search:
//! what the index keeps write by write, this computes when it is asked,
//! from the pools and the accounts it was given. Whenever the accounts
//! change every pool is opened again on them, as a model that reopens on
//! every write would; a state kept as a pair's stopped one keeps the
//! accounts of its moment. Slow and simple: what a search reads of it is
//! what it reads of the index for the same pools.
//!
//! A pool's status is worked out as the index works it out, whenever the
//! pool is opened: [`Status::Stopped`] where its account's bytes say it
//! does not trade ([`Venue::trading`]), [`Status::Missing`] with the first
//! account its quotes read ([`Pool::reads`]) that is not held, else
//! [`Status::Trades`]: an account held not on chain is the module's to
//! read, and lacks nothing. Opened again on new accounts and refused: an
//! account not held makes it missing, one not on chain absent, a pool
//! that does not trade stopped, its own account not on chain lets it go,
//! and any other refusal makes it [`Status::Refused`], in no list, its
//! last state kept.
//!
//! What a test says and the index works out for itself is set by hand:
//! the clock and the head, the hubs, a pool's status and slot until the
//! accounts change, the last state a stopped pool priced on, whether a
//! mint was looked at in full and whether its pair migrates.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU32, Ordering as Atomic};
use std::sync::Arc;

use dad_venue::{
    Accounts, Address, Candidate, Clock, Held as Holding, Mode, Pool, Query, Refusal, Registry,
    Role, Venue, Walk,
};

use crate::route::Ahead;

use super::{
    order, text_order, Edge, Edges, Held, Looked, Market, MintId, MintInfo, Pinned, Pins, PoolId,
    Status, VenueIx, BUSY, RANKED, RANK_AMOUNTS, TOP,
};

/// The accounts a market holds, one moment of them.
pub type Moment = Arc<dyn Accounts + Send + Sync>;

/// One pool of the market: its state, and what the market says of it.
#[derive(Clone)]
struct Entry {
    id: PoolId,
    pool: Arc<dyn Pool>,
    /// What it was opened from, to open it again.
    at: Candidate,
    venue: VenueIx,
    key: Address,
    text: String,
    order: u32,
    mints: [MintId; 2],
    state_slot: u64,
    status: Status,
    /// The accounts of the state's moment.
    accounts: Moment,
    /// Its spots, each way, worked out when it is held ([`Spot`]), as an
    /// index publishes them with the state.
    spots: [super::Spot; 2],
}

/// One mint of the market: its address, its epoch and its pools but those
/// refused, in a hash set, whose order no reader sees.
struct Row {
    key: Address,
    epoch: u32,
    pools: HashSet<PoolId>,
}

/// **A market held in memory.** See the [module](self).
pub struct MemoryMarket {
    venues: Vec<&'static dyn Venue>,
    accounts: Moment,
    clock: Option<Clock>,
    head: u64,
    hubs: Vec<MintId>,
    rows: Vec<Row>,
    mints: HashMap<Address, MintId>,
    pools: Vec<Option<Entry>>,
    keys: HashMap<Address, PoolId>,
    uses: Vec<AtomicU32>,
    stopped: HashMap<(MintId, MintId), Entry>,
    looked: HashMap<Address, Looked>,
    migrating: HashSet<MintId>,
    crew: Option<(Ahead, RunAhead)>,
    asleep: HashSet<PoolId>,
    woken: AtomicU32,
    near_reads: AtomicU32,
    ladders: bool,
}

/// **Who runs ahead of a memory market's asks**: called on the asker's
/// thread as an ask opens a job, with the market and its table.
pub type RunAhead = Arc<dyn Fn(&MemoryMarket, &Ahead) + Send + Sync>;

/// **A reader's hold on a pool of a [`MemoryMarket`]**: a borrow of the
/// market, which nothing changes while it lasts.
pub struct MemoryPin<'m>(&'m Entry);

impl Pinned for MemoryPin<'_> {
    fn held(&self) -> Held<'_> {
        let entry = self.0;
        Held {
            pool: &*entry.pool,
            venue: entry.venue,
            accounts: &*entry.accounts,
            key: entry.key,
            text: &entry.text,
            order: entry.order,
            state_slot: entry.state_slot,
            status: &entry.status,
        }
    }
}

/// A pair's key, whichever way it is named.
fn pair_key(a: MintId, b: MintId) -> (MintId, MintId) {
    (a.min(b), a.max(b))
}

/// The reason of a pool whose account's bytes say it does not trade.
const STOPPED: &str = "the pool's account says it does not trade";

/// What a refusal to open a held pool again makes of its status, but for
/// its own account not on chain, which lets the pool go.
fn status_of(refusal: Refusal) -> Status {
    match refusal {
        Refusal::NotHeld(key) => Status::Missing(key),
        Refusal::Absent(key) => Status::Absent(key),
        Refusal::Inactive(why) => Status::Stopped(why),
        other => Status::Refused(other),
    }
}

/// **The status of a pool its module opened**: stopped where its account's
/// bytes say so; else missing the first account its quotes read that is
/// not held; else trading. One held not on chain lacks nothing: the
/// module prices on it or refuses `absent`.
fn opened(venue: &dyn Venue, pool: &dyn Pool, accounts: &dyn Accounts) -> Status {
    if let Holding::Present(account) = accounts.get(&pool.key()) {
        if venue.trading(Role::Pool, &account.data) == Some(false) {
            return Status::Stopped(STOPPED);
        }
    }
    let pair = pool.pair();
    for input in [pair.base.mint, pair.quote.mint] {
        for key in pool.reads(&input, Walk::WIDEST, accounts) {
            if matches!(accounts.get(&key), Holding::NotHeld) {
                return Status::Missing(key);
            }
        }
    }
    Status::Trades
}

impl MemoryMarket {
    /// A market of the venues of `registry`, each at its place, on
    /// `accounts`, with no pool, no clock, head 0 and no hub.
    pub fn new(registry: &Registry, accounts: Moment) -> MemoryMarket {
        MemoryMarket {
            venues: registry.venues().to_vec(),
            accounts,
            clock: None,
            ladders: false,
            head: 0,
            hubs: Vec::new(),
            rows: Vec::new(),
            mints: HashMap::new(),
            pools: Vec::new(),
            keys: HashMap::new(),
            uses: Vec::new(),
            stopped: HashMap::new(),
            looked: HashMap::new(),
            migrating: HashSet::new(),
            crew: None,
            asleep: HashSet::new(),
            woken: AtomicU32::new(0),
            near_reads: AtomicU32::new(0),
        }
    }

    /// The market's asks run ahead of by `who` from `units` units on, or
    /// by nobody.
    pub fn set_crew(&mut self, units: u32, who: Option<RunAhead>) {
        self.crew = who.map(|who| (Ahead::from_units(units), who));
    }

    /// The pool is asleep: held by nobody ahead of its price
    /// ([`Market::hold`]), and counted each time it is asked for by its
    /// number ([`MemoryMarket::woken`]).
    pub fn set_asleep(&mut self, at: PoolId) {
        self.asleep.insert(at);
    }

    /// The times a pool asleep was asked for.
    pub fn woken(&self) -> u32 {
        self.woken.load(Atomic::Relaxed)
    }

    /// The times a mint's neighbours were read ([`Market::near`]).
    pub fn near_reads(&self) -> u32 {
        self.near_reads.load(Atomic::Relaxed)
    }

    pub fn set_clock(&mut self, clock: Option<Clock>) {
        self.clock = clock;
        for at in 0..self.pools.len() {
            if let Some(entry) = &self.pools[at] {
                let spots = self.spots_of(entry);
                if let Some(entry) = &mut self.pools[at] {
                    entry.spots = spots;
                }
            }
        }
    }

    /// A pool's spots each way, on its accounts at the market's clock.
    fn spots_of(&self, entry: &Entry) -> [super::Spot; 2] {
        match self.clock {
            Some(clock) => entry.mints.map(|mint| {
                let key = self.rows[mint.0 as usize].key;
                super::Spot::of(&*entry.pool, &*entry.accounts, &clock, key)
            }),
            None => [super::Spot::NONE; 2],
        }
    }

    /// **Whether it answers each pool's ladder** ([`Market::ladder`]),
    /// worked out when asked as an index works it out with the busy
    /// mints' rates; off at first.
    pub fn set_ladders(&mut self, ladders: bool) {
        self.ladders = ladders;
    }

    pub fn set_head(&mut self, head: u64) {
        self.head = head;
    }

    /// The number of the mint at `key`, which the market holds from now
    /// on.
    pub fn add_mint(&mut self, key: Address) -> MintId {
        if let Some(&id) = self.mints.get(&key) {
            return id;
        }
        let id = MintId(self.rows.len() as u32);
        self.rows.push(Row {
            key,
            epoch: 0,
            pools: HashSet::new(),
        });
        self.mints.insert(key, id);
        id
    }

    /// The hubs, by address, in the settings' order.
    pub fn set_hubs(&mut self, hubs: &[Address]) {
        self.hubs = hubs.iter().map(|&key| self.add_mint(key)).collect();
    }

    /// **Opens the pool at `at`** with the module whose pools' owner owns its
    /// account, on the market's accounts: its number, the same as before
    /// for a pool already held. A pool its module refuses is not held, and
    /// one already held stays as it was.
    pub fn open(&mut self, at: Candidate) -> Result<PoolId, Refusal> {
        let account = self.accounts.account(&at.pool)?;
        let (place, venue) = self
            .venues
            .iter()
            .enumerate()
            .find(|(_, v)| v.info().owns_pools(&account.owner))
            .map(|(place, venue)| (place, *venue))
            .ok_or(Refusal::Degenerate(
                "no venue of the registry owns the account",
            ))?;
        let pool = venue.open(&at, &*self.accounts)?;
        let pair = pool.pair();
        let mints = [
            self.add_mint(pair.base.mint),
            self.add_mint(pair.quote.mint),
        ];
        let key = pool.key();
        let id = match self.keys.get(&key) {
            Some(&id) => id,
            None => {
                let id = PoolId(self.pools.len() as u32);
                self.keys.insert(key, id);
                self.pools.push(None);
                self.uses.push(AtomicU32::new(0));
                id
            }
        };
        let text = key.to_string();
        let entry = Entry {
            id,
            status: opened(venue, &*pool, &*self.accounts),
            pool,
            at,
            venue: VenueIx(place as u16),
            key,
            order: order(&text),
            text,
            mints,
            state_slot: self.head,
            accounts: Arc::clone(&self.accounts),
            spots: [super::Spot::NONE; 2],
        };
        self.replace(id, entry);
        Ok(id)
    }

    /// Lets the pool at `key` go: it is in no list from now on, and its
    /// mints' epochs move. `false` where it was not held.
    pub fn remove(&mut self, key: &Address) -> bool {
        let Some(id) = self.keys.remove(key) else {
            return false;
        };
        if let Some(old) = self.pools[id.0 as usize].take() {
            for mint in old.mints {
                let row = &mut self.rows[mint.0 as usize];
                row.pools.remove(&id);
                row.epoch = row.epoch.wrapping_add(1);
            }
        }
        true
    }

    /// **The accounts change**: every pool is opened again on them, its
    /// own module asked first ([`Pool::reopen`]), its slot the head and its
    /// status worked out again (see the [module](self)). A pool refused
    /// keeps its last state and its slot: missing what was not held or not
    /// on chain, stopped where it does not trade, let go where its own
    /// account is not on chain, and refused, in no list, for anything else.
    pub fn set_accounts(&mut self, accounts: Moment) {
        self.accounts = accounts;
        let mut gone = Vec::new();
        for at in 0..self.pools.len() {
            let Some(mut entry) = self.pools[at].clone() else {
                continue;
            };
            let venue = self.venues[usize::from(entry.venue.0)];
            let again = match entry.pool.reopen(&*self.accounts) {
                Some(again) => again,
                None => venue.open(&entry.at, &*self.accounts),
            };
            match again {
                Ok(pool) => {
                    entry.status = opened(venue, &*pool, &*self.accounts);
                    entry.pool = pool;
                    entry.accounts = Arc::clone(&self.accounts);
                    entry.state_slot = self.head;
                }
                Err(Refusal::Absent(key)) if key == entry.key => {
                    gone.push(key);
                    continue;
                }
                Err(refusal) => entry.status = status_of(refusal),
            }
            self.replace(PoolId(at as u32), entry);
        }
        for key in gone {
            self.remove(&key);
        }
    }

    /// What the market says of a pool, until the accounts change.
    pub fn set_status(&mut self, pool: PoolId, status: Status) {
        if let Some(mut entry) = self.entry(pool).cloned() {
            entry.status = status;
            self.replace(pool, entry);
        }
    }

    /// The slot a pool's state is of, until the accounts change.
    pub fn set_state_slot(&mut self, pool: PoolId, slot: u64) {
        if let Some(Some(entry)) = self.pools.get_mut(pool.0 as usize) {
            entry.state_slot = slot;
        }
    }

    /// **Keeps the pool's state now as the last its pair priced on**
    /// ([`Market::stopped`]), with the accounts of this moment.
    pub fn keep_stopped(&mut self, pool: PoolId) {
        if let Some(entry) = self.entry(pool).cloned() {
            let [a, b] = entry.mints;
            self.stopped.insert(pair_key(a, b), entry);
        }
    }

    /// The pair has no stopped state any more.
    pub fn clear_stopped(&mut self, a: MintId, b: MintId) {
        self.stopped.remove(&pair_key(a, b));
    }

    /// Whether every pool of the mint at `mint` was looked for: by
    /// default [`Looked::Complete`], what the market holds being all
    /// there is.
    pub fn set_looked(&mut self, mint: Address, looked: Looked) {
        self.looked.insert(mint, looked);
    }

    pub fn set_migrating(&mut self, mint: MintId, migrating: bool) {
        if migrating {
            self.migrating.insert(mint);
        } else {
            self.migrating.remove(&mint);
        }
    }

    /// The number of the pool at `key`.
    pub fn pool_id(&self, key: &Address) -> Option<PoolId> {
        self.keys.get(key).copied()
    }

    /// How often a search said it used the pool ([`Market::used`]).
    pub fn uses(&self, pool: PoolId) -> u32 {
        self.uses
            .get(pool.0 as usize)
            .map_or(0, |n| n.load(Atomic::Relaxed))
    }

    fn entry(&self, pool: PoolId) -> Option<&Entry> {
        self.pools.get(pool.0 as usize)?.as_ref()
    }

    /// Puts `entry` at `id`, in its mints' rows unless it is refused, and
    /// moves the epochs of the mints a pool came to, left or changed its
    /// status on.
    fn replace(&mut self, id: PoolId, entry: Entry) {
        let mut entry = entry;
        entry.spots = self.spots_of(&entry);
        let old = self.pools[id.0 as usize].take();
        let changed = old.as_ref().is_none_or(|old| old.status != entry.status);
        let listed = !matches!(entry.status, Status::Refused(_));
        let mut touched: Vec<MintId> = old.iter().flat_map(|old| old.mints).collect();
        touched.extend(entry.mints);
        touched.sort_unstable();
        touched.dedup();
        for mint in touched {
            let row = &mut self.rows[mint.0 as usize];
            let now = listed && entry.mints.contains(&mint);
            let moved = if now {
                row.pools.insert(id)
            } else {
                row.pools.remove(&id)
            };
            if moved || changed {
                row.epoch = row.epoch.wrapping_add(1);
            }
        }
        self.pools[id.0 as usize] = Some(entry);
    }

    fn busy(&self, mint: MintId) -> bool {
        self.hubs.contains(&mint) || self.rows[mint.0 as usize].pools.len() > BUSY
    }

    /// The pools of `mint` whose other mint `other` admits, in the fixed
    /// order, each with that other mint.
    fn listed(&self, mint: MintId, other: impl Fn(MintId) -> bool) -> Vec<(&Entry, MintId)> {
        let Some(row) = self.rows.get(mint.0 as usize) else {
            return Vec::new();
        };
        // The row's own order is a hash set's: the list is sorted.
        let mut listed: Vec<(&Entry, MintId)> = row
            .pools
            .iter()
            .filter_map(|&id| {
                let entry = self.entry(id)?;
                let [a, b] = entry.mints;
                let across = if a == mint { b } else { a };
                other(across).then_some((entry, across))
            })
            .collect();
        listed.sort_by(|(x, _), (y, _)| text_order((x.order, &x.text), (y.order, &y.text)));
        listed
    }

    /// Writes `listed` into `out`.
    fn write(listed: &[(&Entry, MintId)], out: &mut Edges) -> usize {
        out.clear();
        for (entry, other) in listed {
            out.push(Edge {
                other: *other,
                pool: entry.id,
                venue: entry.venue,
                order: entry.order,
            });
        }
        out.len()
    }

    /// What a pool holds of `mint` in the vault its account names for it:
    /// nothing where it names none, or the vault does not read.
    fn vault_depth(&self, entry: &Entry, mint: &Address) -> u64 {
        let Holding::Present(account) = entry.accounts.get(&entry.key) else {
            return 0;
        };
        let venue = self.venues[usize::from(entry.venue.0)];
        let Some(named) = venue.names(Role::Pool, &account.data) else {
            return 0;
        };
        named
            .mints
            .iter()
            .zip(named.vaults)
            .find(|(m, _)| *m == mint)
            .and_then(|(_, vault)| vault)
            .and_then(|vault| dad_token::account::balance(&*entry.accounts, &vault).ok())
            .unwrap_or(0)
    }
}

impl Market for MemoryMarket {
    type Pin<'m> = MemoryPin<'m>;

    fn mint(&self, key: &Address) -> Option<MintId> {
        self.mints.get(key).copied()
    }

    fn mint_info(&self, mint: MintId) -> MintInfo {
        match self.rows.get(mint.0 as usize) {
            Some(row) => MintInfo::read(&*self.accounts, row.key),
            None => MintInfo {
                key: Address::default(),
                mint: Err(Refusal::Degenerate("the market holds no such mint")),
            },
        }
    }

    fn edges(&self, mint: MintId, out: &mut Edges) -> usize {
        if self.rows.get(mint.0 as usize).is_none() || self.busy(mint) {
            out.clear();
            return 0;
        }
        MemoryMarket::write(&self.listed(mint, |_| true), out)
    }

    fn pair(&self, a: MintId, b: MintId, out: &mut Edges) -> usize {
        if a == b {
            out.clear();
            return 0;
        }
        MemoryMarket::write(&self.listed(a, |other| other == b), out)
    }

    fn top(&self, a: MintId, b: MintId, input: MintId, band: u8, out: &mut [PoolId; TOP]) -> usize {
        let (Some(clock), Some(&amount)) = (self.clock, RANK_AMOUNTS.get(usize::from(band))) else {
            return 0;
        };
        let listed = self.listed(a, |other| other == b);
        if (input != a && input != b) || a == b || listed.len() < RANKED {
            return 0;
        }
        let input = self.rows[input.0 as usize].key;
        let mut paid: Vec<(u64, &Entry)> = listed
            .iter()
            .filter_map(|(entry, _)| {
                let quoted = entry.pool.quote(&Query {
                    accounts: &*entry.accounts,
                    clock: &clock,
                    input,
                    amount,
                    mode: Mode::ExactIn,
                    walk: Walk::WIDEST,
                });
                Some((quoted.ok()?.amount, *entry))
            })
            .collect();
        // Most first; of equal ones, the fixed order, which `listed` is in.
        paid.sort_by(|(x, _), (y, _)| y.cmp(x));
        let mut written = 0;
        for ((_, entry), place) in paid.iter().zip(out.iter_mut()) {
            *place = entry.id;
            written += 1;
        }
        written
    }

    fn near(&self, mint: MintId, out: &mut [MintId]) -> usize {
        self.near_reads.fetch_add(1, Atomic::Relaxed);
        let Some(row) = self.rows.get(mint.0 as usize) else {
            return 0;
        };
        let mut near: Vec<(MintId, u64)> = self
            .listed(mint, |_| true)
            .into_iter()
            .map(|(entry, other)| (other, self.vault_depth(entry, &row.key)))
            .collect();
        // The deepest pool to each neighbour, then the deepest first, ties by
        // the neighbours' addresses.
        near.sort_unstable_by(|(a, x), (b, y)| a.cmp(b).then(y.cmp(x)));
        near.dedup_by_key(|(other, _)| *other);
        near.sort_by(|(a, x), (b, y)| {
            y.cmp(x).then_with(|| {
                self.rows[a.0 as usize]
                    .key
                    .cmp(&self.rows[b.0 as usize].key)
            })
        });
        let mut written = 0;
        for ((other, _), place) in near.iter().zip(out.iter_mut()) {
            *place = *other;
            written += 1;
        }
        written
    }

    fn depth(&self, pool: PoolId, mint: MintId) -> u64 {
        match (self.entry(pool), self.rows.get(mint.0 as usize)) {
            (Some(entry), Some(row)) if entry.mints.contains(&mint) => {
                self.vault_depth(entry, &row.key)
            }
            _ => 0,
        }
    }

    /// Worked out when asked, on the accounts the pool is priced on.
    fn spot(&self, pool: PoolId, input: MintId) -> super::Spot {
        match (
            self.entry(pool),
            self.rows.get(input.0 as usize),
            self.clock,
        ) {
            (Some(entry), Some(row), Some(clock)) if entry.mints.contains(&input) => {
                super::Spot::of(&*entry.pool, &*entry.accounts, &clock, row.key)
            }
            _ => super::Spot::NONE,
        }
    }

    /// Worked out when asked, where it answers ladders, from the pool's
    /// spot and what its vault of the other mint holds.
    fn keeps_ladders(&self) -> bool {
        self.ladders
    }

    fn ladder(&self, pool: PoolId, input: MintId) -> super::Ladder {
        if !self.ladders {
            return super::Ladder::NONE;
        }
        let other = match self.entry(pool) {
            Some(entry) if entry.mints.contains(&input) => {
                entry.mints.into_iter().find(|&mint| mint != input)
            }
            _ => None,
        };
        match (
            self.ladders,
            other,
            self.clock,
            self.rows.get(input.0 as usize),
        ) {
            (true, Some(other), Some(clock), Some(row)) => {
                let entry = self.entry(pool).expect("held");
                super::Ladder::of(
                    &*entry.pool,
                    &*entry.accounts,
                    &clock,
                    row.key,
                    self.spot(pool, input),
                    self.depth(pool, other),
                )
            }
            _ => super::Ladder::NONE,
        }
    }

    /// Worked out when asked, from the two busy mints' rates.
    fn middles_of(&self, a: MintId, b: MintId) -> Option<Arc<super::Middles>> {
        let (low, high) = (a.min(b), a.max(b));
        Some(Arc::new(super::Middles::of(
            self.rates(low)?,
            self.rates(high)?,
        )))
    }

    /// Worked out when asked, for a busy mint, from its pools' spots.
    fn rates(&self, mint: MintId) -> Option<Arc<super::Rates>> {
        let row = self.rows.get(mint.0 as usize)?;
        if row.pools.len() <= BUSY {
            return None;
        }
        let mut rates: std::collections::BTreeMap<MintId, super::Rate> = Default::default();
        for (entry, other) in self.listed(mint, |_| true) {
            let (Some(other_row), Some(pool)) = (
                self.rows.get(other.0 as usize),
                self.pool_id(&entry.pool.key()),
            ) else {
                continue;
            };
            let rate = rates.entry(other).or_insert(super::Rate::empty(other));
            rate.join_laddered(
                (self.spot(pool, mint), &self.ladder(pool, mint)),
                (self.spot(pool, other), &self.ladder(pool, other)),
                self.vault_depth(entry, &row.key),
                self.vault_depth(entry, &other_row.key),
            );
        }
        Some(Arc::new(super::Rates::of(rates.into_values().collect())))
    }

    fn degree(&self, mint: MintId) -> usize {
        self.rows
            .get(mint.0 as usize)
            .map_or(0, |row| row.pools.len())
    }

    fn hubs(&self) -> &[MintId] {
        &self.hubs
    }

    fn pool(&self, at: PoolId) -> Option<MemoryPin<'_>> {
        if self.asleep.contains(&at) {
            self.woken.fetch_add(1, Atomic::Relaxed);
        }
        self.entry(at).map(MemoryPin)
    }

    fn hold<'m>(
        &'m self,
        pools: &[PoolId],
        _from: MintId,
        _amount: u64,
        pins: &mut Pins<MemoryPin<'m>>,
    ) {
        for (pin, pool) in pins.iter_mut().zip(pools) {
            if !self.asleep.contains(pool) {
                *pin = self.pool(*pool);
            }
        }
    }

    fn ahead(&self) -> Option<&Ahead> {
        self.crew.as_ref().map(|(ahead, _)| ahead)
    }

    fn ahead_opened(&self) {
        if let Some((ahead, who)) = &self.crew {
            who(self, ahead);
        }
    }

    fn looked(&self, mint: &Address) -> Looked {
        self.looked.get(mint).copied().unwrap_or(Looked::Complete)
    }

    fn stopped(&self, a: MintId, b: MintId) -> Option<MemoryPin<'_>> {
        self.stopped.get(&pair_key(a, b)).map(MemoryPin)
    }

    fn migrating(&self, mint: MintId) -> bool {
        self.migrating.contains(&mint)
    }

    fn epoch(&self, mint: MintId) -> u32 {
        self.rows.get(mint.0 as usize).map_or(0, |row| row.epoch)
    }

    fn clock(&self) -> Option<Clock> {
        self.clock
    }

    fn head(&self) -> u64 {
        self.head
    }

    fn used(&self, pool: PoolId) {
        if let Some(uses) = self.uses.get(pool.0 as usize) {
            uses.fetch_add(1, Atomic::Relaxed);
        }
    }

    /// Nothing to count: a number is a pool's place in a list that only
    /// grows, given once.
    fn read_begin(&self) -> u64 {
        0
    }

    fn read_done(&self, _begun: u64) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    use dad_testkit::accounts::{address, Chain};
    use dad_testkit::curve::CurveSpec;
    use dad_testkit::vaults::{self, VaultsSpec};
    use dad_testkit::{CLOCK, KIT_CURVE, KIT_VAULTS, KIT_WALK};

    /// **A pool is opened with the venue whose pools its owner owns**, its
    /// swap another program's.
    #[test]
    fn a_wrapped_venues_pool_opens_by_its_owner() {
        let registry =
            Registry::new([&KIT_CURVE as &'static dyn Venue, &dad_testkit::KIT_WRAPPED]).unwrap();
        let mut chain = Chain::new();
        let spec = VaultsSpec::new(
            address("wrapped pool"),
            address("wrapped a"),
            address("wrapped b"),
            [1 << 30; 2],
        );
        spec.put(&mut chain);
        let mut market = MemoryMarket::new(&registry, Arc::new(chain));
        let id = market.open(spec.candidate()).unwrap();
        assert_eq!(market.pool_id(&spec.key), Some(id));
    }

    /// The kit's venues: the vaults' pools at place 1.
    fn registry() -> Registry {
        Registry::new([
            &KIT_CURVE as &'static dyn Venue,
            &KIT_VAULTS as &'static dyn Venue,
            &KIT_WALK as &'static dyn Venue,
        ])
        .unwrap()
    }

    const CURVE: VenueIx = VenueIx(0);
    const VAULTS: VenueIx = VenueIx(1);

    /// An address of these first bytes, the rest a pattern.
    fn led_by(first: u8) -> Address {
        let mut bytes = [0xA7u8; 32];
        bytes[0] = first;
        Address::new_from_array(bytes)
    }

    fn mint(n: usize) -> Address {
        address(&format!("mint {n:04}"))
    }

    /// Made-up pool addresses whose texts are in no order of `n`.
    fn pool_key(n: usize) -> Address {
        address(&format!("{:04} pool", (n * 7_919) % 10_000))
    }

    /// A market of the pools of `specs`, opened in that order, at the
    /// kit's clock and head 100.
    fn market(chain: &Chain, specs: &[VaultsSpec]) -> MemoryMarket {
        let mut market = MemoryMarket::new(&registry(), Arc::new(chain.clone()));
        market.set_clock(Some(CLOCK));
        market.set_head(100);
        for spec in specs {
            market.open(spec.candidate()).unwrap();
        }
        market
    }

    /// What `amount` of `input` pays on the state `pin` holds.
    fn quote(pin: &impl Pinned, input: Address, amount: u64) -> Result<u64, Refusal> {
        let held = pin.held();
        held.pool
            .quote(&Query {
                accounts: held.accounts,
                clock: &CLOCK,
                input,
                amount,
                mode: Mode::ExactIn,
                walk: Walk::WIDEST,
            })
            .map(|q| q.amount)
    }

    fn texts(market: &MemoryMarket, edges: &Edges) -> Vec<String> {
        edges
            .iter()
            .map(|e| market.pool(e.pool).unwrap().held().text.to_string())
            .collect()
    }

    /// **The proof of the order**: a mint's pools and a pair's are in the
    /// order of their texts, whatever order they were opened in.
    #[test]
    fn a_mints_pools_come_in_the_order_of_their_text() {
        let coin = mint(0);
        let mut chain = Chain::new();
        // Forty pools of the coin, each against a mint of its own, and
        // eight more against one mint.
        let mut specs: Vec<VaultsSpec> = (1..=40)
            .map(|n| VaultsSpec::new(pool_key(n), coin, mint(n), [1_000_000, 2_000_000]))
            .collect();
        specs
            .extend((41..=48).map(|n| VaultsSpec::new(pool_key(n), mint(1), coin, [5_000, 7_000])));
        // Two whose texts differ in length, so that the order of their
        // bytes is not the order of their texts: 0x05 first by its bytes,
        // last by its text, which is a character shorter.
        let (short, long) = (led_by(0x05), led_by(0x10));
        assert!(short < long && short.to_string() > long.to_string());
        assert_eq!(short.to_string().len() + 1, long.to_string().len());
        specs.push(VaultsSpec::new(short, coin, mint(49), [10, 10]));
        specs.push(VaultsSpec::new(long, coin, mint(50), [10, 10]));
        for spec in &specs {
            spec.put(&mut chain);
        }
        // And the coin's curve, a pool of another venue.
        let curve = CurveSpec::new(coin);
        curve.put(&mut chain);
        let mut forward = market(&chain, &specs);
        let mut reversed_specs = specs.clone();
        reversed_specs.reverse();
        let mut reversed = market(&chain, &[]);
        reversed.open(curve.candidate()).unwrap();
        for spec in &reversed_specs {
            reversed.open(spec.candidate()).unwrap();
        }
        forward.open(curve.candidate()).unwrap();

        let mut edges = Edges::new();
        let mut again = Edges::with_capacity(64);
        let id = forward.mint(&coin).unwrap();
        assert_eq!(forward.edges(id, &mut edges), 51);
        let listed = texts(&forward, &edges);
        let mut sorted = listed.clone();
        sorted.sort();
        assert_eq!(listed, sorted, "a mint's pools in the order of their text");
        // Opened the other way, the same pools in the same order.
        assert_eq!(
            reversed.edges(reversed.mint(&coin).unwrap(), &mut again),
            51
        );
        assert_eq!(texts(&reversed, &again), listed);
        for edge in edges.iter() {
            let held = forward.pool(edge.pool).unwrap();
            let held = held.held();
            assert_eq!(edge.order, order(held.text));
            // The state carries it too, for a price to read without the
            // text.
            assert_eq!(held.order, order(held.text));
            // Its venue's place, on the edge and in the state alike.
            let place = if held.key == curve.key() {
                CURVE
            } else {
                VAULTS
            };
            assert_eq!((edge.venue, held.venue), (place, place));
            let pair = held.pool.pair();
            let other = if pair.base.mint == coin {
                pair.quote.mint
            } else {
                pair.base.mint
            };
            assert_eq!(forward.mint(&other), Some(edge.other));
        }
        // A pair's pools, whichever way it is asked, each edge across to
        // the other mint.
        let one = forward.mint(&mint(1)).unwrap();
        assert_eq!(forward.pair(id, one, &mut edges), 9);
        let pair = texts(&forward, &edges);
        let mut sorted = pair.clone();
        sorted.sort();
        assert_eq!(pair, sorted);
        assert!(edges.iter().all(|e| e.other == one));
        assert_eq!(forward.pair(one, id, &mut again), 9);
        assert_eq!(texts(&forward, &again), pair);
        assert!(again.iter().all(|e| e.other == id));
        // The list is the caller's, cleared first.
        assert_eq!(forward.pair(id, id, &mut again), 0);
        assert!(again.is_empty());
    }

    #[test]
    fn a_busy_mint_lists_none_of_its_own_pools() {
        let hub = mint(0);
        let crowded = mint(1);
        let coin = mint(2);
        let mut chain = Chain::new();
        let mut specs = vec![VaultsSpec::new(pool_key(1), coin, hub, [10, 10])];
        specs.extend(
            (0..BUSY)
                .map(|n| VaultsSpec::new(pool_key(100 + n), mint(1_000 + n), crowded, [10, 10])),
        );
        for spec in &specs {
            spec.put(&mut chain);
        }
        let mut market = market(&chain, &specs);
        let mut edges = Edges::new();
        let crowded_id = market.mint(&crowded).unwrap();
        // At the bound a mint still lists its pools.
        assert_eq!(market.edges(crowded_id, &mut edges), BUSY);
        let one_more = VaultsSpec::new(pool_key(99), mint(999), crowded, [10, 10]);
        one_more.put(&mut chain);
        market.set_accounts(Arc::new(chain.clone()));
        market.open(one_more.candidate()).unwrap();
        assert_eq!(market.edges(crowded_id, &mut edges), 0);
        // Its pools are read from their other mints, or by the pair.
        let other = market.mint(&mint(999)).unwrap();
        assert_eq!(market.edges(other, &mut edges), 1);
        assert_eq!(edges[0].other, crowded_id);
        assert_eq!(market.pair(crowded_id, other, &mut edges), 1);
        // A hub is busy whatever its count.
        let hub_id = market.mint(&hub).unwrap();
        let coin_id = market.mint(&coin).unwrap();
        assert_eq!(market.edges(hub_id, &mut edges), 1);
        market.set_hubs(&[hub]);
        assert_eq!(market.hubs(), &[hub_id]);
        assert_eq!(market.edges(hub_id, &mut edges), 0);
        assert_eq!(market.edges(coin_id, &mut edges), 1);
        assert_eq!(market.pair(hub_id, coin_id, &mut edges), 1);
    }

    /// A mint's pools are counted whether its list is read or not: a busy
    /// mint and a hub list none, and still count them all.
    #[test]
    fn a_mints_degree_counts_its_pools_busy_or_not() {
        let hub = mint(0);
        let crowded = mint(1);
        let coin = mint(2);
        let mut chain = Chain::new();
        let mut specs = vec![
            VaultsSpec::new(pool_key(1), coin, hub, [10, 10]),
            VaultsSpec::new(pool_key(2), coin, hub, [10, 10]),
            VaultsSpec::new(pool_key(3), coin, mint(3), [10, 10]),
        ];
        specs.extend(
            (0..=BUSY)
                .map(|n| VaultsSpec::new(pool_key(100 + n), mint(1_000 + n), crowded, [10, 10])),
        );
        for spec in &specs {
            spec.put(&mut chain);
        }
        let mut market = market(&chain, &specs);
        market.set_hubs(&[hub]);
        let id = |market: &MemoryMarket, key| market.mint(&key).unwrap();
        let (crowded, hub, coin) = (id(&market, crowded), id(&market, hub), id(&market, coin));
        let mut edges = Edges::new();
        assert_eq!(market.edges(crowded, &mut edges), 0, "busy");
        assert_eq!(market.degree(crowded), BUSY + 1);
        assert_eq!(market.edges(hub, &mut edges), 0, "a hub");
        assert_eq!(market.degree(hub), 2);
        assert_eq!(market.edges(coin, &mut edges), 3);
        assert_eq!(market.degree(coin), 3);
        assert_eq!(market.degree(id(&market, mint(1_000))), 1);
        assert_eq!(market.degree(MintId(9_999)), 0, "not held");
        // A pool refused is in no list and counts for none.
        let garbage = dad_testkit::accounts::account(vaults::PROGRAM, vec![9; vaults::LEN], 1);
        chain.put(pool_key(3), garbage);
        market.set_accounts(Arc::new(chain.clone()));
        assert_eq!(market.degree(coin), 2);
        assert_eq!(market.degree(id(&market, mint(3))), 0);
    }

    #[test]
    fn the_ranks_of_a_pair_are_the_pools_that_pay_most_there() {
        let (a, b) = (mint(1), mint(2));
        let mut chain = Chain::new();
        // Thirty pools, deeper and cheaper in no order of their texts; two
        // of them alike, which the fixed order ranks.
        let specs: Vec<VaultsSpec> = (0..30)
            .map(|n| {
                let depth = 1_000_000_000 + ((n * 37) % 30) as u64 * 50_000_000;
                VaultsSpec::new(pool_key(n), a, b, [depth, depth * 3])
                    .fee(((n * 11) % 7) as u16 * 10)
            })
            .chain([VaultsSpec::new(pool_key(30), a, b, [9_000_000_000, 27_000_000_000]).fee(0)])
            .chain([VaultsSpec::new(pool_key(31), a, b, [9_000_000_000, 27_000_000_000]).fee(0)])
            .collect();
        for spec in &specs {
            spec.put(&mut chain);
        }
        let mut market = market(&chain, &specs);
        let (ia, ib) = (market.mint(&a).unwrap(), market.mint(&b).unwrap());
        for (input, key) in [(ia, a), (ib, b)] {
            for band in 0..RANK_AMOUNTS.len() as u8 {
                let mut top = [PoolId::default(); TOP];
                let n = market.top(ia, ib, input, band, &mut top);
                // Every pool, quoted here, most first, ties by text.
                let amount = RANK_AMOUNTS[usize::from(band)];
                let mut every: Vec<(u64, String, PoolId)> = (0..specs.len() as u32)
                    .filter_map(|p| {
                        let pin = market.pool(PoolId(p)).unwrap();
                        let paid = quote(&pin, key, amount).ok()?;
                        Some((paid, pin.held().text.to_string(), PoolId(p)))
                    })
                    .collect();
                every.sort_by(|x, y| y.0.cmp(&x.0).then_with(|| x.1.cmp(&y.1)));
                let want: Vec<PoolId> = every.iter().take(TOP).map(|e| e.2).collect();
                assert_eq!(&top[..n], &want[..], "band {band}");
                assert_eq!(market.top(ib, ia, input, band, &mut top), n);
            }
        }
        let mut top = [PoolId::default(); TOP];
        let c = market.add_mint(mint(3));
        assert_eq!(
            market.top(ia, ib, c, 0, &mut top),
            0,
            "an input not of the pair"
        );
        assert_eq!(market.top(ia, ib, ia, 11, &mut top), 0, "past the ladder");
        market.remove(&pool_key(30));
        assert_eq!(market.top(ia, ib, ia, 3, &mut top), TOP);
        market.set_clock(None);
        assert_eq!(market.top(ia, ib, ia, 3, &mut top), 0, "no clock, no quote");
        market.set_clock(Some(CLOCK));
        // At the bound a pair is ranked, and a ranked pool gives its
        // venue's place by its number alone; one under it, it is not.
        for n in 0..7 {
            market.remove(&pool_key(n));
        }
        assert_eq!(market.pair(ia, ib, &mut Edges::new()), RANKED);
        assert_eq!(market.top(ia, ib, ia, 3, &mut top), TOP);
        assert!(top
            .iter()
            .all(|&p| market.pool(p).unwrap().held().venue == VAULTS));
        market.remove(&pool_key(7));
        assert_eq!(market.pair(ia, ib, &mut Edges::new()), RANKED - 1);
        assert_eq!(market.top(ia, ib, ia, 3, &mut top), 0);
    }

    #[test]
    fn neighbours_come_deepest_first_and_ties_by_their_address() {
        let coin = mint(0);
        let [shallow, tie_low, tie_high, deep] = [mint(1), mint(2), mint(3), mint(4)];
        assert!(tie_low < tie_high);
        let mut chain = Chain::new();
        let specs = [
            VaultsSpec::new(pool_key(1), coin, shallow, [100, 1]),
            VaultsSpec::new(pool_key(2), tie_high, coin, [1, 500]),
            VaultsSpec::new(pool_key(3), coin, tie_low, [500, 1]),
            // The deepest of its pools makes a neighbour's depth.
            VaultsSpec::new(pool_key(4), coin, deep, [50, 1]),
            VaultsSpec::new(pool_key(5), coin, deep, [900, 1]),
        ];
        for spec in &specs {
            spec.put(&mut chain);
        }
        let market = market(&chain, &specs);
        let id = |key| market.mint(&key).unwrap();
        let mut near = [MintId::default(); 8];
        assert_eq!(market.near(id(coin), &mut near), 4);
        assert_eq!(
            &near[..4],
            &[id(deep), id(tie_low), id(tie_high), id(shallow)]
        );
        let mut two = [MintId::default(); 2];
        assert_eq!(market.near(id(coin), &mut two), 2);
        assert_eq!(two, [id(deep), id(tie_low)]);
        // From the other side, what the pool holds of that side.
        assert_eq!(market.near(id(deep), &mut near), 1);
        assert_eq!(near[0], id(coin));
    }

    /// A busy mint's neighbours are answered whole, deepest first, as any
    /// other mint's: a search reads past any depth for its middles.
    #[test]
    fn a_busy_mints_neighbours_are_answered_whole() {
        let crowded = mint(0);
        let mut chain = Chain::new();
        let specs: Vec<VaultsSpec> = (0..300)
            .map(|n| {
                let held = 10_000 - n as u64;
                VaultsSpec::new(pool_key(n), crowded, mint(1 + n), [held, 1])
            })
            .collect();
        for spec in &specs {
            spec.put(&mut chain);
        }
        let mut market = market(&chain, &specs);
        let id = market.mint(&crowded).unwrap();
        assert_eq!(market.edges(id, &mut Edges::new()), 0, "busy");
        let mut near = vec![MintId::default(); market.degree(id)];
        assert_eq!(market.near(id, &mut near), 300);
        let deepest: Vec<MintId> = (0..300)
            .map(|n| market.mint(&mint(1 + n)).unwrap())
            .collect();
        assert_eq!(near, deepest);
        // As many as there are places for; a hub the same.
        assert_eq!(market.near(id, &mut near[..50]), 50);
        market.set_hubs(&[crowded]);
        assert_eq!(market.near(id, &mut near), 300);
        assert_eq!(near, deepest);
    }

    #[test]
    fn a_state_is_of_its_moment_and_a_stopped_one_keeps_its_own() {
        let (a, b) = (mint(1), mint(2));
        let mut chain = Chain::new();
        let spec = VaultsSpec::new(pool_key(1), a, b, [1_000_000, 1_000_000]).fee(0);
        spec.put(&mut chain);
        let mut market = market(&chain, &[spec]);
        let p = market.pool_id(&spec.key).unwrap();
        let before = quote(&market.pool(p).unwrap(), a, 100_000).unwrap();
        assert_eq!(market.pool(p).unwrap().held().state_slot, 100);
        market.keep_stopped(p);

        // The vaults move: the pool is opened again on them.
        let deeper = VaultsSpec {
            reserves: [4_000_000, 4_000_000],
            ..spec
        };
        deeper.put(&mut chain);
        market.set_head(200);
        market.set_accounts(Arc::new(chain.clone()));
        let after = quote(&market.pool(p).unwrap(), a, 100_000).unwrap();
        assert!(after > before, "{after} after, {before} before");
        assert_eq!(market.pool(p).unwrap().held().state_slot, 200);
        let (ia, ib) = (market.mint(&a).unwrap(), market.mint(&b).unwrap());
        let stopped = market.stopped(ib, ia).expect("the pair's last state");
        assert_eq!(quote(&stopped, a, 100_000), Ok(before));
        assert_eq!(stopped.held().state_slot, 100);
        market.clear_stopped(ia, ib);
        assert!(market.stopped(ia, ib).is_none());

        // A vault let go: the pool is opened again, missing it, and still
        // listed.
        let vault = spec.state.quote_vault;
        chain.forget(&vault);
        market.set_accounts(Arc::new(chain.clone()));
        let held = market.pool(p).unwrap();
        assert_eq!(*held.held().status, Status::Missing(vault));
        assert_eq!(quote(&held, a, 100_000), Err(Refusal::NotHeld(vault)));
        assert_eq!(market.edges(ia, &mut Edges::new()), 1);
        // Not on chain: held, and the module's to read. It trades on what
        // is held, its quotes refused `absent` by its module, and it is
        // still listed.
        chain.gone(vault);
        market.set_accounts(Arc::new(chain.clone()));
        let held = market.pool(p).unwrap();
        assert_eq!(*held.held().status, Status::Trades);
        assert_eq!(quote(&held, a, 100_000), Err(Refusal::Absent(vault)));
        assert_eq!(market.edges(ia, &mut Edges::new()), 1);
        // The pool's own account not held: it cannot be opened again, and
        // keeps its last state, missing it, listed.
        deeper.put(&mut chain);
        chain.forget(&spec.key);
        market.set_head(300);
        market.set_accounts(Arc::new(chain.clone()));
        let held = market.pool(p).unwrap();
        assert_eq!(*held.held().status, Status::Missing(spec.key));
        assert_eq!(held.held().state_slot, 200, "the last state's slot");
        assert_eq!(market.edges(ia, &mut Edges::new()), 1);
    }

    /// What the index makes of a pool's bytes and its account (design of
    /// the index, write by write): refused bytes, in no list; the pool's
    /// own account not on chain, let go; another account it reads not on
    /// chain, missing it and listed; stopped by its bytes, or missing what
    /// its quotes read, listed.
    #[test]
    fn a_pool_refused_is_in_no_list_and_one_not_on_chain_is_let_go() {
        let (a, b, c) = (mint(1), mint(2), mint(3));
        let mut chain = Chain::new();
        let spec = VaultsSpec::new(pool_key(1), a, b, [1_000_000, 1_000_000]);
        let other = VaultsSpec::new(pool_key(2), a, c, [1_000_000, 1_000_000]);
        spec.put(&mut chain);
        other.put(&mut chain);
        let mut market = market(&chain, &[spec, other]);
        let p = market.pool_id(&spec.key).unwrap();
        let (ia, ib) = (market.mint(&a).unwrap(), market.mint(&b).unwrap());
        let mut edges = Edges::new();
        assert_eq!(market.edges(ia, &mut edges), 2);
        let before = quote(&market.pool(p).unwrap(), a, 1_000).unwrap();

        // Bytes its module does not read: refused, with the refusal, in no
        // list, its last state kept.
        let garbage = dad_testkit::accounts::account(vaults::PROGRAM, vec![9; vaults::LEN], 1);
        chain.put(spec.key, garbage);
        let epoch = market.epoch(ia);
        market.set_accounts(Arc::new(chain.clone()));
        let held = market.pool(p).unwrap();
        assert!(
            matches!(held.held().status, Status::Refused(Refusal::Degenerate(_))),
            "{:?}",
            held.held().status
        );
        assert_eq!(quote(&held, a, 1_000), Ok(before));
        assert_eq!(market.edges(ia, &mut edges), 1);
        assert_eq!(edges[0].pool, market.pool_id(&other.key).unwrap());
        assert_eq!(market.pair(ia, ib, &mut edges), 0);
        assert_ne!(market.epoch(ia), epoch);
        // Its bytes read again: listed again, trading.
        spec.put(&mut chain);
        market.set_accounts(Arc::new(chain.clone()));
        assert_eq!(*market.pool(p).unwrap().held().status, Status::Trades);
        assert_eq!(market.pair(ia, ib, &mut edges), 1);

        // Its account not on chain: the pool is let go.
        chain.gone(spec.key);
        let epoch = market.epoch(ia);
        market.set_accounts(Arc::new(chain.clone()));
        assert!(market.pool(p).is_none());
        assert_eq!(market.pool_id(&spec.key), None);
        assert_eq!(market.edges(ia, &mut edges), 1);
        assert_eq!(market.pair(ia, ib, &mut edges), 0);
        assert_ne!(market.epoch(ia), epoch);

        // Another account than its own not on chain: the pool is kept,
        // absent it, listed. A curve opened again reads its coin's mint,
        // which is gone.
        let coin = mint(4);
        let curve = CurveSpec::new(coin);
        curve.put(&mut chain);
        market.set_accounts(Arc::new(chain.clone()));
        let c = market.open(curve.candidate()).unwrap();
        let ic = market.mint(&coin).unwrap();
        assert_eq!(*market.pool(c).unwrap().held().status, Status::Trades);
        chain.gone(coin);
        market.set_accounts(Arc::new(chain.clone()));
        let held = market
            .pool(c)
            .expect("a pool missing its coin's mint is kept");
        assert_eq!(*held.held().status, Status::Absent(coin));
        assert_eq!(held.held().key, curve.key());
        assert_eq!(market.edges(ic, &mut edges), 1);
    }

    #[test]
    fn a_pools_status_is_what_its_bytes_and_its_reads_say() {
        let (a, b) = (mint(1), mint(2));
        let mut chain = Chain::new();
        let stopped = VaultsSpec::new(pool_key(1), a, b, [10, 10]).stopped(true);
        let short = VaultsSpec::new(pool_key(2), a, b, [10, 10]);
        stopped.put(&mut chain);
        short.put(&mut chain);
        chain.forget(&short.state.base_vault);
        let market = market(&chain, &[stopped, short]);
        let held = |key: &Address| {
            market
                .pool(market.pool_id(key).unwrap())
                .unwrap()
                .held()
                .status
                .clone()
        };
        assert_eq!(held(&stopped.key), Status::Stopped(STOPPED));
        assert_eq!(held(&short.key), Status::Missing(short.state.base_vault));
        // Both listed.
        let ia = market.mint(&a).unwrap();
        assert_eq!(market.edges(ia, &mut Edges::new()), 2);
    }

    #[test]
    fn epochs_move_when_a_pool_comes_goes_or_changes_status() {
        let (a, b, c) = (mint(1), mint(2), mint(3));
        let mut chain = Chain::new();
        let first = VaultsSpec::new(pool_key(1), a, b, [10, 10]);
        let second = VaultsSpec::new(pool_key(2), b, c, [10, 10]);
        first.put(&mut chain);
        second.put(&mut chain);
        let mut market = market(&chain, &[]);
        let ia = market.add_mint(a);
        assert_eq!(market.epoch(ia), 0);
        let p = market.open(first.candidate()).unwrap();
        let ib = market.mint(&b).unwrap();
        let moved =
            |m: &MemoryMarket, was: [u32; 2]| [m.epoch(ia) != was[0], m.epoch(ib) != was[1]];
        let mut was = [market.epoch(ia), market.epoch(ib)];
        assert_eq!(was[0], 1, "a pool came");
        // Opened again as it was: nothing moves.
        assert_eq!(market.open(first.candidate()), Ok(p));
        assert_eq!(moved(&market, was), [false, false]);
        market.set_accounts(Arc::new(chain.clone()));
        assert_eq!(moved(&market, was), [false, false]);
        // A pool of another pair moves its own mints only.
        market.open(second.candidate()).unwrap();
        assert_eq!(moved(&market, was), [false, true]);
        was = [market.epoch(ia), market.epoch(ib)];
        market.set_status(p, Status::Gated);
        assert_eq!(moved(&market, was), [true, true]);
        was = [market.epoch(ia), market.epoch(ib)];
        market.set_status(p, Status::Gated);
        market.set_state_slot(p, 7);
        assert_eq!(moved(&market, was), [false, false]);
        assert_eq!(market.pool(p).unwrap().held().state_slot, 7);
        // Opened again, it trades: its status changed back.
        market.set_accounts(Arc::new(chain.clone()));
        assert_eq!(moved(&market, was), [true, true]);
        was = [market.epoch(ia), market.epoch(ib)];
        assert!(market.remove(&first.key));
        assert!(!market.remove(&first.key));
        assert_eq!(moved(&market, was), [true, true]);
        assert!(market.pool(p).is_none());
        assert_eq!(market.epoch(MintId(99)), 0);
    }

    #[test]
    fn what_a_test_says_of_the_market_is_what_it_answers() {
        let (a, b) = (mint(1), mint(2));
        let mut chain = Chain::new();
        let spec = VaultsSpec::new(pool_key(1), a, b, [10, 10]);
        spec.put(&mut chain);
        let mut market = market(&chain, &[spec]);
        let ia = market.mint(&a).unwrap();
        let p = market.pool_id(&spec.key).unwrap();

        // What every pool and mint held is all there is, unless told.
        assert_eq!(market.looked(&a), Looked::Complete);
        assert_eq!(market.looked(&mint(9)), Looked::Complete);
        market.set_looked(mint(9), Looked::Fetching);
        assert_eq!(market.looked(&mint(9)), Looked::Fetching);
        assert!(!market.migrating(ia));
        market.set_migrating(ia, true);
        assert!(market.migrating(ia));
        market.set_migrating(ia, false);
        assert!(!market.migrating(ia));
        assert_eq!((Market::clock(&market), market.head()), (Some(CLOCK), 100));

        assert_eq!(market.uses(p), 0);
        market.used(p);
        market.used(p);
        market.used(PoolId(99));
        assert_eq!(market.uses(p), 2);

        let info = market.mint_info(ia);
        assert_eq!(info.key, a);
        assert_eq!(info.mint.map(|m| m.decimals), Ok(6));
        assert!(market.mint_info(MintId(99)).mint.is_err());
        assert_eq!(market.mint(&mint(9)), None);

        // A pool no venue of the registry owns, or not held, is not opened.
        let nobody = address("nobody's pool");
        chain.put(
            nobody,
            dad_testkit::accounts::account(address("someone"), vec![1; 8], 1),
        );
        market.set_accounts(Arc::new(chain.clone()));
        assert!(matches!(
            market.open(Candidate::account(nobody)),
            Err(Refusal::Degenerate(_))
        ));
        let missing = address("missing pool");
        assert_eq!(
            market.open(Candidate::account(missing)),
            Err(Refusal::NotHeld(missing))
        );
        assert_eq!(market.pool_id(&missing), None);
    }

    /// **A pool's depth on each side** is what the vault its account
    /// names for that mint holds; nothing for a mint not its own or a
    /// pool not held.
    #[test]
    fn a_pools_depth_is_what_its_vault_holds_of_the_mint() {
        let mut chain = Chain::new();
        let spec = VaultsSpec::new(pool_key(1), mint(1), mint(2), [700, 9_000]);
        spec.put(&mut chain);
        let market = market(&chain, &[spec]);
        let pool = market.pool_id(&spec.key).unwrap();
        let [a, b] = [mint(1), mint(2)].map(|m| market.mint(&m).unwrap());
        assert_eq!((market.depth(pool, a), market.depth(pool, b)), (700, 9_000));
        let other = MintId(a.0.max(b.0) + 1);
        assert_eq!(market.depth(pool, other), 0);
        assert_eq!(market.depth(PoolId(99), a), 0);
    }
}
