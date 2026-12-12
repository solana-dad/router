//! The route memo: see [the page of the memos](crate::cache).

use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher, Hash};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use dad_venue::{Address, Mode};

use crate::guard::Limits;
use crate::market::{Market, MintId, Pinned, PoolId};
use crate::route::{Ask, Fixed, VenueSet};

/// The routes an entry keeps, the route served first.
pub const ROUTES: usize = 8;

/// The most steps of a route an entry keeps. Four steps are served only
/// where no shorter route passes, and only a search of the shorter tiers
/// tells that on the state of its moment: an ask served on four steps is
/// not kept, and a hit never serves them.
pub const STEPS: usize = 3;

/// The losing cycles an entry of a cycle keeps after those that pay, the
/// best first: what the next ask of the cycle prices instead of a search.
pub const LOSING_CYCLES: usize = 16;

/// The steps an entry keeps, every route's together: eight routes of four
/// steps, or sixteen cycles of three.
pub const HOPS: usize = 48;

/// The mints whose epochs an entry watches: the two ends and the mints in
/// the middle of its routes that are not hubs. A route whose middles would
/// not fit is not kept.
pub const EPOCHS: usize = 24;

/// The most slots the market's head may be past the head an entry was
/// searched at, for the entry to be priced instead of a search.
pub const AGE_SLOTS: u64 = 8;

/// The bands of an amount a doubling.
pub const BANDS: u32 = 8;

/// The yield per unit a hit for a larger amount than its entry's may lose
/// against the entry's first route at its own amount, in basis points.
pub const YIELD_BPS: u64 = 10;

/// The fewest atoms the yield is compared at: under them one atom is more
/// than [`YIELD_BPS`], and the comparison cannot see its own bound.
pub const YIELD_ATOMS: u64 = 10_000_u64.div_ceil(YIELD_BPS);

/// The bound in entries of a memo made with no ledger part of its own.
pub const DEFAULT_ENTRIES: usize = 4_096;

/// `2^(32 + k / 8)` for `k` from 1 to 7, rounded down: where the bands of
/// one doubling start, in units of 2⁻³² of the doubling's first amount.
const BAND_STARTS: [u128; 7] = [
    4_683_695_047,
    5_107_605_667,
    5_569_883_475,
    6_074_000_999,
    6_623_745_058,
    7_223_245_205,
    7_877_004_751,
];

/// **The band of an amount**: eight a doubling, each `2^(1/8)` (1.09)
/// times as wide as the one before; band `8 e + k` holds the amounts from
/// `2^(e + k/8)` up, of `e` the doubling and `k` from 0 to 7. Zero is the
/// band of zero and of one.
pub fn band(amount: u64) -> u16 {
    if amount == 0 {
        return 0;
    }
    let doubling = 63 - amount.leading_zeros();
    // The amount in units of 2⁻³² of 2^doubling: from 2³² to under 2³³.
    let scaled = (u128::from(amount) << 32) >> doubling;
    let within = BAND_STARTS.iter().filter(|&&start| scaled > start).count() as u32;
    (doubling * BANDS + within) as u16
}

/// **The whole question an ask asks**, but the last digits of its amount:
/// what an entry is kept by. Every field of the ask a search's answer
/// depends on is in it, but those a hit reads from its own ask: its
/// work and its deadline (a hit is priced within them, and a search they
/// cut is not kept), and exact in its slippage, which sets only the
/// threshold of what is served. An ask that samples four steps is
/// searched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Question {
    pub input: Address,
    pub output: Address,
    pub mode: Mode,
    /// [`band`] of the amount.
    pub band: u16,
    pub venues: VenueSet,
    pub max_steps: u8,
    pub reserve_keys: u8,
    pub split: bool,
    /// What the guard holds a route to: which routes pass.
    pub limits: Limits,
    /// Exact out, the slippage: what a route spends and whether it fills
    /// are read at it, and routes are ranked by what they spend. Exact in,
    /// zero.
    pub slippage_bps: u32,
}

