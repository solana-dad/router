//! **A search run ahead of itself** ([`Ahead`]): the pools an ask has not
//! come to yet, priced meanwhile by others.
//!
//! A search of a busy pair prices a thousand pools, one after another,
//! and each price is a pure function of the pool's state, the amount, the
//! walk and the clock. Whoever else runs the same search from a later part
//! of its tiers ([`Ahead::help`]) comes to the pools the asker will come
//! to; each price it makes is **told** in a table both share, and the
//! asker, where it would price a pool, takes the price told instead.
//!
//! **The answer is the asker's alone.** It runs its search whole, in its
//! order: it reads its own lists, spends its own work, keeps its own
//! prices and notes its own refusals, and a price taken is spent, kept and
//! noted as one it made. Where nothing is told it prices the pool itself.
//! Nothing a helper reads, orders or leaves out reaches the answer, but
//! what a pool pays, which is what the asker would have found: a helper's
//! state of a pool is one the market published while the ask ran, as the
//! asker's own is.
//!
//! **Nobody waits.** An ask holds the table if nobody else does ([`Run`]);
//! else it runs as if there were none. A price is told in one place, and
//! read there between two loads of the place's number, which says the job
//! it is of: what is being written, what was written of another key, and
//! what a helper tells late, of an ask that ended, is not read. A helper
//! that stops anywhere costs its help, and a place it was writing holds
//! nothing more.
//!
//! **Who looks at what.** Each part of a tier (a hub, a middle, a pair of
//! hubs) has a place in the order a search looks at them ([`place`]). The
//! asker says where it is; a helper takes the next part past it that no
//! helper took, by one [`fetch_max`](AtomicU64::fetch_max) of the job's
//! number and the place. The pools of a leg are priced from its end by a
//! helper and from its start by the asker, so that two who meet in a leg
//! share it; a helper the asker is past leaves its part for the next. The
//! parts all taken, those the asker has not come to are taken again
//! ([`AHEAD_ROUNDS`]).
//!
//! **What it costs**: helpers read the lists the asker reads again, and
//! price what the asker may not come to. A helper reads a market as a
//! reader of its own ([`Reading`]), holds only what the market has in
//! memory, marks no pool used and asks for nothing ([`Beside`]).

use std::cell::Cell;
use std::sync::atomic::{fence, AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError, TryLockError};

use dad_venue::{Address, Clock, Refusal};

use super::kept::Mixed;
use super::price::{Key, Paid};
use super::quote::{Begun, Scratch};
use super::tiers::Tier;
use super::{Ask, Unpriced};
use crate::market::{
    Edges, Looked, Market, MintId, MintInfo, Pins, PoolId, Reading, VenueIx, HELD, TOP,
};

/// **The units an ask spends before it is run ahead of**: most asks of
/// fewer are a few pools, and end before a helper is awake.
pub const AHEAD_FROM: u32 = 24;

/// The prices the table has places for: twice what the largest asks and
/// those ahead of them make.
pub const AHEAD_PRICES: usize = 4_096;

/// The words of a price told.
const WORDS: usize = 15;

/// The bits of a part's place in a job's order ([`place`]).
const PLACE_BITS: u32 = 24;
/// The bits of a place that are its leg's number in its part.
const LEG_BITS: u32 = 8;

/// **How many times the parts are taken**: once through, then again those
/// the asker has not come to, for what a helper left of them.
pub const AHEAD_ROUNDS: u64 = 3;

/// The bits of a round.
const ROUND_BITS: u32 = 4;

/// The bits of a place's number that count its writes, the lowest one set
/// while it is written; the rest are the job.
const TURN_BITS: u32 = 24;
const TURNS: u64 = (1 << TURN_BITS) - 1;

/// A line of its own for what many threads read and one writes.
#[derive(Default)]
#[repr(align(128))]
struct Line<T>(T);

/// One place: its number (the job and the turns it was written), then the
/// words of a price.
#[repr(align(64))]
struct Slot {
    number: AtomicU64,
    words: [AtomicU64; WORDS],
}

impl Default for Slot {
    fn default() -> Slot {
        Slot {
            number: AtomicU64::new(0),
            words: [const { AtomicU64::new(0) }; WORDS],
        }
    }
}

const _: () = assert!(size_of::<Slot>() == 128);

/// The ask a job runs ahead of, what its search begins with, and whether
/// it is the look that prices every first leg.
#[derive(Debug, Clone, Copy)]
struct Posted {
    job: u64,
    ask: Ask,
    clock: Clock,
    input: MintId,
    output: MintId,
    whole: bool,
}

/// **What was run ahead of, and what came of it** ([`Ahead::counts`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AheadCounts {
    /// The asks run ahead of.
    pub asks: u64,
    /// The prices told.
    pub told: u64,
    /// Those an asker took.
    pub taken: u64,
}

/// **Where the asks of a market are run ahead of**, one at a time: a table
/// of the prices those who run ahead tell, which the asker takes where it
/// would price a pool itself, and [`Ahead::help`] for them to run. Made
/// once; an ask or a helper allocates nothing in it.
pub struct Ahead {
    /// The job open, 0 where none is: told to the helpers.
    open: Line<AtomicU64>,
    /// The last part a helper took: the job, the round and its place.
    taken: Line<AtomicU64>,
    /// Where the asker is: the job and the place of its leg.
    at: Line<AtomicU64>,
    /// Held by the ask of the job open.
    held: Line<AtomicBool>,
    posted: Mutex<Option<Posted>>,
    slots: Box<[Slot]>,
    /// The units an ask spends before it is run ahead of.
    from: u32,
    asks: AtomicU64,
    prices_told: AtomicU64,
    prices_taken: AtomicU64,
}

impl Default for Ahead {
    fn default() -> Ahead {
        Ahead::new()
    }
}

/// **The place of a part of a tier** in the order a search looks at them:
/// the tier, the part (those past the last number share it) and no leg.
pub(super) fn place(tier: Tier, part: usize) -> u64 {
    const PARTS: usize = (1 << (PLACE_BITS - 4 - LEG_BITS)) - 1;
    (tier as u64) << (PLACE_BITS - 4) | (part.min(PARTS) as u64) << LEG_BITS
}

fn of(job: u64, place: u64) -> u64 {
    job << PLACE_BITS | place
}

fn of_round(job: u64, round: u64, place: u64) -> u64 {
    (job << ROUND_BITS | round) << PLACE_BITS | place
}

/// A price as the search keeps it: what it says, the pool's place in the
/// fixed order and the amount; or why there is none.
pub(super) type Told = Result<(Paid, u32, u64), Unpriced>;

/// How a price is told: its fee in the mint that goes in, or the one that
/// comes out; or refused for want of depth. No other price is told.
const FEE_IN: u64 = 0;
const FEE_OUT: u64 = 1;
const NO_DEPTH: u64 = 2;

fn words_of(address: &Address) -> [u64; 4] {
    let bytes = address.to_bytes();
    std::array::from_fn(|word| {
        u64::from_le_bytes(std::array::from_fn(|byte| bytes[word * 8 + byte]))
    })
}

fn address_of(words: &[u64]) -> Address {
    let mut bytes = [0u8; 32];
    for (bytes, word) in bytes.as_chunks_mut().0.iter_mut().zip(words) {
        *bytes = word.to_le_bytes();
    }
    Address::new_from_array(bytes)
}

/// The first three words: what a price is of.
fn words_of_key(key: &Key) -> [u64; 2] {
    [
        u64::from(key.pool.0) | u64::from(key.input.0) << 32,
        key.amount,
    ]
}

