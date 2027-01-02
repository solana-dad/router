//! **A mint's neighbours, deepest first**: the mints it has a pool with,
//! each as deep as the most any of its pools with the mint holds of the
//! mint, in the vault the pool's account names for it (none named:
//! nothing); ties in the order of the neighbours' addresses, as bytes.
//! Every neighbour is answered: a busy mint's list is kept whole.
//!
//! - **An ordinary mint** (at most [`BUSY`] pools) is answered when it is
//!   asked, from its list and each pool's depth as its state was
//!   published, in a buffer on the stack: nothing is allocated.
//! - **A busy mint**'s list is kept by the writer: worked out again at a
//!   boundary where one of its pools changed, at most once in
//!   [`NEAR_SLOTS`] slots, or at the first boundary after
//!   [`crate::Index::settle`]. It is kept in a book ([`NearBook`]): each
//!   pool of the mint with its neighbour and depth, each neighbour with its
//!   pools and how deep it is, and the neighbours in order. A pool whose
//!   state or lists changed is noted in the book ([`Graph::near_touch`])
//!   and looked at again when the list is next worked out, so that the
//!   writer's work is the pools that changed and not the mint's every
//!   pool: a hub's list of a few hundred thousand pools, read whole every
//!   four slots, held the writer, and every read a request waited for,
//!   for 100 to 200 ms. The book is made whole from the mint's list the
//!   first time, and again where [`crate::Index::settle`] asks; the list
//!   is the same either way.

use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Bound;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dad_search::market::{
    text_order, Ladder, Middles, MintId, PoolId, Rate, Rates, Spot, Status, BUSY,
};
use dad_venue::Address;

use crate::api::Index;
use crate::apply::Graph;

/// The fewest slots between two lists of a busy mint's neighbours the
/// writer works out.
pub const NEAR_SLOTS: u64 = 4;

/// The most pools looked at a slot for rates to read again where no state of
/// theirs was published, in all: a venue's config moves under every pool of
/// the venue at once, and a vault many pools share moves at each swap of
/// any of them.
const RATES_AGAIN: usize = 64;

/// **How long a router's writer works out what pools pay, a slot**
/// ([`IndexSettings::rates_time`](crate::IndexSettings::rates_time)): under
/// a fifth of a slot, and several times what mainnet asks of it (4 to 7 ms
/// a slot).
pub const RATES_TIME: Duration = Duration::from_millis(40);

/// **The live accounts that moved, in the order they did**, whose pools
/// have their rates read again with no state of theirs published: a few
/// pools a slot ([`RATES_AGAIN`]), from where the slot before stopped. An
/// account that moves again while its pools are looked at, or while it
/// waits, is in the line once more, or still, behind the others: every
/// pool of each has its turn, however often one of them moves.
#[derive(Default)]
pub(crate) struct Line {
    waiting: VecDeque<u32>,
    /// The accounts of `waiting`.
    held: BTreeSet<u32>,
    /// The account whose pools are being looked at, and how far.
    walk: Option<Walk>,
    /// The slot pools were last looked at in.
    at: Option<u64>,
}

/// How far the pools of one live account were looked at.
struct Walk {
    id: u32,
    /// The last of its mint's pools looked at, by its place in the mint's
    /// list; none before the first, and where the account is no mint.
    member: Option<(u32, Arc<str>)>,
    /// The last of the pools that hold it otherwise, once those of its
    /// mint are done.
    binder: Option<PoolId>,
    members_done: bool,
}

impl Line {
    /// The live account `id` moved.
    pub(crate) fn moved(&mut self, id: u32) {
        if self.held.insert(id) {
            self.waiting.push_back(id);
        }
    }

    /// The account to look at now.
    fn next(&mut self) -> Option<Walk> {
        if let Some(walk) = self.walk.take() {
            return Some(walk);
        }
        let id = self.waiting.pop_front()?;
        self.held.remove(&id);
        Some(Walk {
            id,
            member: None,
            binder: None,
            members_done: false,
        })
    }
}

/// **What the writer did for the busy mints' rates** since the start
/// ([`Index::rates_work`]): the work `IndexSettings::rates` adds to each
/// boundary, none where the index keeps no rates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RatesWork {
    /// Pools of a busy mint read again for its rates: their spots, depths
    /// and ladders.
    pub pools: u64,
    /// Rates of a neighbour worked out again from each of its pools.
    pub rates: u64,
    /// Middles of two busy mints worked out again ([`Middles::of`]).
    pub middles: u64,
    /// States whose ladders were worked out, by the rates or a search
    /// (`PoolState::ladders`): a state's the first time it is read, and
    /// again where an account it reads live moved since.
    pub ladders: u64,
    /// States whose spots were worked out as they were read, by the rates or
    /// a search (`PoolState::spots`): a state's the first time, and again
    /// where an account it reads live moved since.
    pub spots: u64,
}

/// The counts of [`RatesWork`], the writer's alone to raise.
#[derive(Default)]
pub(crate) struct RatesCounters {
    pools: std::sync::atomic::AtomicU64,
    rates: std::sync::atomic::AtomicU64,
    middles: std::sync::atomic::AtomicU64,
}