impl Question {
    pub fn of(ask: &Ask) -> Question {
        Question {
            input: ask.input,
            output: ask.output,
            mode: ask.mode,
            band: band(ask.amount),
            venues: ask.venues,
            max_steps: ask.max_steps,
            reserve_keys: ask.reserve_keys,
            split: ask.split,
            limits: ask.limits,
            slippage_bps: match ask.mode {
                Mode::ExactIn => 0,
                Mode::ExactOut => ask.slippage_bps,
            },
        }
    }
}

/// **One step kept**: the pool by its number and its life, and the mint
/// it goes to, the right way. The mint it comes from is the one the step
/// before goes to, or for the first step the entry's input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Hop {
    pub(crate) pool: PoolId,
    pub(crate) to: MintId,
    /// The pool's address hashed to eight bytes ([`life`]).
    life: u64,
}

impl Hop {
    /// A step on the pool numbered `pool` at `key`, to the mint `to`.
    pub(crate) fn new(pool: PoolId, key: &Address, to: MintId) -> Hop {
        Hop {
            pool,
            to,
            life: life(key),
        }
    }
}

/// **The life of a pool**: its address hashed to eight bytes, with no
/// seed. A pool the market holds under a number kept is the pool kept
/// where its life is the one kept: a number given to another pool since
/// is not, but for one whose address hashes alike, one in 2⁶⁴. That one,
/// of the same pair, is priced on its own state and held to the guard as
/// any pool; of another pair, its step pays a mint other than the one
/// kept, and the entry does not hold.
fn life(key: &Address) -> u64 {
    Seedless::default().hash_one(key)
}

/// **What an entry holds**: the routes kept, the epochs watched, the
/// amount and the head the search was made at.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Remembered {
    /// The numbers of the two mints the search was made for.
    ends: [MintId; 2],
    /// The amount the search was made for.
    pub(crate) amount: u64,
    /// The market's head when the search began.
    pub(crate) found: u64,
    hops: Fixed<Hop, HOPS>,
    /// Each route's steps, in the order kept.
    lens: Fixed<u8, { ROUTES + LOSING_CYCLES }>,
    epochs: Fixed<(MintId, u32), EPOCHS>,
}

impl Remembered {
    /// An entry of no route for an ask of `amount` between `ends`, with
    /// the epochs they had and the head when its search began.
    pub(crate) fn new(ends: [(MintId, u32); 2], amount: u64, found: u64) -> Remembered {
        let mut epochs = Fixed::new();
        for end in ends {
            if !epochs.iter().any(|(mint, _)| *mint == end.0) {
                let _ = epochs.push(end);
            }
        }
        Remembered {
            ends: ends.map(|(mint, _)| mint),
            amount,
            found,
            hops: Fixed::new(),
            lens: Fixed::new(),
            epochs,
        }
    }

    /// **Keeps a route**, its middles that are not hubs watched: `false`,
    /// and nothing kept, where its steps or its middles do not fit, it
    /// has no step or more than [`STEPS`], or it is kept already.
    pub(crate) fn add<M: Market>(&mut self, m: &M, hops: &[Hop]) -> bool {
        if hops.is_empty() || hops.len() > STEPS || self.lens.is_full() {
            return false;
        }
        if self.hops.len() + hops.len() > HOPS {
            return false;
        }
        if self.routes().any(|kept| same_pools(kept, hops)) {
            return false;
        }
        let mut epochs = self.epochs;
        for hop in &hops[..hops.len() - 1] {
            let middle = hop.to;
            if m.hubs().contains(&middle) || epochs.iter().any(|(mint, _)| *mint == middle) {
                continue;
            }
            if epochs.push((middle, m.epoch(middle))).is_err() {
                return false;
            }
        }
        self.epochs = epochs;
        for hop in hops {
            let _ = self.hops.push(*hop);
        }
        let _ = self.lens.push(hops.len() as u8);
        true
    }

    /// The mint every route kept starts from: the ask's input.
    pub(crate) fn start(&self) -> MintId {
        self.ends[0]
    }