/// `told` as the words of its place, where it is told at all.
fn written(key: &Key, input: &Address, told: &Told) -> Option<[u64; WORDS]> {
    let mut words = [0; WORDS];
    words[..2].copy_from_slice(&words_of_key(key));
    words[2] = u64::from(key.walk);
    match told {
        Ok((paid, order, out)) => {
            let kind = if paid.fee_mint == *input {
                FEE_IN
            } else if paid.fee_mint == paid.output {
                FEE_OUT
            } else {
                return None;
            };
            let steps = paid
                .walk_steps
                .map_or(0, |steps| 1 << 16 | u64::from(steps));
            words[2] |= kind << 8 | u64::from(paid.venue.0) << 16 | steps << 32;
            words[3] = *out;
            words[4] = u64::from(*order);
            words[5] = paid.fee_amount;
            words[6] = paid.state_slot;
            words[7..11].copy_from_slice(&words_of(&paid.output));
            words[11..].copy_from_slice(&words_of(&paid.key));
        }
        Err(Unpriced::Refused(Refusal::NoDepth)) => words[2] |= NO_DEPTH << 8,
        Err(_) => return None,
    }
    Some(words)
}

/// What the words of a place say of `key`, where they are of it.
fn read(words: &[u64; WORDS], key: &Key, input: &Address) -> Option<Told> {
    if words[..2] != words_of_key(key) || words[2] & 0xff != u64::from(key.walk) {
        return None;
    }
    let kind = words[2] >> 8 & 0xff;
    if kind == NO_DEPTH {
        return Some(Err(Unpriced::Refused(Refusal::NoDepth)));
    }
    let output = address_of(&words[7..11]);
    let paid = Paid {
        output,
        key: address_of(&words[11..]),
        fee_mint: if kind == FEE_IN { *input } else { output },
        fee_amount: words[5],
        state_slot: words[6],
        from: key.input,
        walk_steps: (words[2] >> 48 & 1 == 1).then_some((words[2] >> 32) as u16),
        venue: VenueIx((words[2] >> 16) as u16),
    };
    Some(Ok((paid, words[4] as u32, words[3])))
}

impl Ahead {
    /// A table for asks of [`AHEAD_FROM`] units.
    pub fn new() -> Ahead {
        Ahead::from_units(AHEAD_FROM)
    }

    /// A table for asks that spent `from` units.
    pub fn from_units(from: u32) -> Ahead {
        Ahead {
            from,
            open: Line::default(),
            taken: Line::default(),
            at: Line::default(),
            held: Line::default(),
            posted: Mutex::new(None),
            slots: (0..AHEAD_PRICES).map(|_| Slot::default()).collect(),
            asks: AtomicU64::new(0),
            prices_told: AtomicU64::new(0),
            prices_taken: AtomicU64::new(0),
        }
    }

    /// The bytes the table holds.
    pub const fn held() -> usize {
        size_of::<Ahead>() + AHEAD_PRICES * size_of::<Slot>()
    }

    pub fn counts(&self) -> AheadCounts {
        AheadCounts {
            asks: self.asks.load(Ordering::Relaxed),
            told: self.prices_told.load(Ordering::Relaxed),
            taken: self.prices_taken.load(Ordering::Relaxed),
        }
    }

    /// **The job open**: the number of the ask to run ahead of
    /// ([`Ahead::help`]), 0 where there is none. A number is of one ask.
    /// Opened before whoever asks wakes a helper
    /// ([`Market::ahead_opened`]) and read after one says it sleeps, in one
    /// order for all.
    pub fn open(&self) -> u64 {
        self.open.0.load(Ordering::SeqCst)
    }

    /// The units an ask spends before it is run ahead of.
    pub(super) fn from(&self) -> u32 {
        self.from
    }

    /// Opens a job for `ask`, its search at `place`, the whole look or
    /// not: `None` where another ask holds the table, or a helper reads
    /// what was posted.
    fn begin(&self, ask: &Ask, begun: &Begun, place: u64, whole: bool) -> Option<u64> {
        let free = !self.held.0.load(Ordering::Relaxed);
        if !free || self.held.0.swap(true, Ordering::Acquire) {
            return None;
        }
        let mut posted = match self.posted.try_lock() {
            Ok(posted) => posted,
            Err(TryLockError::Poisoned(posted)) => posted.into_inner(),
            Err(TryLockError::WouldBlock) => {
                self.held.0.store(false, Ordering::Release);
                return None;
            }
        };
        let job = posted.map_or(0, |posted| posted.job) + 1;
        *posted = Some(Posted {
            job,
            ask: *ask,
            clock: begun.clock,
            input: begun.input,
            output: begun.output,
            whole,
        });
        drop(posted);
        self.asks.store(job, Ordering::Relaxed);
        self.at.0.store(of(job, place), Ordering::Relaxed);
        self.taken
            .0
            .store(of_round(job, 0, place), Ordering::Relaxed);
        self.open.0.store(job, Ordering::SeqCst);
        Some(job)
    }

    /// The ask of the job open ends: its helpers stop at their next price.
    fn end(&self) {
        self.open.0.store(0, Ordering::SeqCst);
        self.held.0.store(false, Ordering::Release);
    }

    /// The places a price of `key` is told in, one or the other.
    fn slots(&self, key: &Key) -> [&Slot; 2] {
        let at = (key.mixed() >> 32) as usize & (AHEAD_PRICES - 1);
        [&self.slots[at], &self.slots[at ^ 1]]
    }

    /// **Whether a price of `key` seems to be told**, its lines reached
    /// for: a hint, which costs a pool held for nothing or not held.
    fn seems(&self, job: u64, key: &Key) -> bool {
        let pool = words_of_key(key)[0];
        self.slots(key).iter().any(|slot| {
            let number = slot.number.load(Ordering::Acquire);
            if number >> TURN_BITS != job || number & 1 == 1 {
                return false;
            }
            std::hint::black_box(slot.words[7].load(Ordering::Relaxed));
            slot.words[0].load(Ordering::Relaxed) == pool
        })
    }

    /// The price of `key` told in `job`.
    fn take(&self, job: u64, key: &Key, input: &Address) -> Option<Told> {
        self.slots(key).iter().find_map(|slot| {
            let number = slot.number.load(Ordering::Acquire);
            if number >> TURN_BITS != job || number & 1 == 1 {
                return None;
            }
            let mut words = [0; WORDS];
            for (word, at) in words.iter_mut().zip(&slot.words) {
                *word = at.load(Ordering::Relaxed);
            }
            // The words are whole where the number did not move: a writer
            // moves it before its first word, and after its last.
            fence(Ordering::Acquire);
            if slot.number.load(Ordering::Relaxed) != number {
                return None;
            }
            read(&words, key, input)
        })
    }

    /// Tells the price of `key` in `job`: whether it was told. Never over
    /// what is being written, nor over a later job's.
    fn tell(&self, job: u64, key: &Key, input: &Address, told: &Told) -> bool {
        let Some(words) = written(key, input, told) else {
            return false;
        };
        let [first, second] = self.slots(key);
        let full = first.number.load(Ordering::Relaxed) >> TURN_BITS == job;
        let slot = if full { second } else { first };
        let was = slot.number.load(Ordering::Relaxed);
        if was & 1 == 1 || was >> TURN_BITS > job {
            return false;
        }
        let now = job << TURN_BITS | (was + 2) & TURNS;
        let begins =
            slot.number
                .compare_exchange(was, now | 1, Ordering::Relaxed, Ordering::Relaxed);
        if begins.is_err() {
            return false;
        }
        fence(Ordering::Release);
        for (at, word) in slot.words.iter().zip(words) {
            at.store(word, Ordering::Relaxed);
        }
        slot.number.store(now, Ordering::Release);
        true
    }