impl RatesCounters {
    fn add(counter: &std::sync::atomic::AtomicU64, n: u64) {
        if n > 0 {
            counter.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// The order of two neighbours: the deeper first, then by address.
fn deeper(index: &Index, a: (MintId, u64), b: (MintId, u64)) -> Ordering {
    b.1.cmp(&a.1)
        .then_with(|| index.mint_key(a.0).cmp(&index.mint_key(b.0)))
}

impl Index {
    /// **What the writer did for the busy mints' rates** since the start
    /// ([`RatesWork`]).
    pub fn rates_work(&self) -> RatesWork {
        let load = |c: &std::sync::atomic::AtomicU64| c.load(std::sync::atomic::Ordering::Relaxed);
        RatesWork {
            pools: load(&self.rates_work.pools),
            rates: load(&self.rates_work.rates),
            middles: load(&self.rates_work.middles),
            ladders: load(&self.reads.ladders),
            spots: load(&self.reads.spots),
        }
    }

    /// **The neighbours of `mint`**, written into `out` (see the
    /// [module](self)): how many.
    /// **Every neighbour of `mint`**, as [`Index::neighbours`] holds them,
    /// in their numbers' order where it is not busy: no pool's depth read.
    pub(crate) fn neighbours_any(&self, mint: MintId, out: &mut [MintId]) -> usize {
        let Some(row) = self.mints.get(mint.0) else {
            return 0;
        };
        let busy = row.list.with(|list| list.is_some_and(|list| list.busy));
        if busy {
            return self.neighbours(mint, out);
        }
        let mut found = [MintId(0); BUSY];
        let mut n = 0;
        row.list.with(|list| {
            for edge in list.map_or(&[][..], |list| &list.edges[..]) {
                if n == BUSY {
                    break;
                }
                found[n] = edge.other;
                n += 1;
            }
        });
        let found = &mut found[..n];
        found.sort_unstable();
        let mut kept = 0;
        for at in 0..found.len() {
            if kept == 0 || found[kept - 1] != found[at] {
                found[kept] = found[at];
                kept += 1;
            }
        }
        let n = kept.min(out.len());
        out[..n].copy_from_slice(&found[..n]);
        n
    }

    pub(crate) fn neighbours(&self, mint: MintId, out: &mut [MintId]) -> usize {
        let Some(row) = self.mints.get(mint.0) else {
            return 0;
        };
        let busy = row.list.with(|list| list.is_some_and(|list| list.busy));
        if busy {
            return row.near.with(|near| {
                let near = near.map_or(&[][..], |near| &near[..]);
                let n = near.len().min(out.len());
                out[..n].copy_from_slice(&near[..n]);
                n
            });
        }
        let mut found = [(MintId(0), 0u64); BUSY];
        let mut n = 0;
        row.list.with(|list| {
            for edge in list.map_or(&[][..], |list| &list.edges[..]) {
                if n == BUSY {
                    break;
                }
                let depth = self
                    .pools
                    .get(crate::cell::place(edge.pool))
                    .map_or(0, |cell| cell.depth_of(mint, crate::cell::life(edge.pool)));
                found[n] = (edge.other, depth);
                n += 1;
            }
        });
        let found = &mut found[..n];
        // The deepest pool to each neighbour.
        found.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
        let mut kept = 0;
        for at in 0..found.len() {
            if kept == 0 || found[kept - 1].0 != found[at].0 {
                found[kept] = found[at];
                kept += 1;
            }
        }
        let found = &mut found[..kept];
        found.sort_unstable_by(|a, b| deeper(self, *a, *b));
        let n = found.len().min(out.len());
        for (place, (other, _)) in out.iter_mut().zip(found.iter()) {
            *place = *other;
        }
        n
    }
}

/// **A busy mint's neighbours as last worked out** (see the
/// [module](self)).
#[derive(Default)]
pub(crate) struct NearBook {
    /// Each pool of the mint counted: its neighbour, and what it holds of
    /// the mint.
    pub(crate) pools: BTreeMap<PoolId, (MintId, u64)>,
    /// Each neighbour: as deep as its deepest pool, its address, its
    /// pools.
    pub(crate) others: BTreeMap<MintId, (u64, Address, Vec<PoolId>)>,
    /// The neighbours, the deeper first, then by address, then by number.
    order: BTreeSet<(Reverse<u64>, Address, MintId)>,
    /// The pools to look at again: their state or their lists changed.
    pending: BTreeSet<PoolId>,
    /// The same for what each neighbour's pools pay ([`Graph::keep_rates`]),
    /// looked at the first boundary of each slot.
    rate_pending: BTreeSet<PoolId>,
    /// Those the slot's time ran out on, each counted as paying anything:
    /// looked at first the next, from `rate_from` on.
    rate_late: BTreeSet<PoolId>,
    rate_from: PoolId,
    /// Each pool counted for the rates.
    rate_pools: BTreeMap<PoolId, Counted>,
    /// Each neighbour's pools counted for the rates.
    rate_others: BTreeMap<MintId, Payers>,
    /// Each neighbour's rate, and whether one changed since last published.
    rates: Rates,
    rates_moved: bool,
    /// The first neighbour that came or went since ([`Rates::put`]), and
    /// whether any rates of this book were published.
    rates_first: Option<MintId>,
    rates_out: bool,
    /// The head at which the pools were last looked at.
    rates_at: Option<u64>,
    /// The pools counted as paying nothing for a refusal of now that no
    /// publish of theirs would end (no clock or no state held yet): looked
    /// at again once a slot. A pool refused on its own state (no depth, an
    /// account it misses, a mint not held, whose coming marks it) is looked
    /// at again when its state is published again.
    rate_recheck: BTreeSet<PoolId>,
    /// The head at which they were last looked at again.
    rechecked_at: Option<u64>,
}

/// **What a busy mint's book is counted at**, in the part of the pools,
/// each pool and each neighbour of it: twice what a map's node holds of an
/// entry at most, half full, and a pool's place in its neighbour's list;
/// a neighbour's entry in the order the same.
pub const NEAR_POOL_BYTES: u64 =
    (2 * size_of::<(PoolId, (MintId, u64))>() + size_of::<PoolId>()) as u64;
pub const NEAR_OTHER_BYTES: u64 = (2 * size_of::<(MintId, (u64, Address, Vec<PoolId>))>()
    + 2 * size_of::<(Reverse<u64>, Address, MintId)>()) as u64;

/// A pool's ladders ([`Ladder`]) and which of the two is its side out.
type Laddered = Option<(Arc<[Ladder; 2]>, u8)>;

/// A pool counted for the rates: its neighbour, its spots out and back, what
/// it holds of the mint and of the neighbour, and its ladders with the side
/// out.
type Counted = (MintId, Spot, Spot, u64, u64, Laddered);

/// How many of a neighbour's pools are summed together ([`Payers`]).
const PAYERS: usize = 32;

/// **A neighbour's pools counted for the rates**, and, where they are more
/// than [`PAYERS`], what each so many of them pay as one: a pool that moves
/// has those beside it summed again, and the neighbour's rate from the
/// sums, not from its every pool.
#[derive(Default)]
struct Payers {
    pools: Vec<PoolId>,
    sums: Vec<Rate>,
}

/// **What a busy mint's rates are counted at**, each pool counted for them
/// and each neighbour: twice what a map's node holds of an entry, as
/// [`NEAR_POOL_BYTES`], and its part of the sums; a neighbour its pools'
/// list and its rate, in the book's list and in the one published.
pub const RATE_POOL_BYTES: u64 = (2 * size_of::<(PoolId, Counted)>()
    + size_of::<PoolId>()
    + 2 * size_of::<Rate>() / PAYERS) as u64;
pub const RATE_OTHER_BYTES: u64 =
    (2 * size_of::<(MintId, Payers)>() + 2 * size_of::<(MintId, Rate)>()) as u64;

impl NearBook {
    /// What it is counted at ([`NEAR_POOL_BYTES`], [`NEAR_OTHER_BYTES`],
    /// and what its rates hold: [`NearBook::rate_bytes`]).
    pub(crate) fn bytes(&self) -> u64 {
        self.pools.len() as u64 * NEAR_POOL_BYTES
            + self.others.len() as u64 * NEAR_OTHER_BYTES
            + self.rate_bytes()
    }

    /// **What its rates are counted at**: each pool and each neighbour
    /// counted for them, as the near book's, and each neighbour's rate
    /// twice, in the book's list and in the one published.
    pub(crate) fn rate_bytes(&self) -> u64 {
        self.rate_pools.len() as u64 * RATE_POOL_BYTES
            + self.rate_others.len() as u64 * RATE_OTHER_BYTES
    }

    /// The pool `pool` out of the book, where it was in it.
    fn take(&mut self, pool: PoolId) {
        let Some((other, depth)) = self.pools.remove(&pool) else {
            return;
        };
        let Some((best, key, pools)) = self.others.get_mut(&other) else {
            return;
        };
        pools.retain(|p| *p != pool);
        let was = (Reverse(*best), *key, other);
        if pools.is_empty() {
            self.order.remove(&was);
            self.others.remove(&other);
            return;
        }
        if depth == *best {
            let now = pools
                .iter()
                .filter_map(|p| self.pools.get(p).map(|(_, d)| *d))
                .max()
                .unwrap_or(0);
            if now != *best {
                *best = now;
                self.order.remove(&was);
                self.order.insert((Reverse(now), *key, other));
            }
        }
    }

    /// The pool `pool` into the book: of the neighbour `other` (whose
    /// address is `key`), `depth` deep.
    fn put(&mut self, pool: PoolId, other: MintId, key: Address, depth: u64) {
        self.pools.insert(pool, (other, depth));
        match self.others.get_mut(&other) {
            Some((best, key, pools)) => {
                pools.push(pool);
                if depth > *best {
                    self.order.remove(&(Reverse(*best), *key, other));
                    *best = depth;
                    self.order.insert((Reverse(depth), *key, other));
                }
            }
            None => {
                self.others.insert(other, (depth, key, vec![pool]));
                self.order.insert((Reverse(depth), key, other));
            }
        }
    }

    /// The pools `pools` to look at again.
    pub(crate) fn touch(&mut self, pools: impl Iterator<Item = PoolId>) {
        for pool in pools {
            self.pending.insert(pool);
            self.rate_pending.insert(pool);
        }
    }

    /// **What `pool` pays is not known** till it is opened again
    /// ([`crate::forget::Stale`]): its rates, where it is counted for them,
    /// are looked at again.
    pub(crate) fn unknown(&mut self, pool: PoolId) {
        if self.rate_pools.contains_key(&pool) {
            self.rate_pending.insert(pool);
        }
    }

    /// **The rates of `old`, kept in this book made whole again**: what it
    /// counted, and the pools to look at again, those that changed since
    /// and every pool of the mint it does not count yet (`pending`, the
    /// mint's pools, filled first). A settle makes the neighbours whole; a
    /// pool's rates read again only where its state moved.
    fn carry_rates(&mut self, old: NearBook) {
        let fresh: Vec<PoolId> = (self.pending.iter())
            .filter(|pool| !old.rate_pools.contains_key(pool))
            .copied()
            .collect();
        self.rate_pending = old.rate_pending;
        self.rate_pending.extend(fresh);
        self.rate_late = old.rate_late;
        self.rate_from = old.rate_from;
        self.rate_pools = old.rate_pools;
        self.rate_others = old.rate_others;
        self.rates = old.rates;
        self.rates_moved = old.rates_moved;
        self.rates_first = old.rates_first;
        self.rates_out = old.rates_out;
        self.rates_at = old.rates_at;
        self.rate_recheck = old.rate_recheck;
        self.rechecked_at = old.rechecked_at;
    }

    /// **The pool `pool` counted as `now`** (`None`: no more). Where that is
    /// not how it was, the neighbours whose rates moved go into `moved`,
    /// each with which of its sums ([`Payers`]) did.
    fn count(&mut self, pool: PoolId, now: Option<Counted>, moved: &mut BTreeSet<(MintId, u32)>) {
        let sum = |at: usize| (at / PAYERS) as u32;
        let was = self.rate_pools.get(&pool).map(|was| was.0);
        if let Some(other) = was {
            let Some(payers) = self.rate_others.get_mut(&other) else {
                return;
            };
            let Some(at) = payers.pools.iter().position(|p| *p == pool) else {
                return;
            };
            if now.as_ref().is_some_and(|now| now.0 == other) {
                if self.rate_pools.get(&pool) != now.as_ref() {
                    moved.insert((other, sum(at)));
                    self.rate_pools.extend(now.map(|now| (pool, now)));
                }
                return;
            }
            // The last in its place.
            payers.pools.swap_remove(at);
            moved.insert((other, sum(at)));
            moved.insert((other, sum(payers.pools.len())));
            if payers.pools.is_empty() {
                self.rate_others.remove(&other);
            }
            self.rate_pools.remove(&pool);
        }
        if let Some(now) = now {
            let payers = self.rate_others.entry(now.0).or_default();
            moved.insert((now.0, sum(payers.pools.len())));
            payers.pools.push(pool);
            self.rate_pools.insert(pool, now);
        }
    }

    /// What `pools` pay as one, of the neighbour `other`.
    fn sum(&self, other: MintId, pools: &[PoolId]) -> Rate {
        let mut rate = Rate::empty(other);
        for pool in pools {
            if let Some((_, out, back, deep_mint, deep_other, ladders)) = self.rate_pools.get(pool)
            {
                let (out_ladder, back_ladder) = match ladders {
                    Some((ladder, side)) => (&ladder[*side as usize], &ladder[1 - *side as usize]),
                    None => (&Ladder::NONE, &Ladder::NONE),
                };
                rate.join_laddered(
                    (*out, out_ladder),
                    (*back, back_ladder),
                    *deep_mint,
                    *deep_other,
                );
            }
        }
        rate
    }

    /// **The rate of the neighbour `other` worked out again**, its sums
    /// `moved` from their pools: `None` where it has no pool.
    fn rate_again(&mut self, other: MintId, moved: impl Iterator<Item = u32>) -> Option<Rate> {
        let mut payers = std::mem::take(self.rate_others.get_mut(&other)?);
        let rate = if payers.pools.len() <= PAYERS {
            payers.sums = Vec::new();
            self.sum(other, &payers.pools)
        } else {
            let all = payers.pools.len().div_ceil(PAYERS);
            let again: Vec<usize> = match payers.sums.is_empty() {
                true => (0..all).collect(),
                false => moved.map(|at| at as usize).filter(|at| *at < all).collect(),
            };
            payers.sums.resize(all, Rate::empty(other));
            for at in again {
                let end = payers.pools.len().min((at + 1) * PAYERS);
                payers.sums[at] = self.sum(other, &payers.pools[at * PAYERS..end]);
            }
            let mut rate = Rate::empty(other);
            for sum in &payers.sums {
                rate.join_rate(sum);
            }
            rate
        };
        self.rate_others.insert(other, payers);
        Some(rate)
    }

    /// The neighbours in order.
    fn list(&self) -> Vec<MintId> {
        self.order.iter().map(|(_, _, m)| *m).collect()
    }
}

impl Graph {
    /// **The pool `pool` of `mints` changed** (its state, or the lists it
    /// is in): looked at again in the book of each busy one when its list
    /// is next worked out.
    pub(crate) fn near_touch(&mut self, pool: PoolId, mints: &[MintId]) {
        for mint in mints {
            if let Some(book) = self.books.get_mut(mint) {
                book.touch(std::iter::once(pool));
            }
        }
    }

    /// **The next pools of the live accounts that moved** ([`Line`]), their
    /// rates to be read again in the book of each busy mint of theirs that
    /// counts them: at the first boundary of a slot, [`RATES_AGAIN`] of them
    /// (all of them where `settle` asks).
    fn walk_the_line(&mut self, head: u64, settle: bool) {
        if !settle && self.line.at.is_some_and(|at| head <= at) {
            return;
        }
        let mut left = if settle { usize::MAX } else { RATES_AGAIN };
        while left > 0 {
            let Some(mut walk) = self.line.next() else {
                break;
            };
            self.line.at = Some(head);
            let mut pools: Vec<PoolId> = Vec::new();
            if !walk.members_done {
                let mint = self.shared.keys.get(walk.id as usize).and_then(|k| k.1);
                let members = mint.map_or(&[][..], |m| &self.mints[m.0 as usize].members);
                let from = walk.member.as_ref().map_or(0, |(order, text)| {
                    members.partition_point(|p| {
                        let entry = &self.pools[p.0 as usize];
                        text_order((entry.order, &entry.text), (*order, text)).is_le()
                    })
                });
                pools.extend(members[from..].iter().take(left));
                walk.members_done = from + pools.len() == members.len();
                if let Some(last) = pools.last() {
                    let entry = &self.pools[last.0 as usize];
                    walk.member = Some((entry.order, entry.text.clone()));
                }
                left -= pools.len();
            }
            if walk.members_done {
                let from = walk.binder.map_or(Bound::Unbounded, Bound::Excluded);
                let was = pools.len();
                pools.extend(self.shared.binders_from(walk.id, from).take(left));
                left -= pools.len() - was;
                if pools.len() > was {
                    walk.binder = pools.last().copied();
                }
            }
            for pool in &pools {
                for mint in self.pools[pool.0 as usize].listed.into_iter().flatten() {
                    if let Some(book) = self.books.get_mut(&mint) {
                        if book.rate_pools.contains_key(pool) {
                            book.rate_pending.insert(*pool);
                        }
                    }
                }
            }
            // Room left: the account has no more.
            if left == 0 {
                self.line.walk = Some(walk);
            }
        }
    }

    /// What the books are counted at ([`NearBook::bytes`]).
    pub(crate) fn near_bytes(&self) -> u64 {
        self.books.values().map(NearBook::bytes).sum::<u64>() + self.middles_bytes
    }

    /// The neighbour of the mint `id` through `pool`, and what `pool`
    /// holds of `id`, where `pool` is in its list: `None` where not.
    fn near_of(&self, index: &Index, id: MintId, pool: PoolId) -> Option<(MintId, u64)> {
        let listed = self.pools.get(pool.0 as usize)?.listed?;
        if !listed.contains(&id) {
            return None;
        }
        let depth = index.pools.get(pool.0).map_or(0, |cell| {
            cell.depth_of(id, cell.life.load(std::sync::atomic::Ordering::Relaxed))
        });
        Some((self.across(pool, id), depth))
    }

    /// **Keeps the neighbours of each busy mint** whose pools changed, at
    /// most once in [`NEAR_SLOTS`] slots, every one where `settle` asks:
    /// from its book, the pools that changed looked at again; the book
    /// made whole from the mint's list where it has none or `settle` asks.
    /// Whether a book changed.
    pub(crate) fn keep_near(&mut self, index: &Index, head: u64, settle: bool) -> bool {
        let mut kept = false;
        for id in std::mem::take(&mut self.near) {
            let mint = &self.mints[id.0 as usize];
            if !mint.busy {
                let gone = self.books.remove(&id).is_some();
                kept |= gone;
                self.books_gone |= gone;
                if let Some(row) = index.mints.get(id.0) {
                    row.rates.replace(None);
                }
                continue;
            }
            let due = mint
                .near_at
                .is_none_or(|was| head >= was.saturating_add(NEAR_SLOTS));
            if !(due || settle) {
                self.near.insert(id);
                continue;
            }
            let mut book = match self.books.remove(&id) {
                Some(book) if !settle => book,
                old => {
                    let members = self.mints[id.0 as usize].members.iter().copied();
                    let mut book = NearBook::default();
                    match old {
                        // Made whole again: the neighbours from every pool,
                        // the rates kept, read again for the pools that
                        // changed since and those they do not count yet.
                        Some(old) => {
                            book.pending.extend(members);
                            book.carry_rates(old);
                        }
                        None => book.touch(members),
                    }
                    book
                }
            };
            for pool in std::mem::take(&mut book.pending) {
                book.take(pool);
                if let Some((other, depth)) = self.near_of(index, id, pool) {
                    book.put(pool, other, index.mint_key(other), depth);
                }
            }
            if let Some(row) = index.mints.get(id.0) {
                row.near.replace(Some(Arc::new(book.list())));
            }
            self.books.insert(id, book);
            self.mints[id.0 as usize].near_at = Some(head);
            kept = true;
        }
        kept
    }

    /// **Keeps what each busy mint's pools with each neighbour pay**: the
    /// pools whose state or lists changed since looked at again at the
    /// first boundary of a slot, and the rates published there where one
    /// moved, at most once a slot (at each boundary where `settle` asks):
    /// what moved is copied, and a busy feed has many boundaries a slot
    /// ([`Market::rates`]). The pools a later boundary of the slot changes
    /// wait for the next slot's first: a pool written at each is read
    /// once, not once a boundary, which held the writer. Only where
    /// the index keeps them (`IndexSettings::rates`). What a
    /// search reads of them is of the last slot's states at most, but for a
    /// pool whose live accounts moved with no state of it published, which
    /// has its turn in the [`Line`]. A mint's
    /// book is made by [`Graph::keep_near`]; until then it has none.
    ///
    /// **Bounded in time**: what a pool pays is its module's to work out,
    /// at several clocks, and a venue run as its program can take
    /// milliseconds a pool. Past [`IndexSettings::rates_time`] a slot, the
    /// pools left are counted as paying anything (a search reads them
    /// itself) and looked at first the next slot, so that the writer keeps
    /// up with the chain whatever a module costs.
    ///
    /// [`IndexSettings::rates_time`]: crate::IndexSettings::rates_time
    /// [`Market::rates`]: dad_search::market::Market::rates
    pub(crate) fn keep_rates(&mut self, index: &Index, head: u64, settle: bool) {
        if !self.rates {
            return;
        }
        self.walk_the_line(head, settle);
        // A book is looked at once a slot, at its first boundary, which
        // publishes what it finds: a pool written at every boundary of a
        // slot is read once, with what its last write left.
        let mut ids: Vec<MintId> = self
            .books
            .iter()
            .filter(|(_, book)| {
                (settle || book.rates_at.is_none_or(|at| head > at))
                    && (!book.rate_pending.is_empty()
                        || !book.rate_late.is_empty()
                        || book.rates_moved
                        || !book.rate_recheck.is_empty())
            })
            .map(|(id, _)| *id)
            .collect();
        if self.rates_spent.0 != head {
            self.rates_spent = (head, Duration::ZERO);
        }
        let (since, before) = (Instant::now(), self.rates_spent.1);
        let most = if settle {
            Duration::MAX
        } else {
            self.rates_time
        };
        // The books in turn: from the one after that the time ran out in.
        if let Some(from) = self.rates_from {
            let at = ids.partition_point(|id| *id < from);
            ids.rotate_left(at);
        }
        // Where the slot's time was out before, the turn is given already.
        let mut ran_out = before >= most;
        let mut republished: BTreeMap<MintId, Option<MintId>> = BTreeMap::new();
        for id in ids {
            let Some(mut book) = self.books.remove(&id) else {
                continue;
            };
            if !book.rate_recheck.is_empty() && book.rechecked_at.is_none_or(|at| head > at) {
                let again: Vec<PoolId> = book.rate_recheck.iter().copied().collect();
                book.rate_pending.extend(again);
                book.rechecked_at = Some(head);
            }
            let mut moved: BTreeSet<(MintId, u32)> = BTreeSet::new();
            let pending = std::mem::take(&mut book.rate_pending);
            RatesCounters::add(&index.rates_work.pools, pending.len() as u64);
            let mut pending = pending.into_iter();
            loop {
                let late = before.saturating_add(since.elapsed()) >= most;
                if late && !ran_out {
                    ran_out = true;
                    self.rates_from = Some(MintId(id.0 + 1));
                }
                // Those the last time ran out on first, while there is
                // some; they are counted already, and wait where it is
                // out, so that a slot costs what moved in it and its time.
                let waited = match late {
                    true => None,
                    false => (book.rate_late.range(book.rate_from..).next())
                        .or_else(|| book.rate_late.first())
                        .copied(),
                };
                let pool = match waited {
                    Some(pool) => {
                        book.rate_from = PoolId(pool.0.saturating_add(1));
                        pool
                    }
                    None => match pending.next() {
                        Some(pool) => pool,
                        None => break,
                    },
                };
                match late {
                    true => book.rate_late.insert(pool),
                    false => book.rate_late.remove(&pool),
                };
                // Asleep and to be opened again: counted as paying anything
                // where it is, unless its mints changed since. Thousands can
                // wait for one account.
                let waits = index.pools.get(pool.0).is_some_and(|cell| {
                    cell.asleep
                        .with(|a| a.is_some_and(crate::forget::Asleep::waits))
                });
                let near = self.near_of(index, id, pool);
                let still = near.map(|(other, _)| other);
                let counted = book.rate_pools.get(&pool);
                if let (true, Some(counted)) = (waits, counted.filter(|c| Some(c.0) == still)) {
                    let (other, _, _, deep_mint, deep_other, _) = *counted;
                    let now = (other, Spot::NONE, Spot::NONE, deep_mint, deep_other, None);
                    book.count(pool, Some(now), &mut moved);
                    book.rate_recheck.remove(&pool);
                    continue;
                }
                let Some((other, deep_mint)) = near else {
                    book.count(pool, None, &mut moved);
                    continue;
                };
                {
                    let clock = dad_search::market::Market::clock(index);
                    // Asleep, and an account it reads live moved: worked
                    // out again here, once, or it was counted as paying
                    // anything and looked at at every slot.
                    let moved_asleep = index.pools.get(pool.0).is_some_and(|cell| {
                        cell.asleep
                            .with(|a| a.is_some_and(|a| a.moved(&index.reads)))
                    });
                    if moved_asleep && !late {
                        index.spot_asleep(pool);
                    }
                    let (out, back, deep_other, refused, ladders) = index.pools.get(pool.0).map_or(
                        (Spot::NONE, Spot::NONE, 0, false, None),
                        |cell| {
                            let life = cell.life.load(std::sync::atomic::Ordering::Relaxed);
                            if late {
                                let deep = cell.depth_of(other, life);
                                return (Spot::NONE, Spot::NONE, deep, false, None);
                            }
                            let (mut out, mut back) = (
                                cell.spot_of(id, life, &index.reads),
                                cell.spot_of(other, life, &index.reads),
                            );
                            // No spot published (a state published before the
                            // clock was held, or refused then): worked out
                            // now, on that state; refused now, it pays
                            // nothing until it is looked at again.
                            let mut refused = false;
                            // Looked at again once a slot only where nothing
                            // republishes it when it could pay: no clock or
                            // no state held yet. Any other refusal is its
                            // state's, and its next publish brings it back:
                            // a mint of it not held too, which coming marks
                            // every pool listed with it.
                            let mut again = false;
                            if !(out.known() && back.known()) {
                                match (cell.load(), clock.as_ref()) {
                                    (Some(state), Some(clock)) => {
                                        // Missing an account other than its
                                        // mints, a request reads it and the
                                        // pool may pay: not known till then.
                                        // Missing a mint, no quote of it
                                        // prices till the mint is read: it
                                        // pays nothing until then.
                                        let missing = match state.status {
                                            Status::Missing(key) => {
                                                key != index.mint_key(id)
                                                    && key != index.mint_key(other)
                                            }
                                            _ => false,
                                        };
                                        for (spot, mint) in [(&mut out, id), (&mut back, other)] {
                                            if !spot.known() {
                                                *spot = state.spot_now(
                                                    index.mint_key(mint),
                                                    clock,
                                                    true,
                                                );
                                                if !spot.known() {
                                                    if !missing {
                                                        *spot = Spot::NOTHING;
                                                    }
                                                    refused = true;
                                                }
                                            }
                                        }
                                    }
                                    // Nothing to work it out on yet (no clock
                                    // held, or no state): counted as paying
                                    // anything, and looked at again; but one
                                    // that waits to be opened again, which
                                    // brings it back
                                    // ([`crate::forget::Stale`]).
                                    _ => {
                                        refused = true;
                                        again = !cell
                                            .asleep
                                            .with(|a| a.is_some_and(crate::forget::Asleep::waits));
                                    }
                                }
                            }
                            // Its ladders, where its state carries them.
                            let ladders = cell.load().and_then(|state| {
                                let side = u8::from(state.mints[0] != id);
                                state.ladders(|l| l.cloned()).map(|ladder| (ladder, side))
                            });
                            (
                                out,
                                back,
                                cell.depth_of(other, life),
                                refused && again,
                                ladders,
                            )
                        },
                    );
                    if refused {
                        book.rate_recheck.insert(pool);
                    } else {
                        book.rate_recheck.remove(&pool);
                    }
                    let now = (other, out, back, deep_mint, deep_other, ladders);
                    book.count(pool, Some(now), &mut moved);
                }
            }
            let moved: Vec<(MintId, u32)> = moved.into_iter().collect();
            let rates: Vec<(MintId, Option<Rate>)> = moved
                .chunk_by(|a, b| a.0 == b.0)
                .map(|sums| {
                    let other = sums[0].0;
                    (other, book.rate_again(other, sums.iter().map(|s| s.1)))
                })
                .collect();
            RatesCounters::add(&index.rates_work.rates, rates.len() as u64);
            if !rates.is_empty() {
                let first = book.rates.put(&rates);
                book.rates_first = book.rates_first.into_iter().chain(first).min();
                book.rates_moved = true;
            }
            book.rates_at = Some(head);
            if book.rates_moved {
                if let Some(row) = index.mints.get(id.0) {
                    row.rates.replace(Some(Arc::new(book.rates.clone())));
                }
                book.rates_moved = false;
                let first = match std::mem::replace(&mut book.rates_out, true) {
                    true => book.rates_first.take(),
                    false => Some(MintId(0)),
                };
                republished.insert(id, first);
            }
            self.books.insert(id, book);
        }
        self.rates_spent.1 = before.saturating_add(since.elapsed());
        self.keep_middles(index, &republished);
    }

    /// **The middles of each two busy mints that keep rates**
    /// ([`Middles`]), after the rates of a boundary: each pair of a mint
    /// whose rates were published again (`republished`, each with the first
    /// neighbour of its that came or went) worked out again on the rates
    /// published, a pair one of whose mints keeps none now let go, and the
    /// map published where any moved, with the rates of the same boundary.
    pub(crate) fn keep_middles(
        &mut self,
        index: &Index,
        republished: &BTreeMap<MintId, Option<MintId>>,
    ) {
        let rates_of = |id: MintId| index.mints.get(id.0).and_then(|row| row.rates.load());
        let mut moved = false;
        if std::mem::take(&mut self.books_gone) {
            let before = self.middles.len();
            self.middles
                .retain(|(a, b), _| self.books.contains_key(a) && self.books.contains_key(b));
            moved = self.middles.len() != before;
        }
        for (&id, &first) in republished {
            let Some(rates) = rates_of(id) else { continue };
            for &other in self.books.keys() {
                // Of two published again, once.
                let also = republished.get(&other);
                if other == id || (also.is_some() && other < id) {
                    continue;
                }
                let Some(other_rates) = rates_of(other) else {
                    continue;
                };
                let (low, high) = if id < other {
                    (rates.clone(), other_rates)
                } else {
                    (other_rates, rates.clone())
                };
                let at = (id.min(other), id.max(other));
                let from = first.into_iter().chain(also.copied().flatten()).min();
                let middles = match self.middles.get(&at) {
                    Some(was) => was.again(low, high, from),
                    None => Middles::of(low, high),
                };
                RatesCounters::add(&index.rates_work.middles, 1);
                if middles.places.is_empty() {
                    moved |= self.middles.remove(&at).is_some();
                } else {
                    self.middles.insert(at, Arc::new(middles));
                    moved = true;
                }
            }
        }
        if moved {
            index.middles.replace(Some(Arc::new(self.middles.clone())));
            self.middles_bytes = self.middles_held();
        }
    }

    /// What the middles of the busy mints are counted at: each pair's
    /// places, and its entry in the map, kept and published.
    pub(crate) fn middles_held(&self) -> u64 {
        self.middles
            .values()
            .map(|m| m.bytes() + 2 * MIDDLES_ENTRY_BYTES)
            .sum()
    }
}

/// **The middles of each two busy mints**, the smaller number first.
pub(crate) type MiddleBooks = BTreeMap<(MintId, MintId), Arc<Middles>>;

/// What a pair's entry in the map of middles is counted at, in each of
/// the two maps: twice what a map's node holds of it.
const MIDDLES_ENTRY_BYTES: u64 =
    (2 * size_of::<((MintId, MintId), Arc<Middles>)>() + size_of::<Middles>()) as u64;

#[cfg(test)]
mod tests {
    use super::*;

    /// **A neighbour's rate worked out on from its sums is the one its pools
    /// make**, however its pools came, went, moved or changed neighbour.
    #[test]
    fn a_rate_kept_in_sums_is_its_pools() {
        let mut at = 5u64;
        let mut next = |under: u64| {
            at = at.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (at >> 33) % under
        };
        let mut book = NearBook::default();
        let mut most = 0;
        for round in 0..3_000 {
            let mut moved = BTreeSet::new();
            // They come for a while, then go.
            let comes = if round % 1_000 < 600 { 8 } else { 3 };
            for _ in 0..next(6) {
                let pool = PoolId(next(300) as u32);
                let now = (next(10) < comes).then(|| {
                    let other = MintId(next(8).min(1) as u32);
                    let deep = 1 + next(1 << 30);
                    (other, Spot::NONE, Spot::NOTHING, deep, deep * 2, None)
                });
                book.count(pool, now, &mut moved);
            }
            let moved: Vec<_> = moved.into_iter().collect();
            for sums in moved.chunk_by(|a, b| a.0 == b.0) {
                let other = sums[0].0;
                let rate = book.rate_again(other, sums.iter().map(|s| s.1));
                let pools: Vec<_> =
                    (book.rate_pools.iter().filter(|(_, p)| p.0 == other)).collect();
                most = most.max(pools.len());
                assert_eq!(rate.is_some(), !pools.is_empty(), "round {round}");
                let Some(rate) = rate else { continue };
                let deepest = pools.iter().map(|(_, p)| p.4).max().unwrap();
                let count: u32 = rate.out.iter().map(|side| u32::from(side.pools)).sum();
                assert_eq!(count as usize, pools.len(), "round {round}");
                assert!(rate.leg_depth(true) >= deepest && rate.leg_depth(true) <= deepest + 256);
                let payers = &mut book.rate_others.get_mut(&other).unwrap();
                assert_eq!(payers.pools.len(), pools.len());
                // Worked out from every pool again: the same.
                payers.sums = Vec::new();
                assert_eq!(book.rate_again(other, std::iter::empty()), Some(rate));
            }
        }
        assert!(most > 2 * PAYERS, "{most}");
    }
}