    /// The routes kept, in the order kept.
    pub(crate) fn routes(&self) -> impl Iterator<Item = &[Hop]> + '_ {
        let mut at = 0;
        self.lens.iter().map(move |&len| {
            let route = &self.hops[at..at + usize::from(len)];
            at += usize::from(len);
            route
        })
    }

    /// **Whether the entry holds on `m` for an ask between the mints the
    /// market numbers `ends` now**: they are the numbers the entry was
    /// kept for, every epoch it watches is the market's, and every pool it
    /// keeps is still held as the pool of its number. The age is the
    /// memo's ([`RouteCache`]).
    pub(crate) fn holds<M: Market>(&self, m: &M, ends: [MintId; 2]) -> bool {
        self.ends == ends
            && self
                .epochs
                .iter()
                .all(|&(mint, epoch)| m.epoch(mint) == epoch)
            && self.hops.iter().all(|hop| {
                m.pool(hop.pool)
                    .is_some_and(|pin| life(&pin.held().key) == hop.life)
            })
    }
}

/// Whether two routes cross the same pools in the same order.
fn same_pools(a: &[Hop], b: &[Hop]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.pool == y.pool)
}

/// **Whether a hit for `asked` serves `served`** (what the route served
/// pays, exact in, or what it quotes in, exact out), where `now` is what
/// the entry's first route pays (or quotes in) at the entry's own amount
/// `kept` on the state of the hit. At an amount no larger than the
/// entry's, always. Larger, `now` scaled to `asked` (rounded down exact
/// in, up exact out) is the most per unit a route the search saw at
/// `kept` can pay at `asked` on a curve that pays less per unit the more
/// it is asked: the hit serves where it is at least [`YIELD_ATOMS`] and
/// `served` is within [`YIELD_BPS`] of it, and searches otherwise.
pub fn yield_holds(mode: Mode, kept: u64, now: u64, asked: u64, served: u64) -> bool {
    if asked <= kept || kept == 0 {
        return true;
    }
    let (now, asked, kept) = (u128::from(now), u128::from(asked), u128::from(kept));
    let scaled = match mode {
        Mode::ExactIn => now * asked / kept,
        Mode::ExactOut => (now * asked).div_ceil(kept),
    };
    if scaled < u128::from(YIELD_ATOMS) {
        return false;
    }
    let (whole, within) = (10_000u128, 10_000 + u128::from(YIELD_BPS));
    match mode {
        Mode::ExactIn => scaled * whole <= u128::from(served) * within,
        Mode::ExactOut => u128::from(served) * whole <= scaled * within,
    }
}

/// **What a memo holds and did**, as a report says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MemoReport {
    pub entries: u64,
    /// The bytes of the places it has written: held from then on, an
    /// entry let go or not.
    pub bytes: u64,
    /// The most entries it holds, and their bytes.
    pub bound_entries: u64,
    pub bound_bytes: u64,
    /// The entries forgotten to keep a new one.
    pub evicted: u64,
    /// The asks a hit answered.
    pub hits: u64,
    /// The asks it held nothing good for: no entry, too old, an epoch
    /// moved or a pool kept is no longer held.
    pub misses: u64,
    /// The hits that served nothing, or not within the yield, and were
    /// searched.
    pub searched_after_hit: u64,
    /// How many slots before the head given the least fresh entry was
    /// used, where it holds one.
    pub oldest_slots: Option<u64>,
}

/// **The bytes an entry takes**, 1,176: its place (its question and what
/// it holds, most of it the [`HOPS`] steps it has room for, 16 bytes
/// each), how fresh it is, and its two places in the table that finds it.
/// A memo reserves its places once, for its bound, and a place is
/// counted from the first time it is written, its entry let go or not:
/// its bytes stay the memo's. The part's bound, 0.5 % of
/// the budget, holds about 25,000 entries at a budget of 8 GiB, and at its
/// largest, 64 MiB (a budget of about 18 GiB), about 57,000.
pub const ENTRY_BYTES: u64 = (std::mem::size_of::<Slot>()
    + std::mem::size_of::<Fresh>()
    + 2 * std::mem::size_of::<u32>()) as u64;

/// A place of the table no entry is found at.
const EMPTY: u32 = u32::MAX;

/// A hash with no seed: where an entry sits in the table depends on its
/// question alone, never on the process.
type Seedless = BuildHasherDefault<DefaultHasher>;

/// One entry, in its place.
#[derive(Debug, Clone, Copy)]
struct Slot {
    question: Question,
    hash: u64,
    entry: Remembered,
}