    /// **Runs ahead of the ask of `job`** on `m`, the market it is asked
    /// of, in buffers of the caller's own, until the ask ends or nothing
    /// is left to take. What a helper's thread calls for each job it finds
    /// open ([`Ahead::open`]), once.
    pub fn help<M: Market>(&self, m: &M, job: u64, s: &mut Scratch) {
        // The asker's own began before the job was opened: while the job
        // is open a number names one pool for both.
        let _reading = Reading::new(m);
        let posted = *self.posted.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(posted) = posted.filter(|posted| posted.job == job) else {
            return;
        };
        if self.open() != job {
            return;
        }
        let begun = Begun {
            clock: posted.clock,
            input: posted.input,
            output: posted.output,
        };
        let run = Run::new(self, job, 0);
        super::quote::ahead(&Beside(m), &posted.ask, &begun, posted.whole, run, s);
    }
}

/// **One search's part in a job**: the asker's or a helper's.
pub(super) struct Run<'a> {
    ahead: &'a Ahead,
    job: u64,
    /// Where it is: its part and its leg.
    place: u64,
    /// The round a helper takes its parts in.
    round: u64,
    /// The prices told, or taken, counted once the search ends.
    prices: Cell<u64>,
}

impl<'a> Run<'a> {
    fn new(ahead: &'a Ahead, job: u64, place: u64) -> Run<'a> {
        Run {
            ahead,
            job,
            place,
            round: 0,
            prices: Cell::new(0),
        }
    }

    /// Whether the job is open.
    pub(super) fn open(&self) -> bool {
        self.ahead.open.0.load(Ordering::Relaxed) == self.job
    }

    /// Whether the parts up to `place` were all come to, or taken.
    pub(super) fn taken(&self, place: u64) -> bool {
        self.ahead.at.0.load(Ordering::Relaxed) >= of(self.job, place)
            || self.ahead.taken.0.load(Ordering::Relaxed) >= of_round(self.job, self.round, place)
    }

    /// **The next round**: every part the asker has not come to, taken
    /// again, for what those who took it did not come to. `false` after
    /// the last.
    pub(super) fn again(&mut self) -> bool {
        self.round += 1;
        if self.round >= AHEAD_ROUNDS || !self.open() {
            return false;
        }
        let at = self.ahead.at.0.load(Ordering::Relaxed) & ((1 << PLACE_BITS) - 1);
        let begins = of_round(self.job, self.round, at);
        self.ahead.taken.0.fetch_max(begins, Ordering::Relaxed);
        // Others may be a round on: theirs is this one's too.
        let now = self.ahead.taken.0.load(Ordering::Relaxed) >> PLACE_BITS;
        self.round = now & ((1 << ROUND_BITS) - 1);
        self.open() && now >> ROUND_BITS == self.job
    }

    /// **A helper at the part of `place`**: whether it is its own to look
    /// at, taken by nobody in its round and not come to by the asker.
    fn takes(&mut self, place: u64) -> bool {
        self.place = place;
        let taken = &self.ahead.taken.0;
        let now = of_round(self.job, self.round, place);
        self.open()
            && self.ahead.at.0.load(Ordering::Relaxed) < of(self.job, place)
            && taken.load(Ordering::Relaxed) < now
            && taken.fetch_max(now, Ordering::Relaxed) < now
    }

    /// The asker at the part of `place`.
    fn passes(&mut self, place: u64) {
        self.place = place;
        self.ahead
            .at
            .0
            .store(of(self.job, place), Ordering::Relaxed);
    }

    /// The next leg of its part.
    fn leg(&mut self) {
        // A part of more legs than are numbered stays at the last.
        if self.place & ((1 << LEG_BITS) - 1) < (1 << LEG_BITS) - 1 {
            self.place += 1;
        }
    }

    /// Whether a helper stops here: the ask ended, or is past the leg.
    fn left(&self) -> bool {
        !self.open() || self.ahead.at.0.load(Ordering::Relaxed) > of(self.job, self.place)
    }

    fn count(&self) {
        self.prices.set(self.prices.get() + 1);
    }

    #[inline(never)]
    fn take(&self, key: &Key, input: &Address, counted: bool) -> Option<Told> {
        let told = self.ahead.take(self.job, key, input)?;
        if counted {
            self.count();
        }
        Some(told)
    }

    #[inline(never)]
    fn tell(&self, key: &Key, input: &Address, told: &Told) {
        if self.ahead.tell(self.job, key, input, told) {
            self.count();
        }
    }
}

/// **What a search is to a run ahead.**
pub(super) enum Role<'a> {
    /// Nobody runs ahead of it, and it runs ahead of nobody.
    Alone,
    /// The asker, its job open as long as this lasts.
    Leads(Run<'a>),
    /// A helper.
    Helps(Run<'a>),
}

impl<'a> Role<'a> {
    /// A helper's.
    pub(super) fn helps(run: Run<'a>) -> Role<'a> {
        Role::Helps(run)
    }

    /// The search comes to the part of `place`: whether it looks at it.
    pub(super) fn part(&mut self, place: u64) -> bool {
        match self {
            Role::Alone => true,
            Role::Leads(run) => {
                run.passes(place);
                true
            }
            Role::Helps(run) => run.takes(place),
        }
    }

    /// **The asker's, from here**, where a run ahead of `ask` is opened:
    /// its search at the part of `place`, the whole look or not.
    pub(super) fn lead(
        &mut self,
        ahead: &'a Ahead,
        ask: &Ask,
        begun: &Begun,
        place: u64,
        whole: bool,
    ) -> bool {
        match ahead.begin(ask, begun, place, whole) {
            Some(job) => {
                *self = Role::Leads(Run::new(ahead, job, place));
                true
            }
            None => false,
        }
    }

    /// The search comes to the next leg of its part.
    #[inline]
    pub(super) fn leg(&mut self) {
        match self {
            Role::Alone => {}
            Role::Leads(run) => {
                run.leg();
                run.ahead
                    .at
                    .0
                    .store(of(run.job, run.place), Ordering::Relaxed);
            }
            Role::Helps(run) => run.leg(),
        }
    }

    #[inline]
    pub(super) fn alone(&self) -> bool {
        matches!(self, Role::Alone)
    }

    /// A helper's next round ([`Run::again`]).
    pub(super) fn again(&mut self) -> bool {
        match self {
            Role::Helps(run) => run.again(),
            _ => false,
        }
    }

    #[inline]
    pub(super) fn helping(&self) -> Option<&Run<'a>> {
        match self {
            Role::Helps(run) => Some(run),
            _ => None,
        }
    }

    #[inline]
    fn run(&self) -> Option<&Run<'a>> {
        match self {
            Role::Alone => None,
            Role::Leads(run) | Role::Helps(run) => Some(run),
        }
    }

    /// Whether a price of `key` seems to be told.
    pub(super) fn seems(&self, key: &Key) -> bool {
        self.run().is_some_and(|run| run.ahead.seems(run.job, key))
    }

    /// The price of `key`, where one is told.
    #[inline]
    pub(super) fn take(&self, key: &Key, input: &Address) -> Option<Told> {
        match self {
            Role::Alone => None,
            Role::Leads(run) => run.take(key, input, true),
            Role::Helps(run) => run.take(key, input, false),
        }
    }

    /// Whether this is a helper with nothing more to price here.
    #[inline]
    pub(super) fn left(&self) -> bool {
        self.helping().is_some_and(Run::left)
    }

    /// A helper's price, told.
    #[inline]
    pub(super) fn tell(&self, key: &Key, input: &Address, told: &Told) {
        if let Some(run) = self.helping() {
            run.tell(key, input, told);
        }
    }
}

impl Drop for Role<'_> {
    fn drop(&mut self) {
        match self {
            Role::Alone => {}
            Role::Leads(run) => {
                run.ahead.end();
                let taken = &run.ahead.prices_taken;
                taken.fetch_add(run.prices.get(), Ordering::Relaxed);
            }
            Role::Helps(run) => {
                let told = &run.ahead.prices_told;
                told.fetch_add(run.prices.get(), Ordering::Relaxed);
            }
        }
    }
}

/// **A market as a helper reads it**: what it holds in memory, as
/// [`Market::hold`] answers it, and nothing asked of it: no pool opened
/// for a search that may not come to it, none marked used, no run ahead.
struct Beside<'m, M: Market>(&'m M);

impl<M: Market> Market for Beside<'_, M> {
    type Pin<'p>
        = M::Pin<'p>
    where
        Self: 'p;

    fn mint(&self, key: &Address) -> Option<MintId> {
        self.0.mint(key)
    }

    fn mint_info(&self, mint: MintId) -> MintInfo {
        self.0.mint_info(mint)
    }

    fn edges(&self, mint: MintId, out: &mut Edges) -> usize {
        self.0.edges(mint, out)
    }

    fn pair(&self, a: MintId, b: MintId, out: &mut Edges) -> usize {
        self.0.pair(a, b, out)
    }

    fn top(&self, a: MintId, b: MintId, input: MintId, band: u8, out: &mut [PoolId; TOP]) -> usize {
        self.0.top(a, b, input, band, out)
    }

    fn near(&self, mint: MintId, out: &mut [MintId]) -> usize {
        self.0.near(mint, out)
    }

    fn near_any(&self, mint: MintId, out: &mut [MintId]) -> usize {
        self.0.near_any(mint, out)
    }

    fn depth(&self, pool: PoolId, mint: MintId) -> u64 {
        self.0.depth(pool, mint)
    }

    fn degree(&self, mint: MintId) -> usize {
        self.0.degree(mint)
    }

    fn hubs(&self) -> &[MintId] {
        self.0.hubs()
    }

    fn pool(&self, at: PoolId) -> Option<M::Pin<'_>> {
        let mut pins = [const { None }; HELD];
        self.0.hold(&[at], MintId::default(), 0, &mut pins);
        pins[0].take()
    }

    fn hold<'p>(
        &'p self,
        pools: &[PoolId],
        from: MintId,
        amount: u64,
        pins: &mut Pins<M::Pin<'p>>,
    ) {
        self.0.hold(pools, from, amount, pins);
    }

    fn looked(&self, mint: &Address) -> Looked {
        self.0.looked(mint)
    }

    fn stopped(&self, a: MintId, b: MintId) -> Option<M::Pin<'_>> {
        self.0.stopped(a, b)
    }

    fn migrating(&self, mint: MintId) -> bool {
        self.0.migrating(mint)
    }

    fn epoch(&self, mint: MintId) -> u32 {
        self.0.epoch(mint)
    }

    fn clock(&self) -> Option<Clock> {
        self.0.clock()
    }

    fn head(&self) -> u64 {
        self.0.head()
    }

    fn used(&self, _pool: PoolId) {}

    fn read_begin(&self) -> u64 {
        self.0.read_begin()
    }

    fn read_done(&self, begun: u64) {
        self.0.read_done(begun);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::sync::atomic::AtomicUsize;
    use std::sync::{Arc, Condvar};

    use dad_testkit::accounts::Chain;
    use dad_venue::{Accounts, Held, Mode};

    use super::super::quote::kit::{self, ask, mint, Builds, Kit};
    use super::super::tiers::SHALLOW;
    use super::super::{quote, Answer, NoAnswer, VenueSet};
    use super::*;
    use crate::market::memory::{MemoryMarket, Moment, RunAhead};
    use crate::market::Status;

    const E9: u64 = 1_000_000_000;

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
    }

    fn key(n: u64) -> Key {
        Key {
            pool: PoolId(n as u32),
            input: MintId(7),
            amount: 1_000 + n,
            walk: 12,
        }
    }

    fn paid(n: u64) -> Paid {
        Paid {
            output: mint("ahead output"),
            key: mint(&format!("ahead pool {n}")),
            fee_mint: mint("ahead output"),
            fee_amount: 3 + n,
            state_slot: 400 + n,
            from: MintId(7),
            walk_steps: Some(5),
            venue: VenueIx(513),
        }
    }

    /// A table with the job `job` open, its ask anything.
    fn opened(ahead: &Ahead, asks: u64) -> u64 {
        let asked = ask(mint("a"), mint("b"), 1, 3);
        let begun = Begun {
            clock: dad_testkit::CLOCK,
            input: MintId(0),
            output: MintId(1),
        };
        let mut job = 0;
        for _ in 0..asks {
            job = ahead.begin(&asked, &begun, 0, false).expect("free");
            if job < asks {
                ahead.end();
            }
        }
        job
    }

    /// **A price told is read as it was made, every number of it**: at
    /// the largest of each, its fee in either mint, with the turns of a
    /// walk and with none; refused for depth. A refusal of another kind,
    /// and a fee in a third mint, are not told.
    #[test]
    fn a_price_is_taken_as_it_was_told() {
        let ahead = Ahead::new();
        let (input, output) = (mint("ahead input"), mint("ahead output"));
        let most = Key {
            pool: PoolId(u32::MAX),
            input: MintId(u32::MAX - 1),
            amount: u64::MAX,
            walk: u8::MAX,
        };
        for (n, key) in [(1, key(1)), (2, most)] {
            for fee_mint in [input, output] {
                for walk_steps in [None, Some(0), Some(u16::MAX)] {
                    let mut paid = paid(n);
                    (paid.fee_mint, paid.walk_steps, paid.from) = (fee_mint, walk_steps, key.input);
                    (paid.fee_amount, paid.state_slot) = (u64::MAX, u64::MAX - 1);
                    paid.venue = VenueIx(u16::MAX);
                    let told: Told = Ok((paid, u32::MAX, u64::MAX - 2));
                    let job = 1 + n;
                    let ahead = Ahead::new();
                    assert!(ahead.tell(job, &key, &input, &told));
                    assert_eq!(ahead.take(job, &key, &input), Some(told));
                    assert!(ahead.seems(job, &key));
                }
            }
        }
        let refused: Told = Err(Unpriced::Refused(Refusal::NoDepth));
        assert!(ahead.tell(1, &key(1), &input, &refused));
        assert_eq!(ahead.take(1, &key(1), &input), Some(refused));
        let mut third = paid(2);
        third.fee_mint = mint("ahead third");
        for told in [
            Ok((third, 0, 0)),
            Err(Unpriced::Gated),
            Err(Unpriced::Refused(Refusal::NotHeld(input))),
            Err(Unpriced::Refused(Refusal::Inactive("stopped"))),
        ] {
            assert!(!ahead.tell(1, &key(2), &input, &told));
            assert_eq!(ahead.take(1, &key(2), &input), None);
            assert!(!ahead.seems(1, &key(2)));
        }
    }

    /// **A price is of one job and one key**: told of another pool,
    /// input, amount or walk, or in another job, it is not taken, in the
    /// place it was told in and the one beside it.
    #[test]
    fn a_price_of_another_job_or_another_key_is_not_taken() {
        let ahead = Ahead::new();
        let input = mint("ahead input");
        assert!(ahead.tell(5, &key(1), &input, &Ok((paid(1), 1, 1))));
        assert_eq!(ahead.take(4, &key(1), &input), None);
        assert_eq!(ahead.take(6, &key(1), &input), None);
        assert!(!ahead.seems(6, &key(1)) && ahead.seems(5, &key(1)));
        let mut others = [key(1); 4];
        others[0].pool = PoolId(2);
        others[1].input = MintId(8);
        others[2].amount = 1;
        others[3].walk = 20;
        let slots = |key: &Key| ahead.slots(key).map(|slot| slot as *const Slot as usize);
        for other in &others {
            // Whatever place it would be looked for in.
            let [first, second] = slots(other);
            assert_eq!(first.abs_diff(second), size_of::<Slot>(), "beside");
            let words = written(&key(1), &input, &Ok((paid(1), 1, 1))).unwrap();
            assert_eq!(read(&words, other, &input), None);
            assert_eq!(ahead.take(5, other, &input), None);
        }
    }

    /// Two keys told in one place and one beside: both are taken, a third
    /// takes the place of the second.
    #[test]
    fn two_prices_of_one_place_are_both_kept() {
        let ahead = Ahead::new();
        let input = mint("ahead input");
        let mut of_place: BTreeMap<usize, Vec<u64>> = BTreeMap::new();
        let three = (0..200_000).find_map(|n| {
            let at = (key(n).mixed() >> 32) as usize & (AHEAD_PRICES - 1);
            let keys = of_place.entry(at).or_default();
            keys.push(n);
            (keys.len() == 3).then(|| keys.clone())
        });
        let three = three.unwrap();
        for &n in &three {
            assert!(ahead.tell(1, &key(n), &input, &Ok((paid(n), 1, n))));
        }
        let taken = three
            .iter()
            .map(|&n| ahead.take(1, &key(n), &input).is_some());
        assert_eq!(taken.collect::<Vec<_>>(), [true, false, true]);
    }

    /// **What is being written is not read, and stops nobody**: a helper
    /// that stops between the two moves of a place's number leaves a
    /// place nothing is taken from or told in, in its job or a later one;
    /// the one beside it serves. A late helper, of a job before, tells
    /// nothing over a later job's price, and what it tells is not taken.
    #[test]
    fn a_helper_that_stops_or_comes_late_reaches_no_other_job() {
        let ahead = Ahead::new();
        let input = mint("ahead input");
        let told: Told = Ok((paid(1), 1, 1));
        assert!(ahead.tell(1, &key(1), &input, &told));
        let first = ahead.slots(&key(1))[0];
        let number = first.number.load(Ordering::Relaxed);
        first.number.store(number | 1, Ordering::Relaxed);
        assert_eq!(ahead.take(1, &key(1), &input), None);
        assert!(!ahead.seems(1, &key(1)));
        // Of the same job: beside it.
        assert!(ahead.tell(1, &key(1), &input, &told));
        assert_eq!(ahead.take(1, &key(1), &input).as_ref(), Some(&told));
        // Of a later one: nothing in the place, and nothing taken of it.
        assert!(!ahead.tell(2, &key(1), &input, &told));
        assert_eq!(ahead.take(2, &key(1), &input), None);

        let ahead = Ahead::new();
        assert!(ahead.tell(3, &key(1), &input, &Ok((paid(1), 1, 33))));
        assert!(!ahead.tell(2, &key(1), &input, &told), "late");
        let Some(Ok((_, _, out))) = ahead.take(3, &key(1), &input) else {
            panic!("the later job's price is there");
        };
        assert_eq!(out, 33);
        // Late in a place nobody told in: of its own job alone.
        assert!(ahead.tell(2, &key(9), &input, &told));
        assert_eq!(ahead.take(3, &key(9), &input), None);
    }

    /// **A price read while it is written again is not mixed**: the first
    /// place is another key's, and the second is told over and over with
    /// prices whose numbers are all one; whatever is taken meanwhile is
    /// whole.
    #[test]
    fn a_price_is_read_whole_or_not_at_all() {
        let ahead = Ahead::new();
        let input = mint("ahead input");
        let done = AtomicBool::new(false);
        let whole = |n: u64| -> Told {
            let mut paid = paid(1);
            (paid.fee_amount, paid.state_slot) = (n, n);
            Ok((paid, n as u32, n))
        };
        let place = |n: u64| (key(n).mixed() >> 32) as usize & (AHEAD_PRICES - 1);
        let other = (2..).find(|&n| place(n) == place(1)).unwrap();
        assert!(ahead.tell(1, &key(other), &input, &whole(1)));
        let taken = std::thread::scope(|threads| {
            threads.spawn(|| {
                for n in 0..400_000u64 {
                    ahead.tell(1, &key(1), &input, &whole(n));
                }
                done.store(true, Ordering::SeqCst);
            });
            let mut taken = 0u64;
            while !done.load(Ordering::SeqCst) {
                let Some(Ok((paid, order, out))) = ahead.take(1, &key(1), &input) else {
                    continue;
                };
                let all = [paid.fee_amount, paid.state_slot, u64::from(order)];
                assert_eq!(all, [out; 3]);
                taken += 1;
            }
            taken
        });
        assert!(taken > 0);
    }

    /// **Two who tell in one place at once leave no mix**: two threads
    /// tell two keys of one place over and over in one job, the first
    /// place held by a third so that both write the second, while another
    /// takes; every price taken is whole, one teller's alone.
    #[test]
    fn two_tellers_of_one_place_leave_no_mix() {
        let ahead = Ahead::new();
        let input = mint("ahead input");
        let place = |n: u64| (key(n).mixed() >> 32) as usize & (AHEAD_PRICES - 1);
        let a = 1;
        let b = (2..).find(|&n| place(n) == place(a)).unwrap();
        let c = (b + 1..).find(|&n| place(n) == place(a)).unwrap();
        assert!(ahead.tell(1, &key(c), &input, &Ok((paid(c), 0, 0))));
        // A price whose words all say `v`, odd for `a` and even for `b`.
        let priced = |n: u64, v: u64| -> Told {
            let mut paid = paid(n);
            (paid.fee_amount, paid.state_slot) = (v, v);
            Ok((paid, v as u32, v))
        };
        let done = AtomicUsize::new(0);
        let (mut taken, mut mixed) = (0u64, 0u64);
        std::thread::scope(|threads| {
            for n in [a, b] {
                let (ahead, done) = (&ahead, &done);
                threads.spawn(move || {
                    for v in 0..300_000u64 {
                        let v = v * 2 + u64::from(n == a);
                        ahead.tell(1, &key(n), &input, &priced(n, v));
                    }
                    done.fetch_add(1, Ordering::SeqCst);
                });
            }
            while done.load(Ordering::SeqCst) < 2 {
                for n in [a, b] {
                    if let Some(Ok((paid, order, out))) = ahead.take(1, &key(n), &input) {
                        taken += 1;
                        let whole = [paid.fee_amount, paid.state_slot, u64::from(order)]
                            == [out; 3]
                            && (out % 2 == 1) == (n == a)
                            && paid.key == mint(&format!("ahead pool {n}"));
                        mixed += u64::from(!whole);
                    }
                }
            }
        });
        assert!(taken > 0);
        assert_eq!(mixed, 0, "of {taken} taken, {mixed} a mix of two prices");
    }

    /// **The places are in the order a search comes to them**: each part
    /// of a tier after the one before, each leg of a part after the part,
    /// every tier's before the next's; and each part is one helper's.
    #[test]
    fn a_part_is_taken_once_and_after_those_before_it() {
        let mut last = 0;
        for tier in SHALLOW {
            for part in [0, 1, 2, 50, 4_094, 4_095] {
                let now = place(tier, part);
                assert!(now >= last && now < 1 << PLACE_BITS, "{tier:?} {part}");
                last = now + (1 << LEG_BITS) - 1;
            }
            assert_eq!(place(tier, usize::MAX), place(tier, 4_095));
        }
        let ahead = Ahead::new();
        let job = opened(&ahead, 3);
        let run = || Run::new(&ahead, job, 0);
        let (mut one, mut two, mut asker) = (run(), run(), run());
        assert!(one.takes(256) && !two.takes(256) && two.takes(512));
        asker.passes(1_024);
        assert!(!one.takes(768) && !one.takes(1_024) && one.takes(1_280));
        assert!(one.taken(1_280) && !one.taken(1_281) && two.taken(1_024));
        // The asker past the part, or past its leg.
        assert!(!one.left() && two.left());
        asker.passes(1_280);
        one.leg();
        assert!(!one.left());
        asker.place += 2;
        ahead.at.0.store(of(job, asker.place), Ordering::Relaxed);
        assert!(one.left());
        // Many legs stay within the part.
        for _ in 0..1_000 {
            two.leg();
        }
        assert_eq!(two.place, 512 + 255);
        // Another round: the parts past the asker, once more, by either.
        assert!(one.again() && two.again());
        assert_eq!((one.round, two.round), (1, 1));
        assert!(!one.takes(1_280) && one.takes(1_536) && !two.takes(1_536));
        // A helper behind the others joins the round they are in.
        let mut three = run();
        assert!(two.again() && two.round == 2 && two.takes(1_536));
        assert!(three.again() && three.round == 2 && !three.takes(1_536));
        assert!(!two.again() && !three.again(), "the last");
        ahead.end();
        let mut two = run();
        assert!(!two.takes(1 << 20) && two.left() && !two.again());
        let job = opened(&ahead, 1);
        assert_eq!(job, 4, "a number of its own");
        assert!(!two.takes(1 << 20), "of the job before");
    }

    /// One ask at a time holds the table, and it is free again however
    /// the ask ends.
    #[test]
    fn one_ask_at_a_time_is_run_ahead_of() {
        let ahead = Ahead::new();
        let asked = ask(mint("a"), mint("b"), 1, 3);
        let begun = Begun {
            clock: dad_testkit::CLOCK,
            input: MintId(0),
            output: MintId(1),
        };
        let mut first = Role::Alone;
        assert!(first.lead(&ahead, &asked, &begun, 0, false));
        let mut second = Role::Alone;
        assert!(!second.lead(&ahead, &asked, &begun, 0, false) && second.alone());
        assert_eq!(ahead.open(), 1);
        let ended = catch_unwind(AssertUnwindSafe(|| {
            let _first = first;
            panic!("the asker's own");
        }));
        assert!(ended.is_err());
        assert_eq!(ahead.open(), 0);
        assert!(second.lead(&ahead, &asked, &begun, 0, false));
        assert_eq!(ahead.open(), 2);
        // While a helper reads what was posted, none opens, and none
        // waits.
        second = Role::Alone;
        let reading = ahead.posted.lock().unwrap();
        assert!(!second.lead(&ahead, &asked, &begun, 0, false));
        drop(reading);
        assert!(second.lead(&ahead, &asked, &begun, 0, false));
        let posted = || ahead.posted.lock().unwrap().map(|p| (p.job, p.whole));
        assert_eq!(posted(), Some((3, false)));
        // The whole look is posted as such: its helpers run it.
        second = Role::Alone;
        assert!(second.lead(&ahead, &asked, &begun, 0, true));
        assert_eq!(posted(), Some((4, true)));
    }

    const COINS: usize = 10;

    fn coin(n: usize) -> Address {
        mint(&format!("ahead coin {n:02}"))
    }

    /// **A market of many middles**: five hubs, each pair of the first
    /// three a few pools, the first two a ranked pair; coins each with a
    /// pool or more to several hubs and to each other, so that an ask of
    /// three steps prices some hundreds; a walking pool and a curve.
    fn world(seed: u64) -> (Kit, Vec<Address>) {
        world_of(seed, 0)
    }

    /// [`world`], each coin's pools holding `more` of the hub.
    fn world_of(seed: u64, more: u64) -> (Kit, Vec<Address>) {
        let mut draw = Draw(0x9E37_79B9_7F4A_7C15 ^ (seed + 1));
        let hubs = kit::hubs();
        let mut kit = Kit::default();
        for n in 0..26u64 {
            kit.pool(hubs[0], hubs[1], [(900 + n) * E9, (901 + n) * E9], 4);
        }
        for (a, b) in [(0, 2), (1, 2), (0, 3), (1, 4)] {
            for n in 0..3u64 {
                kit.pool(hubs[a], hubs[b], [(700 + n) * E9, (700 + 2 * n) * E9], 5);
            }
        }
        for n in 0..COINS {
            for hub in hubs {
                for _ in 0..draw.below(3) {
                    let held = [
                        E9 * (1 + draw.below(90) as u64),
                        E9 * (1 + draw.below(90) as u64 + more),
                    ];
                    kit.pool(coin(n), hub, held, [4, 25, 100][draw.below(3)]);
                }
            }
            let other = coin((n + 1 + draw.below(COINS - 1)) % COINS);
            kit.pool(coin(n), other, [40 * E9, 41 * E9], 25);
        }
        kit.walk(coin(1), hubs[0]);
        kit.curve(coin(COINS - 1), dad_testkit::curve::CurveState::LAUNCH);
        let mints = hubs.into_iter().chain((0..COINS).map(coin)).collect();
        (kit, mints)
    }

    type Answered = Result<Answer, NoAnswer>;

    /// Every pair of `mints` and every cycle asked of `market`: in and
    /// out, of two steps to four, split or not, a venue left out, at the
    /// router's work and at some that cut it.
    fn asked(market: &MemoryMarket, mints: &[Address]) -> Vec<Answered> {
        let builds = Builds::default();
        let mut s = Scratch::new();
        let mut answers = Vec::new();
        for (i, &input) in mints.iter().enumerate() {
            for (o, &output) in mints.iter().enumerate() {
                for case in 0..6usize {
                    let mut asked = ask(input, output, [3_000_000, 70 * E9][case % 2], 0);
                    asked.max_steps = [3, 4, 2][case % 3];
                    asked.mode = match (i + o + case) % 4 {
                        3 => Mode::ExactOut,
                        _ => Mode::ExactIn,
                    };
                    asked.split = case % 5 == 0;
                    asked.work = [1_024, 90, 1_000_000, 150, 1_024, 40][(i + case) % 6];
                    if (i + o + case) % 7 == 0 {
                        asked.venues = VenueSet::ALL.without(kit::VAULTS);
                    }
                    answers.push(quote(market, &builds, &asked, None, &mut s));
                }
            }
        }
        answers
    }

    /// Runs `ahead` of the job open, on this thread.
    fn helps(market: &MemoryMarket, ahead: &Ahead) {
        ahead.help(market, ahead.open(), &mut Scratch::new());
    }

    /// **An ask answers the same whoever runs ahead of it**, word for
    /// word, its units, its cut and its declined routes among them, and
    /// as it answers alone: run ahead of to the end before it goes on; by
    /// two, one after another; by one that prices only drawn pools,
    /// others being held back where it reads them; by nobody who comes;
    /// and it takes what was told.
    #[test]
    fn an_ask_answers_the_same_whoever_runs_ahead_of_it() {
        for (seed, from) in [(0, 1), (1, AHEAD_FROM)] {
            let (kit, mints) = world(seed);
            let mut market = kit.market();
            let alone = asked(&market, &mints);
            let mut some = kit.market();
            let mut draw = Draw(77 + seed);
            for n in 0..200 {
                if draw.below(2) == 0 && some.pool(PoolId(n)).is_some() {
                    some.set_status(PoolId(n), Status::Gated);
                }
            }
            let some = Arc::new(some);
            let crews: [(&str, RunAhead, bool); 4] = [
                ("whole", Arc::new(helps), true),
                (
                    "two",
                    Arc::new(|m: &MemoryMarket, a: &Ahead| {
                        helps(m, a);
                        helps(m, a);
                    }),
                    true,
                ),
                ("some", Arc::new(move |_, a| helps(&some, a)), true),
                ("nobody", Arc::new(|_, _| {}), false),
            ];
            for (name, crew, takes) in crews {
                market.set_crew(from, Some(crew));
                let answers = asked(&market, &mints);
                assert!(answers == alone, "{name} from {from}, seed {seed}");
                let counts = market.ahead().unwrap().counts();
                assert!(counts.asks > 100, "{name}: {counts:?}");
                assert_eq!(counts.taken > 1_000, takes, "{name}: {counts:?}");
                assert_eq!(counts.told > 1_000, takes, "{name}: {counts:?}");
            }
        }
    }

    /// **Run ahead of to the end, an ask makes none of the prices told**,
    /// and what is told before the asker's part is made by nobody again:
    /// of a search of some hundred units, most are taken.
    #[test]
    fn most_prices_of_an_ask_run_ahead_of_are_taken() {
        let (kit, mints) = world(0);
        let mut market = kit.market();
        market.set_crew(0, Some(Arc::new(helps)));
        let answer = kit::quote(&market, &ask(mints[5], mints[6], 3_000_000, 3)).unwrap();
        let counts = market.ahead().unwrap().counts();
        let units = u64::from(answer.spent.quotes);
        assert_eq!(counts.asks, 1);
        assert!(units > 150, "{units}");
        assert!(counts.taken * 3 > units * 2, "{counts:?} of {units}");
        // Walked back: the spot answers of its legs between hubs are its own.
        market.set_crew(0, Some(Arc::new(helps)));
        let mut out = ask(mints[5], mints[6], 3_000_000, 3);
        out.mode = Mode::ExactOut;
        let answer = kit::quote(&market, &out).unwrap();
        let counts = market.ahead().unwrap().counts();
        let units = u64::from(answer.spent.quotes);
        assert!(counts.taken * 4 > units, "{counts:?} of {units}");
    }

    /// **A helper wakes no pool and uses none**: of a market half asleep,
    /// what is asked for is what the asker asks for alone, and the answers
    /// are the same.
    #[test]
    fn a_helper_asks_for_no_pool_asleep() {
        let (kit, mints) = world(1);
        let mut market = kit.market();
        for n in (0..200).step_by(2).map(PoolId) {
            if market.pool(n).is_some() {
                market.set_asleep(n);
            }
        }
        let alone = asked(&market, &mints);
        let woken = market.woken();
        assert!(woken > 1_000);
        market.set_crew(0, Some(Arc::new(helps)));
        assert!(asked(&market, &mints) == alone);
        assert_eq!(market.woken() - woken, woken);
        assert!(market.ahead().unwrap().counts().taken > 1_000);
    }

    /// **A helper prices at the clock the ask began with**: the market's
    /// clock moves on while the job is open, to the epoch from which a
    /// coin's mint withholds 3 % of a transfer, whose pools the vaults'
    /// venue prices at the clock's epoch. Whoever runs ahead reads the
    /// later clock; every answer is the one alone, and the later clock
    /// alone answers otherwise.
    #[test]
    fn a_helper_prices_at_the_clock_the_ask_began_with() {
        use dad_testkit::accounts::Mint;
        use dad_testkit::vaults::VaultsSpec;
        use dad_testkit::CLOCK;
        use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};

        let (mut kit, mut mints) = world(3);
        let taxed = mint("ahead taxed coin");
        let mut withholds = Mint::spl(6).with_fee(300, u64::MAX);
        if let Some(fee) = withholds.fee.as_mut() {
            fee.older.transfer_fee_basis_points = 0;
            fee.newer.epoch = CLOCK.epoch + 1;
        }
        kit.chain.put(taxed, withholds.account());
        let others = kit::hubs().into_iter().chain((0..3).map(coin));
        for (n, other) in others.enumerate() {
            let key = mint(&format!("ahead taxed pool {n}"));
            let held = [(40 + n as u64) * E9, (50 + 3 * n as u64) * E9];
            let spec = VaultsSpec::new(key, taxed, other, held)
                .programs(TOKEN_2022_PROGRAM, TOKEN_PROGRAM);
            kit.vaults(spec);
        }
        mints.push(taxed);
        let mut market = kit.market();
        let alone = asked(&market, &mints);
        let mut moved = kit.market();
        moved.set_clock(Some(Clock {
            slot: CLOCK.slot + 432_000,
            unix_timestamp: CLOCK.unix_timestamp + 172_800,
            epoch: CLOCK.epoch + 1,
        }));
        assert!(
            asked(&moved, &mints) != alone,
            "the later clock prices otherwise"
        );
        let moved = Arc::new(moved);
        market.set_crew(0, Some(Arc::new(move |_, a| helps(&moved, a))));
        assert!(asked(&market, &mints) == alone);
        assert!(market.ahead().unwrap().counts().taken > 1_000);
    }

    /// The accounts of a chain, read through `at` first.
    struct Read<F>(Chain, F);

    impl<F: Fn()> Accounts for Read<F> {
        fn get(&self, key: &Address) -> Held {
            (self.1)();
            self.0.get(key)
        }
    }

    /// Whether this thread is a helper's, by its name.
    fn helper() -> bool {
        std::thread::current().name() == Some("helper")
    }

    fn spawned<'s>(
        threads: &'s std::thread::Scope<'s, '_>,
        f: impl FnOnce() + Send + 's,
    ) -> std::thread::ScopedJoinHandle<'s, ()> {
        std::thread::Builder::new()
            .name("helper".to_string())
            .spawn_scoped(threads, f)
            .unwrap()
    }

    /// **A panic in a module's arithmetic is its caller's own**: on a
    /// helper it ends the help and reaches nobody, the asker answering as
    /// alone; on the asker it is the asker's, the job ended.
    #[test]
    fn a_panic_is_its_caller_s_own() {
        let (kit, mints) = world(1);
        let asked_of = ask(mints[5], mints[7], 3_000_000, 3);
        let alone = kit::quote(&kit.market(), &asked_of);
        for after in [0, 1, 2, 5, 40] {
            let left = Arc::new(AtomicUsize::new(usize::MAX));
            let read = left.clone();
            let accounts: Moment = Arc::new(Read(kit.chain.clone(), move || {
                if left.load(Ordering::SeqCst) != usize::MAX
                    && left.fetch_sub(1, Ordering::SeqCst) == 0
                {
                    left.store(usize::MAX, Ordering::SeqCst);
                    panic!("a helper's read");
                }
            }));
            let mut market = kit.market_on(accounts);
            let panics = Arc::new(AtomicUsize::new(0));
            let (reads, caught) = (read.clone(), panics.clone());
            market.set_crew(
                0,
                Some(Arc::new(move |m, a| {
                    reads.store(after, Ordering::SeqCst);
                    let ended = catch_unwind(AssertUnwindSafe(|| helps(m, a)));
                    reads.store(usize::MAX, Ordering::SeqCst);
                    caught.fetch_add(usize::from(ended.is_err()), Ordering::SeqCst);
                })),
            );
            assert_eq!(kit::quote(&market, &asked_of), alone, "after {after}");
            assert_eq!(panics.load(Ordering::SeqCst), 1);
            // The asker's own, at a read of its own after the job opened.
            let reads = read.clone();
            market.set_crew(
                0,
                Some(Arc::new(move |_, _| reads.store(3, Ordering::SeqCst))),
            );
            let ended = catch_unwind(AssertUnwindSafe(|| kit::quote(&market, &asked_of).is_ok()));
            assert!(ended.is_err());
            let ahead = market.ahead().unwrap();
            assert_eq!((ahead.open(), ahead.counts().asks), (0, 1));
        }
    }

    /// The accounts of two moments, the second from when it is said; a
    /// read is of the moment it began in, however long `stop` keeps it.
    struct Moments<F>([Chain; 2], Arc<AtomicUsize>, F);

    impl<F: Fn()> Accounts for Moments<F> {
        fn get(&self, key: &Address) -> Held {
            let held = self.0[self.1.load(Ordering::SeqCst)].get(key);
            (self.2)();
            held
        }
    }

    /// **A word given once and waited for**, a minute at most: a test
    /// whose threads wait on each other fails where one does not come,
    /// and never hangs.
    #[derive(Default)]
    struct Word(Mutex<bool>, Condvar);

    impl Word {
        fn give(&self) {
            *self.0.lock().unwrap_or_else(PoisonError::into_inner) = true;
            self.1.notify_all();
        }

        /// Whether it was given.
        fn waited(&self) -> bool {
            let given = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            let minute = std::time::Duration::from_secs(60);
            let (given, _) = self
                .1
                .wait_timeout_while(given, minute, |given| !*given)
                .unwrap_or_else(PoisonError::into_inner);
            *given
        }
    }

    /// What a helper and an asker say to each other: the helper begins,
    /// is stopped inside a price, goes on, and has helped.
    #[derive(Default)]
    struct Words {
        begins: Word,
        stopped: Word,
        goes: Word,
        helped: Word,
    }

    /// **A helper stopped inside a price holds nobody up, and what it
    /// tells late reaches no later ask**: it stops at a read of a job's,
    /// the ask is answered, the pools' amounts move, the next ask opens
    /// its own job, and there the helper goes on, and ends what it was
    /// making of the moment before: the second ask takes nothing, and
    /// answers on the moment after. Both asks are answered before
    /// anything is held to, so that one red fails and holds no thread.
    #[test]
    fn a_helper_that_wakes_in_the_next_job_reaches_it_with_nothing() {
        let (kit, mints) = world(2);
        let (later, _) = world_of(2, 9);
        let asked_of = ask(mints[5], mints[8], 3_000_000, 3);
        let alone = [
            kit::quote(&kit.market(), &asked_of),
            kit::quote(&later.market(), &asked_of),
        ];
        assert!(alone[0] != alone[1]);
        for stop_at in [1usize, 2, 7, 30] {
            let words: Arc<Words> = Arc::default();
            let job = Arc::new(AtomicU64::new(0));
            let (reads, now) = (AtomicUsize::new(0), Arc::new(AtomicUsize::new(0)));
            let said = words.clone();
            let stop = move || {
                if helper() && reads.fetch_add(1, Ordering::SeqCst) + 1 == stop_at {
                    said.stopped.give();
                    said.goes.waited();
                }
            };
            let chains = [kit.chain.clone(), later.chain.clone()];
            let mut market = kit.market_on(Arc::new(Moments(chains, now.clone(), stop)));
            let (jobs, met, ended) = (
                AtomicUsize::new(0),
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicBool::new(false)),
            );
            let (opens, saw, saw_end, told) =
                (words.clone(), met.clone(), ended.clone(), job.clone());
            let opened = move |_: &MemoryMarket, ahead: &Ahead| {
                if jobs.fetch_add(1, Ordering::SeqCst) == 0 {
                    // The helper begins, and stops inside a price.
                    told.store(ahead.open(), Ordering::SeqCst);
                    opens.begins.give();
                    saw.store(opens.stopped.waited(), Ordering::SeqCst);
                } else {
                    // In the next job, it goes on to its end.
                    opens.goes.give();
                    saw_end.store(opens.helped.waited(), Ordering::SeqCst);
                }
            };
            market.set_crew(0, Some(Arc::new(opened)));
            let ahead = market.ahead().unwrap();
            let (answers, taken) = std::thread::scope(|threads| {
                let (market, words, job) = (&market, &words, &job);
                spawned(threads, move || {
                    if words.begins.waited() {
                        ahead.help(market, job.load(Ordering::SeqCst), &mut Scratch::new());
                    }
                    words.helped.give();
                });
                let first = kit::quote(market, &asked_of);
                let taken = ahead.counts().taken;
                now.store(1, Ordering::SeqCst);
                let second = kit::quote(market, &asked_of);
                // Let go, whatever came of it.
                words.goes.give();
                ([first, second], taken)
            });
            assert!(
                met.load(Ordering::SeqCst),
                "stopped inside a price at {stop_at}"
            );
            assert!(
                ended.load(Ordering::SeqCst),
                "ended in the next job at {stop_at}"
            );
            assert_eq!(answers[0], alone[0], "at {stop_at}");
            assert_eq!(answers[1], alone[1], "at {stop_at}");
            assert_eq!(ahead.counts().asks, 2);
            assert_eq!(ahead.counts().taken, taken, "at {stop_at}");
        }
    }

    /// **Helpers on threads of their own, asks one after another and
    /// several at once**: every answer as alone, whatever the threads do.
    #[test]
    fn asks_on_threads_answer_as_alone() {
        let (kit, mints) = world(0);
        let mut market = kit.market();
        let mints = &mints[3..11];
        let alone = asked(&market, mints);
        market.set_crew(8, Some(Arc::new(|_, _| {})));
        let (market, stopped) = (&market, &AtomicBool::new(false));
        std::thread::scope(|threads| {
            for _ in 0..3 {
                spawned(threads, move || {
                    let (mut s, mut last) = (Scratch::new(), 0);
                    let ahead = market.ahead().unwrap();
                    while !stopped.load(Ordering::SeqCst) {
                        let job = ahead.open();
                        if job != 0 && job != last {
                            last = job;
                            ahead.help(market, job, &mut s);
                        }
                        std::hint::spin_loop();
                    }
                });
            }
            let askers: Vec<_> = (0..2)
                .map(|_| threads.spawn(move || asked(market, mints)))
                .collect();
            let answers: Vec<_> = askers.into_iter().map(|a| a.join().unwrap()).collect();
            stopped.store(true, Ordering::SeqCst);
            assert!(answers.iter().all(|answers| *answers == alone));
        });
        let counts = market.ahead().unwrap().counts();
        assert!(counts.asks > 100, "{counts:?}");
    }
}