/// **How fresh the entry of a place is**: the head it was last used at,
/// and the places used just before and just after it ([`EMPTY`] for
/// none). The places are in the order they were last used, kept or
/// recalled, the least fresh first: it is found, and a place made the
/// freshest, by reading a few places, whatever the bound.
#[derive(Debug, Clone, Copy)]
struct Fresh {
    used: u64,
    before: u32,
    after: u32,
}

/// **The entries and the table that finds them**: every entry in a place
/// of `slots`, `table` (twice as many places as the bound) holding, where
/// a question's hash lands or past it, the place of its entry, and
/// `fresh` the order the places were last used in, from `least` to
/// `most`.
#[derive(Debug)]
struct Memo {
    slots: Vec<Slot>,
    fresh: Vec<Fresh>,
    table: Vec<u32>,
    capacity: usize,
    least: u32,
    most: u32,
    evicted: u64,
    /// The most places it has held: those it has written, and what the
    /// ledger is charged for.
    written: usize,
    /// The places of `fresh` read or written: what the order of use costs.
    #[cfg(test)]
    touched: u64,
}

impl Memo {
    fn new(capacity: usize) -> Memo {
        Memo {
            slots: Vec::with_capacity(capacity),
            fresh: Vec::with_capacity(capacity),
            table: vec![EMPTY; 2 * capacity],
            capacity,
            least: EMPTY,
            most: EMPTY,
            evicted: 0,
            written: 0,
            #[cfg(test)]
            touched: 0,
        }
    }

    /// Counts `places` of the order of use read or written.
    fn touch(&mut self, _places: u64) {
        #[cfg(test)]
        {
            self.touched += _places;
        }
    }

    /// Takes the place `at` out of the order of use.
    fn detach(&mut self, at: usize) {
        let Fresh { before, after, .. } = self.fresh[at];
        self.touch(1);
        match before {
            EMPTY => self.least = after,
            before => {
                self.fresh[before as usize].after = after;
                self.touch(1);
            }
        }
        match after {
            EMPTY => self.most = before,
            after => {
                self.fresh[after as usize].before = before;
                self.touch(1);
            }
        }
    }

    /// Makes the place `at` the freshest, used at `used`: its place in
    /// `fresh` is written, and it is out of the order of use.
    fn attach(&mut self, at: usize, used: u64) {
        let fresh = Fresh {
            used,
            before: self.most,
            after: EMPTY,
        };
        if at == self.fresh.len() {
            self.fresh.push(fresh);
        } else {
            self.fresh[at] = fresh;
        }
        self.touch(1);
        match self.most {
            EMPTY => self.least = at as u32,
            most => {
                self.fresh[most as usize].after = at as u32;
                self.touch(1);
            }
        }
        self.most = at as u32;
    }

    /// The head the least fresh entry was last used at, where it holds
    /// one.
    fn oldest(&mut self) -> Option<u64> {
        let least = self.fresh.get(self.least as usize)?.used;
        self.touch(1);
        Some(least)
    }

    fn hash(question: &Question) -> u64 {
        Seedless::default().hash_one(question)
    }

    /// The place in the table of `question`'s entry, or the empty place
    /// it would take.
    fn find(&self, question: &Question, hash: u64) -> (usize, Option<usize>) {
        let len = self.table.len();
        let mut at = (hash % len as u64) as usize;
        loop {
            match self.table[at] {
                EMPTY => return (at, None),
                place => {
                    let slot = &self.slots[place as usize];
                    if slot.hash == hash && slot.question == *question {
                        return (at, Some(place as usize));
                    }
                }
            }
            at = (at + 1) % len;
        }
    }

    /// Takes the table's place `at` out, moving back the places after it
    /// that would no longer be found.
    fn unlink(&mut self, mut at: usize) {
        let len = self.table.len();
        self.table[at] = EMPTY;
        let mut next = (at + 1) % len;
        while self.table[next] != EMPTY {
            let place = self.table[next];
            let home = (self.slots[place as usize].hash % len as u64) as usize;
            // Whether `home` lies cyclically outside (at, next]: then the
            // entry moves back to `at`.
            let between = if at <= next {
                at < home && home <= next
            } else {
                at < home || home <= next
            };
            if !between {
                self.table[at] = place;
                self.table[next] = EMPTY;
                at = next;
            }
            next = (next + 1) % len;
        }
    }
}

/// **The route memo of one engine.** See [the page of the memos](crate::cache).
///
/// Every serve thread reads and writes it: a hit holds its lock while it
/// finds its entry, copies it out and makes it the freshest, a search
/// while it writes one, and with every place taken lets the least fresh
/// go. Each is a few places of the table (half of it empty at most) and
/// of the order of use, whatever the bound.
pub struct RouteCache {
    memo: Mutex<Memo>,
    hits: AtomicU64,
    misses: AtomicU64,
    searched_after_hit: AtomicU64,
    #[cfg(feature = "cache")]
    counted: Option<(std::sync::Arc<dad_budget::Ledger>, dad_budget::PartId)>,
}

impl std::fmt::Debug for RouteCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RouteCache")
            .field("report", &self.report(0))
            .finish_non_exhaustive()
    }
}

impl RouteCache {
    /// **A memo of at most `entries` entries** (at least one), counted in
    /// no ledger.
    pub fn new(entries: usize) -> RouteCache {
        RouteCache {
            memo: Mutex::new(Memo::new(entries.max(1))),
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            searched_after_hit: AtomicU64::new(0),
            #[cfg(feature = "cache")]
            counted: None,
        }
    }

    /// The most entries it holds.
    pub fn capacity(&self) -> usize {
        self.lock().capacity
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Memo> {
        self.memo.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// **The entry of `question`**, where the market's head `head` is at
    /// most [`AGE_SLOTS`] past the head it was searched at: copied out,
    /// and made the freshest, used at `head`. Whether it holds on the
    /// market is the caller's to read ([`Remembered::holds`]).
    pub(crate) fn recall(&self, question: &Question, head: u64) -> Option<Remembered> {
        let hash = Memo::hash(question);
        let mut memo = self.lock();
        let (_, place) = memo.find(question, hash);
        let recalled = match place {
            Some(place) if head.saturating_sub(memo.slots[place].entry.found) <= AGE_SLOTS => {
                let used = memo.fresh[place].used.max(head);
                memo.detach(place);
                memo.attach(place, used);
                Some(memo.slots[place].entry)
            }
            _ => None,
        };
        drop(memo);
        if recalled.is_none() {
            self.missed();
        }
        recalled
    }

    /// An entry was asked for and did not hold.
    pub(crate) fn missed(&self) {
        self.misses.fetch_add(1, Ordering::Relaxed);
    }

    /// A hit served the ask.
    pub(crate) fn served(&self) {
        self.hits.fetch_add(1, Ordering::Relaxed);
    }

    /// A hit served nothing, or not within the yield, and the ask was
    /// searched.
    pub(crate) fn searched_after_hit(&self) {
        self.searched_after_hit.fetch_add(1, Ordering::Relaxed);
    }

    /// **Keeps `entry` for `question`**, the freshest, used at `head`: in
    /// the place of the question's entry where it has one, else in a new
    /// place, else in the place of the least fresh entry, forgotten.
    pub(crate) fn keep(&self, question: Question, entry: Remembered, head: u64) {
        let hash = Memo::hash(&question);
        let mut memo = self.lock();
        let slot = Slot {
            question,
            hash,
            entry,
        };
        let (at, place) = memo.find(&question, hash);
        if let Some(place) = place {
            memo.slots[place] = slot;
            let used = memo.fresh[place].used.max(head);
            memo.detach(place);
            memo.attach(place, used);
            return;
        }
        if memo.slots.len() < memo.capacity {
            let place = memo.slots.len();
            memo.table[at] = place as u32;
            memo.slots.push(slot);
            memo.attach(place, head);
            // A place written the first time is charged, once: its bytes
            // stay the memo's when its entry is let go.
            let first = place == memo.written;
            memo.written = memo.written.max(place + 1);
            drop(memo);
            if first {
                self.charge(1);
            }
            return;
        }
        let victim = memo.least as usize;
        let old = memo.slots[victim];
        let (old_at, _) = memo.find(&old.question, old.hash);
        memo.unlink(old_at);
        memo.slots[victim] = slot;
        memo.detach(victim);
        memo.attach(victim, head);
        let (at, _) = memo.find(&question, hash);
        memo.table[at] = victim as u32;
        memo.evicted += 1;
        let oldest = memo.oldest();
        drop(memo);
        self.evict(head, oldest);
    }

    /// **Lets the entry of `question` go**, where it has one: the ask was
    /// searched and kept nothing. Its place stays written, and charged.
    pub(crate) fn forget(&self, question: &Question) {
        let hash = Memo::hash(question);
        let mut memo = self.lock();
        let (at, Some(place)) = memo.find(question, hash) else {
            return;
        };
        memo.unlink(at);
        memo.detach(place);
        let last = memo.slots.len() - 1;
        if place != last {
            // The last entry moves to the place let go, and the places
            // used before and after it name its new place.
            let moved = memo.slots[last];
            let (moved_at, _) = memo.find(&moved.question, moved.hash);
            memo.table[moved_at] = place as u32;
            memo.slots[place] = moved;
            let fresh = memo.fresh[last];
            memo.fresh[place] = fresh;
            match fresh.before {
                EMPTY => memo.least = place as u32,
                before => memo.fresh[before as usize].after = place as u32,
            }
            match fresh.after {
                EMPTY => memo.most = place as u32,
                after => memo.fresh[after as usize].before = place as u32,
            }
        }
        memo.slots.pop();
        memo.fresh.pop();
    }

    /// **What the memo holds and did**, its oldest entry's age read
    /// against `head`.
    pub fn report(&self, head: u64) -> MemoReport {
        let mut memo = self.lock();
        let entries = memo.slots.len() as u64;
        let oldest = memo.oldest().map(|used| head.saturating_sub(used));
        MemoReport {
            entries,
            bytes: memo.written as u64 * ENTRY_BYTES,
            bound_entries: memo.capacity as u64,
            bound_bytes: memo.capacity as u64 * ENTRY_BYTES,
            evicted: memo.evicted,
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
            searched_after_hit: self.searched_after_hit.load(Ordering::Relaxed),
            oldest_slots: oldest,
        }
    }

    /// Whether the memo holds an entry for `question`, of any age.
    pub fn holds(&self, question: &Question) -> bool {
        let memo = self.lock();
        memo.find(question, Memo::hash(question)).1.is_some()
    }
}

#[cfg(not(feature = "cache"))]
impl RouteCache {
    fn charge(&self, _entries: u32) {}
    fn evict(&self, _head: u64, _oldest: Option<u64>) {}
}

#[cfg(feature = "cache")]
mod counted {
    use std::sync::Arc;

    use dad_budget::{Bound, Ledger, PartSpec, Tier};

    use super::{RouteCache, DEFAULT_ENTRIES, ENTRY_BYTES};

    /// **The memo's part of the ledger**: 0.5 % of the budget, at most
    /// 64 MiB.
    pub const PART: PartSpec = PartSpec {
        name: "search.routes",
        tier: Tier::Memo,
        bound: Bound::Share {
            bps: 50,
            max: Some(64 << 20),
        },
    };

    impl RouteCache {
        /// **A memo counted in `ledger`'s part [`PART`]**, of as many
        /// entries as the part's bound holds (at least one). Where the
        /// ledger has no such part, a memo of [`DEFAULT_ENTRIES`] counted
        /// nowhere, and the ledger names the part it was asked for
        /// ([`Ledger::undeclared`]).
        pub fn counted(ledger: Arc<Ledger>) -> RouteCache {
            let Some(part) = ledger.part(PART.name) else {
                return RouteCache::new(DEFAULT_ENTRIES);
            };
            let entries = (ledger.bound(part) / ENTRY_BYTES) as usize;
            let mut memo = RouteCache::new(entries);
            memo.counted = Some((ledger, part));
            memo
        }

        pub(super) fn charge(&self, entries: u32) {
            if let Some((ledger, part)) = &self.counted {
                ledger.charge(*part, entries, u64::from(entries) * ENTRY_BYTES);
            }
        }

        /// One entry forgotten for a new one, the least fresh left used at
        /// `oldest`: the eviction counted (the new entry takes the bytes
        /// let go) and the oldest age the part reports.
        pub(super) fn evict(&self, head: u64, oldest: Option<u64>) {
            if let Some((ledger, part)) = &self.counted {
                ledger.evicted(*part, 1, ENTRY_BYTES);
                ledger.charge(*part, 1, ENTRY_BYTES);
                if let Some(oldest) = oldest {
                    ledger.oldest(*part, head.saturating_sub(oldest));
                }
            }
        }
    }
}

#[cfg(feature = "cache")]
pub use counted::PART;

#[cfg(test)]
mod tests {
    use super::*;

    /// **An entry takes 1,176 bytes**: its place (the question, 112, its
    /// hash, and what it holds, 1,032, of which the 48 steps it has room
    /// for at 16 each, 776 with their count, and the 24 epochs, 200), how
    /// fresh it is, 16, and its two places in the table, 8.
    #[test]
    fn an_entry_takes_1_176_bytes() {
        use std::mem::size_of;
        assert_eq!(
            (
                size_of::<Question>(),
                size_of::<Remembered>(),
                size_of::<Hop>()
            ),
            (112, 1_032, 16)
        );
        assert_eq!((size_of::<Slot>(), size_of::<Fresh>()), (1_152, 16));
        assert_eq!(ENTRY_BYTES, 1_176);
    }

    #[test]
    fn eight_bands_make_a_doubling() {
        assert_eq!(
            (band(0), band(1), band(2), band(3), band(4)),
            (0, 0, 8, 12, 16)
        );
        for amount in [1u64, 3, 7, 1_000, 999_999, 123_456_789_012, u64::MAX / 2] {
            assert_eq!(band(2 * amount), band(amount) + 8, "{amount}");
        }
        // Each band starts 2^(1/8) past the one before: band 160 + k
        // from 2^(20 + k/8) up.
        for k in 1..8u16 {
            let start = 2f64.powf(20.0 + f64::from(k) / 8.0);
            assert_eq!(band(start.ceil() as u64), 160 + k, "{k}");
            assert_eq!(band(start.floor() as u64), 160 + k - 1, "{k}");
        }
        assert_eq!(band(u64::MAX), 63 * 8 + 7);
        // The constants, against the floats they round.
        for (k, start) in BAND_STARTS.iter().enumerate() {
            let exact = 2f64.powf(32.0 + (k + 1) as f64 / 8.0);
            assert!((*start as f64 - exact).abs() < 1.0, "{k}");
        }
    }

    /// A question of its own for each `n`.
    fn question(n: u64) -> Question {
        Question {
            input: Address::new_from_array([7; 32]),
            output: Address::new_from_array([9; 32]),
            mode: Mode::ExactIn,
            band: (n % 500) as u16,
            venues: VenueSet::ALL,
            max_steps: 1 + (n / 500 % 4) as u8,
            reserve_keys: (n / 2_000) as u8,
            split: false,
            limits: Limits::DEFAULT,
            slippage_bps: 0,
        }
    }

    fn entry(n: u64) -> Remembered {
        Remembered::new([(MintId(1), 0), (MintId(2), 0)], n, n)
    }

    /// **The table finds every entry it holds and none it let go**,
    /// through keeps past the bound, entries kept again, used again and
    /// let go: held to a model of what the memo holds, the least fresh
    /// forgotten first.
    #[test]
    fn the_table_finds_what_the_memo_holds_and_nothing_else() {
        const BOUND: usize = 1_000;
        let memo = RouteCache::new(BOUND);
        // The model: each question held, with the head it was last used
        // at, the order it was kept in and the head it was searched at.
        let mut model: std::collections::BTreeMap<u64, (u64, u64, u64)> = Default::default();
        let mut kept = 0u64;
        let mut draw = 0x9E37_79B9_7F4A_7C15u64;
        for head in 1..=20_000u64 {
            draw ^= draw << 13;
            draw ^= draw >> 7;
            draw ^= draw << 17;
            // The question and what is done with it, from other bits.
            let n = (draw >> 16) % 3_000;
            match draw % 10 {
                0 => {
                    memo.forget(&question(n));
                    model.remove(&n);
                }
                1 | 2 => {
                    let recalled = memo.recall(&question(n), head).map(|r| r.found);
                    match model.get_mut(&n) {
                        Some((used, _, found)) if head - *found <= AGE_SLOTS => {
                            assert_eq!(recalled, Some(*found), "{head} {n}");
                            *used = (*used).max(head);
                        }
                        _ => assert_eq!(recalled, None, "{head} {n}"),
                    }
                }
                _ => {
                    kept += 1;
                    memo.keep(question(n), entry(head), head);
                    if model.len() == BOUND && !model.contains_key(&n) {
                        let (&least, _) = model
                            .iter()
                            .min_by_key(|(_, (used, kept, _))| (*used, *kept))
                            .unwrap();
                        model.remove(&least);
                    }
                    model.insert(n, (head, kept, head));
                }
            }
            if head % 97 == 0 {
                for n in 0..3_000 {
                    assert_eq!(
                        memo.holds(&question(n)),
                        model.contains_key(&n),
                        "{head} {n}"
                    );
                }
                assert_eq!(memo.report(head).entries, model.len() as u64);
            }
        }
        assert_eq!(memo.report(20_000).entries, BOUND as u64);
        assert!(memo.report(20_000).evicted > 5_000);
    }

    /// **Keeping an entry with every place taken reads as few places of
    /// the order of use whatever the bound**: five (the least fresh, the
    /// one after it, the place written, the freshest before it, the new
    /// least fresh), in a memo of a thousand entries as in one of the
    /// part's largest bound; a hit, five too (its place, the two beside
    /// it, its place written, the freshest before it).
    #[test]
    fn an_evicting_keep_reads_five_places_of_the_order_of_use_whatever_the_bound() {
        let largest = ((64u64 << 20) / ENTRY_BYTES) as usize;
        for bound in [1_000, largest] {
            let memo = RouteCache::new(bound);
            let n = bound as u64;
            for k in 0..n {
                memo.keep(question(k), entry(k), k);
            }
            let touched = |memo: &RouteCache| memo.lock().touched;
            let before = touched(&memo);
            memo.keep(question(n), entry(n), n);
            assert_eq!(touched(&memo) - before, 5, "{bound}");
            assert_eq!(memo.report(n).evicted, 1);
            let before = touched(&memo);
            assert!(memo.recall(&question(n - 1), n).is_some());
            assert_eq!(touched(&memo) - before, 5, "{bound}");
        }
    }

    #[test]
    fn the_yield_holds_within_ten_basis_points_above_a_thousand_atoms() {
        assert_eq!(YIELD_ATOMS, 1_000);
        // No larger: always.
        assert!(yield_holds(Mode::ExactIn, 1_000, 1, 1_000, 0));
        // Exact in: 10,000 paid at 1,000 now scales to 10,800 at 1,080.
        assert!(yield_holds(Mode::ExactIn, 1_000, 10_000, 1_080, 10_800));
        // 10,800 × 10,000 ≤ 10,790 × 10,010: within.
        assert!(yield_holds(Mode::ExactIn, 1_000, 10_000, 1_080, 10_790));
        assert!(!yield_holds(Mode::ExactIn, 1_000, 10_000, 1_080, 10_788));
        // Under a thousand atoms scaled: never.
        assert!(!yield_holds(Mode::ExactIn, 1_000, 900, 1_080, 1_000_000));
        assert!(yield_holds(Mode::ExactIn, 1_000, 926, 1_080, 1_000_000));
        // Exact out, the mirror: what is quoted in may be at most 10 bps
        // over the scaled cost, rounded up.
        assert!(yield_holds(Mode::ExactOut, 1_000, 10_000, 1_080, 10_810));
        assert!(!yield_holds(Mode::ExactOut, 1_000, 10_000, 1_080, 10_811));
        // 10,001 at 1,000 scales to 10,801.08 at 1,080: exact in 10,801
        // (10,791 within, 10,791 × 10,010 ≥ 10,801 × 10,000), exact out
        // 10,802 (10,812 within, 10,812 × 10,000 ≤ 10,802 × 10,010); each
        // rounded the other way, not.
        assert!(yield_holds(Mode::ExactIn, 1_000, 10_001, 1_080, 10_791));
        assert!(yield_holds(Mode::ExactOut, 1_000, 10_001, 1_080, 10_812));
    }
}
